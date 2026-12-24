//! Android's status bar is as tall as the host's, whose display cutout Larks
//! keeps in its settings file under `display`, and the "Full screen apps"
//! there fill the screen whatever aspect ratio they allow.

use std::path::PathBuf;

use larksdroid_supervisor::control::ControlRequest;
use serde_json::Value;

use crate::text::{Followed, follow_setting};

/// The status bar's height with no cutout, in tenths of a dp.
const PLAIN: u32 = 277;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Screen {
    /// Tenths of a dp, portrait then landscape.
    status_bar: [u32; 2],
    full_screen: Vec<String>,
}

/// The heights Larks gives its status bar for each cutout: larks_flutter_sdk's
/// display_cutout.dart has the same table.
fn status_bar(cutout: &str) -> [u32; 2] {
    match cutout {
        "corner" | "double" | "tall" | "wide" | "notchbarkiller" | "notchbarkillerleft" => {
            [480, 280]
        }
        "hole" => [465, 280],
        "waterfall" => [280, 480],
        "hide" => [280, 280],
        _ => [PLAIN; 2],
    }
}

impl Followed for Screen {
    const NAME: &'static str = "screen";

    fn of(document: &Value) -> Option<Self> {
        let display = &document["display"];
        let cutout = display["cutout"].as_str();
        let apps = display["fullScreenApps"].as_array();
        (cutout.is_some() || apps.is_some()).then(|| Self {
            status_bar: status_bar(cutout.unwrap_or_default()),
            full_screen: apps
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
        })
    }

    fn request(&self) -> ControlRequest {
        ControlRequest::SetScreen {
            status_bar: self.status_bar,
            full_screen: self.full_screen.clone(),
        }
    }
}

pub fn follow(socket: PathBuf) {
    follow_setting::<Screen>(socket);
}

#[cfg(test)]
mod tests {
    use super::Screen;
    use crate::text::Followed;
    use serde_json::json;

    #[test]
    fn the_screen_is_left_alone_until_set() {
        assert_eq!(Screen::of(&json!({"display": {}})), None);
        assert_eq!(
            Screen::of(&json!({"display": {"cutout": "tall"}})),
            Some(Screen { status_bar: [480, 280], full_screen: vec![] })
        );
        assert_eq!(
            Screen::of(&json!({"display": {"fullScreenApps": ["a.b", 3]}})),
            Some(Screen { status_bar: [277, 277], full_screen: vec!["a.b".into()] })
        );
    }
}
