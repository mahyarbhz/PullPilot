use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use crate::config::{Action, Group, Settings};
use crate::util;
use crate::wsl;

/// Commands of an action, trimmed, blank lines dropped.
pub fn clean_commands(action: &Action) -> Vec<String> {
    action
        .commands
        .iter()
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty())
        .collect()
}

pub fn action_label(group_name: &str, action_name: &str) -> String {
    format!("{} / {}", single_line(group_name), single_line(action_name))
}

fn single_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn ps_sq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn bash_sq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn step_label(i: usize, n: usize, cmd: &str) -> String {
    let first = cmd.lines().next().unwrap_or("").trim();
    let mut l: String = first.chars().take(90).collect();
    if first.chars().count() > 90 {
        l.push('…');
    }
    format!("[{i}/{n}] {l}")
}

/// cwd rendered as a bash argument; a leading `~/` expands through $HOME so the
/// path works no matter how the script is launched.
fn bash_cd_target(cwd: &str) -> String {
    let c = cwd.trim();
    if c == "~" {
        return "\"$HOME\"".to_string();
    }
    if let Some(rest) = c.strip_prefix("~/") {
        return format!("\"$HOME\"/{}", bash_sq(rest));
    }
    bash_sq(c)
}

/// The distro an action should run in: its override, else the default from settings.
pub fn resolve_distro<'a>(action: &'a Action, settings: &'a Settings) -> Option<&'a str> {
    action
        .wsl_distro
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let d = settings.default_wsl_distro.trim();
            if d.is_empty() {
                None
            } else {
                Some(d)
            }
        })
}

/// Script for an action: PowerShell for local actions, bash for WSL actions.
pub fn generate_script(group: &Group, action: &Action, distro: Option<&str>) -> Result<String, String> {
    if action.wsl {
        let d = distro
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .ok_or_else(|| "No WSL distro selected for this action".to_string())?;
        Ok(wsl_script(group, action, d))
    } else {
        Ok(native_script(group, action))
    }
}

pub fn native_script(group: &Group, action: &Action) -> String {
    let cmds = clean_commands(action);
    let n = cmds.len();
    let title = format!("=== PullPilot · {} / {} ===", single_line(&group.name), single_line(&action.name));
    let mut s = String::new();
    s.push_str("# PullPilot generated script - do not edit (regenerated on every run)\n");
    s.push_str(&format!("# Action: {}\n", action_label(&group.name, &action.name)));
    s.push_str(&format!("# Generated: {}\n\n", util::utc_stamp(util::now_unix())));
    s.push_str("$ErrorActionPreference = 'Continue'\n");
    s.push_str(&format!("$__pp_stop_on_error = ${}\n", if action.stop_on_error { "true" } else { "false" }));
    s.push_str(&format!("$__pp_keep_open = ${}\n", if action.keep_open { "true" } else { "false" }));
    // The exit code is passed back through a script-scope variable, never through the
    // function's output stream: anything a user command prints would end up in it.
    s.push_str("$__pp_rc = 0\n\n");
    s.push_str("function Invoke-PullPilotAction {\n");
    s.push_str("    Write-Host ''\n");
    s.push_str(&format!("    Write-Host {} -ForegroundColor Yellow\n", ps_sq(&title)));

    if let Some(cwd) = action.cwd.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        s.push_str(&format!(
            "    if (-not (Test-Path -LiteralPath {})) {{\n        Write-Host {} -ForegroundColor Red\n        $script:__pp_rc = 1\n        return\n    }}\n",
            ps_sq(cwd),
            ps_sq(&format!("Working directory not found: {cwd}"))
        ));
        s.push_str(&format!("    Set-Location -LiteralPath {}\n", ps_sq(cwd)));
    }

    for (i, cmd) in cmds.iter().enumerate() {
        let prefix = format!("[{}/{}]", i + 1, n);
        s.push_str("\n    Write-Host ''\n");
        s.push_str(&format!(
            "    Write-Host {} -ForegroundColor Cyan\n",
            ps_sq(&step_label(i + 1, n, cmd))
        ));
        s.push_str("    $global:LASTEXITCODE = 0\n");
        s.push_str(&format!("    {cmd}\n"));
        s.push_str("    $__pp_step_rc = $LASTEXITCODE\n");
        s.push_str("    if ($null -eq $__pp_step_rc) { $__pp_step_rc = 0 }\n");
        s.push_str("    if ($__pp_step_rc -ne 0) {\n");
        s.push_str(&format!(
            "        Write-Host ({} + \" $__pp_step_rc\") -ForegroundColor Red\n",
            ps_sq(&format!("{prefix} failed with exit code"))
        ));
        s.push_str("        if ($__pp_stop_on_error) {\n");
        s.push_str(&format!(
            "            Write-Host {} -ForegroundColor Red\n",
            ps_sq("Stopped: stop-on-error is enabled for this action.")
        ));
        s.push_str("            $script:__pp_rc = $__pp_step_rc\n            return\n        }\n    }\n");
    }

    s.push_str("\n    $script:__pp_rc = 0\n}\n\n");
    s.push_str("Invoke-PullPilotAction\n");
    s.push_str("Write-Host ''\n");
    s.push_str("if ($__pp_rc -eq 0) {\n");
    s.push_str("    Write-Host '=== Action finished successfully ===' -ForegroundColor Green\n");
    s.push_str("} else {\n");
    s.push_str("    Write-Host \"=== Action stopped (exit code $__pp_rc) ===\" -ForegroundColor Red\n");
    s.push_str("}\n");
    s.push_str("if ($__pp_keep_open) {\n");
    s.push_str("    Write-Host ''\n");
    s.push_str("    Read-Host 'Press Enter to close this tab' | Out-Null\n");
    s.push_str("}\n");
    s.push_str("exit $__pp_rc\n");
    s
}

