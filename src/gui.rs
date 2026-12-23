//! The window. Everything in it is drawn here, including the title bar.
//!
//! Four pages share the space under the bar: the big on/off button inside its
//! status ring (no text), the QR code while linking, the number setup that
//! follows the first scan, and the settings behind the gear.

use std::cell::RefCell;
use std::f32::consts::TAU;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontFamily, FontId, Id, Mesh, Painter, Pos2, Rect, Response,
    Sense, Shape, Stroke, StrokeKind, TextureHandle, TextureOptions, UiBuilder, Vec2, ViewportCommand, WidgetInfo,
    Role, pos2, vec2,
};

use crate::config::Config;
use crate::motion::{BOUNCY, SHAKE, SMOOTH, Spring};
use crate::native::{self, ICONS, SEMIBOLD};
use crate::phone;
use crate::tray::{self, Action, Tray};
use crate::water::{self, River};
use crate::wa::{Command, McpStatus, Shared, WaStatus};

/// Fixed window size, title bar included.
pub const SIZE: [f32; 2] = [340.0, 460.0];
const BAR: f32 = 30.0;
const PAD: f32 = 16.0;
/// The round button on the main page, ring included.
const BUTTON_R: f32 = 82.0;

const BG: Color32 = Color32::from_rgb(0x0A, 0x14, 0x17);
const TEXT: Color32 = Color32::from_rgb(0xF0, 0xF5, 0xF4);
const MUTED: Color32 = Color32::from_rgb(0x9A, 0xAE, 0xB0);
const RED: Color32 = Color32::from_rgb(0xFF, 0x4D, 0x4F);
const AMBER: Color32 = Color32::from_rgb(0xFF, 0xB0, 0x20);
const GREEN: Color32 = Color32::from_rgb(0x25, 0xD3, 0x66);
const TEAL: Color32 = Color32::from_rgb(0x12, 0x8C, 0x7E);
/// Title bar and main buttons: WhatsApp's own teal to green.
const BRAND_FROM: Color32 = Color32::from_rgb(0x07, 0x5E, 0x54);
const BRAND_TO: Color32 = Color32::from_rgb(0x17, 0xA3, 0x4F);

/// Code points shared by Segoe Fluent Icons and Segoe MDL2 Assets.
mod glyph {
    pub const GEAR: &str = "\u{E713}";
    pub const BACK: &str = "\u{E72B}";
    pub const MINIMIZE: &str = "\u{E921}";
    pub const CLOSE: &str = "\u{E8BB}";
    pub const LOCK: &str = "\u{E72E}";
    pub const LINK: &str = "\u{E71B}";
    pub const COPY: &str = "\u{E8C8}";
    pub const CODE: &str = "\u{E943}";
    pub const POWER: &str = "\u{E7E8}";
    pub const REFRESH: &str = "\u{E72C}";
    pub const CHEVRON: &str = "\u{E76C}";
}

#[derive(Clone, Copy, PartialEq)]
enum Light {
    Red,
    Amber,
    Green,
}

impl Light {
    fn color(self) -> Color32 {
        match self {
            Light::Red => RED,
            Light::Amber => AMBER,
            Light::Green => GREEN,
        }
    }

    /// Colour of the water behind everything.
    fn water(self) -> Color32 {
        match self {
            Light::Red => Color32::from_rgb(0x6E, 0x16, 0x24),
            Light::Amber => Color32::from_rgb(0x74, 0x46, 0x08),
            Light::Green => Color32::from_rgb(0x07, 0x64, 0x4C),
        }
    }
}

/// Inks that fall in where you click on the water, taking turns.
const INKS: [Color32; 5] = [
    Color32::from_rgb(0x14, 0x6E, 0xE0),
    Color32::from_rgb(0xD0, 0x2A, 0x86),
    Color32::from_rgb(0xE0, 0x90, 0x10),
    Color32::from_rgb(0x70, 0x38, 0xE0),
    Color32::from_rgb(0x10, 0xB4, 0xA0),
];

/// In left-to-right order: a page with a higher value slides in from the right.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Page {
    Main,
    Qr,
    Settings,
    Number,
}

/// What a settings row shows at its right end.
enum End<'a> {
    Icon(&'a str),
    Switch(bool),
}

/// What outlives the window while the app is in the tray.
#[derive(Default)]
pub struct Kept {
    /// `None` if Windows refused the icon; closing then minimizes instead.
    pub tray: Option<Tray>,
    pub autostart: bool,
    pub quitting: bool,
    /// Where the window was, so that it opens there again.
    pub at: Option<Pos2>,
}

/// Runs the tray icon without a window. Returns when the window should open,
/// or with `quitting` set.
pub fn wait_in_tray(shared: &Shared, kept: &mut Kept) {
    loop {
        for action in tray::drain() {
            match action {
                Action::Open => return,
                Action::Toggle => {
                    if let Some((_, command)) = toggle(&shared.status(), &shared.mcp.lock().unwrap()) {
                        shared.send(command);
                        // Linking needs the QR code on screen.
                        if !crate::wa::is_linked() {
                            return;
                        }
                    }
                }
                Action::Autostart => {
                    match save_autostart(!kept.autostart) {
                        Ok(()) => kept.autostart = !kept.autostart,
                        Err(e) => tracing::warn!("couldn't change Start with Windows: {e}"),
                    }
                    if let Some(tray) = &mut kept.tray {
                        tray.invalidate();
                    }
                }
                Action::Quit => {
                    kept.quitting = true;
                    kept.tray = None;
                    return;
                }
                Action::Remove => kept.tray = None,
            }
        }
        if let Some(tray) = &mut kept.tray {
            tray.update(tray_state(shared, kept.autostart));
        }
        tray::wait();
    }
}

fn tray_state(shared: &Shared, autostart: bool) -> tray::State {
    let wa = shared.status();
    let mcp = shared.mcp.lock().unwrap().clone();
    tray::State {
        dot: light(&wa, &mcp).color(),
        status: status_text(&wa, &mcp, shared).0,
        toggle: toggle(&wa, &mcp).map(|(label, _)| label),
        autostart,
    }
}

fn save_autostart(on: bool) -> anyhow::Result<()> {
    crate::autostart::set_enabled(on)?;
    let mut cfg = Config::load();
    cfg.autostart = on;
    if let Err(e) = cfg.save() {
        tracing::warn!("config not saved: {e}");
    }
    Ok(())
}

