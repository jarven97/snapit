//! Host callbacks, hotkey action definitions, and OCR model state for [`super::SettingsView`].

use std::path::PathBuf;

use gpui_kit::{Keystroke, Modifiers};
use snapit_store::Hotkeys;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HotkeyAction {
    Screenshot,
    Ocr,
    Gif,
    Video,
    Scroll,
}

impl HotkeyAction {
    pub const COUNT: usize = 5;
    pub const ALL: [Self; 5] = [
        Self::Screenshot,
        Self::Ocr,
        Self::Gif,
        Self::Video,
        Self::Scroll,
    ];

    pub fn label(self) -> String {
        match self {
            Self::Screenshot => t!("action.screenshot").to_string(),
            Self::Ocr => t!("action.ocr").to_string(),
            Self::Gif => t!("action.gif").to_string(),
            Self::Video => t!("action.video").to_string(),
            Self::Scroll => t!("action.scroll").to_string(),
        }
    }

    pub fn binding(self, hotkeys: &Hotkeys) -> &str {
        match self {
            Self::Screenshot => &hotkeys.screenshot,
            Self::Ocr => &hotkeys.ocr,
            Self::Gif => &hotkeys.gif,
            Self::Video => &hotkeys.video,
            Self::Scroll => &hotkeys.scroll,
        }
    }

    pub fn set_binding(self, hotkeys: &mut Hotkeys, binding: String) {
        match self {
            Self::Screenshot => hotkeys.screenshot = binding,
            Self::Ocr => hotkeys.ocr = binding,
            Self::Gif => hotkeys.gif = binding,
            Self::Video => hotkeys.video = binding,
            Self::Scroll => hotkeys.scroll = binding,
        }
    }
}

fn cap(key: impl Into<String>) -> Keystroke {
    Keystroke {
        modifiers: Modifiers::none(),
        key: key.into(),
        key_char: None,
    }
}

/// Held modifiers as individual caps, in the order both platforms print them.
pub fn modifier_caps(modifiers: Modifiers) -> Vec<Keystroke> {
    let mut caps = Vec::new();
    if modifiers.control {
        caps.push(cap("ctrl"));
    }
    if modifiers.alt {
        caps.push(cap("alt"));
    }
    if modifiers.shift {
        caps.push(cap("shift"));
    }
    if modifiers.platform {
        caps.push(cap("cmd"));
    }
    caps
}

/// One cap per modifier plus one for the main key; `Kbd` prints this platform's
/// labels. Empty when the shortcut is disabled.
pub fn caps(binding: &str) -> Vec<Keystroke> {
    let binding = binding.trim();
    if binding.is_empty() {
        return Vec::new();
    }
    let (modifiers, key) = binding.rsplit_once('+').unwrap_or(("", binding));
    let mut held = Modifiers::none();
    for token in modifiers.split('+') {
        match token.to_ascii_uppercase().as_str() {
            "CONTROL" | "CTRL" => held.control = true,
            "OPTION" | "ALT" => held.alt = true,
            "SHIFT" => held.shift = true,
            "COMMAND" | "CMD" | "SUPER" | "META" => held.platform = true,
            _ => {}
        }
    }
    let mut caps = modifier_caps(held);
    caps.push(cap(key.to_ascii_lowercase()));
    caps
}

/// Platform-neutral snapshot of local OCR model download/availability state.
#[derive(Clone, Debug)]
pub enum OcrModelPanelState {
    Downloading {
        received_bytes: u64,
        total_bytes: u64,
    },
    Failed(String),
    Ready {
        version: String,
        expected_size: u64,
        dir: Option<PathBuf>,
    },
    UpdateAvailable {
        installed_version: String,
        latest_version: String,
    },
    Incompatible,
    Custom {
        dir: Option<PathBuf>,
    },
    Missing {
        expected_size: u64,
    },
    Unavailable(String),
}
