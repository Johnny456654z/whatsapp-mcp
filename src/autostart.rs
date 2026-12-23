//! "Start with Windows": a Run entry under HKCU pointing at this exe, where
//! it lives (the app is a single standalone exe, like a portable app).

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "WhatsAppMCP";

#[cfg(windows)]
fn run_value() -> Option<String> {
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN_KEY)
        .and_then(|k| k.get_value::<String, _>(VALUE))
        .ok()
}

#[cfg(windows)]
fn command_for_this_exe() -> anyhow::Result<String> {
    Ok(format!("\"{}\" --minimized", std::env::current_exe()?.display()))
}

#[cfg(windows)]
pub fn is_enabled() -> bool {
    run_value().is_some()
}

#[cfg(windows)]
pub fn set_enabled(enabled: bool) -> anyhow::Result<()> {
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};
    let (run, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN_KEY)?;
    if enabled {
        run.set_value(VALUE, &command_for_this_exe()?)?;
    } else {
        let _ = run.delete_value(VALUE);
    }
    Ok(())
}

/// If Start with Windows is on but points at another copy of the app (an
/// older one, or the old %LOCALAPPDATA%\Programs install), point it here.
/// Skipped for test copies that run with their own data folder.
#[cfg(windows)]
pub fn follow_this_exe() {
    if std::env::var_os("WHATSAPP_MCP_DATA_DIR").is_some() {
        return;
    }
    if let (Some(current), Ok(wanted)) = (run_value(), command_for_this_exe())
        && !current.eq_ignore_ascii_case(&wanted) {
            if let Err(e) = set_enabled(true) {
                tracing::warn!("could not update Start with Windows: {e}");
            } else {
                tracing::info!("Start with Windows now runs {wanted} (was {current})");
            }
        }
}

#[cfg(not(windows))]
pub fn is_enabled() -> bool {
    false
}

#[cfg(not(windows))]
pub fn set_enabled(_enabled: bool) -> anyhow::Result<()> {
    anyhow::bail!("Start with Windows is only available on Windows")
}

#[cfg(not(windows))]
pub fn follow_this_exe() {}