fn light(wa: &WaStatus, mcp: &McpStatus) -> Light {
    match (wa, mcp) {
        (_, McpStatus::Failed(_)) => Light::Red,
        (WaStatus::NotLinked | WaStatus::Paused | WaStatus::Error(_), _) => Light::Red,
        (WaStatus::Connected, McpStatus::Listening(_)) => Light::Green,
        _ => Light::Amber,
    }
}

pub struct App {
    shared: Arc<Shared>,
    kept: Rc<RefCell<Kept>>,
    port: u16,
    autostart: bool,
    icon: TextureHandle,
    settings_open: bool,
    /// Changing the number from the settings.
    editing_number: bool,
    number_input: String,
    unlink_armed: Option<Instant>,
    note: Option<(String, Instant)>,
    quitting: bool,
    /// Back to `kept` when the window closes.
    tray: Option<Tray>,

    // Animation state.
    /// Off when Windows' "Animation effects" setting is off.
    animate: bool,
    /// Something is still moving, so the next frame should follow at once.
    moving: bool,
    dt: f32,
    page: Page,
    page_in: Spring,
    page_dir: f32,
    page_at: Instant,
    /// The logo popping in when the window opens.
    intro: Spring,
    hover: Spring,
    press: Spring,
    shake: Spring,
    toast: Spring,
    /// Status colour, gliding.
    tint: [f32; 3],
    light: Light,
    /// Ages in seconds of the rings spreading out from the button.
    ripples: Vec<f32>,
    drift: f32,
    river: River,
    river_at: Instant,
    /// Which of `INKS` falls next.
    next_ink: usize,
    /// 1 on the main page, where the river parts around the button.
    rock: Spring,
    /// 1 behind pages with text, where the water quiets down.
    calm: Spring,
    /// False if the graphics card didn't get the water shader.
    shader: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, shared: Arc<Shared>, port: u16, kept: Rc<RefCell<Kept>>) -> Self {
        tray::set_window(Some(cc.egui_ctx.clone()));
        native::install_fonts(&cc.egui_ctx);
        let mut style = (*cc.egui_ctx.global_style()).clone();
        style.visuals = egui::Visuals::dark();
        style.visuals.panel_fill = BG;
        style.visuals.override_text_color = Some(TEXT);
        style.visuals.selection.bg_fill = TEAL;
        style.visuals.window_fill = Color32::from_rgb(0x12, 0x24, 0x27);
        style.visuals.window_stroke = Stroke::new(1.0, Color32::from_white_alpha(20));
        style.interaction.selectable_labels = false;
        cc.egui_ctx.set_global_style(style);

        if let Some(w) = native::Window::of(cc) {
            w.round_corners();
        }

        let image = egui::ColorImage::from_rgba_unmultiplied([512, 512], crate::icon::LOGO_512);
        let options = TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear));
        let icon = cc.egui_ctx.load_texture("app-icon", image, options);

        let (tray, autostart) = {
            let mut kept = kept.borrow_mut();
            (kept.tray.take(), kept.autostart)
        };

        Self {
            shared,
            kept,
            port,
            autostart,
            icon,
            settings_open: false,
            editing_number: false,
            number_input: String::new(),
            unlink_armed: None,
            note: None,
            quitting: false,
            tray,
            animate: native::animations_enabled(),
            moving: false,
            dt: 0.0,
            page: Page::Main,
            page_in: Spring::at(1.0),
            page_dir: 1.0,
            page_at: Instant::now(),
            intro: Spring::at(0.0),
            hover: Spring::default(),
            press: Spring::default(),
            shake: Spring::default(),
            toast: Spring::default(),
            tint: [RED.r() as f32, RED.g() as f32, RED.b() as f32],
            light: Light::Red,
            ripples: Vec::new(),
            drift: 0.0,
            river: River::default(),
            river_at: Instant::now(),
            next_ink: 0,
            rock: Spring::at(1.0),
            calm: Spring::at(0.0),
            shader: cc.wgpu_render_state.as_ref().inspect(|s| water::install(s)).is_some(),
        }
    }

    fn flash(&mut self, text: impl Into<String>) {
        self.note = Some((text.into(), Instant::now()));
    }

    fn hide(&self, ctx: &egui::Context) {
        if self.tray.is_some() {
            // Ends this window; `wait_in_tray` takes over.
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
    }

    fn show(&self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn quit(&mut self, ctx: &egui::Context) {
        self.quitting = true;
        self.tray = None;
        ctx.send_viewport_cmd(ViewportCommand::Close);
        ctx.request_repaint();
    }

    fn set_autostart(&mut self, on: bool) {
        match save_autostart(on) {
            Ok(()) => {
                self.autostart = on;
                self.flash(if on { "Will start with Windows" } else { "Won't start with Windows" });
            }
            Err(e) => self.flash(format!("Couldn't change: {e}")),
        }
    }

    fn mcp_url(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.port)
    }

    fn wanted_page(&self) -> Page {
        if self.editing_number {
            Page::Number
        } else if self.settings_open {
            Page::Settings
        } else if crate::wa::is_linked() && self.shared.recipient().is_none() {
            Page::Number
        } else if self.shared.qr.lock().unwrap().is_some() {
            Page::Qr
        } else {
            Page::Main
        }
    }

    /// Advances everything that moves on its own.
    fn tick(&mut self, ui: &egui::Ui, light: Light) {
        // After an idle spell the first step must not jump.
        self.dt = ui.input(|i| i.stable_dt).min(1.0 / 30.0);
        self.moving = false;
        let dt = self.dt;

        let page = self.wanted_page();
        if page != self.page {
            self.page_dir = if page > self.page { 1.0 } else { -1.0 };
            self.page = page;
            self.page_in = Spring::at(0.0);
            self.page_at = Instant::now();
            self.unlink_armed = None;
            if page == Page::Number {
                self.number_input.clear();
            }
        }
        if light != self.light {
            if light == Light::Green {
                self.ripples.extend([0.0, -0.18, -0.36]);
            }
            self.light = light;
        }

        if !self.animate {
            self.page_in = Spring::at(1.0);
            self.intro = Spring::at(1.0);
            self.shake = Spring::default();
            self.ripples.clear();
        }
        self.moving |= self.page_in.step(1.0, dt, SMOOTH);
        self.moving |= self.intro.step(1.0, dt, (170.0, 15.0));
        self.moving |= self.shake.step(0.0, dt, SHAKE);
        let quiet = matches!(page, Page::Settings | Page::Number) as u8 as f32;
        self.moving |= self.calm.step(quiet, dt, (60.0, 16.0));
        let rock = (page == Page::Main) as u8 as f32;
        self.moving |= self.rock.step(rock, dt, (190.0, 27.0));

        let target = light.color();
        let k = if self.animate { 1.0 - (-dt * 7.0).exp() } else { 1.0 };
        for (c, t) in self.tint.iter_mut().zip([target.r(), target.g(), target.b()]) {
            let gap = t as f32 - *c;
            *c = if gap.abs() < 1.0 { t as f32 } else { *c + gap * k };
            self.moving |= gap.abs() >= 1.0;
        }

        self.ripples.iter_mut().for_each(|a| *a += dt);
        self.ripples.retain(|a| *a < 1.1);
        self.moving |= !self.ripples.is_empty();
        self.drift += dt;
    }

    fn tint(&self) -> Color32 {
        Color32::from_rgb(self.tint[0] as u8, self.tint[1] as u8, self.tint[2] as u8)
    }
}

