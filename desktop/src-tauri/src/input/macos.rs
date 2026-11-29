use std::ffi::{c_char, c_void, CStr};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use crate::input::{FocusedFieldResult, TextInjector};
use crate::protocol::{Gesture, Modifier, MouseButton, SpecialKey};

#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

type CGEventRef = *mut c_void;
type CGEventSourceRef = *const c_void;
type CGKeyCode = u16;
type UniChar = u16;
type UniCharCount = usize;
type CGEventTapLocation = u32;
type CGEventFlags = u64;
type CGEventType = u32;
type CGMouseButton = u32;
type CGEventField = u32;
type CGScrollEventUnit = u32;

const K_CG_EVENT_LEFT_MOUSE_DOWN: CGEventType = 1;
const K_CG_EVENT_LEFT_MOUSE_UP: CGEventType = 2;
const K_CG_EVENT_RIGHT_MOUSE_DOWN: CGEventType = 3;
const K_CG_EVENT_RIGHT_MOUSE_UP: CGEventType = 4;
const K_CG_EVENT_MOUSE_MOVED: CGEventType = 5;
const K_CG_EVENT_LEFT_MOUSE_DRAGGED: CGEventType = 6;
const K_CG_EVENT_RIGHT_MOUSE_DRAGGED: CGEventType = 7;
const K_CG_MOUSE_BUTTON_LEFT: CGMouseButton = 0;
const K_CG_MOUSE_BUTTON_RIGHT: CGMouseButton = 1;
const K_CG_MOUSE_EVENT_CLICK_STATE: CGEventField = 1;
const K_CG_MOUSE_EVENT_DELTA_X: CGEventField = 4;
const K_CG_MOUSE_EVENT_DELTA_Y: CGEventField = 5;
const K_CG_SCROLL_EVENT_UNIT_PIXEL: CGScrollEventUnit = 0;

#[repr(C)]
#[derive(Clone, Copy)]
struct CFRange {
    location: isize,
    length: isize,
}

type AXUIElementRef = *const c_void;
type AXValueRef = *const c_void;
type CFTypeRef = *const c_void;
type CFStringRef = *const c_void;
type CFBooleanRef = *const c_void;
type CFAllocatorRef = *const c_void;
type CFTypeID = usize;
type CFIndex = isize;
type AXError = i32;

const K_CG_SESSION_EVENT_TAP: CGEventTapLocation = 1;
const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const K_CF_NUMBER_SINT64_TYPE: i32 = 4;
const K_AX_VALUE_CF_RANGE_TYPE: u32 = 4;
const K_AX_ERROR_SUCCESS: AXError = 0;
const MAX_SYNC_FIELD_BYTES: usize = 4000;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateSystemWide() -> AXUIElementRef;
    fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> AXError;
    fn AXUIElementCopyParameterizedAttributeValue(
        element: AXUIElementRef,
        parameterized_attribute: CFStringRef,
        parameter: CFTypeRef,
        result: *mut CFTypeRef,
    ) -> AXError;
    fn AXUIElementSetAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: CFTypeRef,
    ) -> AXError;
    fn AXUIElementIsAttributeSettable(
        element: AXUIElementRef,
        attribute: CFStringRef,
        settable: *mut bool,
    ) -> AXError;
    fn AXValueCreate(the_type: u32, value_ptr: *const c_void) -> AXValueRef;
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGGetActiveDisplayList(
        max_displays: u32,
        active_displays: *mut u32,
        display_count: *mut u32,
    ) -> i32;
    fn CGDisplayBounds(display: u32) -> CGRect;
    fn CGEventCreate(source: CGEventSourceRef) -> CGEventRef;
    fn CGEventGetLocation(event: CGEventRef) -> CGPoint;
    fn CGEventCreateKeyboardEvent(
        source: CGEventSourceRef,
        virtual_key: CGKeyCode,
        key_down: bool,
    ) -> CGEventRef;
    fn CGEventCreateMouseEvent(
        source: CGEventSourceRef,
        mouse_type: CGEventType,
        mouse_cursor_position: CGPoint,
        mouse_button: CGMouseButton,
    ) -> CGEventRef;
    fn CGEventCreateScrollWheelEvent(
        source: CGEventSourceRef,
        units: CGScrollEventUnit,
        wheel_count: u32,
        wheel1: i32,
        wheel2: i32,
    ) -> CGEventRef;
    fn CGEventSetIntegerValueField(event: CGEventRef, field: CGEventField, value: i64);
    fn CGEventKeyboardSetUnicodeString(
        event: CGEventRef,
        string_length: UniCharCount,
        unicode_string: *const UniChar,
    );
    fn CGEventSetFlags(event: CGEventRef, flags: CGEventFlags);
    fn CGEventPost(tap: CGEventTapLocation, event: CGEventRef);
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFBooleanTrue: CFBooleanRef;
    fn CFRelease(cf: CFTypeRef);
    fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;
    fn CFStringGetTypeID() -> CFTypeID;
    fn CFNumberGetTypeID() -> CFTypeID;
    fn CFNumberGetValue(number: CFTypeRef, the_type: i32, value_ptr: *mut c_void) -> bool;
    fn CFStringCreateWithBytes(
        alloc: CFAllocatorRef,
        bytes: *const u8,
        num_bytes: CFIndex,
        encoding: u32,
        is_external_representation: bool,
    ) -> CFStringRef;
    fn CFStringGetLength(the_string: CFStringRef) -> CFIndex;
    fn CFStringGetMaximumSizeForEncoding(length: CFIndex, encoding: u32) -> CFIndex;
    fn CFStringGetCString(
        the_string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: CFIndex,
        encoding: u32,
    ) -> bool;
}

