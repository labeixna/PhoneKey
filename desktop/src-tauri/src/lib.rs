mod ble;
mod clipboard;
mod input;
mod protocol;
mod relay;
mod server;
mod sync;
mod transfer;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use relay::run_relay_client;
use server::{emit_status, run_ble_server, run_ws_server, AppState, ServerStatus};
use tauri::{
    image::Image,
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, State, WindowEvent,
};
use tauri_plugin_positioner::{Position, WindowExt};
use tokio::sync::Notify;
#[cfg(target_os = "macos")]
use window_vibrancy::{apply_vibrancy, NSVisualEffectMaterial};

struct PopoverGuard {
    is_open: AtomicBool,
    last_shown_at: Mutex<Option<Instant>>,
}

struct RelayController {
    reload_notify: Arc<Notify>,
}

#[tauri::command]
fn get_status(state: State<'_, Arc<AppState>>) -> ServerStatus {
    state.snapshot()
}

#[tauri::command]
fn regenerate_token(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    relay_ctrl: State<'_, RelayController>,
) -> ServerStatus {
    let status = state.regenerate_token();
    relay_ctrl.reload_notify.notify_one();
    emit_status(&app, &state);
    status
}

#[tauri::command]
fn set_relay_url(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    relay_ctrl: State<'_, RelayController>,
    url: String,
) -> Result<ServerStatus, String> {
    let status = state.set_relay_url(&url)?;
    relay_ctrl.reload_notify.notify_one();
    emit_status(&app, &state);
    Ok(status)
}

#[tauri::command]
fn set_realtime_composing(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    enabled: bool,
) -> ServerStatus {
    let status = state.set_realtime_composing(enabled);
    emit_status(&app, &state);
    status
}

#[tauri::command]
fn open_accessibility_settings(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    state.injector.open_accessibility_settings()
}

#[tauri::command]
fn quit_app(app: AppHandle) {
    app.exit(0);
}

fn close_popover(app: &AppHandle) {
    if let Some(guard) = app.try_state::<PopoverGuard>() {
        guard.is_open.store(false, Ordering::SeqCst);
    }
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
}

fn toggle_popover_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let Some(guard) = app.try_state::<PopoverGuard>() else {
        return;
    };

    if guard.is_open.load(Ordering::SeqCst) || window.is_visible().unwrap_or(false) {
        close_popover(app);
        return;
    }

    *guard.last_shown_at.lock().unwrap() = Some(Instant::now());
    guard.is_open.store(true, Ordering::SeqCst);

    #[cfg(target_os = "macos")]
    {
        let _ = app.show();
    }
    let _ = window.unminimize();
    let _ = window.move_window(Position::TrayBottomCenter);
    let _ = window.show();
    let _ = window.move_window(Position::TrayBottomCenter);
    let _ = window.set_focus();
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app_state = Arc::new(AppState::new());
    let relay_notify = Arc::new(Notify::new());
    let relay_notify_spawn = Arc::clone(&relay_notify);

    tauri::Builder::default()
        .plugin(tauri_plugin_positioner::init())
        .manage(Arc::clone(&app_state))
        .manage(RelayController {
            reload_notify: relay_notify,
        })
        .manage(PopoverGuard {
            is_open: AtomicBool::new(false),
            last_shown_at: Mutex::new(None),
        })
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            {
                let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            }

            if let Some(window) = app.get_webview_window("main") {
                // どの操作スペース・フルスクリーンアプリ上でもその場で開けるようにする
                let _ = window.set_visible_on_all_workspaces(true);

                #[cfg(target_os = "macos")]
                {
                    let _ = apply_vibrancy(
                        &window,
                        NSVisualEffectMaterial::Popover,
                        None,
                        Some(16.0),
                    );
                }

                let app_handle = app.handle().clone();
                window.on_window_event(move |event| {
                    if let WindowEvent::Focused(false) = event {
                        if let Some(guard) = app_handle.try_state::<PopoverGuard>() {
                            if !guard.is_open.load(Ordering::SeqCst) {
                                return;
                            }
                            if let Some(shown_at) = *guard.last_shown_at.lock().unwrap() {
                                if shown_at.elapsed() < Duration::from_millis(250) {
                                    return;
                                }
                            }
                            close_popover(&app_handle);
                        }
                    }
                });
            }

            let icon = Image::from_bytes(include_bytes!("../icons/32x32.png"))?;

            let _tray = TrayIconBuilder::with_id("main-tray")
                .icon(icon)
                .tooltip("PhoneKey")
                .on_tray_icon_event(|tray, event| {
                    tauri_plugin_positioner::on_tray_event(tray.app_handle(), &event);
                    // macOS ネイティブのメニューバーと同じく押した瞬間 (Down) に開閉する
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Down,
                        ..
                    } = event
                    {
                        toggle_popover_window(tray.app_handle());
                    }
                })
                .build(app)?;

            let handle = app.handle().clone();
            let state = app.state::<Arc<AppState>>().inner().clone();
            let handle_ble = handle.clone();
            let state_ble = Arc::clone(&state);
            let handle_relay = handle.clone();
            let state_relay = Arc::clone(&state);
            tauri::async_runtime::spawn(async move {
                run_ws_server(handle, state).await;
            });
            tauri::async_runtime::spawn(async move {
                run_ble_server(handle_ble, state_ble).await;
            });
            tauri::async_runtime::spawn(async move {
                run_relay_client(handle_relay, state_relay, relay_notify_spawn).await;
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_status,
            regenerate_token,
            set_relay_url,
            set_realtime_composing,
            open_accessibility_settings,
            quit_app,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Phone Keyboard desktop app");
}