impl Drop for App {
    fn drop(&mut self) {
        tray::set_window(None);
        let mut kept = self.kept.borrow_mut();
        kept.tray = self.tray.take();
        kept.autostart = self.autostart;
        kept.quitting = self.quitting;
    }
}

impl eframe::App for App {
    /// Runs before every frame.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(r) = ctx.input(|i| i.viewport().outer_rect.filter(|_| i.viewport().minimized != Some(true))) {
            self.kept.borrow_mut().at = Some(r.min);
        }
        // Closing the window keeps the server running in the tray, if there is one.
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting && self.tray.is_none() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.hide(ctx);
        }

        for action in tray::drain() {
            match action {
                Action::Open => self.show(ctx),
                Action::Toggle => {
                    let wa = self.shared.status();
                    let mcp = self.shared.mcp.lock().unwrap().clone();
                    if let Some((_, command)) = toggle(&wa, &mcp) {
                        self.shared.send(command);
                        // Linking needs the QR code on screen.
                        if !crate::wa::is_linked() {
                            self.settings_open = false;
                            self.editing_number = false;
                            self.show(ctx);
                        }
                    }
                }
                Action::Autostart => {
                    self.set_autostart(!self.autostart);
                    if let Some(tray) = &mut self.tray {
                        tray.invalidate();
                    }
                }
                Action::Quit => self.quit(ctx),
                Action::Remove => self.tray = None,
            }
        }

        if let Some(tray) = &mut self.tray {
            tray.update(tray_state(&self.shared, self.autostart));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let wa = self.shared.status();
        let mcp = self.shared.mcp.lock().unwrap().clone();
        let light = light(&wa, &mcp);
        self.tick(ui, light);

        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
            let win = ui.max_rect();
            let (bar, body) = win.split_top_bottom_at_y(win.top() + BAR);
            self.background(ui, body);

            // The incoming page slides a little and fades in.
            let t = self.page_in.v.clamp(0.0, 1.0);
            let slide = vec2((1.0 - self.page_in.v) * 36.0 * self.page_dir, 0.0);
            let area = UiBuilder::new().id_salt("page").max_rect(body.translate(slide));
            ui.scope_builder(area, |ui| {
                ui.set_clip_rect(body);
                ui.multiply_opacity(t);
                let body = ui.max_rect();
                match self.page {
                    Page::Main => self.main_page(ui, body, &wa, &mcp),
                    Page::Qr => self.qr_page(ui, body),
                    Page::Settings => self.settings_page(ui, body, &wa, &mcp),
                    Page::Number => self.number_page(ui, body),
                }
            });

            self.title_bar(ui, bar);
            self.toast(ui, body);
        });

        // Draw only as often as something on screen changes.
        let (minimized, focused) = ctx.input(|i| (i.viewport().minimized.unwrap_or(false), i.focused));
        let on_main = self.page == Page::Main;
        if minimized {
            // Status changes wake the window by themselves.
        } else if self.moving || (light == Light::Amber && on_main) {
            ctx.request_repaint();
        } else if self.animate || self.river.settling() {
            // The river never stands still.
            ctx.request_repaint_after(Duration::from_millis(if focused { 16 } else { 33 }));
        } else {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }
}

// ---------- window frame ----------

impl App {
    /// The river, in the status colour. Every click lets a drop of ink fall in.
    fn background(&mut self, ui: &egui::Ui, r: Rect) {
        let base = self.light.water();
        // Shows through only without the shader.
        ui.painter().rect_filled(r, CornerRadius::ZERO, base);
        if !self.shader {
            return;
        }
        let presses = ui.input(|i| {
            let press = |e: &egui::Event| match e {
                egui::Event::PointerButton { pos, pressed: true, .. } => Some(*pos),
                _ => None,
            };
            i.events.iter().filter_map(press).collect::<Vec<_>>()
        });
        for pos in presses.into_iter().filter(|p| r.contains(*p)) {
            if self.page != Page::Main || pos.distance(r.center()) > BUTTON_R {
                let ink = INKS[self.next_ink % INKS.len()];
                self.next_ink += 1;
                self.river.drop_ink((pos - r.min).into(), 42.0, ink);
            }
        }

        // Real time, so it flows as fast when it is drawn less often.
        let dt = self.river_at.elapsed().as_secs_f32();
        self.river_at = Instant::now();
        self.river.advance(dt, self.animate, base);
        ui.painter().add(self.river.shape(r, self.calm.v.clamp(0.0, 1.0), self.rock.v.clamp(0.0, 1.0)));
    }

