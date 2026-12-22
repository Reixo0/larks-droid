//! Android's widgets for the desktop shell: a relay between the widget host
//! in Android and the shell's home screen, which each come and go on their own.
//!
//! Both sides speak frames of a big-endian `u32` length and that many bytes,
//! the first of which is the frame's type. The relay reads none of them; it
//! only tells each side when the other one arrives (`hello`) or leaves (`bye`).
//!
//! Large pictures skip the sockets: the relay owns a file both sides map.
//! Android gets it with the one byte that greets it, the shell finds it beside
//! its socket.
use std::{
    fs,
    io::{self, Read, Write},
    os::unix::{
        fs::{FileTypeExt, OpenOptionsExt, PermissionsExt},
        io::AsRawFd,
        net::{UnixListener, UnixStream},
    },
    path::Path,
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
};

/// One full-screen RGBA picture and some.
const MAX_FRAME: usize = 32 << 20;
const JSON: u8 = 1;
/// The shared file, beside the sockets, and its size: only what is written to
/// it takes memory.
const PIXELS: &str = "widgets-pixels";
const PIXELS_SIZE: u64 = 256 << 20;
/// What each side calls the other's arrival and departure.
const TO_ANDROID: Words = Words {
    hello: br#"{"op":"hello"}"#,
    bye: br#"{"op":"bye"}"#,
};
const TO_SHELL: Words = Words {
    hello: br#"{"type":"hello"}"#,
    bye: br#"{"type":"bye"}"#,
};

#[derive(Clone, Copy)]
struct Words {
    hello: &'static [u8],
    bye: &'static [u8],
}

type End = Arc<Mutex<Option<UnixStream>>>;

/// Listens for Android at `android` and for the shell at `shell`, for as long
/// as the process lives.
pub fn start(android: PathBuf, shell: PathBuf) -> io::Result<()> {
    // Android's path sits below the owner's private directory and is mounted
    // for its system only; the shell runs as the owner.
    let pixels = share(&android.with_file_name(PIXELS))?;
    let android = bind(&android, 0o666)?;
    let shell = bind(&shell, 0o600)?;
    let (to_android, to_shell) = (End::default(), End::default());
    serve(android, Some(pixels), to_android.clone(), TO_ANDROID, to_shell.clone(), TO_SHELL)?;
    serve(shell, None, to_shell, TO_SHELL, to_android, TO_ANDROID)
}

/// A new file each time: whoever still maps the last relay's keeps that one.
fn share(path: &Path) -> io::Result<fs::File> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => (),
    }
    let file = fs::OpenOptions::new().read(true).write(true).create_new(true).mode(0o600).open(path)?;
    // Android opens the descriptor it is given once more, as a user of its own.
    // The directory keeps everyone else out.
    file.set_permissions(fs::Permissions::from_mode(0o666))?;
    file.set_len(PIXELS_SIZE)?;
    Ok(file)
}

