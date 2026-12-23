//! Android notifications on the desktop session bus. No work runs on the render loop.
use crate::activation::HostGrants;
use async_io::Async;
use futures_lite::{
    StreamExt, future,
    io::{AsyncReadExt, AsyncWriteExt},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, FileTypeExt, OpenOptionsExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::PathBuf,
    time::Duration,
};
use zbus::{Connection, MatchRule, Message, MessageStream, Proxy, message::Type, zvariant::Value};
const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
// Room for a 96 px large icon in hex next to the longest texts.
// A player carries its art (≤ 300 KB hex), a 96 px icon, a 96 px small icon
// and up to four 96 px button icons: up to about 900 KB of JSON.
const MAX_FRAME: usize = 1 << 20;
const MAX_ACTIVE: usize = 256;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub struct Bridge {
    stop: UnixStream,
    path: PathBuf,
}
impl Bridge {
    pub fn start(path: PathBuf, grants: HostGrants) -> io::Result<Self> {
        match fs::symlink_metadata(&path) {
            Ok(m) if m.file_type().is_socket() => fs::remove_file(&path)?,
            Ok(_) => return Err(io::Error::other("notification endpoint is not a socket")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        let listener = Async::new(UnixListener::bind(&path)?)?;
        // Private host parent and system-only guest mount protect this path.
        fs::set_permissions(&path, fs::Permissions::from_mode(0o666))?;
        let (stop, stopped) = UnixStream::pair()?;
        let stopped = Async::new(stopped)?;
        let state_path = path.with_extension("state");
        std::thread::Builder::new()
            .name("larksdroid-notifications".into())
            .spawn(move || {
                larksdroid_cpu_placement::current(larksdroid_cpu_placement::Role::Background);
                future::block_on(async move {
                    loop {
                        let result = future::race(run(&listener, &state_path, &grants), async {
                            let mut b = [0];
                            let _ = (&stopped).read(&mut b).await;
                            Ok(())
                        })
                        .await;
                        match result {
                            Ok(()) => break,
                            Err(_) => eprintln!(
                                "LarksDroid notifications: session bus disconnected; retrying"
                            ),
                        }
                        let stop = future::race(
                            async {
                                async_io::Timer::after(Duration::from_secs(2)).await;
                                false
                            },
                            async {
                                let mut b = [0];
                                let _ = (&stopped).read(&mut b).await;
                                true
                            },
                        )
                        .await;
                        if stop {
                            break;
                        }
                    }
                });
            })?;
        eprintln!("LARKSDROID_NOTIFICATIONS_ABI=6;");
        Ok(Self { stop, path })
    }
}
impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.stop.shutdown(std::net::Shutdown::Both);
        let _ = fs::remove_file(&self.path);
    }
}
fn default_true() -> bool {
    true
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Action {
    key: String,
    label: String,
    /// The action's intent name (DeskClock's PAUSE_TIMER, say), or empty.
    #[serde(default)]
    intent: String,
    /// CallStyle action role: "answer", "decline", "hang_up", or empty.
    #[serde(default)]
    role: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct RemoteInputAction {
    action: String,
    label: String,
    #[serde(default)]
    placeholder: String,
    #[serde(default)]
    choices: Vec<String>,
    #[serde(default = "default_true")]
    allow_free_form: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Note {
    key: String,
    version: String,
    package: String,
    app: String,
    title: String,
    body: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    big_text: String,
    #[serde(default)]
    title_big: String,
    #[serde(default)]
    summary_text: String,
    #[serde(default)]
    lines: Vec<String>,
    actions: Vec<Action>,
    #[serde(default)]
    remote_inputs: Vec<RemoteInputAction>,
    #[serde(default)]
    reply_history: Vec<String>,
    urgency: u8,
    ongoing: bool,
    clearable: bool,
    /// The 48 px app icon as RGBA hex.
    icon: String,
    /// Android's heads-up decision for this post.
    alert: bool,
    /// Android's group key; empty when the notification is not grouped.
    group: String,
    summary: bool,
    /// Milliseconds since the epoch.
    when: i64,
    #[serde(default = "default_true")]
    show_when: bool,
    /// Percent, or -1 without a determinate progress bar.
    progress: i32,
    #[serde(default)]
    progress_indeterminate: bool,
    /// Notification.color (0xAARRGGBB as signed 32-bit int; 0 = none).
    #[serde(default)]
    color: i32,
    #[serde(default)]
    colorized: bool,
    category: String,
    user: u32,
    /// The launcher activity, `package/class`, or empty.
    component: String,
    /// The 144 (or 96) px large icon (a contact photo, say) as RGBA hex, or empty.
    large_icon: String,
    /// BigPictureStyle image as JPEG hex, <= 150 KB raw, or empty.
    #[serde(default)]
    picture: String,
    #[serde(default)]
    picture_collapsed: bool,
    /// The small icon (the status bar's, white on clear) as RGBA hex: 96 px
    /// (48 px from older SystemUI builds), or empty.
    #[serde(default)]
    small_icon: String,
    /// The channel's name, or empty.
    #[serde(default)]
    channel: String,
    /// Notification.number: the count the app gives, 0 for none.
    #[serde(default)]
    number: i32,
    /// Whether the user may change the channel's importance.
    #[serde(default)]
    configurable: bool,
    /// Notification.EXTRA_SUB_TEXT: the header's extra line (a download's
    /// time left), or empty.
    #[serde(default)]
    sub_text: String,
    /// The channel's id, or empty.
    #[serde(default)]
    channel_id: String,
    /// Milliseconds since the epoch the notification's chronometer counts
    /// from (or down to, with `count_down`); 0 for none.
    #[serde(default)]
    chronometer: i64,
    #[serde(default)]
    count_down: bool,
    /// CallStyle: incoming, ongoing or screening; empty for none.
    #[serde(default)]
    call: String,
    /// The last MessagingStyle messages, oldest first.
    messages: Vec<ChatMessage>,
    /// Notification.EXTRA_IS_GROUP_CONVERSATION.
    #[serde(default)]
    group_conversation: bool,
    /// MessagingStyle sender avatars (sender name -> 120 px RGBA hex).
    #[serde(default)]
    sender_icons: HashMap<String, String>,
    /// A media notification's session: the host shows a player instead.
    #[serde(default)]
    media: Option<Media>,
}
/// What a media session plays and the buttons it offers (SystemUI's
/// MediaData).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Media {
    playing: bool,
    buffering: bool,
    /// Milliseconds, when this was sent.
    position: i64,
    /// Playback speed in thousandths; 0 while not playing.
    rate: i32,
    /// Milliseconds, or 0 when unknown.
    duration: i64,
    title: String,
    artist: String,
    album: String,
    /// The artwork as a JPEG in hex, or empty.
    art: String,
    /// The app's small icon at 96 px (4 px per dp) as RGBA hex, or empty:
    /// the player shows it larger than the status bar does.
    #[serde(default)]
    icon: String,
    play: bool,
    pause: bool,
    next: bool,
    previous: bool,
    seek: bool,
    /// The app's own buttons (`PlaybackState.CustomAction`).
    custom: Vec<CustomAction>,
    /// The app has a media browser: SystemUI keeps a resume player for it
    /// after the session ends.
    #[serde(default)]
    resumable: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct CustomAction {
    id: String,
    label: String,
    /// 48 px RGBA as hex, or empty.
    icon: String,
}
impl Media {
    fn valid(&self) -> bool {
        let text = |s: &String| s.len() <= 4096 && !s.contains('\0');
        self.position >= 0
            && self.duration >= 0
            && self.duration <= 7 * 24 * 3_600_000
            && (-100_000..=100_000).contains(&self.rate)
            && [&self.title, &self.artist, &self.album]
                .into_iter()
                .all(text)
            && self.art.len() <= 300_000
            && self.art.len().is_multiple_of(2)
            && self.art.bytes().all(|b| b.is_ascii_hexdigit())
            && rgba_hex(&self.icon, 96)
            && self.custom.len() <= 4
            && self.custom.iter().all(|a| {
                !a.id.is_empty()
                    && a.id.len() <= 1024
                    && text(&a.id)
                    && text(&a.label)
                    && square_rgba_hex(&a.icon, 96)
            })
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct ChatMessage {
    sender: String,
    text: String,
}
impl Note {
    /// The notification settings Larks may change through actions: the app's
    /// settings always, the channel's importance when Android allows it.
    fn controls(&self) -> Vec<&'static str> {
        let mut controls = vec!["x-larks-settings"];
        if self.configurable {
            controls.extend(["x-larks-alerting", "x-larks-silent", "x-larks-turn-off"]);
        }
        controls
    }
}
fn rgba_hex(hex: &str, size: usize) -> bool {
    hex.is_empty() || (hex.len() == size * size * 8 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}
/// A square RGBA icon of any side up to [max] px (a custom action's, at the
/// app's own size), or empty.
fn square_rgba_hex(hex: &str, max: usize) -> bool {
    if hex.is_empty() {
        return true;
    }
    let pixels = hex.len() / 8;
    let side = pixels.isqrt();
    hex.len() % 8 == 0 && side >= 1 && side <= max && side * side == pixels && rgba_hex(hex, side)
}
impl Note {
    fn valid(&self) -> bool {
        !self.key.is_empty()
            && self.key.len() <= 2048
            && !self.version.is_empty()
            && self.version.len() <= 96
            && self.package.len() <= 256
            && self
                .package
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_')
            && self.app.len() <= 1024
            && self.title.len() <= 8192
            && self.body.len() <= 32768
            && self.text.len() <= 32768
            && self.big_text.len() <= 32768
            && self.title_big.len() <= 8192
            && self.summary_text.len() <= 1024
            && self.lines.len() <= 7
            && self.lines.iter().all(|l| l.len() <= 4096 && !l.contains('\0'))
            && self.reply_history.len() <= 3
            && self
                .reply_history
                .iter()
                .all(|h| h.len() <= 4096 && !h.contains('\0'))
            && self.picture.len() <= 300_000
            && self.picture.len().is_multiple_of(2)
            && self.picture.bytes().all(|b| b.is_ascii_hexdigit())
            && self.remote_inputs.len() <= 4
            && self.remote_inputs.iter().all(|r| {
                r.action
                    .strip_prefix("action-")
                    .is_some_and(|n| n.parse::<u8>().is_ok_and(|i| i < 16))
                    && r.label.len() <= 1024
                    && !r.label.contains('\0')
                    && r.placeholder.len() <= 1024
                    && !r.placeholder.contains('\0')
                    && r.choices.len() <= 6
                    && r.choices.iter().all(|c| c.len() <= 512 && !c.contains('\0'))
            })
            && [
                &self.key,
                &self.version,
                &self.app,
                &self.title,
                &self.body,
                &self.text,
                &self.big_text,
                &self.title_big,
                &self.summary_text,
            ]
                .iter()
                .all(|s| !s.contains('\0'))
            && self.urgency <= 2
            && rgba_hex(&self.icon, 48)
            && (rgba_hex(&self.large_icon, 144) || rgba_hex(&self.large_icon, 96))
            && (rgba_hex(&self.small_icon, 96) || rgba_hex(&self.small_icon, 48))
            && self.channel.len() <= 1024
            && !self.channel.contains('\0')
            && self.channel_id.len() <= 1024
            && !self.channel_id.contains('\0')
            && self.chronometer >= 0
            && matches!(self.call.as_str(), "" | "incoming" | "ongoing" | "screening")
            && self.actions.iter().all(|a| {
                a.intent.len() <= 1024
                    && !a.intent.contains('\0')
                    && matches!(a.role.as_str(), "" | "answer" | "decline" | "hang_up")
            })
            && self.number >= 0
            && self.group.len() <= 512
            && self.category.len() <= 64
            && (-1..=100).contains(&self.progress)
            && (self.component.is_empty()
                || (self.component.len() <= 511
                    && self
                        .component
                        .strip_prefix(&self.package)
                        .is_some_and(|class| class.len() > 1 && class.starts_with('/'))))
            && [&self.group, &self.category, &self.component]
                .iter()
                .all(|s| !s.contains('\0'))
            && self.messages.len() <= 5
            && self.messages.iter().all(|m| {
                m.sender.len() <= 1024
                    && m.text.len() <= 4096
                    && !m.sender.contains('\0')
                    && !m.text.contains('\0')
            })
            && self.sender_icons.len() <= 5
            && self.sender_icons.iter().all(|(sender, icon)| {
                !sender.is_empty()
                    && sender.len() <= 1024
                    && !sender.contains('\0')
                    && (rgba_hex(icon, 120) || rgba_hex(icon, 96))
            })
            && self.media.as_ref().is_none_or(Media::valid)
            && self.actions.len() <= 20
            && self.actions.iter().all(|a| {
                (a.key == "default"
                    || matches!(
                        a.key.as_str(),
                        "call-answer" | "call-decline" | "call-hang-up"
                    )
                    || a.key
                        .strip_prefix("action-")
                        .is_some_and(|n| n.parse::<u8>().is_ok_and(|i| i < 16)))
                    && a.label.len() <= 1024
                    && !a.label.contains('\0')
            })
    }
}
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Frame {
    Hello { abi: u32 },
    Begin,
    Post { notification: Note },
    Remove { key: String, version: String },
    End,
    /// The apps Android's task manager lists.
    Active { apps: Vec<active::App> },
    /// The next alarm clock, milliseconds since the epoch, 0 for none.
    Alarm { at: i64 },
    /// NFC: -1 no adapter, 0 off, 1 on.
    Nfc { state: i32 },
    /// An app's text toast, in place of the one showing.
    Toast(toast::Toast),
    ToastHide,
}
struct Peer {
    socket: Async<UnixStream>,
    buffer: Vec<u8>,
    hello: bool,
    snapshot: Option<BTreeMap<String, Note>>,
    known: BTreeMap<String, String>,
    synced: bool,
}
enum Update {
    Snapshot(BTreeMap<String, Note>),
    Post(Note),
    Remove { key: String, version: String },
    Active(Vec<active::App>),
    Alarm(i64),
    Nfc(i32),
    Toast(toast::Toast),
    ToastHide,
}
impl Peer {
    fn ingest(&mut self, bytes: &[u8]) -> Result<Vec<Update>> {
        self.buffer.extend_from_slice(bytes);
        let mut complete = vec![];
        loop {
            if self.buffer.len() < 4 {
                break;
            }
            let length = u32::from_be_bytes(self.buffer[..4].try_into()?) as usize;
            if length == 0 || length > MAX_FRAME {
                return Err("invalid notification frame".into());
            }
            if self.buffer.len() < length + 4 {
                break;
            }
            let frame: Frame = serde_json::from_slice(&self.buffer[4..length + 4])?;
            self.buffer.drain(..length + 4);
            match frame {
                Frame::Hello { abi: 6 } if !self.hello => self.hello = true,
                Frame::Active { apps } if self.hello && active::valid(&apps) => {
                    complete.push(Update::Active(apps));
                }
                Frame::Alarm { at } if self.hello && at >= 0 => complete.push(Update::Alarm(at)),
                Frame::Nfc { state } if self.hello => complete.push(Update::Nfc(state)),
                Frame::Toast(toast) if self.hello && toast.valid() => {
                    complete.push(Update::Toast(toast));
                }
                Frame::ToastHide if self.hello => complete.push(Update::ToastHide),
                Frame::Begin if self.hello && self.snapshot.is_none() => {
                    self.snapshot = Some(BTreeMap::new())
                }
                Frame::Post { notification: n } if self.hello && n.valid() => {
                    if let Some(snapshot) = self.snapshot.as_mut() {
                        if snapshot.len() >= MAX_ACTIVE
                            || snapshot.insert(n.key.clone(), n).is_some()
                        {
                            return Err("invalid notification snapshot".into());
                        }
                    } else {
                        if !self.synced
                            || (!self.known.contains_key(&n.key) && self.known.len() >= MAX_ACTIVE)
                        {
                            return Err(
                                "notification delta before snapshot or over capacity".into()
                            );
                        }
                        self.known.insert(n.key.clone(), n.version.clone());
                        complete.push(Update::Post(n));
                    }
                }
                Frame::End if self.hello => {
                    let snapshot = self.snapshot.take().ok_or("end outside snapshot")?;
                    self.known = snapshot
                        .iter()
                        .map(|(key, note)| (key.clone(), note.version.clone()))
                        .collect();
                    self.synced = true;
                    complete.push(Update::Snapshot(snapshot));
                }
                Frame::Remove { key, version }
                    if self.hello
                        && self.synced
                        && self.snapshot.is_none()
                        && !key.is_empty()
                        && key.len() <= 2048
                        && !version.is_empty()
                        && version.len() <= 96 =>
                {
                    if self.known.get(&key) == Some(&version) {
                        self.known.remove(&key);
                        complete.push(Update::Remove { key, version });
                    }
                }
                _ => return Err("invalid notification sequence".into()),
            }
        }
        Ok(complete)
    }
    async fn command(&self, note: &Note, action: Option<&str>) -> Result<()> {
        let mut command = serde_json::json!({"type":if action.is_some(){"action"}else{"dismiss"},"key":note.key,"version":note.version});
        if let Some(a) = action {
            command["action"] = a.into();
        }
        self.send(command).await
    }
    async fn reply(&self, note: &Note, action: &str, text: &str) -> Result<()> {
        let command = serde_json::json!({
            "type": "reply",
            "key": note.key,
            "version": note.version,
            "action": action,
            "text": text,
        });
        self.send(command).await
    }
    async fn send(&self, command: serde_json::Value) -> Result<()> {
        let body = serde_json::to_vec(&command)?;
        let mut data = (body.len() as u32).to_be_bytes().to_vec();
        data.extend(body);
        future::race(
            async { (&self.socket).write_all(&data).await.map_err(Into::into) },
            async {
                async_io::Timer::after(Duration::from_secs(3)).await;
                Err("notification command timeout".into())
            },
        )
        .await
    }
}
#[derive(Default, Serialize, Deserialize)]
struct Record {
    id: Option<u32>,
    version: String,
    hidden: bool,
    #[serde(skip)]
    note: Option<Note>,
    #[serde(skip)]
    picture_path: Option<PathBuf>,
}
impl Record {
    fn clear_picture(&mut self) {
        if let Some(path) = self.picture_path.take() {
            let _ = fs::remove_file(path);
        }
    }
}
fn write_picture(id: u64, hex_jpeg: &str) -> Option<PathBuf> {
    let bytes = hex::decode(hex_jpeg).ok()?;
    if bytes.is_empty() {
        return None;
    }
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
    let dir = PathBuf::from(runtime).join("larksdroid-media");
    match fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(_) => return None,
    }
    let path = dir.join(format!("pic-{id:x}.jpg"));
    let tmp = path.with_extension("new");
    use std::io::Write;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)
        .ok()?;
    file.write_all(&bytes).ok()?;
    fs::rename(&tmp, &path).ok()?;
    Some(path)
}
#[derive(Default, Serialize, Deserialize)]
struct State {
    #[serde(default)]
    bus_id: String,
    owner: String,
    records: BTreeMap<String, Record>,
}
impl State {
    fn save(&self, path: &PathBuf) -> io::Result<()> {
        let tmp = path.with_extension("new");
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(&serde_json::to_vec(self)?)?;
        fs::rename(tmp, path)
    }
    fn owner(&mut self, owner: String) {
        if self.owner != owner {
            self.owner = owner;
            for record in self.records.values_mut() {
                record.id = None;
                record.hidden = false;
            }
        }
    }
}
struct Desktop<'a> {
    proxy: Proxy<'a>,
    capabilities: Vec<String>,
}
impl Desktop<'_> {
    /// `quiet` marks a replay of what Android already showed: Larks adds or
    /// updates the card without a banner. Other desktops ignore the `x-larks`
    /// hints.
    async fn notify(
        &self,
        n: &Note,
        replaces: u32,
        quiet: bool,
        picture_path: Option<&std::path::Path>,
    ) -> zbus::Result<u32> {
        let actions: Vec<&str> = if self.capabilities.iter().any(|c| c == "actions") {
            n.actions
                .iter()
                .flat_map(|a| [a.key.as_str(), a.label.as_str()])
                .collect()
        } else {
            vec![]
        };
        let (icon, hints) = notify_hints(n, quiet, picture_path);
        let body = if self.capabilities.iter().any(|c| c == "body-markup") {
            escape_markup(&n.body)
        } else {
            n.body.clone()
        };
        self.proxy
            .call(
                "Notify",
                &(
                    &n.app,
                    replaces,
                    icon,
                    if n.title.is_empty() { &n.app } else { &n.title },
                    &body,
                    actions,
                    hints,
                    // Android's ongoing flag governs cancellation, not popup lifetime.
                    // Let the desktop choose its normal timeout; expiry leaves Android active.
                    -1i32,
                ),
            )
            .await
    }
    async fn close(&self, id: u32) {
        let _: zbus::Result<()> = self.proxy.call("CloseNotification", &(id,)).await;
    }
}
/// The Notify icon name and hints for one Android notification. The desktop
/// entry names the icon when Android named a launcher activity.
fn notify_hints<'a>(
    n: &'a Note,
    quiet: bool,
    picture_path: Option<&'a std::path::Path>,
) -> (&'static str, HashMap<&'static str, Value<'a>>) {
    let mut hints: HashMap<&'static str, Value<'a>> = HashMap::new();
    hints.insert("urgency", Value::from(n.urgency));
    // Android's NotificationManagerService owns notification lifetime; marking
    // Android notifications resident stops larksd from emitting a synthetic
    // NotificationClosed(reason=2) -> dismiss when the user taps an action.
    hints.insert("resident", Value::from(true));
    hints.insert("x-larks-clearable", Value::from(n.clearable));
    // Android retains sound policy, including channel preferences and DND.
    hints.insert("suppress-sound", Value::from(true));
    hints.insert("x-larks-alert", Value::from(n.alert && !quiet));
    let desktop_entry = desktop_entry(n);
    if let Some(entry) = &desktop_entry {
        hints.insert("desktop-entry", Value::from(entry.clone()));
    }
    // App icon in image-data; large icon separate in x-larks-large-icon.
    if let Ok(pixels) = hex::decode(&n.icon)
        && !pixels.is_empty()
    {
        let size = (pixels.len() / 4).isqrt() as i32;
        hints.insert(
            "image-data",
            Value::from((size, size, size * 4, true, 8i32, 4i32, pixels)),
        );
    }
    if let Ok(pixels) = hex::decode(&n.large_icon)
        && !pixels.is_empty()
    {
        let size = (pixels.len() / 4).isqrt() as i32;
        hints.insert(
            "x-larks-large-icon",
            Value::from((size, size, size * 4, true, 8i32, 4i32, pixels)),
        );
    }
    if !n.text.is_empty() {
        hints.insert("x-larks-text", Value::from(n.text.as_str()));
    }
    if !n.big_text.is_empty() {
        hints.insert("x-larks-big-text", Value::from(n.big_text.as_str()));
    }
    if !n.title_big.is_empty() {
        hints.insert("x-larks-title-big", Value::from(n.title_big.as_str()));
    }
    if !n.summary_text.is_empty() {
        hints.insert("x-larks-summary-text", Value::from(n.summary_text.as_str()));
    }
    if !n.lines.is_empty() {
        let lines: Vec<&str> = n.lines.iter().map(String::as_str).collect();
        hints.insert("x-larks-lines", Value::from(lines));
    }
    if n.progress_indeterminate {
        hints.insert("x-larks-progress-indeterminate", Value::from(true));
    }
    if n.color != 0 {
        hints.insert("x-larks-color", Value::from(n.color as u32));
    }
    if n.colorized {
        hints.insert("x-larks-colorized", Value::from(true));
    }
    hints.insert("x-larks-show-when", Value::from(n.show_when));
    if let Some(path) = picture_path.and_then(|p| p.to_str()) {
        hints.insert("x-larks-picture", Value::from(path));
    }
    if n.picture_collapsed {
        hints.insert("x-larks-picture-collapsed", Value::from(true));
    }
    let roles: Vec<(&str, &str)> = n
        .actions
        .iter()
        .filter(|a| !a.role.is_empty())
        .map(|a| (a.key.as_str(), a.role.as_str()))
        .collect();
    if !roles.is_empty() {
        hints.insert("x-larks-action-roles", Value::from(roles));
    }
    if !n.remote_inputs.is_empty() {
        let replies: Vec<(&str, &str, &str, Vec<&str>, bool)> = n
            .remote_inputs
            .iter()
            .map(|r| {
                (
                    r.action.as_str(),
                    r.label.as_str(),
                    r.placeholder.as_str(),
                    r.choices.iter().map(String::as_str).collect(),
                    r.allow_free_form,
                )
            })
            .collect();
        hints.insert("x-larks-replies", Value::from(replies));
    }
    if !n.reply_history.is_empty() {
        let history: Vec<&str> = n.reply_history.iter().map(String::as_str).collect();
        hints.insert("x-larks-reply-history", Value::from(history));
    }
    if let Ok(pixels) = hex::decode(&n.small_icon)
        && !pixels.is_empty()
    {
        let side = (pixels.len() / 4).isqrt() as i32;
        hints.insert(
            "x-larks-small-icon",
            Value::from((side, side, side * 4, true, 8i32, 4i32, pixels)),
        );
    }
    if !n.channel.is_empty() {
        hints.insert("x-larks-channel", Value::from(n.channel.as_str()));
    }
    hints.insert("x-larks-controls", Value::from(n.controls()));
    if n.number > 0 {
        hints.insert("x-larks-number", Value::from(n.number));
    }
    if !n.sub_text.is_empty() {
        hints.insert("x-larks-sub-text", Value::from(n.sub_text.as_str()));
    }
    if n.progress >= 0 {
        hints.insert("value", Value::from(n.progress));
    }
    if !n.category.is_empty() {
        hints.insert("category", Value::from(n.category.as_str()));
    }
    if !n.group.is_empty() {
        hints.insert("x-larks-group", Value::from(n.group.as_str()));
    }
    if n.summary {
        hints.insert("x-larks-group-summary", Value::from(true));
    }
    hints.insert("x-larks-time", Value::from(n.when));
    hints.insert("x-larks-package", Value::from(n.package.as_str()));
    if !n.channel_id.is_empty() {
        hints.insert("x-larks-channel-id", Value::from(n.channel_id.as_str()));
    }
    if n.chronometer > 0 {
        hints.insert("x-larks-chronometer", Value::from(n.chronometer));
        hints.insert("x-larks-count-down", Value::from(n.count_down));
    }
    if !n.call.is_empty() {
        hints.insert("x-larks-call", Value::from(n.call.as_str()));
    }
    let intents: Vec<(&str, &str)> = n
        .actions
        .iter()
        .filter(|a| !a.intent.is_empty())
        .map(|a| (a.key.as_str(), a.intent.as_str()))
        .collect();
    if !intents.is_empty() {
        hints.insert("x-larks-action-intents", Value::from(intents));
    }
    if !n.messages.is_empty() {
        let messages: Vec<(&str, &str)> = n
            .messages
            .iter()
            .map(|m| (m.sender.as_str(), m.text.as_str()))
            .collect();
        hints.insert("x-larks-messages", Value::from(messages));
    }
    if n.group_conversation {
        hints.insert("x-larks-group-conversation", Value::from(true));
    }
    if !n.sender_icons.is_empty() {
        let mut sender_icons: HashMap<&str, (i32, i32, i32, bool, i32, i32, Vec<u8>)> =
            HashMap::new();
        for (sender, hex_pixels) in &n.sender_icons {
            if let Ok(pixels) = hex::decode(hex_pixels)
                && !pixels.is_empty()
            {
                let side = (pixels.len() / 4).isqrt() as i32;
                sender_icons.insert(
                    sender.as_str(),
                    (side, side, side * 4, true, 8i32, 4i32, pixels),
                );
            }
        }
        if !sender_icons.is_empty() {
            hints.insert("x-larks-sender-icons", Value::from(sender_icons));
        }
    }
    let icon = if desktop_entry.is_some() {
        ""
    } else {
        "application-x-executable"
    };
    (icon, hints)
}
/// The desktop entry LarksDroid installed for the app, when Android named its
/// launcher activity.
fn desktop_entry(n: &Note) -> Option<String> {
    (!n.component.is_empty()).then(|| {
        format!(
            "larksdroid-{}",
            larksdroid_contracts::applications::application_id(n.user, &n.component)
        )
    })
}
fn escape_markup(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
async fn reconcile(
    state: &mut State,
    snapshot: BTreeMap<String, Note>,
    desktop: &Desktop<'_>,
    players: &mut media::Players,
    pictures: &mut u64,
) -> Result<()> {
    let removed: Vec<_> = state
        .records
        .keys()
        .filter(|k| !snapshot.contains_key(*k))
        .cloned()
        .collect();
    for key in removed {
        players.remove(&key).await;
        if let Some(mut record) = state.records.remove(&key) {
            record.clear_picture();
            if let Some(id) = record.id {
                desktop.close(id).await;
            }
        }
    }
    for (key, note) in snapshot {
        upsert(state, key, note, desktop, players, pictures, true).await?;
    }
    Ok(())
}
async fn upsert(
    state: &mut State,
    key: String,
    note: Note,
    desktop: &Desktop<'_>,
    players: &mut media::Players,
    pictures: &mut u64,
    quiet: bool,
) -> Result<()> {
    // SystemUI shows a media notification as its player only.
    if note.media.is_some() {
        players.update(&note, desktop_entry(&note)).await;
    } else if players.contains(&key) {
        players.remove(&key).await;
    }
    let record = state.records.entry(key).or_default();
    let changed = record.version != note.version;
    // A hidden card (swiped away, or a popup another desktop timed out) comes
    // back only when Android alerts again, as a heads-up would on Android. A
    // quiet update, a ranking change or a listener reconnect, which gives
    // every notification a new version, leaves it hidden.
    if changed && note.alert {
        record.hidden = false;
    }
    let same_picture = !note.picture.is_empty()
        && record.picture_path.is_some()
        && record
            .note
            .as_ref()
            .is_some_and(|prev| prev.picture == note.picture);
    if !same_picture && (changed || (record.picture_path.is_none() && !note.picture.is_empty())) {
        record.clear_picture();
        if !note.picture.is_empty() {
            *pictures += 1;
            record.picture_path = write_picture(*pictures, &note.picture);
        }
    }
    record.version = note.version.clone();
    record.note = Some(note.clone());
    if note.media.is_some() {
        record.clear_picture();
        if let Some(id) = record.id.take() {
            desktop.close(id).await;
        }
        return Ok(());
    }
    if !state.owner.is_empty() && !record.hidden && (changed || record.id.is_none()) {
        record.id = Some(
            desktop
                .notify(&note, record.id.unwrap_or(0), quiet, record.picture_path.as_deref())
                .await?,
        );
    }
    Ok(())
}
enum Event {
    Accept(io::Result<(Async<UnixStream>, std::os::unix::net::SocketAddr)>),
    Data(io::Result<Vec<u8>>),
    Signal(Option<zbus::Result<Message>>),
    Owner(Option<zbus::Result<Message>>),
    /// A button pressed on one of the media players.
    Media(std::result::Result<serde_json::Value, async_channel::RecvError>),
}
async fn read_peer(peer: Option<&Peer>) -> Event {
    let Some(peer) = peer else {
        return future::pending().await;
    };
    let mut bytes = vec![0; 8192];
    Event::Data(match (&peer.socket).read(&mut bytes).await {
        Ok(n) => {
            bytes.truncate(n);
            Ok(bytes)
        }
        Err(e) => Err(e),
    })
}
async fn run(
    listener: &Async<UnixListener>,
    state_path: &PathBuf,
    grants: &HostGrants,
) -> Result<()> {
    let conn = zbus::connection::Builder::session()?
        .method_timeout(Duration::from_secs(3))
        .build()
        .await?;
    serve(listener, state_path, conn, 1000, grants).await
}
async fn serve(
    listener: &Async<UnixListener>,
    state_path: &PathBuf,
    conn: Connection,
    peer_uid: u32,
    grants: &HostGrants,
) -> Result<()> {
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(NAME)?
        .path(PATH)?
        .build();
    let mut signals = MessageStream::for_match_rule(rule, &conn, Some(128)).await?;
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender("org.freedesktop.DBus")?
        .interface("org.freedesktop.DBus")?
        .member("NameOwnerChanged")?
        .add_arg(NAME)?
        .build();
    let mut owners = MessageStream::for_match_rule(rule, &conn, Some(16)).await?;
    let bus = zbus::fdo::DBusProxy::new(&conn).await?;
    let proxy = Proxy::new(&conn, NAME, PATH, NAME).await?;
    let capabilities = proxy.call("GetCapabilities", &()).await.unwrap_or_default();
    let owner = bus
        .get_name_owner(NAME.try_into()?)
        .await
        .map(|s| s.to_string())
        .unwrap_or_default();
    let mut desktop = Desktop {
        proxy,
        capabilities,
    };
    let mut state: State = fs::read(state_path)
        .ok()
        .filter(|b| b.len() < 1024 * 1024)
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    if state.records.len() > MAX_ACTIVE {
        state = State::default();
    }
    let bus_id = bus.get_id().await?.to_string();
    if state.bus_id != bus_id {
        state.owner(String::new());
        state.bus_id = bus_id;
    }
    state.owner(owner);
    let mut peer: Option<Peer> = None;
    let (commands, requests) = async_channel::bounded(32);
    let active = active::Service::start(&conn, commands.clone()).await;
    let alarm = alarm::Service::start(&conn).await;
    let toasts = toast::Service::start(&conn).await;
    let _resume = media::Resume::start(&conn, commands.clone()).await;
    let dnd = dnd::Watch::start(commands.clone());
    let nfc = nfc::Service::start(&conn, commands.clone()).await;
    let mut players = media::Players::new(commands);
    let mut pictures: u64 = 0;
    // Larks emits ActivationToken right before ActionInvoked for one tap.
    let mut activation: Option<(u32, String)> = None;
    loop {
        if peer.is_none() {
            active.set(Vec::new()).await;
            alarm.set(0).await;
            nfc.set(-1).await;
        }
        let event = future::race(
            future::race(
                async { Event::Accept(listener.accept().await) },
                read_peer(peer.as_ref()),
            ),
            future::race(
                future::race(async { Event::Signal(signals.next().await) }, async {
                    Event::Owner(owners.next().await)
                }),
                async { Event::Media(requests.recv().await) },
            ),
        )
        .await;
        match event {
            Event::Accept(Ok((socket, _))) => {
                if !authenticated_peer(socket.get_ref(), peer_uid)? {
                    continue;
                }
                peer = Some(Peer {
                    socket,
                    buffer: vec![],
                    hello: false,
                    snapshot: None,
                    known: BTreeMap::new(),
                    synced: false,
                });
                eprintln!("LarksDroid notifications: Android connected");
            }
            Event::Accept(Err(e)) => return Err(e.into()),
            Event::Data(Ok(bytes)) if !bytes.is_empty() => {
                let had_hello = peer.as_ref().unwrap().hello;
                match peer.as_mut().unwrap().ingest(&bytes) {
                    Ok(snapshots) => {
                        if !had_hello && peer.as_ref().unwrap().hello {
                            if peer
                                .as_ref()
                                .unwrap()
                                .send(serde_json::json!({"type":"hello","abi":6}))
                                .await
                                .is_err()
                            {
                                peer = None;
                                continue;
                            }
                            if let Some(zen) = dnd.current() {
                                if peer.as_ref().unwrap().send(zen).await.is_err() {
                                    peer = None;
                                    continue;
                                }
                            }
                        }
                        let changed = !snapshots.is_empty();
                        for update in snapshots {
                            match update {
                                Update::Snapshot(snapshot) => {
                                    reconcile(
                                        &mut state,
                                        snapshot,
                                        &desktop,
                                        &mut players,
                                        &mut pictures,
                                    )
                                    .await?
                                }
                                Update::Active(apps) => active.set(apps).await,
                                Update::Alarm(at) => alarm.set(at).await,
                                Update::Nfc(state) => nfc.set(state).await,
                                Update::Toast(toast) => toasts.show(&toast).await,
                                Update::ToastHide => toasts.hide().await,
                                Update::Post(note) => {
                                    upsert(
                                        &mut state,
                                        note.key.clone(),
                                        note,
                                        &desktop,
                                        &mut players,
                                        &mut pictures,
                                        false,
                                    )
                                    .await?
                                }
                                Update::Remove { key, version } => {
                                    if state
                                        .records
                                        .get(&key)
                                        .is_some_and(|record| record.version == version)
                                    {
                                        players.remove(&key).await;
                                        if let Some(mut record) = state.records.remove(&key) {
                                            record.clear_picture();
                                            if let Some(id) = record.id {
                                                desktop.close(id).await;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        if changed {
                            state.save(state_path)?;
                        }
                    }
                    Err(error) => {
                        eprintln!(
                            "LarksDroid notifications: invalid Android frame ({error}); disconnected"
                        );
                        peer = None;
                    }
                }
            }
            Event::Data(_) => peer = None,
            Event::Media(Ok(command)) => {
                if let Some(p) = peer.as_ref() {
                    if p.send(command).await.is_err() {
                        peer = None;
                    }
                }
            }
            Event::Media(Err(_)) => (),
            Event::Owner(Some(Ok(message))) => {
                let (_, _, owner): (String, String, String) = message.body().deserialize()?;
                if owner == state.owner {
                    continue;
                }
                state.owner(owner);
                desktop.capabilities = if state.owner.is_empty() {
                    vec![]
                } else {
                    desktop
                        .proxy
                        .call("GetCapabilities", &())
                        .await
                        .unwrap_or_default()
                };
                let snapshot = state
                    .records
                    .iter()
                    .filter_map(|(k, r)| r.note.clone().map(|n| (k.clone(), n)))
                    .collect();
                reconcile(&mut state, snapshot, &desktop, &mut players, &mut pictures).await?;
                state.save(state_path)?;
            }
            Event::Signal(Some(Ok(message))) => {
                if message.header().sender().map(|s| s.as_str()) != Some(state.owner.as_str()) {
                    continue;
                }
                match message.header().member().map(|s| s.as_str()) {
                    Some("ActivationToken") => {
                        let (id, token): (u32, String) = message.body().deserialize()?;
                        if !token.is_empty() && token.len() <= 1024 {
                            activation = Some((id, token));
                        }
                    }
                    Some("ActionInvoked") => {
                        let (id, action): (u32, String) = message.body().deserialize()?;
                        let token = activation
                            .take()
                            .filter(|(token_id, _)| *token_id == id)
                            .map(|(_, token)| token);
                        if let Some(note) = state
                            .records
                            .values()
                            .find(|r| r.id == Some(id))
                            .and_then(|r| r.note.as_ref())
                        {
                            if note.controls().contains(&action.as_str()) {
                                // A setting: no app takes focus.
                                if let Some(p) = peer.as_ref() {
                                    if p.command(note, Some(&action)).await.is_err() {
                                        peer = None;
                                    }
                                }
                            } else if note.actions.iter().any(|a| a.key == action) {
                                if let Some(token) = token {
                                    grants.grant(&note.package, token);
                                }
                                if let Some(p) = peer.as_ref() {
                                    if p.command(note, Some(&action)).await.is_err() {
                                        peer = None;
                                    }
                                }
                            }
                        }
                    }
                    Some("NotificationReplied") => {
                        let (id, text): (u32, String) = message.body().deserialize()?;
                        if !text.is_empty() && text.len() <= 4096 {
                            if let Some(note) = state
                                .records
                                .values()
                                .find(|r| r.id == Some(id))
                                .and_then(|r| r.note.as_ref())
                            {
                                if let Some(ri) = note.remote_inputs.first() {
                                    if let Some(p) = peer.as_ref() {
                                        if p.reply(note, &ri.action, &text).await.is_err() {
                                            peer = None;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Some("NotificationClosed") => {
                        let (id, reason): (u32, u32) = message.body().deserialize()?;
                        if let Some(record) = state.records.values_mut().find(|r| r.id == Some(id))
                        {
                            record.id = None;
                            record.hidden = true;
                            if reason == 2 {
                                if let (Some(note), Some(p)) = (&record.note, &peer) {
                                    if note.clearable && p.command(note, None).await.is_err() {
                                        peer = None;
                                    }
                                }
                            }
                        }
                        state.save(state_path)?;
                    }
                    _ => (),
                }
            }
            Event::Owner(_) | Event::Signal(_) => return Err("session bus closed".into()),
        }
    }
}
fn authenticated_peer(s: &UnixStream, expected_uid: u32) -> io::Result<bool> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: !0,
        gid: !0,
    };
    let mut length = std::mem::size_of_val(&cred) as libc::socklen_t;
    // SAFETY: live socket and writable ucred buffer of the supplied size.
    if unsafe {
        libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &raw mut length,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(cred.uid == expected_uid)
}

mod active;
mod alarm;
mod dnd;
mod nfc;
mod media;
mod toast;
#[cfg(test)]
mod tests;