pub fn wsl_script(group: &Group, action: &Action, distro: &str) -> String {
    let cmds = clean_commands(action);
    let n = cmds.len();
    let title = format!("=== PullPilot · {} / {} ===", single_line(&group.name), single_line(&action.name));
    let mut s = String::new();
    s.push_str("#!/usr/bin/env bash\n");
    s.push_str("# PullPilot generated script - do not edit (regenerated on every run)\n");
    s.push_str(&format!("# Action: {} (WSL: {})\n", action_label(&group.name, &action.name), single_line(distro)));
    s.push_str(&format!("# Generated: {}\n\n", util::utc_stamp(util::now_unix())));
    s.push_str(&format!("__pp_stop_on_error={}\n", if action.stop_on_error { 1 } else { 0 }));
    s.push_str(&format!("__pp_keep_open={}\n\n", if action.keep_open { 1 } else { 0 }));
    s.push_str("__pp_run() {\n");
    s.push_str("    echo \"\"\n");
    s.push_str(&format!("    printf '\\033[1;33m%s\\033[0m\\n' {}\n", bash_sq(&title)));

    if let Some(cwd) = action.cwd.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        s.push_str(&format!(
            "    cd -- {} || {{ printf '\\033[1;31m%s\\033[0m\\n' {}; return 1; }}\n",
            bash_cd_target(cwd),
            bash_sq(&format!("Working directory not found: {cwd}"))
        ));
    }

    for (i, cmd) in cmds.iter().enumerate() {
        let prefix = format!("[{}/{}]", i + 1, n);
        s.push_str("\n    echo \"\"\n");
        s.push_str(&format!(
            "    printf '\\033[1;36m%s\\033[0m\\n' {}\n",
            bash_sq(&step_label(i + 1, n, cmd))
        ));
        s.push_str(&format!("    {cmd}\n"));
        s.push_str("    __pp_step_rc=$?\n");
        s.push_str("    if [ $__pp_step_rc -ne 0 ]; then\n");
        s.push_str(&format!(
            "        printf '\\033[1;31m%s\\033[0m\\n' \"{} failed with exit code $__pp_step_rc\"\n",
            prefix
        ));
        s.push_str("        if [ \"$__pp_stop_on_error\" = \"1\" ]; then\n");
        s.push_str(&format!(
            "            printf '\\033[1;31m%s\\033[0m\\n' {}\n",
            bash_sq("Stopped: stop-on-error is enabled for this action.")
        ));
        s.push_str("            return $__pp_step_rc\n        fi\n    fi\n");
    }

    s.push_str("\n    return 0\n}\n\n");
    s.push_str("__pp_run\n");
    s.push_str("__pp_rc=$?\n");
    s.push_str("echo \"\"\n");
    s.push_str("if [ $__pp_rc -eq 0 ]; then\n");
    s.push_str("    printf '\\033[1;32m%s\\033[0m\\n' '=== Action finished successfully ==='\n");
    s.push_str("else\n");
    s.push_str("    printf '\\033[1;31m%s\\033[0m\\n' \"=== Action stopped (exit code $__pp_rc) ===\"\n");
    s.push_str("fi\n");
    s.push_str("if [ \"$__pp_keep_open\" = \"1\" ]; then\n");
    s.push_str("    echo \"\"\n");
    s.push_str("    echo \"Tab kept open - type 'exit' to close it.\"\n");
    s.push_str("    exec bash -i\n");
    s.push_str("fi\n");
    s.push_str("exit $__pp_rc\n");
    s
}

