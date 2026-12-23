// Release builds are a windowed app (no console window).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// whatsapp-rust instruments large async fns; deep futures need this.
#![recursion_limit = "512"]

mod autostart;
mod config;
mod gui;
mod icon;
mod inbox;
mod mcp;
mod media;
mod motion;
mod native;
mod phone;
mod store;
mod tray;
mod updater;
mod wa;
mod water;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui;
use tracing::{error, info};

use crate::config::Config;
use crate::store::Store;
use crate::wa::{Command, McpStatus, Shared};

fn init_logging() {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(config::log_path());
    let builder = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_ansi(false);
    match file {
        Ok(f) => builder.with_writer(std::sync::Mutex::new(f)).init(),
        Err(_) => builder.init(),
    }
}

/// Shows the window until it is closed to the tray or the app quits.
fn open_window(shared: &Arc<Shared>, port: u16, kept: &Rc<RefCell<gui::Kept>>, minimized: bool) -> eframe::Result {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(config::APP_NAME)
        .with_inner_size(gui::SIZE)
        .with_resizable(false)
        .with_maximize_button(false)
        // The window draws its own title bar.
        .with_decorations(false)
        .with_icon(gui::window_icon());
    let at = kept.borrow().at;
    if let Some(at) = at {
        viewport = viewport.with_position(at);
    }
    // Without a tray icon the taskbar is the only place to start hidden.
    let to_taskbar = minimized && kept.borrow().tray.is_none();
    let options = eframe::NativeOptions { viewport, centered: at.is_none(), ..Default::default() };
    let (shared, kept) = (shared.clone(), kept.clone());
    eframe::run_native(
        config::APP_NAME,
        options,
        Box::new(move |cc| {
            if to_taskbar {
                cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
            Ok(Box::new(gui::App::new(cc, shared, port, kept)))
        }),
    )
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let minimized = args.iter().any(|a| a == "--minimized");
    let after_update = args.iter().any(|a| a == "--after-update");

    init_logging();
    info!("starting v{}", env!("CARGO_PKG_VERSION"));

    let cfg = Config::load();
    let port = cfg.port;

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime");

    let store = match Store::open() {
        Ok(s) => Arc::new(s),
        Err(e) => {
            error!("cannot open message store: {e}");
            return;
        }
    };
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let shared = Arc::new(Shared::new(store, tx));

    // Bind the MCP port first. It doubles as a single-instance lock: a second
    // copy must not open the same WhatsApp session.
    let listener = rt.block_on(async {
        let tries = if after_update { 30 } else { 1 };
        let mut last = None;
        for _ in 0..tries {
            match mcp::bind(port).await {
                Ok(l) => return Ok(l),
                Err(e) => last = Some(e),
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        Err(last.expect("at least one try"))
    });

    match listener {
        Ok(listener) => {
            info!("MCP listening on 127.0.0.1:{port}/mcp");
            *shared.mcp.lock().unwrap() = McpStatus::Listening(port);
            rt.spawn(mcp::serve(shared.clone(), listener));
            rt.spawn(wa::supervisor(shared.clone(), rx));
            updater::spawn_weekly(shared.clone());
            autostart::follow_this_exe();
        }
        Err(e) => {
            // Already running: open that window instead of a second one.
            if tray::open_running_copy(port) {
                info!("already running; asked it to open");
                return;
            }
            error!("port {port} unavailable: {e}");
            *shared.mcp.lock().unwrap() = McpStatus::Failed(format!(
                "Port {port} is used by another program. Close it, then start this app again."
            ));
        }
    }

    let is_main_copy = matches!(*shared.mcp.lock().unwrap(), McpStatus::Listening(_));

    native::use_real_pixels();
    if is_main_copy {
        tray::listen_for_second_launch(port);
    }
    let kept = Rc::new(RefCell::new(gui::Kept {
        tray: tray::Tray::new().inspect_err(|e| tracing::warn!("no tray icon: {e}")).ok(),
        autostart: autostart::is_enabled(),
        ..Default::default()
    }));

    // Either the window is open or the app waits in the tray, without one.
    let mut in_tray = minimized && kept.borrow().tray.is_some();
    loop {
        if in_tray {
            gui::wait_in_tray(&shared, &mut kept.borrow_mut());
        } else if let Err(e) = open_window(&shared, port, &kept, minimized) {
            error!("window error: {e}");
        }
        in_tray = !in_tray;
        let kept = kept.borrow();
        if kept.quitting || (in_tray && kept.tray.is_none()) {
            break;
        }
    }

    // Window closed via Quit: stop WhatsApp cleanly so keys are flushed.
    let (done_tx, done_rx) = tokio::sync::oneshot::channel();
    shared.send(Command::Shutdown(done_tx));
    rt.block_on(async {
        let _ = tokio::time::timeout(Duration::from_secs(8), done_rx).await;
    });
    info!("stopped");
}
