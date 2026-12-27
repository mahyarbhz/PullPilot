use std::path::PathBuf;

/// `PULLPILOT_HOME` overrides both config and data directories (used by tests).
fn home_override() -> Option<PathBuf> {
    std::env::var_os("PULLPILOT_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn env_dir(key: &str) -> PathBuf {
    std::env::var_os(key)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// `%APPDATA%\PullPilot` (config.json lives here).
pub fn config_dir() -> PathBuf {
    match home_override() {
        Some(h) => h.join("config"),
        None => env_dir("APPDATA").join("PullPilot"),
    }
}

/// `%LOCALAPPDATA%\PullPilot` (generated run scripts and the log live here).
pub fn data_dir() -> PathBuf {
    match home_override() {
        Some(h) => h.join("data"),
        None => env_dir("LOCALAPPDATA").join("PullPilot"),
    }
}

pub fn runs_dir() -> PathBuf {
    data_dir().join("runs")
}

pub fn log_path() -> PathBuf {
    data_dir().join("pullpilot.log")
}
