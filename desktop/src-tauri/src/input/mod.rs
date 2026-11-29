use crate::protocol::{Gesture, Modifier, MouseButton, SpecialKey};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(target_os = "windows", target_os = "linux"))]
mod desktop_cross;

#[derive(Debug, Clone)]
pub struct FocusedFieldResult {
    pub text: Option<String>,
    pub debug_info: String,
}

pub trait TextInjector: Send + Sync {
    fn is_accessibility_granted(&self) -> bool;
    fn open_accessibility_settings(&self) -> Result<(), String>;
    fn type_text(&self, text: &str) -> Result<(), String>;
    fn press_key(&self, key: SpecialKey) -> Result<(), String>;
    fn press_key_with_modifiers(
        &self,
        key: SpecialKey,
        modifiers: &[Modifier],
    ) -> Result<(), String> {
        let _ = modifiers;
        self.press_key(key)
    }
    fn press_shortcut(&self, _key: &str, _modifiers: &[Modifier]) -> Result<(), String> {
        Ok(())
    }
    /// PC側で現在フォーカスされているテキスト入力欄の文字列と診断情報を読み取る
    fn read_focused_field(&self) -> FocusedFieldResult;
    fn mouse_move(&self, dx: f64, dy: f64) -> Result<(), String>;
    fn mouse_click(&self, button: MouseButton, count: u8) -> Result<(), String>;
    fn mouse_down(&self, button: MouseButton) -> Result<(), String>;
    fn mouse_up(&self, button: MouseButton) -> Result<(), String>;
    fn mouse_scroll(&self, dx: f64, dy: f64) -> Result<(), String>;
    /// ジェスチャーを、そのOSでトラックパッド操作に割り当てられている標準の操作として実行する
    fn gesture(&self, _gesture: Gesture) -> Result<(), String> {
        Ok(())
    }
}

pub fn create_platform_injector() -> Box<dyn TextInjector> {
    #[cfg(target_os = "macos")]
    {
        Box::new(macos::MacOsInjector::new())
    }
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        Box::new(desktop_cross::CrossPlatformInjector::new())
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        Box::new(FallbackInjector)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
struct FallbackInjector;

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
impl TextInjector for FallbackInjector {
    fn is_accessibility_granted(&self) -> bool {
        true
    }
    fn open_accessibility_settings(&self) -> Result<(), String> {
        Ok(())
    }
    fn type_text(&self, _text: &str) -> Result<(), String> {
        Err("Text injection is not yet implemented on this OS".to_string())
    }
    fn press_key(&self, _key: SpecialKey) -> Result<(), String> {
        Err("Key injection is not yet implemented on this OS".to_string())
    }
    fn read_focused_field(&self) -> FocusedFieldResult {
        FocusedFieldResult {
            text: None,
            debug_info: "unsupported OS".to_string(),
        }
    }
    fn mouse_move(&self, _dx: f64, _dy: f64) -> Result<(), String> {
        Ok(())
    }
    fn mouse_click(&self, _button: MouseButton, _count: u8) -> Result<(), String> {
        Ok(())
    }
    fn mouse_down(&self, _button: MouseButton) -> Result<(), String> {
        Ok(())
    }
    fn mouse_up(&self, _button: MouseButton) -> Result<(), String> {
        Ok(())
    }
    fn mouse_scroll(&self, _dx: f64, _dy: f64) -> Result<(), String> {
        Ok(())
    }
}