static RUN_SEQ: AtomicU64 = AtomicU64::new(0);

/// Everything needed to launch one action: written script, argv and tab title.
#[derive(Clone, Debug)]
pub struct Prepared {
    pub title: String,
    pub script_path: PathBuf,
    pub script: String,
    pub argv: Vec<String>,
    pub wsl_path: Option<String>,
}

/// Write the run script and build the payload argv (PowerShell for local, the
/// expanded WSL template for WSL). Does not launch anything.
pub fn prepare(settings: &Settings, group: &Group, action: &Action) -> Result<Prepared, String> {
    let cmds = clean_commands(action);
    if cmds.is_empty() {
        return Err(format!(
            "Action '{}' has no commands. Add at least one command in PullPilot.",
            action.name
        ));
    }
    let distro = if action.wsl {
        Some(
            resolve_distro(action, settings)
                .ok_or_else(|| "No WSL distro configured (Settings → Default WSL distro).".to_string())?
                .to_string(),
        )
    } else {
        None
    };

    let script = generate_script(group, action, distro.as_deref())?;

    let dir = crate::paths::runs_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    prune_runs(&dir, settings.keep_run_scripts_days);

    let ext = if action.wsl { "sh" } else { "ps1" };
    let stamp = util::utc_stamp(util::now_unix()).replace(' ', "-").replace(':', "");
    let seq = RUN_SEQ.fetch_add(1, Ordering::Relaxed);
    let path = dir.join(format!("run-{}-{}-{}.{}", stamp, std::process::id(), seq, ext));
    fs::write(&path, script.as_bytes()).map_err(|e| format!("could not write {}: {e}", path.display()))?;

    let title = util::sanitize_title(&format!("PullPilot · {} / {}", group.name, action.name));

    let (argv, wsl_path) = if let Some(d) = &distro {
        let wp = wsl::to_wsl_path(d, &path)?;
        let argv = wsl::expand_template(&settings.wsl_template, d, &wp)?;
        (argv, Some(wp))
    } else {
        let argv = vec![
            "powershell.exe".to_string(),
            "-NoLogo".to_string(),
            "-NoProfile".to_string(),
            "-ExecutionPolicy".to_string(),
            "Bypass".to_string(),
            "-File".to_string(),
            path.to_string_lossy().to_string(),
        ];
        (argv, None)
    };

    Ok(Prepared { title, script_path: path, script, argv, wsl_path })
}

/// Full `wt.exe` argv for a prepared action.
pub fn terminal_command_line(prepared: &Prepared, settings: &Settings, wt_program: &Path) -> Vec<String> {
    let mut v = vec![
        wt_program.to_string_lossy().to_string(),
        "-w".to_string(),
        settings.wt_window_mode.flag().to_string(),
        "new-tab".to_string(),
        "--title".to_string(),
        prepared.title.clone(),
    ];
    v.extend(prepared.argv.iter().cloned());
    v
}

/// Locate wt.exe (Store execution alias first, then PATH).
pub fn find_wt() -> Option<PathBuf> {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let p = PathBuf::from(local).join(r"Microsoft\WindowsApps\wt.exe");
        if p.exists() {
            return Some(p);
        }
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let p = dir.join("wt.exe");
        if p.exists() {
            return Some(p);
        }
    }
    None
}

