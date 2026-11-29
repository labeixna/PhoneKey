//! System clipboard access. macOS uses NSPasteboard via `clipboard_macos.m`;
//! other platforms report "unsupported" until they get an implementation.

#[cfg(target_os = "macos")]
mod ffi {
    extern "C" {
        pub fn pk_clip_free(ptr: *mut u8);
        pub fn pk_clip_set_text(utf8: *const u8, len: usize) -> i32;
        pub fn pk_clip_get_text(out_len: *mut usize) -> *mut u8;
        pub fn pk_clip_set_image(bytes: *const u8, len: usize) -> i32;
        pub fn pk_clip_set_file(path: *const u8, len: usize) -> i32;
        pub fn pk_clip_get_image(
            max_bytes: usize,
            out_is_jpeg: *mut i32,
            out_len: *mut usize,
        ) -> *mut u8;
        pub fn pk_clip_send_paste() -> i32;
    }

    pub fn take(ptr: *mut u8, len: usize) -> Option<Vec<u8>> {
        if ptr.is_null() {
            return None;
        }
        let v = unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec();
        unsafe { pk_clip_free(ptr) };
        Some(v)
    }
}

#[cfg(target_os = "macos")]
pub fn set_text(text: &str) -> Result<(), String> {
    let ok = unsafe { ffi::pk_clip_set_text(text.as_ptr(), text.len()) };
    if ok == 1 {
        Ok(())
    } else {
        Err("クリップボードに書き込めませんでした".into())
    }
}

#[cfg(target_os = "macos")]
pub fn get_text() -> Option<String> {
    let mut len = 0usize;
    let ptr = unsafe { ffi::pk_clip_get_text(&mut len) };
    ffi::take(ptr, len).and_then(|b| String::from_utf8(b).ok())
}

/// `bytes` is an encoded image (PNG/JPEG/HEIC...). Returns Err if it cannot be decoded.
#[cfg(target_os = "macos")]
pub fn set_image(bytes: &[u8]) -> Result<(), String> {
    let ok = unsafe { ffi::pk_clip_set_image(bytes.as_ptr(), bytes.len()) };
    if ok == 1 {
        Ok(())
    } else {
        Err("画像として読み込めませんでした".into())
    }
}

#[cfg(target_os = "macos")]
pub fn set_file(path: &std::path::Path) -> Result<(), String> {
    let s = path.to_string_lossy();
    let ok = unsafe { ffi::pk_clip_set_file(s.as_ptr(), s.len()) };
    if ok == 1 {
        Ok(())
    } else {
        Err("クリップボードに書き込めませんでした".into())
    }
}

/// Current clipboard image as `(bytes, mime)`: PNG, or JPEG when PNG would exceed `max_bytes`.
#[cfg(target_os = "macos")]
pub fn get_image(max_bytes: usize) -> Option<(Vec<u8>, &'static str)> {
    let mut len = 0usize;
    let mut is_jpeg = 0i32;
    let ptr = unsafe { ffi::pk_clip_get_image(max_bytes, &mut is_jpeg, &mut len) };
    let bytes = ffi::take(ptr, len)?;
    Some((
        bytes,
        if is_jpeg == 1 {
            "image/jpeg"
        } else {
            "image/png"
        },
    ))
}

/// Sends Cmd+V to the frontmost application.
#[cfg(target_os = "macos")]
pub fn send_paste() -> Result<(), String> {
    if unsafe { ffi::pk_clip_send_paste() } == 1 {
        Ok(())
    } else {
        Err("貼り付けキーを送れませんでした".into())
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
mod cross {
    use std::borrow::Cow;
    use std::io::Cursor;

    use arboard::{Clipboard, ImageData};
    use enigo::{Direction, Enigo, Key, Keyboard, Settings};
    use image::{ImageFormat, RgbaImage};

    pub fn set_text(text: &str) -> Result<(), String> {
        let mut cb = Clipboard::new().map_err(|e| e.to_string())?;
        cb.set_text(text.to_string()).map_err(|e| e.to_string())
    }

    pub fn get_text() -> Option<String> {
        let mut cb = Clipboard::new().ok()?;
        cb.get_text().ok().filter(|s| !s.is_empty())
    }

    pub fn set_image(bytes: &[u8]) -> Result<(), String> {
        let img = image::load_from_memory(bytes)
            .map_err(|_| "画像として読み込めませんでした".to_string())?
            .to_rgba8();
        let (width, height) = img.dimensions();
        let data = ImageData {
            width: width as usize,
            height: height as usize,
            bytes: Cow::Owned(img.into_raw()),
        };
        let mut cb = Clipboard::new().map_err(|e| e.to_string())?;
        cb.set_image(data).map_err(|e| e.to_string())
    }

    pub fn set_file(path: &std::path::Path) -> Result<(), String> {
        set_text(&path.to_string_lossy())
    }

    pub fn get_image(max_bytes: usize) -> Option<(Vec<u8>, &'static str)> {
        let mut cb = Clipboard::new().ok()?;
        let img = cb.get_image().ok()?;
        let rgba = RgbaImage::from_raw(img.width as u32, img.height as u32, img.bytes.into_owned())?;
        let dyn_img = image::DynamicImage::ImageRgba8(rgba);

        let mut png_buf = Vec::new();
        if dyn_img
            .write_to(&mut Cursor::new(&mut png_buf), ImageFormat::Png)
            .is_ok()
            && png_buf.len() <= max_bytes
        {
            return Some((png_buf, "image/png"));
        }

        let mut jpg_buf = Vec::new();
        if dyn_img
            .to_rgb8()
            .write_to(&mut Cursor::new(&mut jpg_buf), ImageFormat::Jpeg)
            .is_ok()
            && jpg_buf.len() <= max_bytes
        {
            return Some((jpg_buf, "image/jpeg"));
        }

        None
    }

    pub fn send_paste() -> Result<(), String> {
        let mut enigo = Enigo::new(&Settings::default()).map_err(|e| e.to_string())?;
        enigo
            .key(Key::Control, Direction::Press)
            .map_err(|e| e.to_string())?;
        let res = enigo
            .key(Key::Unicode('v'), Direction::Click)
            .map_err(|e| e.to_string());
        let _ = enigo.key(Key::Control, Direction::Release);
        res
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
pub use cross::*;

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod fallback {
    const MSG: &str = "この OS のクリップボードにはまだ対応していません";
    pub fn set_text(_: &str) -> Result<(), String> {
        Err(MSG.into())
    }
    pub fn get_text() -> Option<String> {
        None
    }
    pub fn set_image(_: &[u8]) -> Result<(), String> {
        Err(MSG.into())
    }
    pub fn set_file(_: &std::path::Path) -> Result<(), String> {
        Err(MSG.into())
    }
    pub fn get_image(_: usize) -> Option<(Vec<u8>, &'static str)> {
        None
    }
    pub fn send_paste() -> Result<(), String> {
        Err(MSG.into())
    }
}
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub use fallback::*;