    fn title_bar(&mut self, ui: &mut egui::Ui, bar: Rect) {
        let focused = ui.input(|i| i.focused);
        let p = ui.painter().clone();
        let mut m = Mesh::default();
        let dim = |c: Color32| if focused { c } else { c.lerp_to_gamma(BG, 0.35) };
        gradient(&mut m, bar, dim(BRAND_FROM), dim(BRAND_TO), dim(BRAND_FROM), dim(BRAND_TO));
        p.add(Shape::mesh(m));
        p.hline(bar.x_range(), bar.bottom() - 0.5, Stroke::new(1.0, Color32::from_black_alpha(60)));

        let drag = ui.interact(bar, Id::unique("title-bar"), Sense::click_and_drag());
        if drag.drag_started_by(egui::PointerButton::Primary) {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }

        let logo = Rect::from_center_size(pos2(bar.left() + 18.0, bar.center().y), Vec2::splat(16.0));
        p.image(self.icon.id(), logo, FULL_UV, Color32::WHITE);
        let ink = Color32::WHITE.gamma_multiply(if focused { 1.0 } else { 0.7 });
        p.text(pos2(bar.left() + 32.0, bar.center().y), Align2::LEFT_CENTER, crate::config::APP_NAME, bold(12.0), ink);

        let slot = |i: f32| Rect::from_min_size(pos2(bar.right() - 38.0 * (i + 1.0), bar.top()), vec2(38.0, BAR));
        if self.bar_button(ui, slot(0.0), glyph::CLOSE, 9.0, "Close to tray", 0.0, true).clicked() {
            self.hide(ui.ctx());
        }
        if self.bar_button(ui, slot(1.0), glyph::MINIMIZE, 9.0, "Minimize", 0.0, false).clicked() {
            ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        let open = self.settings_open;
        let spin = ui.ctx().animate_bool_with_time(Id::unique("gear-spin"), open, 0.35) * TAU / 4.0;
        let (icon, name) = if open { (glyph::BACK, "Back") } else { (glyph::GEAR, "Settings") };
        let spin = if open { 0.0 } else { spin };
        if self.bar_button(ui, slot(2.0), icon, 12.5, name, spin, false).clicked() {
            if self.editing_number {
                self.editing_number = false;
            } else {
                self.settings_open = !open;
            }
        }
    }

    #[expect(clippy::too_many_arguments)]
    fn bar_button(&self, ui: &egui::Ui, r: Rect, icon: &str, size: f32, name: &str, turn: f32, danger: bool) -> Response {
        let id = Id::unique(("bar", name));
        let resp = ui.interact(r, id, Sense::click());
        label_for_access(&resp, Role::Button, name);
        let h = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.12);
        let down = resp.is_pointer_button_down_on();
        let fill = if danger { Color32::from_rgb(0xE8, 0x11, 0x23) } else { Color32::from_white_alpha(38) };
        ui.painter().rect_filled(r, CornerRadius::ZERO, fill.gamma_multiply(h * if down { 0.7 } else { 1.0 }));
        // The gear leans into the hover.
        let turn = if icon == glyph::GEAR { turn + h * 0.6 } else { turn };
        icon_at(ui.painter(), r.center(), icon, if down { size * 0.92 } else { size }, Color32::WHITE, turn);
        resp.on_hover_text(name)
    }

    /// Short confirmation ("Address copied") that rises from the bottom.
    fn toast(&mut self, ui: &egui::Ui, body: Rect) {
        let on = self.note.as_ref().is_some_and(|(_, at)| at.elapsed() < Duration::from_millis(2400));
        if self.animate {
            self.moving |= self.toast.step(on as u8 as f32, self.dt, SMOOTH);
        } else {
            self.toast = Spring::at(on as u8 as f32);
        }
        if on {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        let t = self.toast.v.clamp(0.0, 1.0);
        let Some((text, _)) = &self.note else { return };
        if t < 0.01 {
            return;
        }
        let p = ui.painter();
        let galley = p.layout(text.clone(), bold(12.5), Color32::WHITE, body.width() - 64.0);
        let c = pos2(body.center().x, body.bottom() - 32.0 + (1.0 - self.toast.v) * 40.0);
        let r = Rect::from_center_size(c, galley.size() + vec2(28.0, 14.0));
        p.rect_filled(r, CornerRadius::same(17), Color32::from_rgb(0x12, 0x8C, 0x5A).gamma_multiply(t));
        p.galley(r.center() - galley.size() / 2.0, galley, Color32::WHITE);
    }
}

// ---------- pages ----------

impl App {
    /// The logo as a button inside the status ring.
    fn main_page(&mut self, ui: &mut egui::Ui, body: Rect, wa: &WaStatus, mcp: &McpStatus) {
        let c = body.center();
        let ring_r = 77.0;
        let area = Rect::from_center_size(c, Vec2::splat(BUTTON_R * 2.0));
        let resp = ui.interact(area, Id::unique("big"), Sense::click());
        let hint = hover_text(wa, mcp);
        label_for_access(&resp, Role::Button, &hint);

        // It is round: its corners are water. Presses without a pointer (keyboard,
        // screen reader) always count.
        let inside = resp.interact_pointer_pos().or(resp.hover_pos()).is_none_or(|p| p.distance(c) <= BUTTON_R);
        let on = |b: bool| (b && inside) as u8 as f32;
        let (over, down) = (on(resp.hovered()), on(resp.is_pointer_button_down_on()));
        if self.animate {
            self.moving |= self.hover.step(over, self.dt, BOUNCY);
            self.moving |= self.press.step(down, self.dt, BOUNCY);
        } else {
            (self.hover, self.press) = (Spring::at(over), Spring::at(down));
        }
        let (hover, press, pop) = (self.hover.v, self.press.v, self.intro.v.max(0.0));
        let light = self.light;
        let col = self.tint();
        let time = self.drift;
        let ring_r = ring_r * (0.86 + 0.14 * pop);
        let p = ui.painter().clone();

        let breathe = match light {
            Light::Green => 0.8 + 0.2 * (time * 1.7).sin(),
            Light::Amber => 0.9,
            Light::Red => 0.6,
        } + 0.3 * hover;
        // A light behind the ring, strongest at its edge.
        let halo = |r: f32, a: f32| (r, col.gamma_multiply((a * breathe).clamp(0.0, 1.0)));
        rings(&p, c, &[halo(ring_r - 6.0, 0.40), halo(ring_r + 6.0, 0.16), halo(ring_r + 14.0, 0.05), halo(ring_r + 28.0, 0.0)]);

        // Rings spreading out after a click and when it connects.
        for age in self.ripples.iter().filter(|a| **a > 0.0) {
            let f = age / 1.1;
            let grow = 1.0 - (1.0 - f).powi(3);
            let fade = (1.0 - f).powi(2);
            p.circle_stroke(c, ring_r + grow * 58.0, Stroke::new(3.0 * fade + 0.5, col.gamma_multiply(0.7 * fade)));
        }

        // Button face, then track and ring.
        let scale = pop * (1.0 + 0.02 * hover - 0.08 * press);
        let face = Color32::from_rgb(0x1B, 0x33, 0x35);
        disc(&p, c, ring_r, face, Color32::from_rgb(0x0B, 0x1A, 0x1C));
        p.circle_stroke(c, ring_r, Stroke::new(9.0, Color32::from_black_alpha(90)));
        p.circle_stroke(c, ring_r, Stroke::new(4.5, col.gamma_multiply(if light == Light::Amber { 0.35 } else { 1.0 })));

        // Connecting: a comet running round the ring, stretching as it goes.
        if light == Light::Amber {
            let head = time * 4.2;
            let len = 1.7 + 0.9 * (time * 2.3).sin();
            let n = 48;
            let on_ring = |a: f32| c + vec2(a.cos(), a.sin()) * ring_r;
            for i in 0..n {
                let f = i as f32 / n as f32;
                let (a, b) = (head - len * (1.0 - f), head - len * (1.0 - f - 1.0 / n as f32));
                p.line_segment([on_ring(a), on_ring(b)], Stroke::new(4.5, col.gamma_multiply(f)));
            }
            p.circle_filled(on_ring(head), 3.8, Color32::from_rgb(0xFF, 0xE9, 0xB8));
        }

        // The logo, with a soft shadow that grows as it lifts.
        let size = 128.0 * scale;
        let lift = 1.5 * hover - 1.5 * press;
        // Its tail sticks out at the bottom left; a nudge the other way evens it out.
        let mid = c + vec2(0.025, -0.022) * size;
        for (i, spread) in [12.0f32, 7.0, 3.0].into_iter().enumerate() {
            let r = Rect::from_center_size(mid + vec2(0.0, 5.0 + lift), Vec2::splat((size + spread).max(0.0)));
            p.image(self.icon.id(), r, FULL_UV, Color32::from_black_alpha(24 + 12 * i as u8));
        }
        p.image(self.icon.id(), Rect::from_center_size(mid - vec2(0.0, lift), Vec2::splat(size)), FULL_UV, Color32::WHITE);

        if inside
            && let Some((_, command)) = toggle(wa, mcp)
            && resp.on_hover_text(hint).on_hover_cursor(CursorIcon::PointingHand).clicked()
        {
            self.ripples.push(0.0);
            self.moving = true;
            self.shared.send(command);
        }
    }