/// Generate the script, save it and launch it in Windows Terminal (or a plain
/// console when wt.exe is missing). Returns a human-readable status line.
pub fn run_action(settings: &Settings, group: &Group, action: &Action) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    let prepared = prepare(settings, group, action)?;
    let label = action_label(&group.name, &action.name);
    match find_wt() {
        Some(wt) => {
            let mut line = terminal_command_line(&prepared, settings, &wt);
            let program = line.remove(0);
            Command::new(&program)
                .args(&line)
                .creation_flags(util::CREATE_NO_WINDOW)
                .spawn()
                .map_err(|e| format!("could not start Windows Terminal ({program}): {e}"))?;
            util::log_line(&format!(
                "run \"{label}\" via wt -w {} script={}",
                settings.wt_window_mode.flag(),
                prepared.script_path.display()
            ));
            Ok(format!("Started '{}' in Windows Terminal", label))
        }
        None => {
            let program = prepared
                .argv
                .first()
                .ok_or_else(|| "WSL template expanded to an empty command".to_string())?
                .clone();
            Command::new(&program)
                .args(&prepared.argv[1..])
                .creation_flags(util::CREATE_NEW_CONSOLE)
                .spawn()
                .map_err(|e| format!("could not start {program}: {e}"))?;
            util::log_line(&format!(
                "run \"{label}\" without wt (plain console) script={}",
                prepared.script_path.display()
            ));
            Ok(format!(
                "Started '{}' (Windows Terminal not found, used a plain console)",
                label
            ))
        }
    }
}