unsafe fn make_cfstring(s: &str) -> CFStringRef {
    CFStringCreateWithBytes(
        std::ptr::null(),
        s.as_ptr(),
        s.len() as CFIndex,
        K_CF_STRING_ENCODING_UTF8,
        false,
    )
}

unsafe fn cfstring_to_rust(cf: CFTypeRef) -> Option<String> {
    if cf.is_null() || CFGetTypeID(cf) != CFStringGetTypeID() {
        return None;
    }
    let len = CFStringGetLength(cf);
    if len == 0 {
        return Some(String::new());
    }
    let max_size = CFStringGetMaximumSizeForEncoding(len, K_CF_STRING_ENCODING_UTF8) + 1;
    if max_size <= 0 || (max_size as usize) > MAX_SYNC_FIELD_BYTES * 2 {
        return None;
    }
    let mut buf = vec![0u8; max_size as usize];
    let ok = CFStringGetCString(
        cf,
        buf.as_mut_ptr() as *mut c_char,
        max_size,
        K_CF_STRING_ENCODING_UTF8,
    );
    if !ok {
        return None;
    }
    let cstr = CStr::from_ptr(buf.as_ptr() as *const c_char);
    cstr.to_str().ok().map(|s| s.to_string())
}

unsafe fn ax_copy_attr(elem: AXUIElementRef, attr_name: &str) -> Result<CFTypeRef, AXError> {
    let attr = make_cfstring(attr_name);
    if attr.is_null() {
        return Err(-1);
    }
    let mut val: CFTypeRef = std::ptr::null();
    let err = AXUIElementCopyAttributeValue(elem, attr, &mut val);
    CFRelease(attr);
    if err == K_AX_ERROR_SUCCESS && !val.is_null() {
        Ok(val)
    } else {
        Err(err)
    }
}

unsafe fn ax_copy_string_attr(elem: AXUIElementRef, attr_name: &str) -> Result<String, AXError> {
    let val = ax_copy_attr(elem, attr_name)?;
    let res = cfstring_to_rust(val);
    CFRelease(val);
    res.ok_or(-2)
}

unsafe fn ax_set_bool_attr(elem: AXUIElementRef, attr_name: &str) {
    let attr = make_cfstring(attr_name);
    if !attr.is_null() {
        let _ = AXUIElementSetAttributeValue(elem, attr, kCFBooleanTrue);
        CFRelease(attr);
    }
}

unsafe fn ax_is_attr_settable(elem: AXUIElementRef, attr_name: &str) -> bool {
    let attr = make_cfstring(attr_name);
    if attr.is_null() {
        return false;
    }
    let mut settable = false;
    let err = AXUIElementIsAttributeSettable(elem, attr, &mut settable);
    CFRelease(attr);
    err == K_AX_ERROR_SUCCESS && settable
}

