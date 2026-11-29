use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use base64::{engine::general_purpose, Engine as _};
use futures_util::{SinkExt, StreamExt};
use rand::Rng;
use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use tokio::sync::Notify;
use tokio_tungstenite::{connect_async, tungstenite::Message};

use crate::protocol::{ClientMessage, ServerMessage};
use crate::server::{
    apply_input_message, emit_file_received, emit_status, read_focused_field_async, AppState,
    SYNC_COOLDOWN_MS,
};
use crate::sync::ComposingSync;
use crate::transfer::{Outgoing, Transfers, Transport};

const NONCE_LEN: usize = 12;
const DEFAULT_RELAY_URL: &str = "https://phonekey.pages.dev";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct StoredConfig {
    #[serde(default)]
    relay_url: String,
}

#[derive(Debug, Deserialize)]
struct RelayControl {
    relay: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct EncryptedEnvelope {
    e: String,
}

pub struct RelayCipher {
    cipher: Aes256Gcm,
}

impl RelayCipher {
    pub fn from_base64url(key_b64url: &str) -> Result<Self, String> {
        let raw = general_purpose::URL_SAFE_NO_PAD
            .decode(key_b64url.trim())
            .map_err(|e| format!("invalid key base64url: {e}"))?;
        if raw.len() != 32 {
            return Err(format!("invalid key length: {}", raw.len()));
        }
        let cipher =
            Aes256Gcm::new_from_slice(&raw).map_err(|e| format!("invalid AES key: {e}"))?;
        Ok(Self { cipher })
    }

    pub fn encrypt_bytes(&self, plain: &[u8]) -> Result<Vec<u8>, String> {
        let mut nonce_bytes = [0u8; NONCE_LEN];
        rand::rng().fill(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ciphertext = self
            .cipher
            .encrypt(nonce, plain)
            .map_err(|_| "AES-GCM encrypt failed".to_string())?;
        let mut out = Vec::with_capacity(NONCE_LEN + ciphertext.len());
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    pub fn decrypt_bytes(&self, payload: &[u8]) -> Result<Vec<u8>, String> {
        if payload.len() <= NONCE_LEN {
            return Err("encrypted payload too short".to_string());
        }
        let nonce = Nonce::from_slice(&payload[..NONCE_LEN]);
        self.cipher
            .decrypt(nonce, &payload[NONCE_LEN..])
            .map_err(|_| "AES-GCM decrypt failed".to_string())
    }

    pub fn encrypt_text(&self, text: &str) -> Result<String, String> {
        let encrypted = self.encrypt_bytes(text.as_bytes())?;
        let envelope = EncryptedEnvelope {
            e: general_purpose::STANDARD.encode(encrypted),
        };
        serde_json::to_string(&envelope).map_err(|e| e.to_string())
    }

    pub fn decrypt_text(&self, raw: &str) -> Result<String, String> {
        let env: EncryptedEnvelope =
            serde_json::from_str(raw).map_err(|e| format!("invalid encrypted envelope: {e}"))?;
        let payload = general_purpose::STANDARD
            .decode(env.e.trim())
            .map_err(|e| format!("invalid envelope base64: {e}"))?;
        let plain = self.decrypt_bytes(&payload)?;
        String::from_utf8(plain).map_err(|e| format!("invalid utf8: {e}"))
    }
}

pub fn generate_room_id() -> String {
    const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut rng = rand::rng();
    (0..10)
        .map(|_| {
            let idx = rng.random_range(0..ALPHABET.len());
            ALPHABET[idx] as char
        })
        .collect()
}

pub fn generate_e2ee_key() -> String {
    let mut key = [0u8; 32];
    rand::rng().fill(&mut key);
    general_purpose::URL_SAFE_NO_PAD.encode(key)
}

fn config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("phone-keyboard").join("config.json"))
}

pub fn normalize_relay_url(input: &str) -> String {
    input.trim().trim_end_matches('/').to_string()
}

pub fn load_relay_url() -> String {
    if let Some(path) = config_path() {
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(cfg) = serde_json::from_str::<StoredConfig>(&raw) {
                let norm = normalize_relay_url(&cfg.relay_url);
                if !norm.is_empty() {
                    return norm;
                }
            }
        }
    }
    if let Ok(env_url) = std::env::var("PK_RELAY_URL") {
        let norm = normalize_relay_url(&env_url);
        if !norm.is_empty() {
            return norm;
        }
    }
    if let Some(compile_url) = option_env!("PK_RELAY_URL") {
        let norm = normalize_relay_url(compile_url);
        if !norm.is_empty() {
            return norm;
        }
    }
    DEFAULT_RELAY_URL.to_string()
}

