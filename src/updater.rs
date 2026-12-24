//! Daily self-update from GitHub Releases.
//!
//! self_update uses blocking HTTP, so this runs on plain OS threads, never
//! on the tokio runtime.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::{DateTime, Utc};
use tracing::{info, warn};

use crate::config::{self, Config};
use crate::wa::{Command, Shared};

const CHECK_EVERY: chrono::Duration = chrono::Duration::hours(24);
/// How long to wait after a check that failed, for example without internet.
const RETRY_EVERY: chrono::Duration = chrono::Duration::hours(1);
/// How often the background thread looks at the clock. A sleeping PC stops
/// this wait but not the clock, so it has to be short.
const LOOK_EVERY: Duration = Duration::from_secs(60);

/// True while a check runs, so that a second one can't start next to it.
static CHECKING: AtomicBool = AtomicBool::new(false);

/// Keep these short: the settings row shows the version in front of them and
/// has room for about 35 letters in all.
fn set_info(shared: &Shared, text: impl Into<String>) {
    let text = text.into();
    let old = std::mem::replace(&mut *shared.update_info.lock().unwrap(), text.clone());
    if old != text {
        shared.repaint();
    }
}

/// How long until the next check is due, by the real clock: the time the app
/// was closed or the PC slept counts too. `None` means it is due now.
fn time_left(last: Option<DateTime<Utc>>, now: DateTime<Utc>) -> Option<chrono::Duration> {
    let left = last? + CHECK_EVERY - now;
    // More than a whole wait means the PC's clock was set back.
    (left > chrono::Duration::zero() && left <= CHECK_EVERY).then_some(left)
}

fn next_check(left: chrono::Duration) -> String {
    // Rounded up: with minutes to go it is still "1 hour".
    match (left.num_minutes() + 59) / 60 {
        ..=1 => "Next check in 1 hour".into(),
        hours => format!("Next check in {hours} hours"),
    }
}

/// Background thread: checks for a new version once a day and shows how long
/// it is until the next time.
pub fn spawn_daily(shared: Arc<Shared>) {
    std::thread::spawn(move || {
        if !config::updates_configured() {
            set_info(&shared, "Not set up yet");
            return;
        }
        // Let the app settle (and WhatsApp connect) before the first check.
        let mut not_before = Utc::now() + chrono::Duration::seconds(30);
        loop {
            let now = Utc::now();
            if let Some(left) = time_left(Config::load().last_update_check, now) {
                if !CHECKING.load(Ordering::SeqCst) {
                    set_info(&shared, next_check(left));
                }
            } else if now >= not_before || not_before - now > RETRY_EVERY {
                run_check(&shared);
                not_before = Utc::now() + RETRY_EVERY;
            }
            let wait = (not_before - Utc::now()).to_std().unwrap_or(LOOK_EVERY);
            std::thread::sleep(wait.clamp(Duration::from_secs(1), LOOK_EVERY));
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
    if CHECKING.swap(true, Ordering::SeqCst) {
        return;
    }
    check(shared);
    CHECKING.store(false, Ordering::SeqCst);
}

fn check(shared: &Arc<Shared>) {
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
            // Leave last_update_check alone, so it is tried again.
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

#[cfg(test)]
mod tests {
    use super::{next_check, time_left};
    use chrono::{Duration, Utc};

    #[test]
    fn hours_until_the_next_check() {
        assert_eq!(next_check(Duration::hours(24)), "Next check in 24 hours");
        assert_eq!(next_check(Duration::minutes(61)), "Next check in 2 hours");
        assert_eq!(next_check(Duration::minutes(60)), "Next check in 1 hour");
        assert_eq!(next_check(Duration::minutes(5)), "Next check in 1 hour");
    }

    #[test]
    fn a_check_is_due_after_a_day_on_the_real_clock() {
        let now = Utc::now();
        let ago = |hours| Some(now - Duration::hours(hours));
        assert_eq!(time_left(ago(0), now), Some(Duration::hours(24)));
        assert_eq!(time_left(ago(20), now), Some(Duration::hours(4)));
        assert_eq!(time_left(ago(24), now), None);
        assert_eq!(time_left(ago(500), now), None);
        assert_eq!(time_left(None, now), None);
        // The clock was set back.
        assert_eq!(time_left(ago(-3), now), None);
    }
}
