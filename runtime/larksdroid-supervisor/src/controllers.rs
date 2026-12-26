//! Game controllers for Android.
//!
//! Android sees no input device of the host: touches and keys come from the
//! compositor, which knows what is in front. Games want to see a controller
//! itself, though, its sticks and what it can do. So the nodes of game
//! controllers, and of nothing else, are put into a folder that Android has
//! read-only as `/dev/input`, and taken away again when the controller goes.
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::Duration;

use super::media_scan::{owned, stopped};
use crate::CellSpec;
use crate::development::{CONTROLLERS_MAKING, CONTROLLERS_OFFERED};

const HOST: &str = "/dev/input";
/// `AID_INPUT`, which Android's input reader is in.
const ANDROID_INPUT: u32 = 1004;
/// How the controllers `nx809j-gamepad` makes are located.
const VIRTUAL: &[u8] = b"nx809j-vpad";
/// By then `nx809j-gamepad` has taken a controller that it stands in for.
const SETTLE: Duration = Duration::from_millis(900);
/// How often to look whether a taken controller was let go.
const TAKEN: Duration = Duration::from_secs(2);

const EV_KEY: u32 = 1;
const EV_ABS: u32 = 3;
const EVIOCGRAB: u32 = 0x4004_4590;

/// Keeps Android's controllers those of the host until dropped.
pub(super) struct ControllerWatch {
    stop: OwnedFd,
    thread: Option<JoinHandle<()>>,
}

impl Drop for ControllerWatch {
    fn drop(&mut self) {
        let value = 1_u64;
        // SAFETY: the eventfd is owned by self and the buffer is 8 bytes.
        unsafe { libc::write(self.stop.as_raw_fd(), (&raw const value).cast(), 8) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(super) fn start(spec: &CellSpec) -> Option<ControllerWatch> {
    let watch = || -> io::Result<ControllerWatch> {
        // SAFETY: plain calls that return a new descriptor or -1.
        let inotify = owned(unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) })?;
        // SAFETY: as above.
        let stop = owned(unsafe { libc::eventfd(0, libc::EFD_CLOEXEC) })?;
        // SAFETY: a valid descriptor and NUL-terminated path.
        if unsafe {
            libc::inotify_add_watch(
                inotify.as_raw_fd(),
                c"/dev/input".as_ptr(),
                libc::IN_CREATE | libc::IN_DELETE | libc::IN_ONLYDIR,
            )
        } < 0
        {
            return Err(io::Error::last_os_error());
        }
        let wake = stop.try_clone()?;
        let mut shelf = Shelf::new(&spec.runtime_dir);
        let thread = std::thread::Builder::new()
            .name("controllers".into())
            .spawn(move || follow(&mut shelf, &inotify, &wake))?;
        Ok(ControllerWatch {
            stop,
            thread: Some(thread),
        })
    };
    watch()
        .inspect_err(|error| eprintln!("Android gets no controllers: {error}"))
        .ok()
}

fn follow(shelf: &mut Shelf, inotify: &OwnedFd, stop: &OwnedFd) {
    loop {
        // The ones made here are ready at once.
        let mut ready = found(false);
        ready.extend(shelf.still_there());
        shelf.sync(&ready);
        if stopped(stop, SETTLE) {
            return;
        }
        if drain(inotify) {
            continue;
        }
        loop {
            let all = found(true);
            let taken = all.values().any(|one| one.taken);
            shelf.sync(&all);
            match wait(inotify, stop, taken.then_some(TAKEN)) {
                Wake::Stop => return,
                Wake::Changed => break,
                Wake::Again => {}
            }
        }
        drain(inotify);
    }
}

enum Wake {
    Stop,
    Changed,
    Again,
}

fn wait(inotify: &OwnedFd, stop: &OwnedFd, timeout: Option<Duration>) -> Wake {
    let mut fds = [inotify, stop].map(|fd| libc::pollfd {
        fd: fd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    });
    let timeout = timeout.map_or(-1, |time| {
        i32::try_from(time.as_millis()).unwrap_or(i32::MAX)
    });
    // SAFETY: two valid pollfds over descriptors owned for the whole call.
    let ready = unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout) };
    if ready < 0 {
        return if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            Wake::Again
        } else {
            Wake::Stop
        };
    }
    if fds[1].revents != 0 {
        Wake::Stop
    } else if fds[0].revents & libc::POLLIN != 0 {
        Wake::Changed
    } else if fds[0].revents != 0 {
        Wake::Stop
    } else {
        Wake::Again
    }
}