fn prune_runs(dir: &Path, days: u32) {
    let keep = Duration::from_secs(60 * 60 * 24 * days.max(1) as u64);
    let now = SystemTime::now();
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            let ours = p
                .extension()
                .map(|x| x == "ps1" || x == "sh")
                .unwrap_or(false);
            if !ours || !p.is_file() {
                continue;
            }
            if let Ok(md) = e.metadata() {
                if let Ok(m) = md.modified() {
                    if now.duration_since(m).map(|d| d > keep).unwrap_or(false) {
                        let _ = fs::remove_file(&p);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Settings;

    fn action(commands: &[&str]) -> Action {
        Action {
            id: "a1".into(),
            name: "Pull".into(),
            wsl: false,
            wsl_distro: None,
            cwd: None,
            stop_on_error: true,
            keep_open: true,
            commands: commands.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn group() -> Group {
        Group { id: "g1".into(), name: "Papatty".into(), actions: vec![] }
    }

    #[test]
    fn native_script_runs_commands_in_order_and_checks_exit_codes() {
        let mut a = action(&["git pull --rebase", "git status -sb"]);
        a.cwd = Some(r"C:\repos\it's here".into());
        let s = native_script(&group(), &a);

        let pos_pull = s.find("    git pull --rebase\n").unwrap();
        let pos_status = s.find("    git status -sb\n").unwrap();
        assert!(pos_pull < pos_status, "commands must stay in order");
        assert!(s.contains("[1/2] git pull --rebase"));
        assert!(s.contains("[2/2] git status -sb"));
        assert!(s.contains("Set-Location -LiteralPath 'C:\\repos\\it''s here'"));
        assert!(s.contains("$__pp_stop_on_error = $true"));
        assert!(s.contains("$__pp_keep_open = $true"));
        assert!(s.contains("exit $__pp_rc"));
        assert!(s.contains("Read-Host 'Press Enter to close this tab'"));
        // every command is followed by an exit-code check
        assert_eq!(s.matches("$__pp_step_rc = $LASTEXITCODE").count(), 2);
        assert_eq!(s.matches("$global:LASTEXITCODE = 0").count(), 2);
        assert_eq!(s.matches("$script:__pp_rc = $__pp_step_rc").count(), 2);
        // never assign the function's output stream to the exit code
        assert!(!s.contains("$__pp_rc = Invoke-PullPilotAction"));
        assert!(s.contains("
Invoke-PullPilotAction
"));
        // LF only
        assert!(!s.contains('\r'));
    }

    #[test]
    fn native_script_flags_off_drop_stop_and_keep_open() {
        let mut a = action(&["echo a"]);
        a.stop_on_error = false;
        a.keep_open = false;
        let s = native_script(&group(), &a);
        assert!(s.contains("$__pp_stop_on_error = $false"));
        assert!(s.contains("$__pp_keep_open = $false"));
    }

    #[test]
    fn native_script_blank_commands_are_skipped() {
        let a = action(&["echo one", "   ", "", "echo two"]);
        let s = native_script(&group(), &a);
        assert!(s.contains("[1/2] echo one"));
        assert!(s.contains("[2/2] echo two"));
        assert!(!s.contains("[3/2]"));
    }

    #[test]
    fn wsl_script_cd_and_steps() {
        let mut a = action(&["git pull --rebase", "echo done"]);
        a.wsl = true;
        a.cwd = Some("~/papatty".into());
        let s = wsl_script(&group(), &a, "Ubuntu");
        assert!(s.starts_with("#!/usr/bin/env bash\n"));
        assert!(s.contains("cd -- \"$HOME\"/'papatty' ||"));
        assert!(s.contains("__pp_stop_on_error=1"));
        assert!(s.contains("__pp_keep_open=1"));
        let p1 = s.find("    git pull --rebase\n").unwrap();
        let p2 = s.find("    echo done\n").unwrap();
        assert!(p1 < p2);
        assert_eq!(s.matches("__pp_step_rc=$?").count(), 2);
        assert!(s.contains("exec bash -i"));
        assert!(s.contains("(WSL: Ubuntu)"));
        assert!(!s.contains('\r'));
    }

    #[test]
    fn wsl_cwd_variants() {
        let mut a = action(&["pwd"]);
        a.wsl = true;
        a.cwd = Some("~".into());
        assert!(wsl_script(&group(), &a, "Ubuntu").contains("cd -- \"$HOME\" ||"));
        a.cwd = Some("/srv/it's app".into());
        let s = wsl_script(&group(), &a, "Ubuntu");
        assert!(s.contains(r"cd -- '/srv/it'\''s app' ||"));
        a.cwd = None;
        assert!(!wsl_script(&group(), &a, "Ubuntu").contains("cd --"));
    }

    #[test]
    fn wsl_script_quotes_labels_safely() {
        let mut a = action(&["echo 'x' \"y\" $(whoami) `id`"]);
        a.wsl = true;
        a.name = "It's a test".into();
        let s = wsl_script(&group(), &a, "Ubuntu");
        // the command line itself is emitted verbatim, never inside a string
        assert!(s.contains("    echo 'x' \"y\" $(whoami) `id`\n"));
        // the label is single-quoted and every single quote inside it is escaped
        assert!(s.contains("'[1/1] echo '\\''x'\\''"));
        assert!(!s.contains("cd --"));
    }

    fn have(program: &str, arg: &str) -> bool {
        std::process::Command::new(program)
            .arg(arg)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok()
    }

    #[test]
    fn wsl_script_runs_in_bash_stops_on_error_and_keeps_order() {
        if !have("bash", "-c") {
            return; // no bash on PATH (e.g. plain PowerShell session) - skip
        }
        let base = std::env::temp_dir().join(format!("pp-wsl-script-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let path = base.join("run.sh");

        let mut a = action(&["echo 'x' \"y\"", "false", "echo NEVER"]);
        a.wsl = true;
        a.keep_open = false;
        a.name = "It's a test".into();
        std::fs::write(&path, wsl_script(&group(), &a, "Ubuntu")).unwrap();
        // run from the folder with a relative name: a native Windows process cannot hand
        // an MSYS bash a C:\... path
        let out = std::process::Command::new("bash").arg("run.sh").current_dir(&base).output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        assert_eq!(out.status.code(), Some(1), "script must exit with the failing code:\n{stdout}");
        assert!(stdout.contains("[1/3] echo 'x' \"y\""), "{stdout}");
        assert!(stdout.contains("[2/3] false"), "{stdout}");
        assert!(stdout.contains("failed with exit code 1"), "{stdout}");
        assert!(!stdout.contains("NEVER"), "step 3 must not run after a failure:\n{stdout}");
        assert!(stdout.contains("Action stopped (exit code 1)"), "{stdout}");

        // stop_on_error = false: all three run and the script ends successfully
        a.stop_on_error = false;
        std::fs::write(&path, wsl_script(&group(), &a, "Ubuntu")).unwrap();
        // run from the folder with a relative name: a native Windows process cannot hand
        // an MSYS bash a C:\... path
        let out = std::process::Command::new("bash").arg("run.sh").current_dir(&base).output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        assert_eq!(out.status.code(), Some(0), "{stdout}");
        assert!(stdout.contains("NEVER"), "{stdout}");
        assert!(stdout.contains("Action finished successfully"), "{stdout}");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn native_script_runs_in_powershell_stops_on_error_and_keeps_order() {
        if !have("powershell.exe", "-NoLogo") {
            return;
        }
        let base = std::env::temp_dir().join(format!("pp-ps-script-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let path = base.join("run.ps1");

        let mut a = action(&["Write-Output step-one", "cmd /c exit 3", "Write-Output NEVER"]);
        a.keep_open = false;
        std::fs::write(&path, native_script(&group(), &a)).unwrap();
        let out = std::process::Command::new("powershell.exe")
            .args(["-NoLogo", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&path)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        assert_eq!(out.status.code(), Some(3), "script must exit with the failing code:\n{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
        assert!(stdout.contains("[1/3] Write-Output step-one"), "{stdout}");
        assert!(stdout.contains("step-one"), "{stdout}");
        assert!(stdout.contains("[2/3] failed with exit code 3"), "{stdout}");
        assert!(!stdout.contains("NEVER"), "step 3 must not run after a failure:\n{stdout}");
        assert!(stdout.contains("Action stopped (exit code 3)"), "{stdout}");

        a.stop_on_error = false;
        std::fs::write(&path, native_script(&group(), &a)).unwrap();
        let out = std::process::Command::new("powershell.exe")
            .args(["-NoLogo", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&path)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        assert_eq!(out.status.code(), Some(0), "{stdout}");
        assert!(stdout.contains("NEVER"), "{stdout}");
        assert!(stdout.contains("Action finished successfully"), "{stdout}");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn script_requires_distro_for_wsl() {
        let mut a = action(&["echo hi"]);
        a.wsl = true;
        assert!(generate_script(&group(), &a, None).is_err());
        assert!(generate_script(&group(), &a, Some("  ")).is_err());
        assert!(generate_script(&group(), &a, Some("Ubuntu")).is_ok());
        a.wsl = false;
        assert!(generate_script(&group(), &a, None).is_ok());
    }

    #[test]
    fn distro_resolution_prefers_override() {
        let mut settings = Settings::default();
        settings.default_wsl_distro = "Ubuntu".into();
        let mut a = action(&["x"]);
        a.wsl = true;
        assert_eq!(resolve_distro(&a, &settings), Some("Ubuntu"));
        a.wsl_distro = Some("Debian".into());
        assert_eq!(resolve_distro(&a, &settings), Some("Debian"));
        a.wsl_distro = Some("  ".into());
        assert_eq!(resolve_distro(&a, &settings), Some("Ubuntu"));
        settings.default_wsl_distro = " ".into();
        a.wsl_distro = None;
        assert_eq!(resolve_distro(&a, &settings), None);
    }

    #[test]
    fn terminal_line_uses_window_mode_and_title() {
        let prepared = Prepared {
            title: "PullPilot · G / A".into(),
            script_path: PathBuf::from(r"C:\x\run.ps1"),
            script: String::new(),
            argv: vec!["powershell.exe".into(), "-File".into(), r"C:\x\run.ps1".into()],
            wsl_path: None,
        };
        let settings = Settings::default();
        let line = terminal_command_line(&prepared, &settings, Path::new(r"C:\wt.exe"));
        assert_eq!(
            line,
            vec![
                r"C:\wt.exe", "-w", "new", "new-tab", "--title", "PullPilot · G / A", "powershell.exe", "-File", r"C:\x\run.ps1"
            ]
        );
        let mut reuse = settings.clone();
        reuse.wt_window_mode = crate::config::WtWindowMode::Reuse;
        let line = terminal_command_line(&prepared, &reuse, Path::new(r"C:\wt.exe"));
        assert_eq!(line[1], "-w");
        assert_eq!(line[2], "0");
    }

    #[test]
    fn titles_never_contain_wt_delimiters() {
        assert_eq!(util::sanitize_title("a;b \"c\"\n d"), "a b c d");
        assert_eq!(util::sanitize_title("  Pull  "), "Pull");
    }

    #[test]
    fn prepare_writes_script_and_builds_argv_for_local_action() {
        let base = std::env::temp_dir().join(format!("pullpilot-test-{}", std::process::id()));
        std::env::set_var("PULLPILOT_HOME", &base);
        let settings = Settings::default();
        let a = action(&["echo hello"]);
        let p = prepare(&settings, &group(), &a).unwrap();
        assert_eq!(p.argv[0], "powershell.exe");
        assert_eq!(p.argv.last().unwrap(), &p.script_path.to_string_lossy().to_string());
        assert!(p.script_path.exists());
        assert_eq!(std::fs::read_to_string(&p.script_path).unwrap(), p.script);
        assert!(p.wsl_path.is_none());
        assert!(p.title.starts_with("PullPilot"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn prepare_rejects_empty_actions() {
        let settings = Settings::default();
        let a = action(&["   ", ""]);
        assert!(prepare(&settings, &group(), &a).is_err());
    }
}
