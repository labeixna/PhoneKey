use std::sync::Mutex;

use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};

use crate::input::{FocusedFieldResult, TextInjector};
use crate::protocol::{Gesture, Modifier, MouseButton, SpecialKey};

pub struct CrossPlatformInjector {
    enigo: Mutex<Option<Enigo>>,
    rem_x: Mutex<f64>,
    rem_y: Mutex<f64>,
    rem_scroll_x: Mutex<f64>,
    rem_scroll_y: Mutex<f64>,
}

impl CrossPlatformInjector {
    pub fn new() -> Self {
        let instance = Enigo::new(&Settings::default()).ok();
        Self {
            enigo: Mutex::new(instance),
            rem_x: Mutex::new(0.0),
            rem_y: Mutex::new(0.0),
            rem_scroll_x: Mutex::new(0.0),
            rem_scroll_y: Mutex::new(0.0),
        }
    }

    fn with_enigo<F>(&self, f: F) -> Result<(), String>
    where
        F: FnOnce(&mut Enigo) -> Result<(), String>,
    {
        let mut guard = self.enigo.lock().unwrap();
        if guard.is_none() {
            *guard = Enigo::new(&Settings::default()).ok();
        }
        let Some(enigo) = guard.as_mut() else {
            return Err("入力デバイスを初期化できませんでした".to_string());
        };
        f(enigo)
    }
}

fn map_special_key(key: SpecialKey) -> Key {
    match key {
        SpecialKey::Backspace => Key::Backspace,
        SpecialKey::Enter => Key::Return,
        SpecialKey::Tab => Key::Tab,
        SpecialKey::Escape => Key::Escape,
        SpecialKey::ArrowLeft => Key::LeftArrow,
        SpecialKey::ArrowRight => Key::RightArrow,
        SpecialKey::ArrowUp => Key::UpArrow,
        SpecialKey::ArrowDown => Key::DownArrow,
    }
}

fn map_modifier(m: Modifier, map_meta_to_ctrl: bool) -> Key {
    match m {
        Modifier::Shift => Key::Shift,
        Modifier::Ctrl => Key::Control,
        Modifier::Alt => Key::Alt,
        Modifier::Meta => {
            if map_meta_to_ctrl {
                Key::Control
            } else {
                Key::Meta
            }
        }
    }
}

fn map_mouse_button(button: MouseButton) -> Button {
    match button {
        MouseButton::Left => Button::Left,
        MouseButton::Right => Button::Right,
    }
}

fn press_combo(enigo: &mut Enigo, mods: &[Key], key: Key) -> Result<(), String> {
    for &m in mods {
        enigo.key(m, Direction::Press).map_err(|e| e.to_string())?;
    }
    let res = enigo.key(key, Direction::Click).map_err(|e| e.to_string());
    for &m in mods.iter().rev() {
        let _ = enigo.key(m, Direction::Release);
    }
    res
}

impl TextInjector for CrossPlatformInjector {
    fn is_accessibility_granted(&self) -> bool {
        true
    }

    fn open_accessibility_settings(&self) -> Result<(), String> {
        Ok(())
    }

    fn type_text(&self, text: &str) -> Result<(), String> {
        if text.is_empty() {
            return Ok(());
        }
        self.with_enigo(|e| e.text(text).map_err(|err| err.to_string()))
    }

    fn press_key(&self, key: SpecialKey) -> Result<(), String> {
        let k = map_special_key(key);
        self.with_enigo(|e| e.key(k, Direction::Click).map_err(|err| err.to_string()))
    }

    fn press_key_with_modifiers(
        &self,
        key: SpecialKey,
        modifiers: &[Modifier],
    ) -> Result<(), String> {
        let mods: Vec<Key> = modifiers.iter().map(|&m| map_modifier(m, false)).collect();
        let k = map_special_key(key);
        self.with_enigo(|e| press_combo(e, &mods, k))
    }

