use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use rand::Rng;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{accept_async, tungstenite::Message};

use crate::ble::{self, BleEvent};
use crate::input::{create_platform_injector, FocusedFieldResult, TextInjector};
use crate::protocol::{ClientMessage, QrPayload, ServerMessage, SpecialKey};
use crate::relay;
use crate::sync::ComposingSync;
use crate::transfer::{Outgoing, ReceivedFile, Transfers, Transport};

const DEFAULT_PORT: u16 = 48921;
pub(crate) const SYNC_COOLDOWN_MS: u64 = 1000;

#[derive(Debug, Clone, Serialize)]
pub struct ServerStatus {
    pub host: String,
    pub port: u16,
    pub token: String,
    pub host_name: String,
    pub connected_device: Option<String>,
    pub accessibility_granted: bool,
    pub realtime_composing: bool,
    pub sync_debug: String,
    pub ble_status: String,
    pub relay_url: String,
    pub relay_status: String,
    pub room_id: String,
    pub web_qr_url: Option<String>,
    pub qr_payload: String,
}

pub struct AppState {
    pub port: Mutex<u16>,
    pub token: Mutex<String>,
    pub host_name: String,
    pub connected_device: Mutex<Option<String>>,
    pub realtime_composing: Mutex<bool>,
    pub sync_debug: Mutex<String>,
    pub ble_status: Mutex<String>,
    pub relay_url: Mutex<String>,
    pub relay_status: Mutex<String>,
    pub room_id: Mutex<String>,
    pub e2ee_key: Mutex<String>,
    pub injector: Arc<dyn TextInjector>,
}

impl AppState {
    pub fn new() -> Self {
        let host_name = hostname::get()
            .ok()
            .and_then(|s| s.into_string().ok())
            .map(|s| s.trim_end_matches(".local").to_string())
            .unwrap_or_else(|| "Mac".to_string());

        let relay_url = relay::load_relay_url();
        let relay_status = if relay_url.is_empty() {
            "未設定 (ローカルのみ)".to_string()
        } else {
            "接続準備中...".to_string()
        };

        Self {
            port: Mutex::new(DEFAULT_PORT),
            token: Mutex::new(initial_token()),
            host_name,
            connected_device: Mutex::new(None),
            realtime_composing: Mutex::new(true),
            sync_debug: Mutex::new("待機中".to_string()),
            ble_status: Mutex::new("初期化中...".to_string()),
            relay_url: Mutex::new(relay_url),
            relay_status: Mutex::new(relay_status),
            room_id: Mutex::new(relay::generate_room_id()),
            e2ee_key: Mutex::new(relay::generate_e2ee_key()),
            injector: Arc::from(create_platform_injector()),
        }
    }

    pub fn snapshot(&self) -> ServerStatus {
        let host = local_ip_address::local_ip()
            .map(|ip| ip.to_string())
            .unwrap_or_else(|_| "127.0.0.1".to_string());
        let port = *self.port.lock().unwrap();
        let token = self.token.lock().unwrap().clone();
        let connected_device = self.connected_device.lock().unwrap().clone();
        let realtime_composing = *self.realtime_composing.lock().unwrap();
        let sync_debug = self.sync_debug.lock().unwrap().clone();
        let ble_status = self.ble_status.lock().unwrap().clone();
        let relay_url = self.relay_url.lock().unwrap().clone();
        let relay_status = self.relay_status.lock().unwrap().clone();
        let room_id = self.room_id.lock().unwrap().clone();
        let e2ee_key = self.e2ee_key.lock().unwrap().clone();
        let accessibility_granted = self.injector.is_accessibility_granted();

        let web_qr_url = relay::build_qr_url(&relay_url, &room_id, &token, &e2ee_key);
        let qr = QrPayload {
            v: 1,
            host: host.clone(),
            port,
            token: token.clone(),
            name: self.host_name.clone(),
            ble_name: format!("PK-{}", self.host_name),
        };
        let local_qr_payload = serde_json::to_string(&qr).unwrap_or_default();
        let qr_payload = web_qr_url.clone().unwrap_or(local_qr_payload);

        ServerStatus {
            host,
            port,
            token,
            host_name: self.host_name.clone(),
            connected_device,
            accessibility_granted,
            realtime_composing,
            sync_debug,
            ble_status,
            relay_url,
            relay_status,
            room_id,
            web_qr_url,
            qr_payload,
        }
    }

