//! The notification-area (tray) icon: the logo with a status dot, a
//! right-click menu, and the "second launch opens the running app" signal.
//!
//! In the tray there is no window at all, so that nothing of it stays in memory
//! or on the graphics card. Tray and menu events arrive on callbacks, so they
//! are queued here and the main thread is woken: `App::logic` drains the queue
//! while the window is open, `gui::wait_in_tray` while it is not.

use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicU32, Ordering};

use eframe::egui::{Color32, Context};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

const SIZE: u32 = 32;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    /// Show the window and bring it to the front.
    Open,
    /// Same as clicking the big button.
    Toggle,
    Autostart,
    Quit,
    /// The process is about to exit: take the icon away first.
    Remove,
}

static QUEUE: Mutex<Vec<Action>> = Mutex::new(Vec::new());
/// The open window, if there is one.
static WINDOW: Mutex<Option<Context>> = Mutex::new(None);
static MAIN_THREAD: AtomicU32 = AtomicU32::new(0);

fn push(action: Action) {
    QUEUE.lock().unwrap().push(action);
    wake();
}

/// Something changed: draws the window, or refreshes the tray icon.
pub fn wake() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_NULL};
    let window = WINDOW.lock().unwrap().clone();
    if let Some(ctx) = window {
        ctx.request_repaint();
    } else {
        // SAFETY: carries no pointers; an unknown thread is an error, not a crash.
        unsafe { PostThreadMessageW(MAIN_THREAD.load(Ordering::Relaxed), WM_NULL, 0, 0) };
    }
}

/// Sleeps until Windows or `wake` has something for the main thread.
pub fn wait() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, MSG, TranslateMessage};
    // SAFETY: `msg` is plain data that outlives the calls.
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        if GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

pub fn drain() -> Vec<Action> {
    std::mem::take(&mut *QUEUE.lock().unwrap())
}

pub fn set_window(ctx: Option<Context>) {
    *WINDOW.lock().unwrap() = ctx;
}

/// So that an update restart comes back the way it was.
pub fn window_hidden() -> bool {
    WINDOW.lock().unwrap().is_none()
}

/// Called before a hard exit (update restart), which would otherwise leave a
/// dead icon in the tray until the mouse passes over it.
pub fn remove_before_exit() {
    push(Action::Remove);
    std::thread::sleep(std::time::Duration::from_millis(400));
}

/// What the tray shows; the icon is only touched when this changes.
#[derive(Clone, PartialEq)]
pub struct State {
    pub dot: Color32,
    pub status: String,
    /// Text of the on/off item, or `None` when it can't be used right now.
    pub toggle: Option<&'static str>,
    pub autostart: bool,
}

pub struct Tray {
    icon: TrayIcon,
    status: MenuItem,
    toggle: MenuItem,
    autostart: CheckMenuItem,
    shown: Option<State>,
}

impl Tray {
    /// Must be called on the main thread, which then runs the window or `wait`.
    pub fn new() -> anyhow::Result<Self> {
        // SAFETY: takes nothing and can't fail.
        MAIN_THREAD.store(unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }, Ordering::Relaxed);
        let status = MenuItem::new("Starting…", false, None);
        let open = MenuItem::new("Open", true, None);
        let toggle = MenuItem::new("Turn on", false, None);
        let autostart = CheckMenuItem::new("Start with Windows", true, false, None);
        let quit = MenuItem::new("Quit", true, None);

        let menu = Menu::new();
        menu.append_items(&[
            &status,
            &PredefinedMenuItem::separator(),
            &open,
            &toggle,
            &autostart,
            &PredefinedMenuItem::separator(),
            &quit,
        ])?;