/// Whether anything came or went since the last time.
fn drain(inotify: &OwnedFd) -> bool {
    let mut buffer = [0_u8; 4096];
    let mut any = false;
    // SAFETY: reads into an owned buffer of the given length.
    while unsafe {
        libc::read(
            inotify.as_raw_fd(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
        )
    } > 0
    {
        any = true;
    }
    any
}

/// A controller of the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Controller {
    device: u64,
    /// Another controller may get the same name and number.
    inode: u64,
    /// Someone keeps what it does to themselves: `nx809j-gamepad`, which
    /// stands in for it. Android would see a second one that does nothing.
    taken: bool,
}

/// The host's controllers by the names of their nodes; without `all`, only
/// those `nx809j-gamepad` makes.
fn found(all: bool) -> BTreeMap<String, Controller> {
    let Ok(entries) = fs::read_dir(HOST) else {
        return BTreeMap::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let number = name.strip_prefix("event")?;
            if number.is_empty() || !number.bytes().all(|each| each.is_ascii_digit()) {
                return None;
            }
            let node = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
                .open(entry.path())
                .ok()?;
            let metadata = node.metadata().ok()?;
            if !metadata.file_type().is_char_device() || !is_controller(&node) {
                return None;
            }
            let own = located(&node, VIRTUAL);
            if !own && !all {
                return None;
            }
            Some((
                name,
                Controller {
                    device: metadata.rdev(),
                    inode: metadata.ino(),
                    taken: !own && is_taken(&node),
                },
            ))
        })
        .collect()
}

const fn read_request(number: u32, length: usize) -> u32 {
    #[allow(clippy::cast_possible_truncation)]
    let length = length as u32;
    2 << 30 | length << 16 | (b'E' as u32) << 8 | number
}

/// Reads `buffer` with an evdev request; what is not filled stays zero.
fn ask(node: &File, number: u32, buffer: &mut [u8]) -> bool {
    let request = read_request(number, buffer.len());
    // SAFETY: the request carries the length of the buffer it fills.
    unsafe {
        libc::ioctl(
            node.as_raw_fd(),
            libc::Ioctl::from(request),
            buffer.as_mut_ptr(),
        ) >= 0
    }
}

fn is_controller(node: &File) -> bool {
    let (mut keys, mut axes) = ([0_u8; 96], [0_u8; 8]);
    ask(node, 0x20 + EV_KEY, &mut keys)
        && ask(node, 0x20 + EV_ABS, &mut axes)
        && plays(&keys, &axes)
}

/// Whether these buttons and axes are a controller's: a joystick's or
/// gamepad's button and a stick. The phone's shoulder triggers have no
/// stick, a controller's touchpad and motion sensors no such button.
fn plays(keys: &[u8], axes: &[u8]) -> bool {
    let has = |bits: &[u8], bit: usize| bits[bit / 8] & (1 << (bit % 8)) != 0;
    (0x120..0x140).any(|button| has(keys, button)) && has(axes, 0) && has(axes, 1)
}

fn located(node: &File, prefix: &[u8]) -> bool {
    let mut place = [0_u8; 64];
    ask(node, 0x07, &mut place) && place.starts_with(prefix)
}

/// Only one can have a device to itself, so trying tells whether one does.
fn is_taken(node: &File) -> bool {
    let grab = |on: libc::c_ulong| {
        // SAFETY: EVIOCGRAB takes a plain number.
        unsafe { libc::ioctl(node.as_raw_fd(), libc::Ioctl::from(EVIOCGRAB), on) }
    };
    if grab(1) == 0 {
        grab(0);
        return false;
    }
    io::Error::last_os_error().raw_os_error() == Some(libc::EBUSY)
}

/// The folder Android has as `/dev/input`.
struct Shelf {
    making: PathBuf,
    offered: PathBuf,
    now: BTreeMap<String, Controller>,
}

impl Shelf {
    fn new(runtime: &Path) -> Self {
        Self {
            making: runtime.join(CONTROLLERS_MAKING),
            offered: runtime.join(CONTROLLERS_OFFERED),
            now: BTreeMap::new(),
        }
    }

    /// What was offered and has not left the host.
    fn still_there(&self) -> BTreeMap<String, Controller> {
        let mut now = self.now.clone();
        now.retain(|name, one| {
            fs::metadata(Path::new(HOST).join(name)).is_ok_and(|node| node.ino() == one.inode)
        });
        now
    }