    pub fn regenerate_token(&self) -> ServerStatus {
        *self.token.lock().unwrap() = generate_token();
        *self.room_id.lock().unwrap() = relay::generate_room_id();
        *self.e2ee_key.lock().unwrap() = relay::generate_e2ee_key();
        self.snapshot()
    }

    pub fn set_relay_url(&self, url: &str) -> Result<ServerStatus, String> {
        let saved = relay::save_relay_url(url)?;
        *self.relay_url.lock().unwrap() = saved;
        Ok(self.snapshot())
    }

    pub fn set_realtime_composing(&self, enabled: bool) -> ServerStatus {
        *self.realtime_composing.lock().unwrap() = enabled;
        self.snapshot()
    }
}

fn initial_token() -> String {
    generate_token()
}

pub fn generate_token() -> String {
    let mut rng = rand::rng();
    let bytes: [u8; 16] = rng.random();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn emit_status(app: &AppHandle, state: &AppState) {
    let _ = app.emit("server-status", state.snapshot());
}

pub(crate) fn emit_file_received(app: &AppHandle, info: Option<ReceivedFile>) {
    if let Some(info) = info {
        let _ = app.emit("file-received", info);
    }
}

async fn send_ws_outgoing(
    ws_tx: &mut futures_util::stream::SplitSink<
        tokio_tungstenite::WebSocketStream<TcpStream>,
        Message,
    >,
    items: Vec<Outgoing>,
) -> Result<(), ()> {
    for item in items {
        match item {
            Outgoing::Json(msg) => send_ws_json(ws_tx, &msg).await?,
            Outgoing::Binary(bytes) => ws_tx
                .send(Message::Binary(bytes.into()))
                .await
                .map_err(|_| ())?,
        }
    }
    Ok(())
}

fn send_ble_msg(msg: &ServerMessage) {
    if let Ok(json) = serde_json::to_string(msg) {
        ble::send_ble_json(&json);
    }
}

pub(crate) async fn read_focused_field_async(injector: Arc<dyn TextInjector>) -> FocusedFieldResult {
    tokio::task::spawn_blocking(move || injector.read_focused_field())
        .await
        .unwrap_or(FocusedFieldResult {
            text: None,
            debug_info: "読み取りエラー".to_string(),
        })
}

fn apply_client_diff(
    injector: &dyn TextInjector,
    backspaces: usize,
    text: &str,
    suffix_offset: usize,
) {
    if suffix_offset > 0 {
        for _ in 0..suffix_offset {
            let _ = injector.press_key(SpecialKey::ArrowLeft);
        }
    }
    for _ in 0..backspaces {
        let _ = injector.press_key(SpecialKey::Backspace);
    }
    if !text.is_empty() {
        let _ = injector.type_text(text);
    }
    if suffix_offset > 0 {
        for _ in 0..suffix_offset {
            let _ = injector.press_key(SpecialKey::ArrowRight);
        }
    }
}

pub(crate) fn apply_input_message(
    injector: &dyn TextInjector,
    sync_engine: &mut ComposingSync,
    realtime_enabled: bool,
    msg: ClientMessage,
) -> Option<ClientMessage> {
    match msg {
        ClientMessage::ComposingUpdate { text } => {
            let _ = sync_engine.handle_composing_update(injector, &text, realtime_enabled);
            None
        }
        ClientMessage::Commit { text } => {
            let _ = sync_engine.handle_commit(injector, &text, realtime_enabled);
            None
        }
        ClientMessage::Diff {
            backspaces,
            text,
            suffix_offset,
        } => {
            apply_client_diff(injector, backspaces, &text, suffix_offset);
            None
        }
        ClientMessage::Text { text } => {
            let _ = sync_engine.handle_bulk_text(injector, &text);
            None
        }
        ClientMessage::Key { key, modifiers } => {
            if modifiers.is_empty() {
                let _ = sync_engine.handle_key(injector, key);
            } else {
                sync_engine.reset();
                let _ = injector.press_key_with_modifiers(key, &modifiers);
            }
            None
        }
        ClientMessage::Shortcut { key, modifiers } => {
            sync_engine.reset();
            let _ = injector.press_shortcut(&key, &modifiers);
            None
        }
        ClientMessage::MouseMove { dx, dy } => {
            let _ = injector.mouse_move(dx, dy);
            None
        }
        ClientMessage::MouseClick { button, count } => {
            let _ = injector.mouse_click(button, count);
            None
        }
        ClientMessage::MouseDown { button } => {
            let _ = injector.mouse_down(button);
            None
        }
        ClientMessage::MouseUp { button } => {
            let _ = injector.mouse_up(button);
            None
        }
        ClientMessage::MouseScroll { dx, dy } => {
            let _ = injector.mouse_scroll(dx, dy);
            None
        }
        ClientMessage::Gesture { name } => {
            let _ = injector.gesture(name);
            None
        }
        ClientMessage::ResetComposing => {
            sync_engine.reset();
            None
        }
        other => Some(other),
    }
}

pub async fn run_ws_server(app: AppHandle, state: Arc<AppState>) {
    let listener = match TcpListener::bind(("0.0.0.0", DEFAULT_PORT)).await {
        Ok(l) => l,
        Err(_) => match TcpListener::bind(("0.0.0.0", 0)).await {
            Ok(l) => l,
            Err(e) => {
                eprintln!("Failed to bind WebSocket server: {e}");
                return;
            }
        },
    };

    if let Ok(addr) = listener.local_addr() {
        *state.port.lock().unwrap() = addr.port();
        emit_status(&app, &state);
    }

    loop {
        match listener.accept().await {
            Ok((stream, _addr)) => {
                let app_clone = app.clone();
                let state_clone = Arc::clone(&state);
                tokio::spawn(async move {
                    handle_ws_connection(stream, app_clone, state_clone).await;
                });
            }
            Err(e) => {
                eprintln!("WebSocket accept error: {e}");
            }
        }
    }
}

async fn send_ws_json(
    ws_tx: &mut futures_util::stream::SplitSink<
        tokio_tungstenite::WebSocketStream<TcpStream>,
        Message,
    >,
    msg: &ServerMessage,
) -> Result<(), ()> {
    let text = serde_json::to_string(msg).map_err(|_| ())?;
    ws_tx.send(Message::Text(text.into())).await.map_err(|_| ())
}

async fn handle_ws_connection(stream: TcpStream, app: AppHandle, state: Arc<AppState>) {
    let ws_stream = match accept_async(stream).await {
        Ok(ws) => ws,
        Err(e) => {
            eprintln!("WebSocket handshake failed: {e}");
            return;
        }
    };

    let (mut ws_tx, mut ws_rx) = ws_stream.split();
    let mut authenticated = false;
    let mut my_device_name: Option<String> = None;
    let mut sync_engine = ComposingSync::new();
    let mut last_client_input_at: Option<Instant> = None;
    let mut last_pushed_field: Option<String> = None;
    let mut poll_interval = tokio::time::interval(Duration::from_millis(450));
    let mut transfers = Transfers::new(Transport::Wifi);

    loop {
        tokio::select! {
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
                        if send_ws_json(&mut ws_tx, &ServerMessage::FieldSync { text: field_text }).await.is_err() {
                            break;
                        }
                    }
                }
            }
            next_msg = ws_rx.next() => {
                let Some(Ok(msg)) = next_msg else {
                    break;
                };
                let raw = match msg {
                    Message::Text(raw) => raw,
                    Message::Binary(bytes) => {
                        if authenticated {
                            if let Some(reply) = transfers.chunk(&bytes) {
                                if send_ws_json(&mut ws_tx, &reply).await.is_err() {
                                    break;
                                }
                            }
                        }
                        continue;
                    }
                    Message::Close(_) => break,
                    _ => continue,
                };

                let parsed: ClientMessage = match serde_json::from_str(&raw) {
                    Ok(m) => m,
                    Err(e) => {
                        eprintln!("Invalid client message: {e}");
                        continue;
                    }
                };

                if !authenticated {
                    match parsed {
                        ClientMessage::Auth { token, device_name } => {
                            let expected = state.token.lock().unwrap().clone();
                            if token == expected {
                                authenticated = true;
                                my_device_name = Some(format!("{device_name} (Wi-Fi)"));
                                *state.connected_device.lock().unwrap() = my_device_name.clone();
                                emit_status(&app, &state);

                                let ok_msg = ServerMessage::AuthOk {
                                    host_name: state.host_name.clone(),
                                    accessibility_granted: state.injector.is_accessibility_granted(),
                                    realtime_composing: *state.realtime_composing.lock().unwrap(),
                                };
                                if send_ws_json(&mut ws_tx, &ok_msg).await.is_err() {
                                    break;
                                }
                                let field_res = read_focused_field_async(Arc::clone(&state.injector)).await;
                                *state.sync_debug.lock().unwrap() = field_res.debug_info;
                                emit_status(&app, &state);
                                if let Some(field_text) = field_res.text {
                                    last_pushed_field = Some(field_text.clone());
                                    let _ = send_ws_json(&mut ws_tx, &ServerMessage::FieldSync { text: field_text }).await;
                                }
                            } else {
                                let _ = send_ws_json(
                                    &mut ws_tx,
                                    &ServerMessage::AuthError {
                                        reason: "Invalid token".to_string(),
                                    },
                                )
                                .await;
                                break;
                            }
                        }
                        _ => {
                            let _ = send_ws_json(
                                &mut ws_tx,
                                &ServerMessage::AuthError {
                                    reason: "Authentication required".to_string(),
                                },
                            )
                            .await;
                            break;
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
                            let _ = send_ws_json(&mut ws_tx, &ServerMessage::FieldSync { text: field_text }).await;
                        }
                    }
                    ClientMessage::Ping => {
                        let _ = send_ws_json(&mut ws_tx, &ServerMessage::Pong).await;
                    }
                    ClientMessage::Auth { .. } => {}
                    ClientMessage::FileBegin { id, name, mime, size, mode } => {
                        let reply = transfers.begin(id, &name, &mime, size, mode);
                        if send_ws_json(&mut ws_tx, &reply).await.is_err() {
                            break;
                        }
                    }
                    ClientMessage::FileEnd { id } => {
                        let granted = state.injector.is_accessibility_granted();
                        let (reply, info) = transfers.end(id, granted).await;
                        emit_file_received(&app, info);
                        if send_ws_json(&mut ws_tx, &reply).await.is_err() {
                            break;
                        }
                    }
                    ClientMessage::TransferCancel { id } => transfers.cancel(id),
                    ClientMessage::ClipboardSetText { text } => {
                        let reply = transfers.set_clipboard_text(text).await;
                        if send_ws_json(&mut ws_tx, &reply).await.is_err() {
                            break;
                        }
                    }
                    ClientMessage::ClipboardGet { accept } => {
                        let items = transfers.get_clipboard(&accept).await;
                        if send_ws_outgoing(&mut ws_tx, items).await.is_err() {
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
}

/// BLE Peripheral 経由のメッセージ処理と双方向同期ループ
pub async fn run_ble_server(app: AppHandle, state: Arc<AppState>) {
    let local_name = format!("PK-{}", state.host_name);
    let mut ble_rx = ble::start_ble_peripheral(&local_name);
    let mut ble_connected = false;
    let mut rx_buf = Vec::new();
    let mut sync_engine = ComposingSync::new();
    let mut last_client_input_at: Option<Instant> = None;
    let mut last_pushed_field: Option<String> = None;
    let mut poll_interval = tokio::time::interval(Duration::from_millis(450));
    let ble_transfers = Transfers::new(Transport::Ble);

    loop {
        tokio::select! {
            _ = poll_interval.tick(), if ble_connected => {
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
                        if let Ok(json) = serde_json::to_string(&ServerMessage::FieldSync { text: field_text }) {
                            ble::send_ble_json(&json);
                        }
                    }
                }
            }
            ev = ble_rx.recv() => {
                let Some(ev) = ev else { break };
                match ev {
                    BleEvent::StateChanged(code) => {
                        let status_text = match code {
                            1 => {
                                if ble_connected {
                                    ble_connected = false;
                                    rx_buf.clear();
                                    let mut conn = state.connected_device.lock().unwrap();
                                    if conn.as_deref().map(|s| s.contains("(BLE)")).unwrap_or(false) {
                                        *conn = None;
                                    }
                                }
                                "待機中 (アドバタイズ中)".to_string()
                            }
                            2 => {
                                ble_connected = true;
                                rx_buf.clear();
                                last_pushed_field = None;
                                *state.connected_device.lock().unwrap() = Some("iPhone (BLE)".to_string());
                                // 接続直後に AuthOk と初期フィールド同期を送信
                                let ok_msg = ServerMessage::AuthOk {
                                    host_name: state.host_name.clone(),
                                    accessibility_granted: state.injector.is_accessibility_granted(),
                                    realtime_composing: *state.realtime_composing.lock().unwrap(),
                                };
                                if let Ok(json) = serde_json::to_string(&ok_msg) {
                                    ble::send_ble_json(&json);
                                }
                                "BLE接続中".to_string()
                            }
                            3 => {
                                ble_connected = false;
                                "Bluetoothオフまたは未許可".to_string()
                            }
                            _ => "初期化中...".to_string(),
                        };
                        *state.ble_status.lock().unwrap() = status_text;
                        emit_status(&app, &state);
                    }
                    BleEvent::Data(bytes) => {
                        rx_buf.extend_from_slice(&bytes);
                        while let Some(message) = take_ble_message(&mut rx_buf) {
                            let Ok(parsed) = message else {
                                continue;
                            };
                            let realtime_enabled = *state.realtime_composing.lock().unwrap();
                            match parsed {
                                ClientMessage::Auth { device_name, .. } => {
                                    *state.connected_device.lock().unwrap() = Some(format!("{device_name} (BLE)"));
                                    emit_status(&app, &state);
                                    let ok_msg = ServerMessage::AuthOk {
                                        host_name: state.host_name.clone(),
                                        accessibility_granted: state.injector.is_accessibility_granted(),
                                        realtime_composing: realtime_enabled,
                                    };
                                    if let Ok(json) = serde_json::to_string(&ok_msg) {
                                        ble::send_ble_json(&json);
                                    }
                                }
                                ClientMessage::RequestFieldSync => {
                                    let field_res = read_focused_field_async(Arc::clone(&state.injector)).await;
                                    *state.sync_debug.lock().unwrap() = field_res.debug_info;
                                    emit_status(&app, &state);
                                    if let Some(field_text) = field_res.text {
                                        last_pushed_field = Some(field_text.clone());
                                        if let Ok(json) = serde_json::to_string(&ServerMessage::FieldSync { text: field_text }) {
                                            ble::send_ble_json(&json);
                                        }
                                    }
                                }
                                ClientMessage::Ping => {
                                    if let Ok(json) = serde_json::to_string(&ServerMessage::Pong) {
                                        ble::send_ble_json(&json);
                                    }
                                }
                                // BLE はテキストのクリップボードのみ (docs/protocol.md 5.1)
                                ClientMessage::FileBegin { id, .. } | ClientMessage::FileEnd { id } => {
                                    send_ble_msg(&ServerMessage::transfer_error(
                                        id,
                                        "unsupported_transport",
                                        "Bluetooth 接続ではファイルを送れません。Wi-Fi で接続してください",
                                    ));
                                }
                                ClientMessage::TransferCancel { .. } => {}
                                ClientMessage::ClipboardSetText { text } => {
                                    send_ble_msg(&ble_transfers.set_clipboard_text(text).await);
                                }
                                ClientMessage::ClipboardGet { accept } => {
                                    for item in ble_transfers.get_clipboard(&accept).await {
                                        if let Outgoing::Json(msg) = item {
                                            send_ble_msg(&msg);
                                        }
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
            }
        }
    }
}

fn take_ble_message(buffer: &mut Vec<u8>) -> Option<serde_json::Result<ClientMessage>> {
    let end = buffer.iter().position(|byte| *byte == b'\n')?;
    let message = serde_json::from_slice(&buffer[..end]);
    buffer.drain(..=end);
    Some(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ble_waits_for_complete_utf8_lines_and_recovers_after_invalid_frames() {
        let frame = "{\"type\":\"text\",\"text\":\"漢😀\"}\n";
        let split = frame.find('漢').unwrap() + 1;
        let mut buffer = frame.as_bytes()[..split].to_vec();
        assert!(take_ble_message(&mut buffer).is_none());

        buffer.extend_from_slice(&frame.as_bytes()[split..]);
        buffer.extend_from_slice(b"invalid\n{\"type\":\"ping\"}\n");
        assert!(matches!(
            take_ble_message(&mut buffer),
            Some(Ok(ClientMessage::Text { text })) if text == "漢😀"
        ));
        assert!(matches!(take_ble_message(&mut buffer), Some(Err(_))));
        assert!(matches!(
            take_ble_message(&mut buffer),
            Some(Ok(ClientMessage::Ping))
        ));
        assert!(buffer.is_empty());
    }
}