    fn qr_page(&mut self, ui: &mut egui::Ui, body: Rect) {
        let Some(code) = self.shared.qr.lock().unwrap().clone() else { return };
        let size = 296.0;
        let rect = Rect::from_center_size(body.center() - vec2(0.0, 28.0), Vec2::splat(size));
        let p = ui.painter().clone();
        glow(&p, rect.center(), 230.0, GREEN.gamma_multiply(0.22));
        p.rect_filled(rect, CornerRadius::same(20), Color32::WHITE);

        // The code assembles from the middle outwards.
        let age = if self.animate { self.page_at.elapsed().as_secs_f32() } else { 9.0 };
        self.moving |= age < 0.9;
        if let Ok(qr) = qrcode::QrCode::with_error_correction_level(code.as_bytes(), qrcode::EcLevel::M) {
            let n = qr.width();
            let inner = rect.shrink(16.0);
            let cell = inner.width() / n as f32;
            let mut mesh = Mesh::default();
            for (i, _) in qr.to_colors().iter().enumerate().filter(|(_, c)| **c == qrcode::Color::Dark) {
                let min = inner.min + vec2((i % n) as f32, (i / n) as f32) * cell;
                let r = Rect::from_min_size(min, Vec2::splat(cell));
                let far = (r.center() - rect.center()).length() / (inner.width() * 0.71);
                let t = ((age - far * 0.5) / 0.3).clamp(0.0, 1.0);
                if t > 0.0 {
                    let grow = if t < 1.0 { r.scale_from_center(t) } else { r.expand(0.15) };
                    mesh.add_colored_rect(grow, Color32::from_rgb(0x0B, 0x1F, 0x1D));
                }
            }
            p.add(Shape::mesh(mesh));
        }
        p.circle_filled(rect.center(), 24.0, Color32::WHITE);
        let badge = Rect::from_center_size(rect.center(), Vec2::splat(42.0 * self.page_in.v.max(0.0)));
        p.image(self.icon.id(), badge, FULL_UV, Color32::WHITE);
        ui.interact(rect, Id::unique("qr"), Sense::hover())
            .on_hover_text("WhatsApp on your phone → Settings → Linked devices → Link a device");

        let c = pos2(rect.center().x, rect.bottom() + 36.0);
        let id = Id::unique("cancel-qr");
        let cancel = ui.interact(Rect::from_center_size(c, Vec2::splat(44.0)), id, Sense::click());
        label_for_access(&cancel, Role::Button, "Cancel");
        let h = ui.ctx().animate_bool_with_time(id.with("h"), cancel.hovered(), 0.15);
        p.circle_filled(c, 20.0 + 1.5 * h, Color32::from_white_alpha(18 + (22.0 * h) as u8));
        icon_at(&p, c, glyph::CLOSE, 12.0, TEXT, h * TAU / 4.0);
        if cancel.on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Cancel").clicked() {
            self.shared.send(Command::Logout);
        }
    }