        let ids: [(MenuId, Action); 4] = [
            (open.id().clone(), Action::Open),
            (toggle.id().clone(), Action::Toggle),
            (autostart.id().clone(), Action::Autostart),
            (quit.id().clone(), Action::Quit),
        ];
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
            if let Some((_, action)) = ids.iter().find(|(id, _)| *id == e.id) {
                push(*action);
            }
        })));
        TrayIconEvent::set_event_handler(Some(|e: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                push(Action::Open);
            }
        }));

        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip(crate::config::APP_NAME)
            .with_icon(icon_with_dot(Color32::GRAY)?)
            .build()?;
        Ok(Self { icon, status, toggle, autostart, shown: None })
    }

    pub fn update(&mut self, state: State) {
        if self.shown.as_ref() == Some(&state) {
            return;
        }
        if self.shown.as_ref().is_none_or(|s| s.dot != state.dot)
            && let Ok(icon) = icon_with_dot(state.dot) {
                let _ = self.icon.set_icon(Some(icon));
            }
        let _ = self
            .icon
            .set_tooltip(Some(format!("{}: {}", crate::config::APP_NAME, state.status)));
        self.status.set_text(&state.status);
        self.toggle.set_enabled(state.toggle.is_some());
        if let Some(text) = state.toggle {
            self.toggle.set_text(text);
        }
        self.autostart.set_checked(state.autostart);
        self.shown = Some(state);
    }

    /// Forces the next `update` to write everything again. Windows flips a
    /// check item itself on click, even when the change then fails.
    pub fn invalidate(&mut self) {
        self.shown = None;
    }
}

fn icon_with_dot(dot: Color32) -> anyhow::Result<Icon> {
    Ok(Icon::from_rgba(dotted_logo(dot), SIZE, SIZE)?)
}

/// The logo with a status dot in the lower right, cut out by a clear gap so
/// it reads on light and dark taskbars.
fn dotted_logo(dot: Color32) -> Vec<u8> {
    let mut px = crate::icon::LOGO_32.to_vec();
    let (c, r, gap) = (24.0f32, 7.0f32, 2.0f32);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let d = ((x as f32 + 0.5 - c).powi(2) + (y as f32 + 0.5 - c).powi(2)).sqrt();
            let i = ((y * SIZE + x) * 4) as usize;
            let cover = (r + 0.5 - d).clamp(0.0, 1.0);
            if cover > 0.0 {
                px[i..i + 4].copy_from_slice(&[dot.r(), dot.g(), dot.b(), (cover * 255.0) as u8]);
            } else {
                let keep = (d - r - gap + 0.5).clamp(0.0, 1.0);
                px[i + 3] = (px[i + 3] as f32 * keep) as u8;
            }
        }
    }
    px
}

// ---------- one running copy ----------

fn event_name(port: u16) -> Vec<u16> {
    format!("Local\\WhatsAppMCP-open-{port}\0").encode_utf16().collect()
}

/// Asks an already running copy to show its window. False if there is none.
pub fn open_running_copy(port: u16) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{EVENT_MODIFY_STATE, OpenEventW, SetEvent};
    use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
    let name = event_name(port);
    // SAFETY: `name` is NUL-terminated and outlives the call; the handle is
    // checked before use and closed once.
    unsafe {
        let event = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
        if event.is_null() {
            return false;
        }
        // The user just launched us, so we may pass on the right to come to the front.
        AllowSetForegroundWindow(ASFW_ANY);
        let ok = SetEvent(event) != 0;
        CloseHandle(event);
        ok
    }
}

/// Opens the window whenever another copy is launched.
pub fn listen_for_second_launch(port: u16) {
    use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
    use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
    std::thread::spawn(move || {
        let name = event_name(port);
        // SAFETY: `name` is NUL-terminated and outlives the call; the handle is
        // used only on this thread and lives as long as the process.
        unsafe {
            let event = CreateEventW(std::ptr::null(), 0, 0, name.as_ptr());
            if event.is_null() {
                return;
            }
            while WaitForSingleObject(event, INFINITE) == WAIT_OBJECT_0 {
                push(Action::Open);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dot_is_painted_over_the_logo() {
        let px = dotted_logo(Color32::from_rgb(1, 2, 3));
        assert_eq!(px.len(), (SIZE * SIZE * 4) as usize);
        let i = ((24 * SIZE + 24) * 4) as usize;
        assert_eq!(&px[i..i + 4], &[1, 2, 3, 255]);
        // Clear gap between dot and logo.
        let g = ((24 * SIZE + 15) * 4) as usize;
        assert!(px[g + 3] < 128);
    }

    #[test]
    fn no_running_copy_on_an_unused_port() {
        assert!(!open_running_copy(1));
    }
}