unsafe fn ax_copy_int_attr(elem: AXUIElementRef, attr_name: &str) -> Option<i64> {
    let val = ax_copy_attr(elem, attr_name).ok()?;
    let mut num: i64 = 0;
    let ok = CFGetTypeID(val) == CFNumberGetTypeID()
        && CFNumberGetValue(val, K_CF_NUMBER_SINT64_TYPE, &mut num as *mut i64 as *mut c_void);
    CFRelease(val);
    if ok {
        Some(num)
    } else {
        None
    }
}

/// Chrome / Electron / contenteditable 等、AXValueが空でも AXNumberOfCharacters + AXStringForRange で
/// テキストを取得できる要素向けのフォールバック読み取り。
unsafe fn ax_copy_string_for_full_range(elem: AXUIElementRef) -> Option<String> {
    let num_chars = ax_copy_int_attr(elem, "AXNumberOfCharacters")?;
    if num_chars <= 0 {
        return Some(String::new());
    }
    if num_chars > 2000 {
        return None;
    }
    let range = CFRange {
        location: 0,
        length: num_chars as isize,
    };
    let ax_range = AXValueCreate(K_AX_VALUE_CF_RANGE_TYPE, &range as *const CFRange as *const c_void);
    if ax_range.is_null() {
        return None;
    }
    let attr = make_cfstring("AXStringForRange");
    if attr.is_null() {
        CFRelease(ax_range);
        return None;
    }
    let mut out: CFTypeRef = std::ptr::null();
    let err = AXUIElementCopyParameterizedAttributeValue(elem, attr, ax_range, &mut out);
    CFRelease(attr);
    CFRelease(ax_range);
    if err != K_AX_ERROR_SUCCESS || out.is_null() {
        return None;
    }
    let text = cfstring_to_rust(out);
    CFRelease(out);
    text
}

pub struct MacOsInjector {
    left_down: AtomicBool,
    right_down: AtomicBool,
}

impl MacOsInjector {
    pub fn new() -> Self {
        Self {
            left_down: AtomicBool::new(false),
            right_down: AtomicBool::new(false),
        }
    }

    fn current_cursor_pos(&self) -> Option<CGPoint> {
        unsafe {
            let ev = CGEventCreate(std::ptr::null());
            if ev.is_null() {
                return None;
            }
            let pos = CGEventGetLocation(ev);
            CFRelease(ev as CFTypeRef);
            Some(pos)
        }
    }

    fn post_unicode_char(&self, ch: char) -> Result<(), String> {
        let mut buf = [0u16; 2];
        let utf16 = ch.encode_utf16(&mut buf);

        unsafe {
            let key_down = CGEventCreateKeyboardEvent(std::ptr::null(), 0, true);
            if key_down.is_null() {
                return Err("Failed to create CGEvent (key_down)".to_string());
            }
            CGEventSetFlags(key_down, 0);
            CGEventKeyboardSetUnicodeString(key_down, utf16.len(), utf16.as_ptr());
            CGEventPost(K_CG_SESSION_EVENT_TAP, key_down);
            CFRelease(key_down as *const c_void);

            let key_up = CGEventCreateKeyboardEvent(std::ptr::null(), 0, false);
            if !key_up.is_null() {
                CGEventSetFlags(key_up, 0);
                CGEventPost(K_CG_SESSION_EVENT_TAP, key_up);
                CFRelease(key_up as *const c_void);
            }
        }
        thread::sleep(Duration::from_millis(1));
        Ok(())
    }

    fn post_virtual_key(&self, key_code: CGKeyCode) -> Result<(), String> {
        unsafe {
            let key_down = CGEventCreateKeyboardEvent(std::ptr::null(), key_code, true);
            if key_down.is_null() {
                return Err("Failed to create CGEvent for virtual key".to_string());
            }
            CGEventSetFlags(key_down, 0);
            CGEventPost(K_CG_SESSION_EVENT_TAP, key_down);
            CFRelease(key_down as *const c_void);

            let key_up = CGEventCreateKeyboardEvent(std::ptr::null(), key_code, false);
            if !key_up.is_null() {
                CGEventSetFlags(key_up, 0);
                CGEventPost(K_CG_SESSION_EVENT_TAP, key_up);
                CFRelease(key_up as *const c_void);
            }
        }
        thread::sleep(Duration::from_millis(2));
        Ok(())
    }

