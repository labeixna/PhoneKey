//! File transfer (phone -> PC) and clipboard sharing. See docs/protocol.md section 5.
//!
//! Transport-agnostic: callers feed parsed messages / binary frames in and send the
//! returned [`Outgoing`] items back over their own transport.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use crate::clipboard;
use crate::protocol::{ServerMessage, TransferMode};

pub const CHUNK_SIZE: usize = 256 * 1024;
pub const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_CLIPBOARD_IMAGE_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_CLIPBOARD_TEXT_WIFI: usize = 1024 * 1024;
pub const MAX_CLIPBOARD_TEXT_BLE: usize = 4 * 1024;
pub const MAX_CONCURRENT: usize = 4;
const HEADER_LEN: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Wifi,
    Ble,
}

impl Transport {
    fn max_clipboard_text(self) -> usize {
        match self {
            Transport::Wifi => MAX_CLIPBOARD_TEXT_WIFI,
            Transport::Ble => MAX_CLIPBOARD_TEXT_BLE,
        }
    }
}

pub enum Outgoing {
    Json(ServerMessage),
    Binary(Vec<u8>),
}

/// Encodes a binary frame: `[u32 id BE][u64 offset BE][payload]`.
pub fn encode_frame(id: u32, offset: u64, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(HEADER_LEN + payload.len());
    v.extend_from_slice(&id.to_be_bytes());
    v.extend_from_slice(&offset.to_be_bytes());
    v.extend_from_slice(payload);
    v
}

pub fn decode_frame(frame: &[u8]) -> Option<(u32, u64, &[u8])> {
    if frame.len() < HEADER_LEN {
        return None;
    }
    let id = u32::from_be_bytes(frame[0..4].try_into().ok()?);
    let offset = u64::from_be_bytes(frame[4..12].try_into().ok()?);
    Some((id, offset, &frame[HEADER_LEN..]))
}

static OUTGOING_ID: AtomicU32 = AtomicU32::new(1);

fn next_outgoing_id() -> u32 {
    0x8000_0000 | (OUTGOING_ID.fetch_add(1, Ordering::Relaxed) & 0x7fff_ffff)
}

/// Received file info reported to the desktop UI (`file-received` event).
#[derive(Debug, Clone, serde::Serialize)]
pub struct ReceivedFile {
    pub name: String,
    pub path: Option<String>,
    pub size: u64,
    pub copied: bool,
    pub pasted: bool,
}

enum Sink {
    /// Downloads/.<name>.<id>.pkpart
    Disk { tmp: PathBuf, file: File },
    /// `mode: clipboard` keeps the image in memory only.
    Memory(Vec<u8>),
}

struct Incoming {
    name: String,
    mime: String,
    size: u64,
    mode: TransferMode,
    received: u64,
    sink: Sink,
}

impl Incoming {
    fn discard(self) {
        if let Sink::Disk { tmp, file } = self.sink {
            drop(file);
            let _ = fs::remove_file(tmp);
        }
    }
}

/// Per-connection state of incoming transfers. Dropping it deletes unfinished temp files.
pub struct Transfers {
    transport: Transport,
    dir: PathBuf,
    map: HashMap<u32, Incoming>,
}

impl Transfers {
    pub fn new(transport: Transport) -> Self {
        Self {
            transport,
            dir: downloads_dir(),
            map: HashMap::new(),
        }
    }

    #[cfg(test)]
    fn with_dir(transport: Transport, dir: PathBuf) -> Self {
        Self {
            transport,
            dir,
            map: HashMap::new(),
        }
    }

