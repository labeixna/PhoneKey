use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QrPayload {
    pub v: u8,
    pub host: String,
    pub port: u16,
    pub token: String,
    pub name: String,
    pub ble_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    Auth {
        token: String,
        #[serde(default = "default_device_name")]
        device_name: String,
    },
    ComposingUpdate {
        text: String,
    },
    Commit {
        text: String,
    },
    Diff {
        backspaces: usize,
        text: String,
        #[serde(default)]
        suffix_offset: usize,
    },
    Text {
        text: String,
    },
    Key {
        key: SpecialKey,
        #[serde(default)]
        modifiers: Vec<Modifier>,
    },
    Shortcut {
        key: String,
        #[serde(default)]
        modifiers: Vec<Modifier>,
    },
    MouseMove {
        dx: f64,
        dy: f64,
    },
    MouseClick {
        button: MouseButton,
        #[serde(default = "default_click_count")]
        count: u8,
    },
    MouseDown {
        button: MouseButton,
    },
    MouseUp {
        button: MouseButton,
    },
    MouseScroll {
        dx: f64,
        dy: f64,
    },
    /// トラックパッドのジェスチャー。各OSの標準操作に置き換えて実行する
    Gesture {
        name: Gesture,
    },
    ResetComposing,
    RequestFieldSync,
    Ping,
    /// docs/protocol.md 5.3
    FileBegin {
        id: u32,
        name: String,
        #[serde(default)]
        mime: String,
        size: u64,
        #[serde(default)]
        mode: TransferMode,
    },
    FileEnd {
        id: u32,
    },
    TransferCancel {
        id: u32,
    },
    /// docs/protocol.md 5.4
    ClipboardSetText {
        text: String,
    },
    ClipboardGet {
        #[serde(default = "default_clipboard_accept")]
        accept: Vec<String>,
    },
}

/// What the PC does with a received file (docs/protocol.md 5.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferMode {
    #[default]
    Save,
    Copy,
    Paste,
    Clipboard,
}

fn default_clipboard_accept() -> Vec<String> {
    vec!["text".to_string(), "image".to_string()]
}

fn default_click_count() -> u8 {
    1
}

fn default_device_name() -> String {
    "Mobile Device".to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Modifier {
    Shift,
    Ctrl,
    Alt,
    Meta,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SpecialKey {
    Backspace,
    Enter,
    Tab,
    Escape,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Gesture {
    #[serde(rename = "swipe3_up")]
    Swipe3Up,
    #[serde(rename = "swipe3_down")]
    Swipe3Down,
    #[serde(rename = "swipe3_left")]
    Swipe3Left,
    #[serde(rename = "swipe3_right")]
    Swipe3Right,
    #[serde(rename = "tap3")]
    Tap3,
    PinchIn,
    PinchOut,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    AuthOk {
        host_name: String,
        accessibility_granted: bool,
        realtime_composing: bool,
    },
    AuthError {
        reason: String,
    },
    Status {
        accessibility_granted: bool,
        realtime_composing: bool,
    },
    FieldSync {
        text: String,
    },
    Pong,
    TransferReady {
        id: u32,
        chunk_size: u32,
    },
    TransferProgress {
        id: u32,
        received: u64,
    },
    TransferDone {
        id: u32,
        path: Option<String>,
        size: u64,
        copied: bool,
        pasted: bool,
    },
    TransferError {
        id: u32,
        code: String,
        message: String,
    },
    ClipboardSetOk,
    ClipboardData {
        kind: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        mime: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        size: Option<u64>,
    },
    ClipboardError {
        code: String,
        message: String,
    },
}

impl ServerMessage {
    pub fn transfer_error(id: u32, code: &str, message: impl Into<String>) -> Self {
        Self::TransferError {
            id,
            code: code.to_string(),
            message: message.into(),
        }
    }

    pub fn clipboard_error(code: &str, message: impl Into<String>) -> Self {
        Self::ClipboardError {
            code: code.to_string(),
            message: message.into(),
        }
    }

    pub fn clipboard_kind(kind: &str) -> Self {
        Self::ClipboardData {
            kind: kind.to_string(),
            text: None,
            id: None,
            mime: None,
            size: None,
        }
    }
}
