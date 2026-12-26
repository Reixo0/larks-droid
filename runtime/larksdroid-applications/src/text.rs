//! Android's text follows the host's font size and Bold text, which Larks
//! keeps in its settings file under `display`.

use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use larksdroid_supervisor::control::{ControlRequest, request};
use rustix::fs::inotify;
use serde_json::Value;

/// Wait before trying again while Android is not there.
const RETRY: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Text {
    size: u32,
    bold: bool,
}

impl Text {
    /// None until the user has picked either, which leaves Android's alone.
    fn of(document: &Value) -> Option<Self> {
        let display = &document["display"];
        let size = display["fontSize"].as_f64();
        let bold = display["boldText"].as_bool();
        (size.is_some() || bold.is_some()).then(|| Self {
            size: size.unwrap_or(100.0).clamp(85.0, 200.0).round() as u32,
            bold: bold.unwrap_or(false),
        })
    }
}

fn settings_path(file: &str) -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .map(|config| config.join("larks").join(file))
}

/// Something in Larks's settings that Android is given.
pub trait Followed: Clone + PartialEq + Send + 'static {
    /// What the log calls it.
    const NAME: &'static str;
    /// The file of Larks's that it is in.
    const FILE: &'static str = "settings.json";

    /// Its value in the settings; None leaves Android's alone.
    fn of(document: &Value) -> Option<Self>;

    fn request(&self) -> ControlRequest;
}

impl Followed for Text {
    const NAME: &'static str = "text size";

    fn of(document: &Value) -> Option<Self> {
        Text::of(document)
    }

    fn request(&self) -> ControlRequest {
        let Text { size, bold } = *self;
        ControlRequest::SetText { size, bold }
    }
}

fn read<T: Followed>(path: &Path) -> Option<T> {
    T::of(&serde_json::from_slice(&std::fs::read(path).ok()?).ok()?)
}

pub fn follow(socket: PathBuf) {
    follow_setting::<Text>(socket);
}

/// Follows the settings on a thread of its own for the life of the process.
pub fn follow_setting<T: Followed>(socket: PathBuf) {
    let Some(path) = settings_path(T::FILE) else {
        return;
    };
    let spawned = thread::Builder::new()
        .name("larksdroid-set".into())
        .spawn(move || watch::<T>(&socket, &path));
    if let Err(error) = spawned {
        eprintln!("larksdroid-applications: {} follow unavailable: {error}", T::NAME);
    }
}

fn watch<T: Followed>(socket: &Path, path: &Path) {
    let folder = path.parent().unwrap_or(path);
    let mut buffer = [MaybeUninit::uninit(); 1024];
    let mut given: Option<T> = None;
    let mut reported = false;
    loop {
        // Watched before the file is read, so no change falls in between.
        // Larks replaces the file, so its folder is watched.
        let events = match changes(folder) {
            Ok(events) => events,
            Err(error) => {
                eprintln!("larksdroid-applications: {} not followed: {error}", T::NAME);
                return;
            }
        };
        let mut events = inotify::Reader::new(events, &mut buffer);
        loop {
            let wanted = read(path);
            if let Some(value) = wanted.as_ref().filter(|_| wanted != given) {
                match give(socket, &value.request()) {
                    Ok(()) => {
                        given = wanted;
                        reported = false;
                    }
                    Err(why) => {
                        // Android is stopped or still booting: once in the log.
                        if !reported {
                            eprintln!("larksdroid-applications: {} deferred: {why}", T::NAME);
                            reported = true;
                        }
                        thread::sleep(RETRY);
                        continue;
                    }
                }
            }
            // Asleep until something in the folder changes.
            if let Err(error) = events.next() {
                if error == rustix::io::Errno::INTR {
                    continue;
                }
                break;
            }
        }
        thread::sleep(RETRY);
    }
}

fn changes(folder: &Path) -> rustix::io::Result<OwnedFd> {
    let events = inotify::init(inotify::CreateFlags::CLOEXEC)?;
    let flags = inotify::WatchFlags::CLOSE_WRITE | inotify::WatchFlags::MOVED_TO;
    inotify::add_watch(&events, folder, flags)?;
    Ok(events)
}

fn give(socket: &Path, wanted: &ControlRequest) -> Result<(), String> {
    match request(socket, wanted) {
        Ok(response) if response.ok => Ok(()),
        Ok(response) => Err(response.message),
        Err(error) => Err(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::Text;
    use serde_json::json;

    #[test]
    fn text_is_left_alone_until_picked() {
        assert_eq!(Text::of(&json!({"display": {}})), None);
        assert_eq!(
            Text::of(&json!({"display": {"fontSize": 130}})),
            Some(Text { size: 130, bold: false })
        );
        assert_eq!(
            Text::of(&json!({"display": {"boldText": true}})),
            Some(Text { size: 100, bold: true })
        );
    }
}