    pub fn begin(
        &mut self,
        id: u32,
        name: &str,
        mime: &str,
        size: u64,
        mode: TransferMode,
    ) -> ServerMessage {
        if self.transport == Transport::Ble {
            return ServerMessage::transfer_error(
                id,
                "unsupported_transport",
                "Bluetooth 接続ではファイルを送れません。Wi-Fi で接続してください",
            );
        }
        if self.map.contains_key(&id) {
            return ServerMessage::transfer_error(id, "bad_offset", "同じ id の転送が進行中です");
        }
        if self.map.len() >= MAX_CONCURRENT {
            return ServerMessage::transfer_error(
                id,
                "too_many_transfers",
                format!("同時に送れるのは {MAX_CONCURRENT} 件までです"),
            );
        }
        let limit = if mode == TransferMode::Clipboard {
            MAX_CLIPBOARD_IMAGE_BYTES
        } else {
            MAX_FILE_BYTES
        };
        if size > limit {
            return ServerMessage::transfer_error(
                id,
                "too_large",
                format!("{} MiB までのファイルを送れます", limit / 1024 / 1024),
            );
        }
        if mode == TransferMode::Clipboard && !mime.starts_with("image/") {
            return ServerMessage::transfer_error(
                id,
                "not_image",
                "クリップボードに送れるのは画像だけです",
            );
        }

        let name = sanitize_file_name(name);
        let sink = if mode == TransferMode::Clipboard {
            Sink::Memory(Vec::with_capacity(size as usize))
        } else {
            if let Err(e) = fs::create_dir_all(&self.dir) {
                return ServerMessage::transfer_error(
                    id,
                    "io_error",
                    format!("保存先を作れません: {e}"),
                );
            }
            let tmp = self.dir.join(format!(".{name}.{id}.pkpart"));
            match File::create(&tmp) {
                Ok(file) => Sink::Disk { tmp, file },
                Err(e) => {
                    return ServerMessage::transfer_error(
                        id,
                        "io_error",
                        format!("保存できません: {e}"),
                    )
                }
            }
        };
        self.map.insert(
            id,
            Incoming {
                name,
                mime: mime.to_string(),
                size,
                mode,
                received: 0,
                sink,
            },
        );
        ServerMessage::TransferReady {
            id,
            chunk_size: CHUNK_SIZE as u32,
        }
    }

    /// Handles one binary frame. Frames for unknown ids are ignored (they may be in flight after a cancel).
    pub fn chunk(&mut self, frame: &[u8]) -> Option<ServerMessage> {
        let (id, offset, payload) = decode_frame(frame)?;
        let t = self.map.get_mut(&id)?;
        let fail = |code: &str, msg: String| Some(ServerMessage::transfer_error(id, code, msg));
        if offset != t.received {
            let t = self.map.remove(&id).unwrap();
            t.discard();
            return fail(
                "bad_offset",
                format!("offset {offset} が受信済み位置と一致しません"),
            );
        }
        if t.received + payload.len() as u64 > t.size || payload.len() > CHUNK_SIZE {
            let t = self.map.remove(&id).unwrap();
            t.discard();
            return fail("size_mismatch", "宣言されたサイズを超えました".into());
        }
        let res = match &mut t.sink {
            Sink::Disk { file, .. } => file.write_all(payload).map_err(|e| e.to_string()),
            Sink::Memory(buf) => {
                buf.extend_from_slice(payload);
                Ok(())
            }
        };
        if let Err(e) = res {
            let t = self.map.remove(&id).unwrap();
            t.discard();
            return fail("io_error", format!("書き込みに失敗しました: {e}"));
        }
        t.received += payload.len() as u64;
        Some(ServerMessage::TransferProgress {
            id,
            received: t.received,
        })
    }

