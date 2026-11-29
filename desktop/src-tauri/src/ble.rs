use std::sync::OnceLock;
use tokio::sync::mpsc;

#[derive(Debug, Clone)]
pub enum BleEvent {
    StateChanged(i32),
    Data(Vec<u8>),
}

static BLE_TX: OnceLock<mpsc::UnboundedSender<BleEvent>> = OnceLock::new();

#[cfg(target_os = "macos")]
mod ffi {
    use std::ffi::{c_char, CString};

    extern "C" {
        fn pk_ble_start(
            local_name: *const c_char,
            data_cb: extern "C" fn(*const u8, usize),
            state_cb: extern "C" fn(i32),
        );
        fn pk_ble_send(data: *const u8, len: usize);
    }

    extern "C" fn on_ble_data(ptr: *const u8, len: usize) {
        if ptr.is_null() || len == 0 {
            return;
        }
        let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
        if let Some(tx) = super::BLE_TX.get() {
            let _ = tx.send(super::BleEvent::Data(slice.to_vec()));
        }
    }

    extern "C" fn on_ble_state(state: i32) {
        if let Some(tx) = super::BLE_TX.get() {
            let _ = tx.send(super::BleEvent::StateChanged(state));
        }
    }

    pub fn start(local_name: &str) {
        if let Ok(cname) = CString::new(local_name) {
            unsafe {
                pk_ble_start(cname.as_ptr(), on_ble_data, on_ble_state);
            }
        }
    }

    pub fn send(bytes: &[u8]) {
        if !bytes.is_empty() {
            unsafe {
                pk_ble_send(bytes.as_ptr(), bytes.len());
            }
        }
    }
}

pub fn start_ble_peripheral(local_name: &str) -> mpsc::UnboundedReceiver<BleEvent> {
    let (tx, rx) = mpsc::unbounded_channel();
    let _ = BLE_TX.set(tx);

    #[cfg(target_os = "macos")]
    {
        ffi::start(local_name);
    }

    rx
}

pub fn send_ble_json(json_line: &str) {
    #[cfg(target_os = "macos")]
    {
        let mut bytes = json_line.as_bytes().to_vec();
        bytes.push(b'\n');
        ffi::send(&bytes);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = json_line;
    }
}