    /// "Who can your AI message?": after the first scan, and from the settings.
    fn number_page(&mut self, ui: &mut egui::Ui, body: Rect) {
        let current = self.shared.recipient();
        let p = ui.painter().clone();
        let x = body.center().x;
        let mut y = body.top() + 58.0;

        let pop = self.page_in.v.max(0.0);
        glow(&p, pos2(x, y), 80.0, GREEN.gamma_multiply(0.35));
        disc(&p, pos2(x, y), 32.0 * pop, GREEN, TEAL);
        icon_at(&p, pos2(x, y), glyph::LOCK, 26.0 * pop.max(0.05), Color32::WHITE, 0.0);

        y += 54.0;
        p.text(pos2(x, y), Align2::CENTER_CENTER, "Who can your AI message?", bold(18.0), TEXT);
        let sub = match &current {
            Some(d) => format!("Now locked to {}.\nType a new number to switch.", phone::pretty(d)),
            None => "It can send to this one number only.\nYou can switch it later in settings.".into(),
        };
        let galley = p.layout_job(centered(&sub, 13.0, MUTED, body.width() - 40.0));
        p.galley(pos2(x, y + 18.0), galley.clone(), MUTED);
        y += 18.0 + galley.size().y + 18.0;

        // The field.
        let left = body.left() + 28.0 + self.shake.v;
        let field = Rect::from_min_size(pos2(left, y), vec2(body.width() - 56.0, 46.0));
        let id = Id::unique("number-field");
        let focus = ui.ctx().animate_bool_with_time(id.with("f"), ui.memory(|m| m.has_focus(id)), 0.18);
        p.rect_filled(field, CornerRadius::same(12), Color32::from_black_alpha(90));
        let line = Color32::from_white_alpha(30).lerp_to_gamma(GREEN, focus);
        p.rect_stroke(field, CornerRadius::same(12), Stroke::new(1.0 + focus, line), StrokeKind::Inside);
        let edit = egui::TextEdit::singleline(&mut self.number_input)
            .id(id)
            .font(FontId::proportional(18.0))
            .hint_text(egui::RichText::new("+44 7700 900123").color(Color32::from_white_alpha(70)))
            .align(egui::Align2::CENTER_CENTER)
            .char_limit(24)
            .frame(egui::Frame::NONE);
        let edit = ui.put(field.shrink2(vec2(12.0, 2.0)), edit);
        if self.page_at.elapsed() < Duration::from_millis(150) {
            edit.request_focus();
        }
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

        // Exactly what will be locked, before it is.
        let home = phone::home_code();
        let parsed = phone::normalize(&self.number_input, home.as_deref());
        let (note, col) = match &parsed {
            Ok(d) => (format!("Will be locked to {}", phone::pretty(d)), GREEN),
            Err(_) if self.number_input.trim().is_empty() => (String::new(), MUTED),
            Err(e) => (e.to_string(), AMBER),
        };
        p.text(pos2(x, field.bottom() + 17.0), Align2::CENTER_CENTER, note, FontId::proportional(12.5), col);

        // The button.
        let btn = Rect::from_min_size(pos2(body.left() + 28.0, field.bottom() + 36.0), vec2(body.width() - 56.0, 44.0));
        let resp = pill(ui, btn, "Lock this number", parsed.is_ok());
        if resp.clicked() || enter {
            match parsed {
                Ok(d) => match self.shared.set_recipient(Some(d.clone())) {
                    Ok(()) => {
                        self.editing_number = false;
                        self.flash(format!("Locked to {}", phone::pretty(&d)));
                    }
                    Err(e) => self.flash(format!("Couldn't save: {e}")),
                },
                Err(_) => {
                    if self.animate {
                        self.shake.vel = 420.0;
                        self.moving = true;
                    }
                    edit.request_focus();
                }
            }
        }

        // Right after linking a number has to be chosen; only a switch can be cancelled.
        let cancel = Rect::from_center_size(pos2(x, btn.bottom() + 24.0), vec2(110.0, 28.0));
        if self.editing_number && text_button(ui, cancel, "Cancel", "Cancel", MUTED).clicked() {
            self.editing_number = false;
        }
    }