    /// Finishes a transfer: verifies size, moves the file into place and applies `mode`.
    pub async fn end(
        &mut self,
        id: u32,
        accessibility_granted: bool,
    ) -> (ServerMessage, Option<ReceivedFile>) {
        let Some(t) = self.map.remove(&id) else {
            return (
                ServerMessage::transfer_error(id, "unknown_transfer", "該当する転送がありません"),
                None,
            );
        };
        if t.received != t.size {
            let msg = format!("{} / {} バイトしか届いていません", t.received, t.size);
            t.discard();
            return (
                ServerMessage::transfer_error(id, "size_mismatch", msg),
                None,
            );
        }

        let is_image = t.mime.starts_with("image/");
        let Incoming {
            name,
            size,
            mode,
            sink,
            ..
        } = t;

        match sink {
            Sink::Memory(bytes) => {
                let res = tokio::task::spawn_blocking(move || clipboard::set_image(&bytes))
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()));
                match res {
                    Ok(()) => {
                        let info = ReceivedFile {
                            name,
                            path: None,
                            size,
                            copied: true,
                            pasted: false,
                        };
                        (done(id, &info), Some(info))
                    }
                    Err(e) => (ServerMessage::transfer_error(id, "not_image", e), None),
                }
            }
            Sink::Disk { tmp, mut file } => {
                let _ = file.flush();
                drop(file);
                let dest = unique_path(&self.dir, &name);
                if let Err(e) = fs::rename(&tmp, &dest) {
                    let _ = fs::remove_file(&tmp);
                    return (
                        ServerMessage::transfer_error(
                            id,
                            "io_error",
                            format!("保存に失敗しました: {e}"),
                        ),
                        None,
                    );
                }

                let mut copied = false;
                let mut pasted = false;
                if matches!(mode, TransferMode::Copy | TransferMode::Paste) {
                    let path = dest.clone();
                    copied = tokio::task::spawn_blocking(move || {
                        if is_image && size <= MAX_CLIPBOARD_IMAGE_BYTES {
                            if let Ok(bytes) = fs::read(&path) {
                                if clipboard::set_image(&bytes).is_ok() {
                                    return true;
                                }
                            }
                        }
                        clipboard::set_file(&path).is_ok()
                    })
                    .await
                    .unwrap_or(false);
                    if copied && mode == TransferMode::Paste && accessibility_granted {
                        // Let the pasteboard change settle before the target app reads it.
                        tokio::time::sleep(Duration::from_millis(80)).await;
                        pasted = clipboard::send_paste().is_ok();
                    }
                }
                let info = ReceivedFile {
                    name: dest
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or(name),
                    path: Some(dest.to_string_lossy().into_owned()),
                    size,
                    copied,
                    pasted,
                };
                (done(id, &info), Some(info))
            }
        }
    }

    pub fn cancel(&mut self, id: u32) {
        if let Some(t) = self.map.remove(&id) {
            t.discard();
        }
    }

    /// `clipboard_set_text`
    pub async fn set_clipboard_text(&self, text: String) -> ServerMessage {
        let max = self.transport.max_clipboard_text();
        if text.len() > max {
            return ServerMessage::clipboard_error(
                "too_large",
                format!("テキストは {} KiB までです", max / 1024),
            );
        }
        match tokio::task::spawn_blocking(move || clipboard::set_text(&text))
            .await
            .unwrap_or_else(|e| Err(e.to_string()))
        {
            Ok(()) => ServerMessage::ClipboardSetOk,
            Err(e) => ServerMessage::clipboard_error("io_error", e),
        }
    }

    /// `clipboard_get`: returns the JSON reply followed by binary frames for an image.
    pub async fn get_clipboard(&self, accept: &[String]) -> Vec<Outgoing> {
        let want_image = accept.iter().any(|a| a == "image");
        let want_text = accept.iter().any(|a| a == "text");
        let transport = self.transport;

        let (image, text) = tokio::task::spawn_blocking(move || {
            let image = if want_image && transport == Transport::Wifi {
                clipboard::get_image(MAX_CLIPBOARD_IMAGE_BYTES as usize)
            } else {
                None
            };
            let text = if want_text {
                clipboard::get_text()
            } else {
                None
            };
            (image, text)
        })
        .await
        .unwrap_or((None, None));

        if let Some((bytes, mime)) = image {
            if bytes.len() as u64 > MAX_CLIPBOARD_IMAGE_BYTES {
                return vec![Outgoing::Json(ServerMessage::clipboard_error(
                    "too_large",
                    "PC のクリップボード画像が 32 MiB を超えています",
                ))];
            }
            let id = next_outgoing_id();
            let mut out = vec![Outgoing::Json(ServerMessage::ClipboardData {
                kind: "image".into(),
                text: None,
                id: Some(id),
                mime: Some(mime.into()),
                size: Some(bytes.len() as u64),
            })];
            for (i, chunk) in bytes.chunks(CHUNK_SIZE).enumerate() {
                out.push(Outgoing::Binary(encode_frame(
                    id,
                    (i * CHUNK_SIZE) as u64,
                    chunk,
                )));
            }
            return out;
        }
        if let Some(text) = text.filter(|t| !t.is_empty()) {
            let max = transport.max_clipboard_text();
            if text.len() > max {
                return vec![Outgoing::Json(ServerMessage::clipboard_error(
                    "too_large",
                    format!("PC のテキストが {} KiB を超えています", max / 1024),
                ))];
            }
            return vec![Outgoing::Json(ServerMessage::ClipboardData {
                kind: "text".into(),
                text: Some(text),
                id: None,
                mime: None,
                size: None,
            })];
        }
        vec![Outgoing::Json(ServerMessage::clipboard_kind("empty"))]
    }
}

