//! Last-run status per action: a small persisted map updated when an action is
//! launched, reconciled with the `<run-id>.result` file the generated script
//! writes when its commands finish.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::paths;

/// A run still marked "running" with no result file after this long is treated
/// as failed (the terminal was probably closed before the action finished).
pub const STALE_RUNNING_SECS: u64 = 12 * 60 * 60;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RunStatus {
    Running,
    Succeeded,
    Failed,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct RunRecord {
    pub run_id: String,
    pub started_at: u64,
    #[serde(default)]
    pub finished_at: Option<u64>,
    pub status: RunStatus,
    #[serde(default)]
    pub exit_code: Option<i32>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct LastRuns {
    #[serde(default)]
    pub actions: BTreeMap<String, RunRecord>,
}

pub fn status_path() -> PathBuf {
    paths::data_dir().join("last-runs.json")
}

pub fn result_path_for(run_id: &str) -> PathBuf {
    paths::runs_dir().join(format!("{run_id}.result"))
}

/// Parse the script-written result file: `<exit_code> <finished_unix>`.
pub fn parse_result(text: &str) -> Option<(i32, u64)> {
    let mut it = text.split_whitespace();
    let code = it.next()?.parse::<i32>().ok()?;
    let finished = it.next()?.parse::<u64>().ok()?;
    Some((code, finished))
}

fn read_result_at(dir: &Path, run_id: &str) -> Option<(i32, u64)> {
    let text = fs::read_to_string(dir.join(format!("{run_id}.result"))).ok()?;
    parse_result(&text)
}

impl LastRuns {
    /// Check running records against result files in `result_dir`; also mark
    /// stale running records failed. Returns true when anything changed.
    pub fn reconcile(&mut self, result_dir: &Path, now: u64) -> bool {
        let mut changed = false;
        for rec in self.actions.values_mut() {
            if rec.status != RunStatus::Running {
                continue;
            }
            if let Some((code, finished)) = read_result_at(result_dir, &rec.run_id) {
                rec.exit_code = Some(code);
                rec.finished_at = Some(if finished > 0 { finished } else { now });
                rec.status = if code == 0 {
                    RunStatus::Succeeded
                } else {
                    RunStatus::Failed
                };
                changed = true;
            } else if now.saturating_sub(rec.started_at) > STALE_RUNNING_SECS {
                rec.status = RunStatus::Failed;
                rec.finished_at = Some(now);
                rec.exit_code = None;
                changed = true;
            }
        }
        changed
    }
}

fn load_from(path: &Path) -> LastRuns {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_to(path: &Path, data: &LastRuns) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    }
    let json = serde_json::to_string_pretty(data).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json.as_bytes()).map_err(|e| format!("could not write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| format!("could not replace {}: {e}", path.display()))?;
    Ok(())
}

fn mark_running_at(path: &Path, action_id: &str, run_id: &str, started_at: u64) -> Result<(), String> {
    let mut lr = load_from(path);
    lr.actions.insert(
        action_id.to_string(),
        RunRecord {
            run_id: run_id.to_string(),
            started_at,
            finished_at: None,
            status: RunStatus::Running,
            exit_code: None,
        },
    );
    save_to(path, &lr)
}

pub fn mark_running(action_id: &str, run_id: &str, started_at: u64) -> Result<(), String> {
    mark_running_at(&status_path(), action_id, run_id, started_at)
}

fn mark_launch_failed_at(path: &Path, action_id: &str, run_id: &str, started_at: u64) -> Result<(), String> {
    let mut lr = load_from(path);
    lr.actions.insert(
        action_id.to_string(),
        RunRecord {
            run_id: run_id.to_string(),
            started_at,
            finished_at: Some(started_at),
            status: RunStatus::Failed,
            exit_code: None,
        },
    );
    save_to(path, &lr)
}

pub fn mark_launch_failed(action_id: &str, run_id: &str, started_at: u64) -> Result<(), String> {
    mark_launch_failed_at(&status_path(), action_id, run_id, started_at)
}

fn reconcile_and_save_at(path: &Path, result_dir: &Path, now: u64) -> LastRuns {
    let mut lr = load_from(path);
    if lr.reconcile(result_dir, now) {
        let _ = save_to(path, &lr);
    }
    lr
}

/// Load the persisted last-run map, reconcile it with any new result files and
/// save the reconciled state back when something changed.
pub fn load_reconciled(now: u64) -> LastRuns {
    reconcile_and_save_at(&status_path(), &paths::runs_dir(), now)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pp-runs-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parse_result_reads_code_and_timestamp() {
        assert_eq!(parse_result("0 1766930000\n"), Some((0, 1766930000)));
        assert_eq!(parse_result("  7 99"), Some((7, 99)));
        assert_eq!(parse_result("garbage"), None);
        assert_eq!(parse_result(""), None);
    }

    #[test]
    fn reconcile_turns_running_into_succeeded_or_failed_from_result_files() {
        let base = temp_dir("reconcile");
        let dir = base.join("runs");
        fs::create_dir_all(&dir).unwrap();
        let store = base.join("last-runs.json");
        mark_running_at(&store, "a_ok", "run-ok", 1000).unwrap();
        mark_running_at(&store, "a_bad", "run-bad", 1000).unwrap();
        mark_running_at(&store, "a_old", "run-old", 1000).unwrap();
        fs::write(dir.join("run-ok.result"), "0 1005\n").unwrap();
        fs::write(dir.join("run-bad.result"), "3 1006\n").unwrap();

        let lr = reconcile_and_save_at(&store, &dir, 2000);
        let ok = lr.actions.get("a_ok").unwrap();
        assert_eq!(ok.status, RunStatus::Succeeded);
        assert_eq!(ok.exit_code, Some(0));
        assert_eq!(ok.finished_at, Some(1005));
        assert_eq!(ok.started_at, 1000);
        let bad = lr.actions.get("a_bad").unwrap();
        assert_eq!(bad.status, RunStatus::Failed);
        assert_eq!(bad.exit_code, Some(3));
        assert_eq!(bad.finished_at, Some(1006));
        // still running and not stale yet
        assert_eq!(lr.actions.get("a_old").unwrap().status, RunStatus::Running);
        // saved back to disk
        let reloaded = load_from(&store);
        assert_eq!(reloaded, lr);

        // stale running with no result becomes failed
        let lr = reconcile_and_save_at(&store, &dir, 1000 + STALE_RUNNING_SECS + 1);
        let old = lr.actions.get("a_old").unwrap();
        assert_eq!(old.status, RunStatus::Failed);
        assert_eq!(old.exit_code, None);
        assert_eq!(old.finished_at, Some(1000 + STALE_RUNNING_SECS + 1));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn rerun_replaces_the_record_and_ignores_an_old_result() {
        let base = temp_dir("rerun");
        let dir = base.join("runs");
        fs::create_dir_all(&dir).unwrap();
        let store = base.join("last-runs.json");
        mark_running_at(&store, "a1", "run-1", 1000).unwrap();
        mark_running_at(&store, "a1", "run-2", 1050).unwrap();
        // late result of run-1 must not complete run-2
        fs::write(dir.join("run-1.result"), "0 1020\n").unwrap();
        let lr = reconcile_and_save_at(&store, &dir, 1100);
        let rec = lr.actions.get("a1").unwrap();
        assert_eq!(rec.run_id, "run-2");
        assert_eq!(rec.status, RunStatus::Running);
        fs::write(dir.join("run-2.result"), "1 1200\n").unwrap();
        let lr = reconcile_and_save_at(&store, &dir, 1300);
        let rec = lr.actions.get("a1").unwrap();
        assert_eq!(rec.status, RunStatus::Failed);
        assert_eq!(rec.exit_code, Some(1));
        assert_eq!(rec.finished_at, Some(1200));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn launch_failure_is_recorded_as_failed() {
        let base = temp_dir("launchfail");
        let store = base.join("last-runs.json");
        mark_running_at(&store, "a1", "run-1", 500).unwrap();
        mark_launch_failed_at(&store, "a1", "run-1", 500).unwrap();
        let rec = load_from(&store).actions.remove("a1").unwrap();
        assert_eq!(rec.status, RunStatus::Failed);
        assert_eq!(rec.exit_code, None);
        assert_eq!(rec.finished_at, Some(500));
        let _ = fs::remove_dir_all(&base);
    }
}
