//! Android's time zone, which follows the host's.
//!
//! The host's zone is the file `/etc/localtime` links to. It is given to
//! Android once Android has started, and again each time the link changes.
use std::ffi::CStr;
use std::fs;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::Path;
use std::process::Stdio;
use std::thread::JoinHandle;
use std::time::Duration;

use super::media_scan::{owned, stopped};
use super::{android_init_pid, diagnostics};
use crate::CellSpec;

const FOLDER: &CStr = c"/etc";
const LINK: &str = "/etc/localtime";
/// The link is replaced by a rename, or removed for UTC.
const MASK: u32 = libc::IN_MOVED_TO | libc::IN_CREATE | libc::IN_DELETE | libc::IN_ONLYDIR;
/// Wait before asking again while Android starts.
const RETRY: Duration = Duration::from_secs(2);

/// Keeps the cell's time zone the host's until dropped.
pub(super) struct ZoneWatch {
    stop: OwnedFd,
    thread: Option<JoinHandle<()>>,
}

impl Drop for ZoneWatch {
    fn drop(&mut self) {
        let value = 1_u64;
        // SAFETY: the eventfd is owned by self and the buffer is 8 bytes.
        unsafe { libc::write(self.stop.as_raw_fd(), (&raw const value).cast(), 8) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(super) fn start(spec: &CellSpec) -> Option<ZoneWatch> {
    let watch = || -> io::Result<ZoneWatch> {
        // SAFETY: plain calls that return a new descriptor or -1.
        let inotify = owned(unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) })?;
        // SAFETY: as above.
        let stop = owned(unsafe { libc::eventfd(0, libc::EFD_CLOEXEC) })?;
        // SAFETY: a valid descriptor and NUL-terminated path.
        if unsafe { libc::inotify_add_watch(inotify.as_raw_fd(), FOLDER.as_ptr(), MASK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let wake = stop.try_clone()?;
        let spec = spec.clone();
        let thread = std::thread::Builder::new()
            .name("time-zone".into())
            .spawn(move || follow(&spec, &inotify, &wake))?;
        Ok(ZoneWatch {
            stop,
            thread: Some(thread),
        })
    };
    watch()
        .inspect_err(|error| eprintln!("time zone watch unavailable: {error}"))
        .ok()
}

fn follow(spec: &CellSpec, inotify: &OwnedFd, stop: &OwnedFd) {
    // The zone Android was last given, or could not be given.
    let mut settled: Option<String> = None;
    loop {
        let zone = host_zone(Path::new(LINK));
        while settled.as_ref() != Some(&zone) {
            match give(spec, &zone) {
                Ok(true) => settled = Some(zone.clone()),
                Ok(false) => {
                    if stopped(stop, RETRY) {
                        return;
                    }
                    if host_zone(Path::new(LINK)) != zone {
                        break;
                    }
                }
                Err(error) => {
                    eprintln!("Android's time zone was not set: {error}");
                    settled = Some(zone.clone());
                }
            }
        }
        if settled.as_ref() == Some(&zone) && !changed(inotify, stop) {
            return;
        }
    }
}

/// Waits for a change in the watched folder; false once `stop` is signalled.
fn changed(inotify: &OwnedFd, stop: &OwnedFd) -> bool {
    let mut fds = [inotify, stop].map(|fd| libc::pollfd {
        fd: fd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    });
    // SAFETY: two valid pollfds over descriptors owned for the whole call.
    let ready = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
    if ready < 0 {
        return io::Error::last_os_error().kind() == io::ErrorKind::Interrupted;
    }
    if fds[1].revents != 0 || fds[0].revents & libc::POLLIN == 0 {
        return false;
    }
    // Which file it was does not matter: the link is read again.
    let mut buffer = [0_u8; 4096];
    // SAFETY: reads into an owned buffer of the given length.
    while unsafe { libc::read(inotify.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len()) } > 0 {}
    true
}

/// The zone `link` names; UTC without one, as systemd has it.
fn host_zone(link: &Path) -> String {
    fs::read_link(link)
        .ok()
        .and_then(|target| {
            let (_, zone) = target.to_str()?.split_once("/zoneinfo/")?;
            valid(zone).then(|| zone.to_owned())
        })
        .unwrap_or_else(|| "UTC".to_owned())
}

fn valid(zone: &str) -> bool {
    zone.starts_with(|first: char| first.is_ascii_alphabetic())
        && zone
            .chars()
            .all(|each| each.is_ascii_alphanumeric() || "_+-/".contains(each))
}

/// Gives Android the zone; false while it has not started.
fn give(spec: &CellSpec, zone: &str) -> Result<bool, String> {
    let Ok(Some(init)) = android_init_pid(spec) else {
        return Ok(false);
    };
    let property = |name| android(init, &["/system/bin/getprop", name]);
    if property("sys.boot_completed").is_none_or(|value| value != "1") {
        return Ok(false);
    }
    let has = || property("persist.sys.timezone").is_some_and(|value| value == zone);
    if has() {
        return Ok(true);
    }
    android(init, &["/system/bin/cmd", "alarm", "set-timezone", zone]);
    if has() {
        Ok(true)
    } else {
        Err(format!("Android did not keep {zone}"))
    }
}

fn android(init: u32, arguments: &[&str]) -> Option<String> {
    let mut command = larksdroid_cpu_placement::command("/usr/bin/timeout");
    command
        .args(["--kill-after=1s", "10s", "/usr/bin/nsenter", "--target"])
        .arg(init.to_string())
        .args([
            "--mount", "--uts", "--ipc", "--net", "--pid", "--cgroup", "--root", "--wd", "--env", "--",
        ])
        .args(arguments);
    let output = diagnostics::capture_with_stdin(&mut command, Stdio::null()).ok()?;
    Some(output.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_zone_is_what_the_link_names() {
        let folder = tempfile::tempdir().unwrap();
        let link = folder.path().join("localtime");
        assert_eq!(host_zone(&link), "UTC");
        for (target, zone) in [
            ("/usr/share/zoneinfo/Europe/Madrid", "Europe/Madrid"),
            ("../usr/share/zoneinfo/America/Argentina/Buenos_Aires", "America/Argentina/Buenos_Aires"),
            ("/usr/share/zoneinfo/Etc/GMT+3", "Etc/GMT+3"),
            ("/usr/share/zoneinfo/--help", "UTC"),
            ("/somewhere/else", "UTC"),
        ] {
            let _ = fs::remove_file(&link);
            std::os::unix::fs::symlink(target, &link).unwrap();
            assert_eq!(host_zone(&link), zone);
        }
    }
}