    fn press_shortcut(&self, key: &str, modifiers: &[Modifier]) -> Result<(), String> {
        let Some(ch) = key.chars().next() else {
            return Ok(());
        };
        // Map Meta (Cmd from mobile UI) to Ctrl on Windows/Linux for Copy/Paste/Undo/Select All.
        let mods: Vec<Key> = modifiers.iter().map(|&m| map_modifier(m, true)).collect();
        self.with_enigo(|e| press_combo(e, &mods, Key::Unicode(ch.to_ascii_lowercase())))
    }

    fn read_focused_field(&self) -> FocusedFieldResult {
        FocusedFieldResult {
            text: None,
            debug_info: "Windows/Linux".to_string(),
        }
    }

    fn mouse_move(&self, dx: f64, dy: f64) -> Result<(), String> {
        let (ix, iy) = {
            let mut rx = self.rem_x.lock().unwrap();
            let mut ry = self.rem_y.lock().unwrap();
            *rx += dx;
            *ry += dy;
            let ix = rx.trunc() as i32;
            let iy = ry.trunc() as i32;
            *rx -= ix as f64;
            *ry -= iy as f64;
            (ix, iy)
        };
        if ix == 0 && iy == 0 {
            return Ok(());
        }
        self.with_enigo(|e| {
            e.move_mouse(ix, iy, Coordinate::Rel)
                .map_err(|err| err.to_string())
        })
    }

    fn mouse_click(&self, button: MouseButton, count: u8) -> Result<(), String> {
        let btn = map_mouse_button(button);
        self.with_enigo(|e| {
            for _ in 0..count.max(1) {
                e.button(btn, Direction::Click)
                    .map_err(|err| err.to_string())?;
            }
            Ok(())
        })
    }

    fn mouse_down(&self, button: MouseButton) -> Result<(), String> {
        let btn = map_mouse_button(button);
        self.with_enigo(|e| {
            e.button(btn, Direction::Press)
                .map_err(|err| err.to_string())
        })
    }

    fn mouse_up(&self, button: MouseButton) -> Result<(), String> {
        let btn = map_mouse_button(button);
        self.with_enigo(|e| {
            e.button(btn, Direction::Release)
                .map_err(|err| err.to_string())
        })
    }

    fn mouse_scroll(&self, dx: f64, dy: f64) -> Result<(), String> {
        let (sx, sy) = {
            let mut rx = self.rem_scroll_x.lock().unwrap();
            let mut ry = self.rem_scroll_y.lock().unwrap();
            *rx += dx / 12.0;
            *ry += dy / 12.0;
            let sx = rx.trunc() as i32;
            let sy = ry.trunc() as i32;
            *rx -= sx as f64;
            *ry -= sy as f64;
            (sx, sy)
        };
        if sx == 0 && sy == 0 {
            return Ok(());
        }
        self.with_enigo(|e| {
            if sy != 0 {
                e.scroll(-sy, Axis::Vertical)
                    .map_err(|err| err.to_string())?;
            }
            if sx != 0 {
                e.scroll(sx, Axis::Horizontal)
                    .map_err(|err| err.to_string())?;
            }
            Ok(())
        })
    }

    fn gesture(&self, gesture: Gesture) -> Result<(), String> {
        self.with_enigo(|e| match gesture {
            Gesture::Swipe3Up => press_combo(e, &[Key::Meta], Key::Tab),
            Gesture::Swipe3Down => press_combo(e, &[Key::Meta], Key::Unicode('d')),
            Gesture::Swipe3Left => press_combo(e, &[Key::Alt], Key::Tab),
            Gesture::Swipe3Right => press_combo(e, &[Key::Alt, Key::Shift], Key::Tab),
            Gesture::Tap3 => press_combo(e, &[Key::Meta], Key::Unicode('s')),
            Gesture::PinchOut => press_combo(e, &[Key::Control], Key::Unicode('=')),
            Gesture::PinchIn => press_combo(e, &[Key::Control], Key::Unicode('-')),
        })
    }
}
