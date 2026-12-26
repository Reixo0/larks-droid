//! Android games draw at the resolution and frame rate that Larks's game menu
//! keeps for each in `games.json`.

use std::path::PathBuf;

use larksdroid_supervisor::control::{ControlRequest, GameLimit};
use serde_json::Value;

use crate::text::{Followed, follow_setting};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Games(Vec<GameLimit>);

impl Followed for Games {
    const NAME: &'static str = "game limits";
    const FILE: &'static str = "games.json";

    /// Always something once there are games: a limit that is gone from the
    /// file goes from Android too.
    fn of(document: &Value) -> Option<Self> {
        let profiles = document["profiles"].as_object()?;
        let whole = |value: &Value, none: u64| {
            u32::try_from(value.as_u64().unwrap_or(none)).unwrap_or_default()
        };
        Some(Self(
            profiles
                .iter()
                .map(|(id, profile)| GameLimit {
                    package: id.clone(),
                    percent: whole(&profile["graphics"]["resolution"], 100).clamp(30, 100),
                    fps: match whole(&profile["graphics"]["fps"], 0) {
                        0 => 0,
                        fps => fps.clamp(10, 240),
                    },
                })
                .filter(|limit| limit.percent < 100 || limit.fps > 0)
                .collect(),
        ))
    }

    fn request(&self) -> ControlRequest {
        ControlRequest::SetGameLimits { limits: self.0.clone() }
    }
}

pub fn follow(socket: PathBuf) {
    follow_setting::<Games>(socket);
}

#[cfg(test)]
mod tests {
    use super::{GameLimit, Games};
    use crate::text::Followed;
    use serde_json::json;

    #[test]
    fn only_games_with_a_limit_are_told_of() {
        assert_eq!(Games::of(&json!({})), None);
        let document = json!({"profiles": {
            "a.b": {"graphics": {"resolution": 70, "fps": 60}},
            "c.d": {"graphics": {"resolution": 100, "fps": 0}},
            "e.f": {"graphics": {"fps": 30}},
            "g.h": {"graphics": {"resolution": 5, "fps": "x"}},
            "dolphin-emu": {"stats": "off"},
        }});
        let limit = |package: &str, percent, fps| GameLimit { package: package.into(), percent, fps };
        assert_eq!(
            Games::of(&document),
            Some(Games(vec![limit("a.b", 70, 60), limit("e.f", 100, 30), limit("g.h", 30, 0)]))
        );
    }
}
