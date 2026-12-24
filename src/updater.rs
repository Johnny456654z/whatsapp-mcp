//! Weekly self-update from GitHub Releases.
//!
//! self_update uses blocking HTTP, so this runs on plain OS threads, never
//! on the tokio runtime.

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use tracing::{info, warn};

use crate::config::{self, Config};
use crate::wa::{Command, Shared};

const CHECK_EVERY: chrono::Duration = chrono::Duration::days(7);
/// How often the background thread wakes to see whether a check is due.
const WAKE_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// Keep these short: the settings row shows the version in front of them and
/// has room for about 35 letters in all.
fn set_info(shared: &Shared, text: impl Into<String>) {
    *shared.update_info.lock().unwrap() = text.into();
    shared.repaint();
}

fn show_next_check(shared: &Shared, last: chrono::DateTime<Utc>) {
    let next = (last + CHECK_EVERY).with_timezone(&chrono::Local);
    set_info(shared, format!("Next check {}", next.format("%-d %b")));
}

/// Background thread: checks on start-up if the last check is a week old,
/// then re-checks every few hours whether another week has passed.
pub fn spawn_weekly(shared: Arc<Shared>) {
    std::thread::spawn(move || {
        if let Some(t) = Config::load().last_update_check.filter(|t| Utc::now() - *t < CHECK_EVERY) {
            show_next_check(&shared, t);
        }
        // Let the app settle (and WhatsApp connect) first.
        std::thread::sleep(Duration::from_secs(30));
        loop {
            let cfg = Config::load();
            let due = cfg
                .last_update_check
                .is_none_or(|t| Utc::now() - t >= CHECK_EVERY);
            if !config::updates_configured() {
                set_info(&shared, "Not set up yet");
            } else if due {
                run_check(&shared);
            } else if let Some(t) = cfg.last_update_check {
                show_next_check(&shared, t);
            }
            std::thread::sleep(WAKE_EVERY);
        }
    });
}

/// "Check now" button.
pub fn check_now(shared: Arc<Shared>) {
    std::thread::spawn(move || {
        if !config::updates_configured() {
            set_info(&shared, "Not set up yet");
            return;
        }
        run_check(&shared);
    });
}

fn run_check(shared: &Arc<Shared>) {
    set_info(shared, "Checking…");
    let result = self_update::backends::github::Update::configure()
        .repo_owner(config::UPDATE_REPO_OWNER)
        .repo_name(config::UPDATE_REPO_NAME)
        .bin_name("whatsapp-mcp")
        .current_version(env!("CARGO_PKG_VERSION"))
        .no_confirm(true)
        .show_download_progress(false)
        .show_output(false)
        .build()
        .and_then(|u| u.update());

    let mut cfg = Config::load();
    match result {
        Ok(status) => {
            cfg.last_update_check = Some(Utc::now());
            if let Err(e) = cfg.save() {
                warn!("config not saved: {e}");
            }
            let v = status.version().trim_start_matches('v').to_string();
            if status.is_updated() {
                info!("updated to {v}");
                set_info(shared, format!("Updated to v{v}"));
                restart(shared);
            } else {
                info!("no update: latest is {v}");
                set_info(shared, "Up to date");
            }
        }
        Err(e) => {
            // Leave last_update_check alone so the next wake retries.
            warn!("update check failed: {e}");
            set_info(shared, "Couldn't check, try again");
        }
    }
}

/// Stop WhatsApp cleanly (flushing keys), start the new exe, exit.
fn restart(shared: &Shared) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    shared.send(Command::Shutdown(tx));
    let _ = std::thread::spawn(move || rx.blocking_recv()).join();
    crate::tray::remove_before_exit();
    if let Ok(exe) = std::env::current_exe() {
        let mut cmd = std::process::Command::new(exe);
        cmd.arg("--after-update");
        if crate::tray::window_hidden() {
            cmd.arg("--minimized");
        }
        let _ = cmd.spawn();
    }
    std::process::exit(0);
}