    fn sync(&mut self, all: &BTreeMap<String, Controller>) {
        let (gone, new) = changes(&self.now, all);
        for name in gone {
            if let Err(error) = fs::remove_file(self.offered.join(&name)) {
                eprintln!("Android keeps the controller {name}: {error}");
            }
            self.now.remove(&name);
        }
        for (name, controller) in new {
            match self.offer(&name, controller) {
                Ok(()) => {
                    eprintln!("Android got the controller {name}");
                    self.now.insert(name, controller);
                }
                Err(error) => eprintln!("Android did not get the controller {name}: {error}"),
            }
        }
    }

    /// Android opens a node the moment its name appears, so it is made
    /// elsewhere and gets its name once Android may open it.
    fn offer(&self, name: &str, controller: Controller) -> io::Result<()> {
        let making = self.making.join(name);
        let _ = fs::remove_file(&making);
        let path = std::ffi::CString::new(making.as_os_str().as_bytes())?;
        // SAFETY: the path is NUL-terminated and outlives the call.
        if unsafe { libc::mknod(path.as_ptr(), libc::S_IFCHR | 0o600, controller.device) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let done = std::os::unix::fs::chown(&making, Some(0), Some(ANDROID_INPUT))
            .and_then(|()| {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&making, fs::Permissions::from_mode(0o660))
            })
            .and_then(|()| fs::hard_link(&making, self.offered.join(name)));
        let _ = fs::remove_file(&making);
        done
    }
}

/// What to take away and what to put there to get from `now` to `all`.
fn changes(
    now: &BTreeMap<String, Controller>,
    all: &BTreeMap<String, Controller>,
) -> (Vec<String>, Vec<(String, Controller)>) {
    let wanted = |name: &String| all.get(name).filter(|one| !one.taken);
    let gone = now
        .iter()
        .filter(|(name, one)| wanted(name) != Some(one))
        .map(|(name, _)| name.clone())
        .collect();
    let new = all
        .iter()
        .filter(|(name, one)| !one.taken && now.get(*name) != Some(one))
        .map(|(name, one)| (name.clone(), *one))
        .collect();
    (gone, new)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bits(all: &[usize]) -> [u8; 96] {
        let mut bytes = [0; 96];
        for bit in all {
            bytes[bit / 8] |= 1 << (bit % 8);
        }
        bytes
    }

    #[test]
    fn only_controllers_are_offered() {
        let sticks = bits(&[0, 1, 2, 5, 16, 17]);
        assert!(plays(&bits(&[0x130, 0x131, 0x136]), &sticks[..8]));
        assert!(plays(&bits(&[0x120]), &sticks[..8]));
        // The phone's shoulder triggers.
        assert!(!plays(&bits(&[0x130, 0x136, 0x137]), &[0; 8]));
        // A touchscreen, a touchpad, a mouse, motion sensors, a keyboard.
        assert!(!plays(&bits(&[0x14a]), &sticks[..8]));
        assert!(!plays(&bits(&[0x110, 0x145, 0x14a]), &sticks[..8]));
        assert!(!plays(&bits(&[0x110, 0x111]), &[0; 8]));
        assert!(!plays(&bits(&[]), &sticks[..8]));
        assert!(!plays(&bits(&[1, 30, 57]), &[0; 8]));
    }

    #[test]
    fn requests_are_the_kernels() {
        // EVIOCGBIT(EV_ABS, 8) and EVIOCGPHYS(64).
        assert_eq!(read_request(0x20 + EV_ABS, 8), 0x8008_4523);
        assert_eq!(read_request(0x07, 64), 0x8040_4507);
    }

    #[test]
    fn a_taken_or_replaced_controller_goes() {
        let one = |inode, taken| Controller {
            device: 5,
            inode,
            taken,
        };
        let set = |all: &[(&str, Controller)]| -> BTreeMap<String, Controller> {
            all.iter()
                .map(|(name, one)| ((*name).to_owned(), *one))
                .collect()
        };
        let now = set(&[("event1", one(1, false)), ("event2", one(2, false))]);
        assert_eq!(changes(&now, &now), (vec![], vec![]));
        let all = set(&[("event1", one(1, true)), ("event2", one(3, false))]);
        assert_eq!(
            changes(&now, &all),
            (
                vec!["event1".into(), "event2".into()],
                vec![("event2".into(), one(3, false))]
            )
        );
        assert_eq!(changes(&set(&[]), &all).1.len(), 1);
    }
}