pub fn save_relay_url(url: &str) -> Result<String, String> {
    let norm = normalize_relay_url(url);
    if !norm.is_empty() && !norm.starts_with("https://") && !norm.starts_with("http://") {
        return Err("URL は https:// または http:// で始めてください".to_string());
    }
    if let Some(path) = config_path() {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let cfg = StoredConfig {
            relay_url: norm.clone(),
        };
        let json = serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())?;
        std::fs::write(&path, json).map_err(|e| format!("設定の保存に失敗: {e}"))?;
    }
    Ok(norm)
}

fn build_ws_endpoint(base_url: &str, room_id: &str) -> Option<String> {
    let trimmed = normalize_relay_url(base_url);
    if trimmed.is_empty() {
        return None;
    }
    let ws_base = if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        return None;
    };
    Some(format!("{ws_base}/ws/room/{room_id}?role=pc"))
}

pub fn build_qr_url(base_url: &str, room_id: &str, token: &str, e2ee_key: &str) -> Option<String> {
    let trimmed = normalize_relay_url(base_url);
    if trimmed.is_empty() {
        return None;
    }
    Some(format!("{trimmed}/#r={room_id}&t={token}&k={e2ee_key}"))
}

fn set_relay_status(app: &AppHandle, state: &AppState, status: impl Into<String>) {
    *state.relay_status.lock().unwrap() = status.into();
    emit_status(app, state);
}

async fn send_encrypted_json<S>(
    ws_tx: &mut S,
    cipher: &RelayCipher,
    msg: &ServerMessage,
) -> Result<(), ()>
where
    S: SinkExt<Message> + Unpin,
{
    let json = serde_json::to_string(msg).map_err(|_| ())?;
    let frame = cipher.encrypt_text(&json).map_err(|_| ())?;
    ws_tx.send(Message::Text(frame.into())).await.map_err(|_| ())
}

async fn send_encrypted_outgoing<S>(
    ws_tx: &mut S,
    cipher: &RelayCipher,
    items: Vec<Outgoing>,
) -> Result<(), ()>
where
    S: SinkExt<Message> + Unpin,
{
    for item in items {
        match item {
            Outgoing::Json(msg) => send_encrypted_json(ws_tx, cipher, &msg).await?,
            Outgoing::Binary(bytes) => {
                let encrypted = cipher.encrypt_bytes(&bytes).map_err(|_| ())?;
                ws_tx
                    .send(Message::Binary(encrypted.into()))
                    .await
                    .map_err(|_| ())?;
            }
        }
    }
    Ok(())
}