    /// 修飾キー付きでキーを押す（イベントフラグのみ付与し、OSの修飾キー状態やHIDトラックパッドに干渉させない）
    fn post_virtual_key_with_flags(&self, key_code: CGKeyCode, flags: CGEventFlags) -> Result<(), String> {
        unsafe {
            let key_down = CGEventCreateKeyboardEvent(std::ptr::null(), key_code, true);
            if key_down.is_null() {
                return Err("Failed to create CGEvent for shortcut".to_string());
            }
            CGEventSetFlags(key_down, flags);
            CGEventPost(K_CG_SESSION_EVENT_TAP, key_down);
            CFRelease(key_down as *const c_void);

            let key_up = CGEventCreateKeyboardEvent(std::ptr::null(), key_code, false);
            if !key_up.is_null() {
                CGEventSetFlags(key_up, flags);
                CGEventPost(K_CG_SESSION_EVENT_TAP, key_up);
                CFRelease(key_up as *const c_void);
            }
        }
        thread::sleep(Duration::from_millis(2));
        Ok(())
    }
}

impl TextInjector for MacOsInjector {
    fn is_accessibility_granted(&self) -> bool {
        unsafe { AXIsProcessTrusted() }
    }

    fn open_accessibility_settings(&self) -> Result<(), String> {
        Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
            .spawn()
            .map_err(|e| format!("Failed to open System Settings: {e}"))?;
        Ok(())
    }

    fn type_text(&self, text: &str) -> Result<(), String> {
        if !self.is_accessibility_granted() {
            return Err("Accessibility permission is not granted".to_string());
        }

        for ch in text.chars() {
            if ch == '\n' {
                self.press_key(SpecialKey::Enter)?;
            } else if ch == '\t' {
                self.press_key(SpecialKey::Tab)?;
            } else if ch != '\r' {
                self.post_unicode_char(ch)?;
            }
        }

        Ok(())
    }

    fn press_key(&self, key: SpecialKey) -> Result<(), String> {
        self.press_key_with_modifiers(key, &[])
    }

    fn press_key_with_modifiers(
        &self,
        key: SpecialKey,
        modifiers: &[Modifier],
    ) -> Result<(), String> {
        if !self.is_accessibility_granted() {
            return Err("Accessibility permission is not granted".to_string());
        }
        let (code, is_arrow): (CGKeyCode, bool) = match key {
            SpecialKey::Backspace => (0x33, false),
            SpecialKey::Enter => (0x24, false),
            SpecialKey::Tab => (0x30, false),
            SpecialKey::Escape => (0x35, false),
            SpecialKey::ArrowLeft => (0x7B, true),
            SpecialKey::ArrowRight => (0x7C, true),
            SpecialKey::ArrowDown => (0x7D, true),
            SpecialKey::ArrowUp => (0x7E, true),
        };
        let mut flags = modifiers_to_cg_flags(modifiers);
        if is_arrow && flags != 0 {
            flags |= 0x0080_0000 | 0x0020_0000;
        }
        if flags == 0 {
            self.post_virtual_key(code)
        } else {
            self.post_virtual_key_with_flags(code, flags)
        }
    }

    fn press_shortcut(&self, key: &str, modifiers: &[Modifier]) -> Result<(), String> {
        if !self.is_accessibility_granted() {
            return Err("Accessibility permission is not granted".to_string());
        }
        let lower = key.to_ascii_lowercase();
        let Some(code) = ansi_keycode_for_str(&lower) else {
            return Err("Unsupported shortcut key".to_string());
        };
        let flags = modifiers_to_cg_flags(modifiers);
        self.post_virtual_key_with_flags(code, flags)
    }

