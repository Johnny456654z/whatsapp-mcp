//! The bits of Windows the custom-drawn window relies on: rounded corners,
//! sharp drawing, system fonts, and the animation setting.

use std::sync::Arc;

use eframe::egui::{Context, FontData, FontDefinitions, FontFamily};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute};
use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW};

/// Semibold text family, always defined by `install_fonts`.
pub const SEMIBOLD: &str = "semibold";
/// Windows' own icon font.
pub const ICONS: &str = "icons";

/// The native window handle, used only from the window's thread.
#[derive(Clone, Copy)]
pub struct Window(HWND);

impl Window {
    pub fn of(cc: &eframe::CreationContext<'_>) -> Option<Self> {
        match cc.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(Self(h.hwnd.get() as HWND)),
            _ => None,
        }
    }

    fn set(self, attribute: i32, value: i32) {
        // SAFETY: the handle is this process's live window, and the pointer
        // and size describe one i32. Unsupported attributes return an error.
        unsafe {
            DwmSetWindowAttribute(self.0, attribute as u32, (&raw const value).cast(), size_of::<i32>() as u32);
        }
    }

    /// Windows 11 rounds the corners; Windows 10 leaves them square.
    pub fn round_corners(self) {
        self.set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND);
    }
}

/// Draws in real pixels on scaled screens. The tray icon comes before the
/// window, and Windows only allows this before anything is on screen.
pub fn use_real_pixels() {
    // SAFETY: takes a constant; failing leaves the default.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// False when the user turned off "Animation effects" in Windows settings.
pub fn animations_enabled() -> bool {
    let mut on: i32 = 1;
    // SAFETY: this query writes one BOOL to the pointer.
    let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) };
    ok == 0 || on != 0
}

/// Uses the fonts Windows itself draws with. Anything missing falls back to
/// the built-in font.
pub fn install_fonts(ctx: &Context) {
    let dir = std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "C:\\Windows".into())
        .join("Fonts");
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut add = |family: FontFamily, files: &[&str]| {
        let mut names = fallback.clone();
        if let Some((file, bytes)) = files.iter().find_map(|f| Some((f, std::fs::read(dir.join(f)).ok()?))) {
            fonts.font_data.insert(file.to_string(), Arc::new(FontData::from_owned(bytes)));
            names.insert(0, file.to_string());
        }
        fonts.families.insert(family, names);
    };
    add(FontFamily::Proportional, &["segoeui.ttf"]);
    add(FontFamily::Name(SEMIBOLD.into()), &["seguisb.ttf", "segoeuib.ttf"]);
    // Windows 11, then Windows 10; both use the same code points.
    add(FontFamily::Name(ICONS.into()), &["SegoeIcons.ttf", "segmdl2.ttf"]);
    ctx.set_fonts(fonts);
}
