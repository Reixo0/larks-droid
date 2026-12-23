//! Android's text toasts, as signals of `org.larksdroid.Toast` for the
//! desktop to draw. Android times them: each `Show` ends with a `Hide` or
//! with the next `Show`.
use serde::Deserialize;
use zbus::{Connection, interface, object_server::SignalEmitter};

const NAME: &str = "org.larksdroid.Toast";
const PATH: &str = "/org/larksdroid/Toast";
/// The largest side of an app's icon, in pixels.
const MAX_ICON: usize = 144;

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Toast {
    text: String,
    /// The app's icon as square RGBA in hex, or empty.
    icon: String,
    /// How many lines to show at most, or 0 for all of them.
    lines: u32,
}
impl Toast {
    pub(super) fn valid(&self) -> bool {
        self.text.len() <= 4096
            && !self.text.contains('\0')
            && super::square_rgba_hex(&self.icon, MAX_ICON)
    }
    /// The icon's RGBA bytes.
    fn pixels(&self) -> Vec<u8> {
        let digit = |byte: u8| char::from(byte).to_digit(16).unwrap_or(0) as u8;
        self.icon
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| digit(pair[0]) << 4 | digit(pair[1]))
            .collect()
    }
}

struct Object;
#[interface(name = "org.larksdroid.Toast")]
impl Object {
    /// A toast to show: its text, the app's icon as square RGBA or empty, and
    /// the most lines it takes, 0 for no limit.
    #[zbus(signal)]
    async fn show(
        emitter: &SignalEmitter<'_>,
        text: &str,
        icon: &[u8],
        lines: u32,
    ) -> zbus::Result<()>;
    /// The toast ends.
    #[zbus(signal)]
    async fn hide(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

/// The toasts on the session bus.
pub(super) struct Service {
    conn: Connection,
}
impl Service {
    pub(super) async fn start(conn: &Connection) -> Self {
        let served = async {
            conn.object_server().at(PATH, Object).await?;
            conn.request_name(NAME).await
        };
        if let Err(error) = served.await {
            eprintln!("LarksDroid toasts: not on the session bus ({error})");
        }
        Self { conn: conn.clone() }
    }

    pub(super) async fn show(&self, toast: &Toast) {
        if toast.text.is_empty() {
            return self.hide().await;
        }
        if let Ok(emitter) = SignalEmitter::new(&self.conn, PATH) {
            let _ = Object::show(&emitter, &toast.text, &toast.pixels(), toast.lines).await;
        }
    }

    pub(super) async fn hide(&self) {
        if let Ok(emitter) = SignalEmitter::new(&self.conn, PATH) {
            let _ = Object::hide(&emitter).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toast(icon: &str) -> Toast {
        Toast {
            text: "Copied".into(),
            icon: icon.into(),
            lines: 2,
        }
    }

    #[test]
    fn an_icon_is_square_and_decoded() {
        assert!(toast("").valid());
        let one = toast("ff8000Ff");
        assert!(one.valid());
        assert_eq!(one.pixels(), [255, 128, 0, 255]);
        assert!(!toast("ff8000ffff8000ff").valid());
        assert!(!toast("zz8000ff").valid());
        assert!(
            !Toast {
                text: "a\0".into(),
                ..toast("")
            }
            .valid()
        );
    }
}