    fn gesture(&self, gesture: Gesture) -> Result<(), String> {
        if !self.is_accessibility_granted() {
            return Err("Accessibility permission is not granted".to_string());
        }
        const CONTROL: CGEventFlags = 0x0004_0000;
        const COMMAND: CGEventFlags = 0x0010_0000;
        // 矢印キーは実機のキーボードと同じく Fn・テンキーのフラグを付けないとシステムショートカットが反応しない
        const ARROW: CGEventFlags = 0x0080_0000 | 0x0020_0000;
        // macOS のトラックパッドで同じジェスチャーに割り当てられている既定の操作
        let (code, flags): (CGKeyCode, CGEventFlags) = match gesture {
            Gesture::Swipe3Up => (0x7E, CONTROL | ARROW),    // Mission Control
            Gesture::Swipe3Down => (0x7D, CONTROL | ARROW),  // App Exposé
            Gesture::Swipe3Left => (0x7C, CONTROL | ARROW),  // 右の操作スペースへ
            Gesture::Swipe3Right => (0x7B, CONTROL | ARROW), // 左の操作スペースへ
            Gesture::Tap3 => (0x02, CONTROL | COMMAND),      // 調べる（⌃⌘D）
            Gesture::PinchOut => (0x18, COMMAND),            // 拡大（⌘=）
            Gesture::PinchIn => (0x1B, COMMAND),             // 縮小（⌘-）
        };
        self.post_virtual_key_with_flags(code, flags)
    }