pub async fn run_relay_client(app: AppHandle, state: Arc<AppState>, reload_notify: Arc<Notify>) {
    let mut backoff_secs = 2u64;

    loop {
        let base_url = state.relay_url.lock().unwrap().clone();
        let room_id = state.room_id.lock().unwrap().clone();
        let e2ee_key = state.e2ee_key.lock().unwrap().clone();

        let Some(ws_url) = build_ws_endpoint(&base_url, &room_id) else {
            set_relay_status(&app, &state, "未設定 (ローカルのみ)");
            reload_notify.notified().await;
            continue;
        };

        let Ok(cipher) = RelayCipher::from_base64url(&e2ee_key) else {
            set_relay_status(&app, &state, "暗号鍵エラー");
            reload_notify.notified().await;
            continue;
        };

        set_relay_status(&app, &state, "中継サーバーへ接続中...");

        let connect_res = tokio::select! {
            res = connect_async(&ws_url) => res,
            _ = reload_notify.notified() => {
                backoff_secs = 2;
                continue;
            }
        };

        let (ws_stream, _) = match connect_res {
            Ok(pair) => {
                backoff_secs = 2;
                pair
            }
            Err(e) => {
                eprintln!("Relay connect failed ({ws_url}): {e}");
                set_relay_status(&app, &state, "中継サーバーへ再接続待ち");
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(backoff_secs)) => {}
                    _ = reload_notify.notified() => {
                        backoff_secs = 2;
                        continue;
                    }
                }
                backoff_secs = (backoff_secs * 2).min(30);
                continue;
            }
        };

        set_relay_status(&app, &state, "待機中 (ブラウザ接続可)");

        let (mut ws_tx, mut ws_rx) = ws_stream.split();
        let mut authenticated = false;
        let mut my_device_name: Option<String> = None;
        let mut sync_engine = ComposingSync::new();
        let mut last_client_input_at: Option<Instant> = None;
        let mut last_pushed_field: Option<String> = None;
        let mut poll_interval = tokio::time::interval(Duration::from_millis(450));
        let mut heartbeat_interval = tokio::time::interval(Duration::from_secs(25));
        let mut transfers = Transfers::new(Transport::Wifi);

        loop {
            tokio::select! {
                _ = reload_notify.notified() => {
                    let _ = ws_tx.send(Message::Close(None)).await;
                    break;
                }
                _ = heartbeat_interval.tick() => {
                    if ws_tx.send(Message::Text(r#"{"relay":"ping"}"#.into())).await.is_err() {
                        break;
                    }
                }
                _ = poll_interval.tick(), if authenticated => {
                    let in_cooldown = last_client_input_at
                        .map(|t| t.elapsed() < Duration::from_millis(SYNC_COOLDOWN_MS))
                        .unwrap_or(false);
                    if in_cooldown {
                        continue;
                    }
                    let field_res = read_focused_field_async(Arc::clone(&state.injector)).await;
                    {
                        let mut dbg = state.sync_debug.lock().unwrap();
                        if *dbg != field_res.debug_info {
                            *dbg = field_res.debug_info.clone();
                            drop(dbg);
                            emit_status(&app, &state);
                        }
                    }
                    if let Some(field_text) = field_res.text {
                        if last_pushed_field.as_deref() != Some(field_text.as_str()) {
                            last_pushed_field = Some(field_text.clone());
                            if send_encrypted_json(
                                &mut ws_tx,
                                &cipher,
                                &ServerMessage::FieldSync { text: field_text },
                            ).await.is_err() {
                                break;
                            }
                        }
                    }
                }
                next_msg = ws_rx.next() => {
                    let Some(Ok(msg)) = next_msg else {
                        break;
                    };

                    let raw_text = match msg {
                        Message::Text(t) => t,
                        Message::Binary(bytes) => {
                            if authenticated {
                                if let Ok(plain) = cipher.decrypt_bytes(&bytes) {
                                    if let Some(reply) = transfers.chunk(&plain) {
                                        if send_encrypted_json(&mut ws_tx, &cipher, &reply).await.is_err() {
                                            break;
                                        }
                                    }
                                }
                            }
                            continue;
                        }
                        Message::Close(_) => break,
                        _ => continue,
                    };

                    // Unencrypted relay control frames
                    if let Ok(ctrl) = serde_json::from_str::<RelayControl>(&raw_text) {
                        if ctrl.relay == "peer_left" {
                            if authenticated {
                                authenticated = false;
                                sync_engine.reset();
                                transfers = Transfers::new(Transport::Wifi);
                                last_pushed_field = None;
                                let mut connected = state.connected_device.lock().unwrap();
                                if *connected == my_device_name {
                                    *connected = None;
                                }
                                drop(connected);
                                my_device_name = None;
                                emit_status(&app, &state);
                            }
                        }
                        continue;
                    }

                    let plain_json = match cipher.decrypt_text(&raw_text) {
                        Ok(s) => s,
                        Err(e) => {
                            eprintln!("Relay decrypt failed: {e}");
                            continue;
                        }
                    };

                    let parsed: ClientMessage = match serde_json::from_str(&plain_json) {
                        Ok(m) => m,
                        Err(e) => {
                            eprintln!("Invalid relay client message: {e}");
                            continue;
                        }
                    };

                    if !authenticated {
                        match parsed {
                            ClientMessage::Auth { token, device_name } => {
                                let expected = state.token.lock().unwrap().clone();
                                if token == expected {
                                    authenticated = true;
                                    my_device_name = Some(format!("{device_name} (Web)"));
                                    *state.connected_device.lock().unwrap() = my_device_name.clone();
                                    emit_status(&app, &state);

                                    let ok_msg = ServerMessage::AuthOk {
                                        host_name: state.host_name.clone(),
                                        accessibility_granted: state.injector.is_accessibility_granted(),
                                        realtime_composing: *state.realtime_composing.lock().unwrap(),
                                    };
                                    if send_encrypted_json(&mut ws_tx, &cipher, &ok_msg).await.is_err() {
                                        break;
                                    }
                                    let field_res = read_focused_field_async(Arc::clone(&state.injector)).await;
                                    *state.sync_debug.lock().unwrap() = field_res.debug_info;
                                    emit_status(&app, &state);
                                    if let Some(field_text) = field_res.text {
                                        last_pushed_field = Some(field_text.clone());
                                        let _ = send_encrypted_json(
                                            &mut ws_tx,
                                            &cipher,
                                            &ServerMessage::FieldSync { text: field_text },
                                        ).await;
                                    }
                                } else {
                                    let _ = send_encrypted_json(
                                        &mut ws_tx,
                                        &cipher,
                                        &ServerMessage::AuthError {
                                            reason: "Invalid token".to_string(),
                                        },
                                    ).await;
                                }
                            }
                            _ => {
                                let _ = send_encrypted_json(
                                    &mut ws_tx,
                                    &cipher,
                                    &ServerMessage::AuthError {
                                        reason: "Authentication required".to_string(),
                                    },
                                ).await;
                            }
                        }
                        continue;
                    }

                    let realtime_enabled = *state.realtime_composing.lock().unwrap();
                    match parsed {
                        ClientMessage::RequestFieldSync => {
                            let field_res = read_focused_field_async(Arc::clone(&state.injector)).await;
                            *state.sync_debug.lock().unwrap() = field_res.debug_info;
                            emit_status(&app, &state);
                            if let Some(field_text) = field_res.text {
                                last_pushed_field = Some(field_text.clone());
                                let _ = send_encrypted_json(
                                    &mut ws_tx,
                                    &cipher,
                                    &ServerMessage::FieldSync { text: field_text },
                                ).await;
                            }
                        }
                        ClientMessage::Ping => {
                            let _ = send_encrypted_json(&mut ws_tx, &cipher, &ServerMessage::Pong).await;
                        }
                        ClientMessage::Auth { .. } => {}
                        ClientMessage::FileBegin { id, name, mime, size, mode } => {
                            let reply = transfers.begin(id, &name, &mime, size, mode);
                            if send_encrypted_json(&mut ws_tx, &cipher, &reply).await.is_err() {
                                break;
                            }
                        }
                        ClientMessage::FileEnd { id } => {
                            let granted = state.injector.is_accessibility_granted();
                            let (reply, info) = transfers.end(id, granted).await;
                            emit_file_received(&app, info);
                            if send_encrypted_json(&mut ws_tx, &cipher, &reply).await.is_err() {
                                break;
                            }
                        }
                        ClientMessage::TransferCancel { id } => transfers.cancel(id),
                        ClientMessage::ClipboardSetText { text } => {
                            let reply = transfers.set_clipboard_text(text).await;
                            if send_encrypted_json(&mut ws_tx, &cipher, &reply).await.is_err() {
                                break;
                            }
                        }
                        ClientMessage::ClipboardGet { accept } => {
                            let items = transfers.get_clipboard(&accept).await;
                            if send_encrypted_outgoing(&mut ws_tx, &cipher, items).await.is_err() {
                                break;
                            }
                        }
                        input_msg => {
                            let is_mouse_click = matches!(
                                input_msg,
                                ClientMessage::MouseClick { .. } | ClientMessage::MouseUp { .. }
                            );
                            let is_mouse_only = matches!(
                                input_msg,
                                ClientMessage::MouseMove { .. }
                                    | ClientMessage::MouseScroll { .. }
                                    | ClientMessage::MouseDown { .. }
                                    | ClientMessage::MouseUp { .. }
                                    | ClientMessage::MouseClick { .. }
                            );
                            if !is_mouse_only {
                                last_client_input_at = Some(Instant::now());
                            }
                            if is_mouse_click || !is_mouse_only {
                                last_pushed_field = None;
                            }
                            let _ = apply_input_message(
                                state.injector.as_ref(),
                                &mut sync_engine,
                                realtime_enabled,
                                input_msg,
                            );
                        }
                    }
                }
            }
        }

        if authenticated {
            let mut connected = state.connected_device.lock().unwrap();
            if *connected == my_device_name {
                *connected = None;
            }
            drop(connected);
            emit_status(&app, &state);
        }

        // Brief pause before reconnect unless explicitly triggered
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(backoff_secs)) => {}
            _ = reload_notify.notified() => {
                backoff_secs = 2;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn e2ee_text_and_binary_roundtrip() {
        let key = generate_e2ee_key();
        let cipher = RelayCipher::from_base64url(&key).expect("valid key");

        let plain = r#"{"type":"commit","text":"こんにちは🚀"}"#;
        let enc = cipher.encrypt_text(plain).expect("encrypt text");
        assert!(!enc.contains("こんにちは"));
        let dec = cipher.decrypt_text(&enc).expect("decrypt text");
        assert_eq!(dec, plain);

        let bin = vec![0u8, 1, 2, 3, 255, 128, 42];
        let enc_bin = cipher.encrypt_bytes(&bin).expect("encrypt bin");
        let dec_bin = cipher.decrypt_bytes(&enc_bin).expect("decrypt bin");
        assert_eq!(dec_bin, bin);
    }

    #[test]
    fn qr_url_and_ws_endpoint() {
        let qr = build_qr_url("https://pk.example.com/", "abcd1234", "tok", "key123").unwrap();
        assert_eq!(qr, "https://pk.example.com/#r=abcd1234&t=tok&k=key123");

        let ws = build_ws_endpoint("https://pk.example.com/", "abcd1234").unwrap();
        assert_eq!(ws, "wss://pk.example.com/ws/room/abcd1234?role=pc");

        let ws_local = build_ws_endpoint("http://127.0.0.1:8787", "abcd1234").unwrap();
        assert_eq!(ws_local, "ws://127.0.0.1:8787/ws/room/abcd1234?role=pc");
    }
}