impl Drop for Transfers {
    fn drop(&mut self) {
        for (_, t) in self.map.drain() {
            t.discard();
        }
    }
}

fn done(id: u32, info: &ReceivedFile) -> ServerMessage {
    ServerMessage::TransferDone {
        id,
        path: info.path.clone(),
        size: info.size,
        copied: info.copied,
        pasted: info.pasted,
    }
}

fn downloads_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Downloads")
}

/// Removes path separators, control characters and leading dots.
pub fn sanitize_file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let mut s: String = base
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    while s.starts_with('.') {
        s.replace_range(..1, "_");
    }
    let s = s.trim().to_string();
    let s = if s.is_empty() || s.chars().all(|c| c == '_') && s.len() <= 2 {
        "file".to_string()
    } else {
        s
    };
    // Keep within common 255-byte filesystem limits (leave room for " (99)" and temp suffix).
    if s.len() > 200 {
        let (stem, ext) = split_ext(&s);
        let mut stem = stem.to_string();
        while stem.len() + ext.len() > 200 {
            stem.pop();
        }
        format!("{stem}{ext}")
    } else {
        s
    }
}

fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 && name.len() - i <= 10 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = split_ext(name);
    for n in 1.. {
        let p = dir.join(format!("{stem} ({n}){ext}"));
        if !p.exists() {
            return p;
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_names() {
        assert_eq!(sanitize_file_name("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_file_name(".hidden"), "_hidden");
        assert_eq!(sanitize_file_name("a:b\u{0}.jpg"), "a_b_.jpg");
        assert_eq!(sanitize_file_name(""), "file");
        assert_eq!(sanitize_file_name("IMG_0001.HEIC"), "IMG_0001.HEIC");
    }

    #[test]
    fn frame_roundtrip() {
        let f = encode_frame(0x8000_0001, 262_144, b"abc");
        assert_eq!(decode_frame(&f), Some((0x8000_0001, 262_144, &b"abc"[..])));
        assert_eq!(decode_frame(&[0; 5]), None);
    }

    #[tokio::test]
    async fn receives_file_in_chunks() {
        let dir = std::env::temp_dir().join(format!("pk-transfer-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut t = Transfers::with_dir(Transport::Wifi, dir.clone());
        let data: Vec<u8> = (0..(CHUNK_SIZE * 2 + 10)).map(|i| i as u8).collect();
        assert!(matches!(
            t.begin(
                7,
                "photo.jpg",
                "image/jpeg",
                data.len() as u64,
                TransferMode::Save
            ),
            ServerMessage::TransferReady { id: 7, .. }
        ));
        for (i, c) in data.chunks(CHUNK_SIZE).enumerate() {
            let r = t.chunk(&encode_frame(7, (i * CHUNK_SIZE) as u64, c));
            assert!(matches!(
                r,
                Some(ServerMessage::TransferProgress { id: 7, .. })
            ));
        }
        let (msg, info) = t.end(7, false).await;
        assert!(matches!(msg, ServerMessage::TransferDone { id: 7, .. }));
        let path = PathBuf::from(info.unwrap().path.unwrap());
        assert_eq!(fs::read(&path).unwrap(), data);

        // Same name again gets a numbered copy.
        t.begin(8, "photo.jpg", "image/jpeg", 1, TransferMode::Save);
        t.chunk(&encode_frame(8, 0, b"x"));
        let (_, info) = t.end(8, false).await;
        assert!(info.unwrap().path.unwrap().ends_with("photo (1).jpg"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn rejects_bad_offset_and_cleans_up() {
        let dir = std::env::temp_dir().join(format!("pk-transfer-test2-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut t = Transfers::with_dir(Transport::Wifi, dir.clone());
        t.begin(
            1,
            "a.bin",
            "application/octet-stream",
            10,
            TransferMode::Save,
        );
        let r = t.chunk(&encode_frame(1, 5, b"zz"));
        assert!(
            matches!(r, Some(ServerMessage::TransferError { ref code, .. }) if code == "bad_offset")
        );
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ble_rejects_files() {
        let mut t = Transfers::new(Transport::Ble);
        let r = t.begin(1, "a.jpg", "image/jpeg", 10, TransferMode::Save);
        assert!(
            matches!(r, ServerMessage::TransferError { ref code, .. } if code == "unsupported_transport")
        );
    }
}