/// One byte with `file` attached.
fn greet(client: &UnixStream, file: &fs::File) -> io::Result<()> {
    let mut byte = [1_u8];
    let mut data = libc::iovec { iov_base: byte.as_mut_ptr().cast(), iov_len: 1 };
    let size = u32::try_from(size_of::<libc::c_int>()).expect("a descriptor is small");
    // Aligned as a cmsghdr must be, and large enough for one descriptor.
    let mut control = [0_u64; 8];
    // SAFETY: all of the message lives until sendmsg returns, and `control`
    // holds CMSG_SPACE of one descriptor.
    let sent = unsafe {
        let mut message: libc::msghdr = std::mem::zeroed();
        message.msg_iov = &raw mut data;
        message.msg_iovlen = 1;
        message.msg_control = control.as_mut_ptr().cast();
        message.msg_controllen = libc::CMSG_SPACE(size) as _;
        let header = libc::CMSG_FIRSTHDR(&raw const message);
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = libc::CMSG_LEN(size) as _;
        libc::CMSG_DATA(header).cast::<libc::c_int>().write_unaligned(file.as_raw_fd());
        libc::sendmsg(client.as_raw_fd(), &raw const message, libc::MSG_NOSIGNAL)
    };
    if sent == 1 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

fn bind(path: &Path, mode: u32) -> io::Result<UnixListener> {
    match fs::symlink_metadata(path) {
        Ok(found) if found.file_type().is_socket() => fs::remove_file(path)?,
        Ok(_) => return Err(io::Error::other("widget endpoint is not a socket")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error),
    }
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    Ok(listener)
}

/// Takes one client at a time; the next one waits until it leaves.
fn serve(listener: UnixListener, greeting: Option<fs::File>, own: End, own_words: Words, other: End, other_words: Words) -> io::Result<()> {
    thread::Builder::new()
        .name("larks-widgets".into())
        .spawn(move || {
            larksdroid_cpu_placement::current(larksdroid_cpu_placement::Role::Normal);
            for client in listener.incoming() {
                let Ok(client) = client else { continue };
                let Ok(writer) = client.try_clone() else { continue };
                if greeting.as_ref().is_some_and(|file| greet(&client, file).is_err()) {
                    continue;
                }
                *own.lock().unwrap() = Some(writer);
                if other.lock().unwrap().is_some() {
                    say(&other, other_words.hello);
                    say(&own, own_words.hello);
                }
                let _ = pump(client, &other);
                *own.lock().unwrap() = None;
                say(&other, other_words.bye);
            }
        })
        .map(drop)
}

fn say(end: &End, words: &[u8]) {
    let mut frame = Vec::with_capacity(words.len() + 1);
    frame.push(JSON);
    frame.extend_from_slice(words);
    deliver(end, &frame);
}

/// Whole frames only, so what the relay says never lands inside one.
fn deliver(end: &End, frame: &[u8]) {
    let mut end = end.lock().unwrap();
    let Some(stream) = end.as_mut() else { return };
    let length = u32::try_from(frame.len()).expect("frames are bounded");
    if stream
        .write_all(&length.to_be_bytes())
        .and_then(|()| stream.write_all(frame))
        .is_err()
    {
        // Its own reader sees the closed socket and makes room for the next.
        let _ = stream.shutdown(std::net::Shutdown::Both);
        *end = None;
    }
}

fn pump(mut from: UnixStream, to: &End) -> io::Result<()> {
    let mut length = [0; 4];
    let mut frame = Vec::new();
    loop {
        from.read_exact(&mut length)?;
        let size = u32::from_be_bytes(length) as usize;
        if size == 0 || size > MAX_FRAME {
            return Err(io::Error::other("invalid widget frame"));
        }
        frame.resize(size, 0);
        from.read_exact(&mut frame)?;
        deliver(to, &frame);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::{fd::FromRawFd, unix::fs::FileExt};
    use std::time::Duration;

    fn read(stream: &mut UnixStream) -> Vec<u8> {
        let mut length = [0; 4];
        stream.read_exact(&mut length).unwrap();
        let mut frame = vec![0; u32::from_be_bytes(length) as usize];
        stream.read_exact(&mut frame).unwrap();
        frame
    }
    fn write(stream: &mut UnixStream, frame: &[u8]) {
        stream
            .write_all(&u32::try_from(frame.len()).unwrap().to_be_bytes())
            .unwrap();
        stream.write_all(frame).unwrap();
    }
    fn connect(path: &Path) -> UnixStream {
        let stream = UnixStream::connect(path).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        stream
    }
    fn json(words: &[u8]) -> Vec<u8> {
        [&[JSON], words].concat()
    }

    /// Takes the greeting and the file that comes with it.
    fn greeted(client: &UnixStream) -> fs::File {
        let mut byte = [0_u8];
        let mut data = libc::iovec { iov_base: byte.as_mut_ptr().cast(), iov_len: 1 };
        let mut control = [0_u64; 8];
        // SAFETY: the buffers outlive recvmsg, and the kernel made the
        // descriptor for us alone.
        unsafe {
            let mut message: libc::msghdr = std::mem::zeroed();
            message.msg_iov = &raw mut data;
            message.msg_iovlen = 1;
            message.msg_control = control.as_mut_ptr().cast();
            message.msg_controllen = size_of_val(&control) as _;
            assert_eq!(libc::recvmsg(client.as_raw_fd(), &raw mut message, 0), 1);
            assert_eq!(byte, [1]);
            let header = libc::CMSG_FIRSTHDR(&raw const message);
            assert_eq!((*header).cmsg_type, libc::SCM_RIGHTS);
            fs::File::from_raw_fd(libc::CMSG_DATA(header).cast::<libc::c_int>().read_unaligned())
        }
    }

    #[test]
    fn relays_whole_frames_and_tells_who_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let (android_path, shell_path) = (dir.path().join("a"), dir.path().join("s"));
        start(android_path.clone(), shell_path.clone()).unwrap();
        let mut android = connect(&android_path);
        let shared = greeted(&android);
        assert_eq!(shared.metadata().unwrap().len(), PIXELS_SIZE);
        // Both sides see the same memory.
        shared.write_at(b"pixels", 4096).unwrap();
        let mut seen = [0; 6];
        fs::File::open(dir.path().join(PIXELS)).unwrap().read_exact_at(&mut seen, 4096).unwrap();
        assert_eq!(&seen, b"pixels");
        thread::sleep(Duration::from_millis(50));
        let mut shell = connect(&shell_path);
        assert_eq!(read(&mut android), json(TO_ANDROID.hello));
        assert_eq!(read(&mut shell), json(TO_SHELL.hello));

        let picture: Vec<u8> = (0..3_000_000u32).map(|i| i as u8).collect();
        let sender = {
            let (mut android, picture) = (android.try_clone().unwrap(), picture.clone());
            thread::spawn(move || write(&mut android, &picture))
        };
        assert_eq!(read(&mut shell), picture);
        sender.join().unwrap();
        write(&mut shell, b"\x01tap");
        assert_eq!(read(&mut android), b"\x01tap");

        // The shell restarts: Android hears it leave and come back.
        drop(shell);
        assert_eq!(read(&mut android), json(TO_ANDROID.bye));
        let mut shell = connect(&shell_path);
        assert_eq!(read(&mut android), json(TO_ANDROID.hello));
        assert_eq!(read(&mut shell), json(TO_SHELL.hello));
        drop(android);
        assert_eq!(read(&mut shell), json(TO_SHELL.bye));
    }
}