    fn read_focused_field(&self) -> FocusedFieldResult {
        if !self.is_accessibility_granted() {
            return FocusedFieldResult {
                text: None,
                debug_info: "アクセシビリティ権限未許可".to_string(),
            };
        }
        unsafe {
            let system_wide = AXUIElementCreateSystemWide();
            if system_wide.is_null() {
                return FocusedFieldResult {
                    text: None,
                    debug_info: "AXSystemWide作成失敗".to_string(),
                };
            }

            // 1. フォーカス中アプリを取得し、Chrome / Electron / WebView向けにAXツリーを有効化
            let mut focused: Option<AXUIElementRef> = None;
            let mut app_title = String::new();
            if let Ok(app_elem) = ax_copy_attr(system_wide, "AXFocusedApplication") {
                app_title = ax_copy_string_attr(app_elem, "AXTitle").unwrap_or_default();
                ax_set_bool_attr(app_elem, "AXEnhancedUserInterface");
                ax_set_bool_attr(app_elem, "AXManualAccessibility");
                if let Ok(el) = ax_copy_attr(app_elem, "AXFocusedUIElement") {
                    focused = Some(el);
                }
                CFRelease(app_elem);
            }

            // 2. フォールバック: system_wide から直接 AXFocusedUIElement を取得
            if focused.is_none() {
                match ax_copy_attr(system_wide, "AXFocusedUIElement") {
                    Ok(el) => focused = Some(el),
                    Err(e) => {
                        CFRelease(system_wide);
                        return FocusedFieldResult {
                            text: None,
                            debug_info: format!("要素未取得 ({app_title}, err={e})"),
                        };
                    }
                }
            }
            CFRelease(system_wide);

            let elem = focused.unwrap();
            let role = ax_copy_string_attr(elem, "AXRole").unwrap_or_else(|_| "unknown".to_string());
            let value_settable = ax_is_attr_settable(elem, "AXValue");
            let has_selection = ax_copy_attr(elem, "AXSelectedTextRange")
                .map(|v| {
                    CFRelease(v);
                    true
                })
                .unwrap_or(false);
            let is_text_role = matches!(
                role.as_str(),
                "AXTextField" | "AXTextArea" | "AXComboBox" | "AXSearchField"
            ) || (role == "AXWebArea" && value_settable)
                || (has_selection && value_settable);

            if !is_text_role {
                CFRelease(elem);
                return FocusedFieldResult {
                    text: None,
                    debug_info: format!("テキスト欄以外 ({app_title} / {role})"),
                };
            }

            // 空欄なのに AXValue にプレースホルダー文字が返るブラウザ/WebView対策
            let num_chars = ax_copy_int_attr(elem, "AXNumberOfCharacters");
            if num_chars == Some(0) {
                CFRelease(elem);
                return FocusedFieldResult {
                    text: Some(String::new()),
                    debug_info: format!("同期中 ({app_title} / {role} / 0文字)"),
                };
            }

            let placeholders: Vec<String> = [
                "AXPlaceholderValue",
                "AXDescription",
                "AXHelp",
            ]
            .iter()
            .filter_map(|attr| ax_copy_string_attr(elem, attr).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

            let strip_placeholder = |s: String| -> String {
                let trimmed = s.trim();
                if trimmed.is_empty() {
                    return String::new();
                }
                // ProseMirror 等の空欄 (<p><br></p>) で AXNumberOfCharacters==1 なのに
                // CSS ::before のプレースホルダー文字列が AXValue に混ざるケースを除外
                if num_chars == Some(1) && trimmed.chars().count() > 1 {
                    return String::new();
                }
                if placeholders.iter().any(|ph| ph == trimmed) {
                    return String::new();
                }
                s
            };

            let res = match ax_copy_string_attr(elem, "AXValue") {
                Ok(text) if !text.is_empty() && text.len() <= MAX_SYNC_FIELD_BYTES => {
                    let cleaned = strip_placeholder(text);
                    let count = cleaned.chars().count();
                    FocusedFieldResult {
                        text: Some(cleaned),
                        debug_info: format!("同期中 ({app_title} / {role} / {count}文字)"),
                    }
                }
                Ok(text) if text.is_empty() => {
                    if let Some(range_text) = ax_copy_string_for_full_range(elem) {
                        let cleaned = strip_placeholder(range_text);
                        let count = cleaned.chars().count();
                        FocusedFieldResult {
                            text: Some(cleaned),
                            debug_info: format!("同期中 ({app_title} / {role} / {count}文字)"),
                        }
                    } else {
                        FocusedFieldResult {
                            text: Some(String::new()),
                            debug_info: format!("同期中 ({app_title} / {role} / 0文字)"),
                        }
                    }
                }
                Ok(_) => FocusedFieldResult {
                    text: None,
                    debug_info: format!("長文のためスキップ ({app_title} / {role})"),
                },
                Err(e) => {
                    if let Some(range_text) = ax_copy_string_for_full_range(elem) {
                        let cleaned = strip_placeholder(range_text);
                        let count = cleaned.chars().count();
                        FocusedFieldResult {
                            text: Some(cleaned),
                            debug_info: format!("同期中 ({app_title} / {role} / {count}文字)"),
                        }
                    } else {
                        FocusedFieldResult {
                            text: None,
                            debug_info: format!("AXValue取得不可 ({app_title} / {role}, err={e})"),
                        }
                    }
                }
            };

            CFRelease(elem);
            res
        }
    }

    fn mouse_move(&self, dx: f64, dy: f64) -> Result<(), String> {
        if !self.is_accessibility_granted() {
            return Err("Accessibility permission is not granted".to_string());
        }
        let Some(cur) = self.current_cursor_pos() else {
            return Err("Failed to read cursor position".to_string());
        };
        let raw_next = CGPoint {
            x: cur.x + dx,
            y: cur.y + dy,
        };
        let next = clamp_point_to_active_displays(raw_next);
        let (ev_type, btn) = if self.left_down.load(Ordering::Relaxed) {
            (K_CG_EVENT_LEFT_MOUSE_DRAGGED, K_CG_MOUSE_BUTTON_LEFT)
        } else if self.right_down.load(Ordering::Relaxed) {
            (K_CG_EVENT_RIGHT_MOUSE_DRAGGED, K_CG_MOUSE_BUTTON_RIGHT)
        } else {
            (K_CG_EVENT_MOUSE_MOVED, K_CG_MOUSE_BUTTON_LEFT)
        };
        unsafe {
            let ev = CGEventCreateMouseEvent(std::ptr::null(), ev_type, next, btn);
            if ev.is_null() {
                return Err("Failed to create mouse move CGEvent".to_string());
            }
            // Dock の自動表示やホットコーナー検知のために相対移動量 (DeltaX/Y) を必ず付与する
            CGEventSetIntegerValueField(ev, K_CG_MOUSE_EVENT_DELTA_X, dx.round() as i64);
            CGEventSetIntegerValueField(ev, K_CG_MOUSE_EVENT_DELTA_Y, dy.round() as i64);
            CGEventPost(K_CG_SESSION_EVENT_TAP, ev);
            CFRelease(ev as CFTypeRef);
        }
        Ok(())
    }

    fn mouse_click(&self, button: MouseButton, count: u8) -> Result<(), String> {
        if !self.is_accessibility_granted() {
            return Err("Accessibility permission is not granted".to_string());
        }
        let Some(pos) = self.current_cursor_pos() else {
            return Err("Failed to read cursor position".to_string());
        };
        let (down_type, up_type, btn) = match button {
            MouseButton::Left => (
                K_CG_EVENT_LEFT_MOUSE_DOWN,
                K_CG_EVENT_LEFT_MOUSE_UP,
                K_CG_MOUSE_BUTTON_LEFT,
            ),
            MouseButton::Right => (
                K_CG_EVENT_RIGHT_MOUSE_DOWN,
                K_CG_EVENT_RIGHT_MOUSE_UP,
                K_CG_MOUSE_BUTTON_RIGHT,
            ),
        };
        let clicks = count.clamp(1, 3);
        unsafe {
            for click_state in 1..=clicks {
                let down = CGEventCreateMouseEvent(std::ptr::null(), down_type, pos, btn);
                if !down.is_null() {
                    CGEventSetIntegerValueField(down, K_CG_MOUSE_EVENT_CLICK_STATE, click_state as i64);
                    CGEventPost(K_CG_SESSION_EVENT_TAP, down);
                    CFRelease(down as CFTypeRef);
                }
                let up = CGEventCreateMouseEvent(std::ptr::null(), up_type, pos, btn);
                if !up.is_null() {
                    CGEventSetIntegerValueField(up, K_CG_MOUSE_EVENT_CLICK_STATE, click_state as i64);
                    CGEventPost(K_CG_SESSION_EVENT_TAP, up);
                    CFRelease(up as CFTypeRef);
                }
            }
        }
        if button == MouseButton::Left {
            self.left_down.store(false, Ordering::Relaxed);
        }
        Ok(())
    }

    fn mouse_down(&self, button: MouseButton) -> Result<(), String> {
        if !self.is_accessibility_granted() {
            return Err("Accessibility permission is not granted".to_string());
        }
        let Some(pos) = self.current_cursor_pos() else {
            return Err("Failed to read cursor position".to_string());
        };
        let (down_type, btn) = match button {
            MouseButton::Left => (K_CG_EVENT_LEFT_MOUSE_DOWN, K_CG_MOUSE_BUTTON_LEFT),
            MouseButton::Right => (K_CG_EVENT_RIGHT_MOUSE_DOWN, K_CG_MOUSE_BUTTON_RIGHT),
        };
        unsafe {
            let down = CGEventCreateMouseEvent(std::ptr::null(), down_type, pos, btn);
            if !down.is_null() {
                CGEventPost(K_CG_SESSION_EVENT_TAP, down);
                CFRelease(down as CFTypeRef);
            }
        }
        match button {
            MouseButton::Left => self.left_down.store(true, Ordering::Relaxed),
            MouseButton::Right => self.right_down.store(true, Ordering::Relaxed),
        }
        Ok(())
    }

    fn mouse_up(&self, button: MouseButton) -> Result<(), String> {
        if !self.is_accessibility_granted() {
            return Err("Accessibility permission is not granted".to_string());
        }
        let Some(pos) = self.current_cursor_pos() else {
            return Err("Failed to read cursor position".to_string());
        };
        let (up_type, btn) = match button {
            MouseButton::Left => (K_CG_EVENT_LEFT_MOUSE_UP, K_CG_MOUSE_BUTTON_LEFT),
            MouseButton::Right => (K_CG_EVENT_RIGHT_MOUSE_UP, K_CG_MOUSE_BUTTON_RIGHT),
        };
        unsafe {
            let up = CGEventCreateMouseEvent(std::ptr::null(), up_type, pos, btn);
            if !up.is_null() {
                CGEventPost(K_CG_SESSION_EVENT_TAP, up);
                CFRelease(up as CFTypeRef);
            }
        }
        match button {
            MouseButton::Left => self.left_down.store(false, Ordering::Relaxed),
            MouseButton::Right => self.right_down.store(false, Ordering::Relaxed),
        }
        Ok(())
    }

    fn mouse_scroll(&self, dx: f64, dy: f64) -> Result<(), String> {
        if !self.is_accessibility_granted() {
            return Err("Accessibility permission is not granted".to_string());
        }
        let w1 = dy.round() as i32;
        let w2 = dx.round() as i32;
        if w1 == 0 && w2 == 0 {
            return Ok(());
        }
        unsafe {
            let ev = CGEventCreateScrollWheelEvent(
                std::ptr::null(),
                K_CG_SCROLL_EVENT_UNIT_PIXEL,
                2,
                w1,
                w2,
            );
            if !ev.is_null() {
                CGEventPost(K_CG_SESSION_EVENT_TAP, ev);
                CFRelease(ev as CFTypeRef);
            }
        }
        Ok(())
    }
}

fn clamp_point_to_active_displays(pt: CGPoint) -> CGPoint {
    let mut displays = [0u32; 16];
    let mut count: u32 = 0;
    let err = unsafe { CGGetActiveDisplayList(16, displays.as_mut_ptr(), &mut count) };
    if err != 0 || count == 0 {
        return pt;
    }

    let mut best = pt;
    let mut best_dist_sq = f64::INFINITY;

    for &disp in &displays[..(count as usize)] {
        let bounds = unsafe { CGDisplayBounds(disp) };
        let min_x = bounds.origin.x;
        let max_x = (bounds.origin.x + bounds.size.width - 1.0).max(min_x);
        let min_y = bounds.origin.y;
        let max_y = (bounds.origin.y + bounds.size.height - 1.0).max(min_y);

        if pt.x >= min_x && pt.x <= max_x && pt.y >= min_y && pt.y <= max_y {
            return pt;
        }

        let cx = pt.x.clamp(min_x, max_x);
        let cy = pt.y.clamp(min_y, max_y);
        let ddx = pt.x - cx;
        let ddy = pt.y - cy;
        let dist_sq = ddx * ddx + ddy * ddy;
        if dist_sq < best_dist_sq {
            best_dist_sq = dist_sq;
            best = CGPoint { x: cx, y: cy };
        }
    }

    best
}

fn modifiers_to_cg_flags(modifiers: &[Modifier]) -> CGEventFlags {
    let mut flags: CGEventFlags = 0;
    for m in modifiers {
        flags |= match m {
            Modifier::Shift => 0x0002_0000,
            Modifier::Ctrl => 0x0004_0000,
            Modifier::Alt => 0x0008_0000,
            Modifier::Meta => 0x0010_0000,
        };
    }
    flags
}

/// macOS ANSI 仮想キーコード (HIToolbox/Events.h) — 韓国語2ボル式配列からの直接入力もサポート
fn ansi_keycode_for_str(key: &str) -> Option<CGKeyCode> {
    let code = match key {
        "a" | "ㅁ" => 0x00,
        "s" | "ㄴ" => 0x01,
        "d" | "ㅇ" => 0x02,
        "f" | "ㄹ" => 0x03,
        "h" | "ㅗ" => 0x04,
        "g" | "ㅎ" => 0x05,
        "z" | "ㅋ" => 0x06,
        "x" | "ㅌ" => 0x07,
        "c" | "ㅊ" => 0x08,
        "v" | "ㅍ" => 0x09,
        "b" | "ㅠ" => 0x0B,
        "q" | "ㅂ" | "ㅃ" => 0x0C,
        "w" | "ㅈ" | "ㅉ" => 0x0D,
        "e" | "ㄷ" | "ㄸ" => 0x0E,
        "r" | "ㄱ" | "ㄲ" => 0x0F,
        "y" | "ㅛ" => 0x10,
        "t" | "ㅅ" | "ㅆ" => 0x11,
        "1" => 0x12,
        "2" => 0x13,
        "3" => 0x14,
        "4" => 0x15,
        "6" => 0x16,
        "5" => 0x17,
        "=" => 0x18,
        "9" => 0x19,
        "7" => 0x1A,
        "-" => 0x1B,
        "8" => 0x1C,
        "0" => 0x1D,
        "]" => 0x1E,
        "o" | "ㅐ" | "ㅒ" => 0x1F,
        "u" | "ㅕ" => 0x20,
        "[" => 0x21,
        "i" | "ㅑ" => 0x22,
        "p" | "ㅔ" | "ㅖ" => 0x23,
        "\n" | "enter" => 0x24,
        "l" | "ㅣ" => 0x25,
        "j" | "ㅓ" => 0x26,
        "'" => 0x27,
        "k" | "ㅏ" => 0x28,
        ";" => 0x29,
        "\\" => 0x2A,
        "," => 0x2B,
        "/" => 0x2C,
        "n" | "ㅜ" => 0x2D,
        "m" | "ㅡ" => 0x2E,
        "." => 0x2F,
        "\t" | "tab" => 0x30,
        " " | "　" | "space" => 0x31,
        "`" => 0x32,
        "backspace" => 0x33,
        "escape" => 0x35,
        _ => return None,
    };
    Some(code)
}
