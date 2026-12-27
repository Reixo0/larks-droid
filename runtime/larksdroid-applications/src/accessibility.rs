//! Android waits as long for a hold, and leaves its messages up as long, as
//! Larks's Accessibility settings say, and drops its animations with them.

use std::path::PathBuf;

use larksdroid_supervisor::control::ControlRequest;
use serde_json::Value;

use crate::text::{Followed, follow_setting};

/// Each None until the user has picked it, which leaves Android's alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Accessibility {
    hold: Option<u32>,
    action: Option<u32>,
    animations: Option<bool>,
}

impl Followed for Accessibility {
    const NAME: &'static str = "accessibility";

    fn of(document: &Value) -> Option<Self> {
        let kept = &document["accessibility"];
        let number = |key: &str, low: f64, high: f64| {
            kept[key].as_f64().map(|number| number.clamp(low, high).round() as u32)
        };
        let found = Self {
            hold: number("touchHoldDelay", 100.0, 3000.0),
            action: number("actionTimeout", 0.0, 120_000.0),
            animations: kept["removeAnimations"].as_bool().map(|removed| !removed),
        };
        (found != Self::default()).then_some(found)
    }

    fn request(&self) -> ControlRequest {
        let Self { hold, action, animations } = *self;
        ControlRequest::SetAccessibility { hold, action, animations }
    }
}

pub fn follow(socket: PathBuf) {
    follow_setting::<Accessibility>(socket);
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn only_what_was_picked_is_given() {
        assert_eq!(Accessibility::of(&json!({})), None);
        assert_eq!(Accessibility::of(&json!({"accessibility": {"monoAudio": true}})), None);
        assert_eq!(
            Accessibility::of(&json!({"accessibility": {"removeAnimations": true}})),
            Some(Accessibility { animations: Some(false), ..Accessibility::default() })
        );
        assert_eq!(
            Accessibility::of(&json!({"accessibility": {"touchHoldDelay": 1000, "actionTimeout": 9e9}})),
            Some(Accessibility { hold: Some(1000), action: Some(120_000), animations: None })
        );
    }
}