    fn settings_page(&mut self, ui: &mut egui::Ui, body: Rect, wa: &WaStatus, mcp: &McpStatus) {
        let inner = body.shrink2(vec2(PAD, 0.0));
        ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            egui::ScrollArea::vertical()
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    ui.add_space(12.0);
                    self.settings_rows(ui, wa, mcp);
                    ui.add_space(12.0);
                });
        });
    }

    fn settings_rows(&mut self, ui: &mut egui::Ui, wa: &WaStatus, mcp: &McpStatus) {
        let (title, sub) = status_text(wa, mcp, &self.shared);
        let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
        let p = ui.painter();
        let dot = pos2(head.left() + 10.0, head.top() + 13.0);
        glow(p, dot, 16.0, self.tint().gamma_multiply(0.6));
        p.circle_filled(dot, 5.0, self.tint());
        p.text(pos2(head.left() + 26.0, dot.y), Align2::LEFT_CENTER, title, bold(17.0), TEXT);
        elided(p, pos2(head.left() + 26.0, dot.y + 20.0), &sub, 12.0, MUTED, head.width() - 28.0);

        ui.add_space(6.0);
        let number = match self.shared.recipient() {
            Some(d) => phone::pretty(&d),
            None => "No number yet. Sending is off".into(),
        };
        if self.group(ui, 0, &[(glyph::LOCK, "Your AI can message", &number, End::Icon(glyph::CHEVRON))]) == Some(0) {
            self.editing_number = true;
        }

        let url = self.mcp_url();
        let rows = [
            (glyph::LINK, "MCP address", url.as_str(), End::Icon(glyph::COPY)),
            (glyph::CODE, "Add to your AI agent", "Copy the MCP setup", End::Icon(glyph::COPY)),
        ];
        match self.group(ui, 1, &rows) {
            Some(0) => {
                ui.ctx().copy_text(url);
                self.flash("Address copied");
            }
            Some(_) => {
                // The form most agents read from their MCP settings file.
                let setup = serde_json::json!({ "mcpServers": { "whatsapp": { "type": "http", "url": url } } });
                ui.ctx().copy_text(format!("{setup:#}"));
                self.flash("Copied. Paste it in your agent's MCP settings");
            }
            None => {}
        }

        let info = self.shared.update_info.lock().unwrap().clone();
        let info = if info.is_empty() { "Checks every week".to_string() } else { info };
        let version = format!("v{} · {info}", env!("CARGO_PKG_VERSION"));
        let rows = [
            (glyph::POWER, "Start with Windows", "Opens in the tray", End::Switch(self.autostart)),
            (glyph::REFRESH, "Updates", version.as_str(), End::Icon(glyph::REFRESH)),
        ];
        match self.group(ui, 2, &rows) {
            Some(0) => self.set_autostart(!self.autostart),
            Some(_) => crate::updater::check_now(self.shared.clone()),
            None => {}
        }

        ui.add_space(2.0);
        let (foot, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
        let armed = self.unlink_armed.is_some_and(|at| at.elapsed() < Duration::from_secs(4));
        if crate::wa::is_linked() {
            let r = Rect::from_min_size(foot.min, vec2(150.0, 32.0));
            let text = if armed { "Click again to unlink" } else { "Unlink phone" };
            if text_button(ui, r, text, text, RED).clicked() {
                if armed {
                    // A newly linked phone gets asked for its own number.
                    self.shared.forget_recipient();
                    self.settings_open = false;
                    self.shared.send(Command::Logout);
                } else {
                    self.unlink_armed = Some(Instant::now());
                }
            }
        }
        let r = Rect::from_min_max(pos2(foot.right() - 70.0, foot.top()), foot.max);
        if text_button(ui, r, "Quit", "Quit and stop the server", TEXT).clicked() {
            self.quit(ui.ctx());
        }
    }

    /// A rounded card of rows. Returns the row that was clicked. Cards arrive
    /// one after another when the page opens.
    fn group(&mut self, ui: &mut egui::Ui, order: u32, rows: &[(&str, &str, &str, End)]) -> Option<usize> {
        const ROW: f32 = 50.0;
        let age = if self.animate { self.page_at.elapsed().as_secs_f32() } else { 9.0 };
        let t = ((age - 0.05 * order as f32) / 0.28).clamp(0.0, 1.0);
        self.moving |= t < 1.0;
        let t = 1.0 - (1.0 - t).powi(3);

        let size = vec2(ui.available_width(), ROW * rows.len() as f32);
        let (card, _) = ui.allocate_exact_size(size, Sense::hover());
        ui.add_space(10.0);
        let card = card.translate(vec2(0.0, (1.0 - t) * 16.0));
        let mut p = ui.painter().clone();
        p.multiply_opacity(t);
        let round = CornerRadius::same(14);
        p.rect_filled(card, round, Color32::from_white_alpha(13));

        let mut clicked = None;
        for (i, (icon, title, sub, end)) in rows.iter().enumerate() {
            let r = Rect::from_min_size(card.min + vec2(0.0, ROW * i as f32), vec2(card.width(), ROW));
            let id = Id::unique(("row", *title));
            let resp = ui.interact(r, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            match end {
                End::Switch(on) => {
                    let on = *on;
                    resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, on, *title));
                }
                End::Icon(_) => label_for_access(&resp, Role::Button, title),
            }
            let h = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.14);
            let press = resp.is_pointer_button_down_on();
            let corners = CornerRadius {
                nw: if i == 0 { round.nw } else { 0 },
                ne: if i == 0 { round.ne } else { 0 },
                sw: if i + 1 == rows.len() { round.sw } else { 0 },
                se: if i + 1 == rows.len() { round.se } else { 0 },
            };
            let shade = (16.0 * h) as u8 + if press { 8 } else { 0 };
            p.rect_filled(r, corners, Color32::from_white_alpha(shade));
            if i > 0 {
                p.hline(r.left() + 50.0..=r.right(), r.top(), Stroke::new(1.0, Color32::from_white_alpha(14)));
            }

            let c = pos2(r.left() + 26.0, r.center().y);
            let tile = Rect::from_center_size(c, Vec2::splat(28.0 + 1.5 * h));
            p.rect_filled(tile, CornerRadius::same(8), GREEN.gamma_multiply(0.22));
            icon_at(&p, c, icon, 14.0, Color32::from_rgb(0x6B, 0xEE, 0x9C), 0.0);
            let x = r.left() + 50.0;
            p.text(pos2(x, r.center().y - 8.5), Align2::LEFT_CENTER, *title, bold(13.5), TEXT);
            elided(&p, pos2(x, r.center().y + 9.5), sub, 12.0, MUTED, r.width() - 50.0 - 54.0);

            let e = pos2(r.right() - 22.0, r.center().y);
            match end {
                End::Icon(g) => icon_at(&p, e + vec2(2.0 * h, 0.0), g, 13.0, MUTED.lerp_to_gamma(TEXT, h), 0.0),
                End::Switch(on) => {
                    let s = ui.ctx().animate_bool_with_time(id.with("s"), *on, 0.18);
                    let track = Rect::from_center_size(e - vec2(6.0, 0.0), vec2(38.0, 22.0));
                    p.rect_filled(track, CornerRadius::same(11), Color32::from_white_alpha(45).lerp_to_gamma(GREEN, s));
                    // The knob stretches while it travels.
                    let stretch = 1.0 - (s * 2.0 - 1.0).powi(2);
                    let k = pos2(egui::lerp(track.left() + 11.0..=track.right() - 11.0, s), track.center().y);
                    let knob = Rect::from_center_size(k, vec2(16.0 + 5.0 * stretch, 16.0));
                    p.rect_filled(knob, CornerRadius::same(8), Color32::WHITE);
                }
            }
            if resp.clicked() {
                clicked = Some(i);
            }
        }
        clicked
    }
}

// ---------- drawing helpers ----------

const FULL_UV: Rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));

fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

/// Names a hand-drawn control for screen readers.
fn label_for_access(resp: &Response, kind: Role, name: &str) {
    resp.widget_info(|| WidgetInfo::labeled(kind, true, name));
}

fn icon_at(p: &Painter, c: Pos2, glyph: &str, size: f32, col: Color32, turn: f32) {
    let galley = p.layout_no_wrap(glyph.to_string(), FontId::new(size, FontFamily::Name(ICONS.into())), col);
    let pos = c - galley.size() / 2.0;
    p.add(egui::epaint::TextShape::new(pos, galley, col).with_angle_and_anchor(turn, Align2::CENTER_CENTER));
}

/// One line of text, cut with "…" when it doesn't fit.
fn elided(p: &Painter, left_center: Pos2, text: &str, size: f32, col: Color32, width: f32) {
    let mut job = egui::text::LayoutJob::simple(text.into(), FontId::proportional(size), col, width);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    let galley = p.layout_job(job);
    p.galley(left_center - vec2(0.0, galley.size().y / 2.0), galley, col);
}

fn centered(text: &str, size: f32, col: Color32, width: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::simple(text.into(), FontId::proportional(size), col, width);
    job.halign = egui::Align::Center;
    job
}

fn text_button(ui: &egui::Ui, r: Rect, text: &str, name: &str, col: Color32) -> Response {
    let id = Id::unique(("text-button", r.left() as i32, r.width() as i32));
    let resp = ui.interact(r, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    label_for_access(&resp, Role::Button, name);
    let h = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.14);
    ui.painter().rect_filled(r, CornerRadius::same(10), Color32::from_white_alpha((20.0 * h) as u8));
    ui.painter().text(r.center(), Align2::CENTER_CENTER, text, bold(13.0), col.gamma_multiply(0.8 + 0.2 * h));
    resp
}

/// The filled main button, in the brand gradient.
fn pill(ui: &egui::Ui, r: Rect, text: &str, enabled: bool) -> Response {
    let id = Id::unique(("pill", text));
    let resp = ui.interact(r, id, Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, text));
    let resp = if enabled { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp };
    let on = ui.ctx().animate_bool_with_time(id.with("e"), enabled, 0.2);
    let h = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered() && enabled, 0.14);
    let d = ui.ctx().animate_bool_with_time(id.with("d"), resp.is_pointer_button_down_on() && enabled, 0.07);
    let r = r.expand2(vec2(2.0, 1.0) * (h - 2.0 * d));
    let p = ui.painter();
    let round = CornerRadius::same(12);
    let glow = egui::epaint::Shadow { offset: [0, 4], blur: 18, spread: 0, color: GREEN.gamma_multiply(0.30 * on * (0.6 + 0.4 * h)) };
    p.add(glow.as_shape(r, round));
    let fill = Color32::from_white_alpha(22).lerp_to_gamma(BRAND_TO.lerp_to_gamma(GREEN, 0.35 * h), on);
    p.rect_filled(r, round, fill);
    p.text(r.center(), Align2::CENTER_CENTER, text, bold(14.5), Color32::WHITE.gamma_multiply(0.45 + 0.55 * on));
    resp
}

/// A rectangle shaded between its corners.
fn gradient(m: &mut Mesh, r: Rect, lt: Color32, rt: Color32, lb: Color32, rb: Color32) {
    let i = m.vertices.len() as u32;
    m.colored_vertex(r.left_top(), lt);
    m.colored_vertex(r.right_top(), rt);
    m.colored_vertex(r.left_bottom(), lb);
    m.colored_vertex(r.right_bottom(), rb);
    m.add_triangle(i, i + 1, i + 2);
    m.add_triangle(i + 1, i + 3, i + 2);
}

/// Concentric rings of colour, from the centre out.
fn rings(p: &Painter, c: Pos2, stops: &[(f32, Color32)]) {
    const N: u32 = 72;
    let mut m = Mesh::default();
    for (r, col) in stops {
        for i in 0..N {
            let a = i as f32 / N as f32 * TAU;
            m.colored_vertex(c + vec2(a.cos(), a.sin()) * *r, *col);
        }
    }
    for s in 0..stops.len() as u32 - 1 {
        for i in 0..N {
            let (a, b) = (s * N + i, s * N + (i + 1) % N);
            m.add_triangle(a, b, a + N);
            m.add_triangle(b, b + N, a + N);
        }
    }
    p.add(Shape::mesh(m));
}

/// A soft light that fades to nothing at `r`.
fn glow(p: &Painter, c: Pos2, r: f32, col: Color32) {
    let stops: Vec<_> = (0..=8)
        .map(|i| {
            let f = i as f32 / 8.0;
            (r * f, col.gamma_multiply((1.0 - f * f).powi(2)))
        })
        .collect();
    rings(p, c, &stops);
}

/// A disc shaded from `inner` to `outer`.
fn disc(p: &Painter, c: Pos2, r: f32, inner: Color32, outer: Color32) {
    if r > 0.5 {
        rings(p, c, &[(0.0, inner), (r - 0.5, outer), (r + 0.5, Color32::TRANSPARENT)]);
    }
}

// ---------- words ----------

/// What the big button (and the tray's on/off item) does right now.
fn toggle(wa: &WaStatus, mcp: &McpStatus) -> Option<(&'static str, Command)> {
    if let McpStatus::Failed(_) = mcp {
        return None;
    }
    match wa {
        WaStatus::NotLinked => Some(("Link phone…", Command::Start)),
        WaStatus::Paused | WaStatus::Error(_) => Some(("Turn on", Command::Start)),
        WaStatus::Connected => Some(("Turn off", Command::Pause)),
        WaStatus::Starting | WaStatus::Connecting => Some(("Stop connecting", Command::Pause)),
        WaStatus::WaitingForScan => None,
    }
}

fn hover_text(wa: &WaStatus, mcp: &McpStatus) -> String {
    if let McpStatus::Failed(e) = mcp {
        return e.clone();
    }
    match wa {
        WaStatus::NotLinked => "Click to link your phone".into(),
        WaStatus::Paused => "Off. Click to connect".into(),
        WaStatus::Starting | WaStatus::Connecting => "Connecting… click to stop".into(),
        WaStatus::WaitingForScan => "Scan the QR code".into(),
        WaStatus::Connected => "On. Click to turn off".into(),
        WaStatus::Error(e) => e.to_string(),
    }
}

fn status_text(wa: &WaStatus, mcp: &McpStatus, shared: &Shared) -> (String, String) {
    if let McpStatus::Failed(e) = mcp {
        return ("MCP server stopped".into(), e.clone());
    }
    match wa {
        WaStatus::NotLinked => ("Not linked".into(), "Go back and click the icon".into()),
        WaStatus::Paused => ("Off".into(), "Linked, but switched off".into()),
        WaStatus::Starting => ("Starting…".into(), "Opening a secure connection".into()),
        WaStatus::WaitingForScan => ("Waiting for scan".into(), "Scan the QR code with your phone".into()),
        WaStatus::Connecting => ("Connecting…".into(), "Linked. Reaching WhatsApp".into()),
        WaStatus::Connected => {
            let me = shared.me.lock().unwrap().clone().unwrap_or_default();
            let number = me.split('@').next().unwrap_or("").to_string();
            let sub = if number.is_empty() {
                "Your AI can use your WhatsApp".to_string()
            } else {
                format!("Linked to {}", phone::pretty(&number))
            };
            ("Connected".into(), sub)
        }
        WaStatus::Error(e) => ("Needs attention".into(), e.to_string()),
    }
}

/// Window and taskbar icon.
pub fn window_icon() -> egui::IconData {
    egui::IconData {
        rgba: crate::icon::LOGO_64.to_vec(),
        width: 64,
        height: 64,
    }
}
