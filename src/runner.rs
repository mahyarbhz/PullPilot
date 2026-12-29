use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use crate::config::{Action, Command as ConfigCommand, Group, Settings};
use crate::util;
use crate::wsl;

fn has_enabled_nonblank(cmds: &[ConfigCommand]) -> bool {
    cmds.iter().any(|c| c.enabled && !c.text.trim().is_empty())
}

/// `exit` / `exit 0` / `exit;` — a command that ends the remote SSH shell and
/// therefore closes the block.
fn is_exit_command(cmd: &str) -> bool {
    let t = cmd.trim();
    if t.is_empty() {
        return false;
    }
    let first = t.split(|c: char| c.is_whitespace() || c == ';').next().unwrap_or("");
    first == "exit"
}

/// Index of the first enabled, non-blank `exit` command at or after `from`.
fn first_enabled_exit(cmds: &[ConfigCommand], from: usize) -> Option<usize> {
    (from..cmds.len()).find(|&j| {
        let c = &cmds[j];
        c.enabled && !c.text.trim().is_empty() && is_exit_command(&c.text)
    })
}

/// Enabled commands of an action, trimmed, blank lines dropped. A disabled bare
/// `ssh host` line skips its block, so the lines below it never run locally; an
/// enabled `exit` line ends a block and the lines after it continue normally. A
/// stray `exit` outside a block ends the action without being emitted as a shell
/// command (it must not kill PullPilot's result-writing wrapper).
pub fn clean_commands(action: &Action) -> Vec<String> {
    let cmds = &action.commands;
    let cmd_count = cmds.len();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < cmd_count {
        let c = &cmds[i];
        let text = c.text.trim();
        if text.is_empty() {
            i += 1;
            continue;
        }
        let bare_ssh = bare_ssh_login(text).is_some();
        if !c.enabled {
            if bare_ssh && has_enabled_nonblank(&cmds[i + 1..]) {
                if let Some(exit_idx) = first_enabled_exit(cmds, i + 1) {
                    i = exit_idx + 1; // skip the block through its closing `exit`
                    continue;
                }
                break; // no closing `exit`: the block runs to the end
            }
            i += 1;
            continue;
        }
        if bare_ssh && has_enabled_nonblank(&cmds[i + 1..]) {
            // Enabled block opener: keep it and the enabled lines up to and
            // including the closing `exit` (or the end); `build_steps` folds them
            // into one remote step.
            out.push(text.to_string());
            let exit_idx = first_enabled_exit(cmds, i + 1);
            let end_inclusive = exit_idx.unwrap_or(cmd_count - 1);
            for rest in &cmds[i + 1..=end_inclusive] {
                if rest.enabled {
                    let t = rest.text.trim();
                    if !t.is_empty() {
                        out.push(t.to_string());
                    }
                }
            }
            if let Some(e) = exit_idx {
                i = e + 1;
                continue;
            }
            break;
        }
        if is_exit_command(text) {
            // A leftover `exit` outside any ssh block ends the action, but it is
            // not emitted as a script line: running `exit` would terminate
            // PullPilot's wrapper before it writes the result file, leaving the
            // run stuck in "running".
            break;
        }
        out.push(text.to_string());
        i += 1;
    }
    out
}

/// How the editor lays out an action's commands: plain local rows and framed
/// SSH blocks whose header names the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DisplayItem {
    Local(usize),
    SshBlock { ssh: usize, host: String, commands: Vec<usize> },
}

pub fn ssh_block_header(host: &str) -> String {
    format!("On: {host} (SSH)")
}

/// Partition raw command indices for display. A bare `ssh host` line with at
/// least one enabled non-blank command below it opens a block that runs up to
/// and including the first enabled `exit` line (or to the end), matching
/// `clean_commands`/`build_steps`, even when the ssh line itself is disabled.
pub fn display_plan(commands: &[ConfigCommand]) -> Vec<DisplayItem> {
    let mut out = Vec::new();
    let n = commands.len();
    let mut i = 0usize;
    while i < n {
        let text = commands[i].text.trim();
        if !text.is_empty() {
            if let Some(b) = bare_ssh_login(text) {
                if has_enabled_nonblank(&commands[i + 1..]) {
                    let end_inclusive = first_enabled_exit(commands, i + 1).unwrap_or(n - 1);
                    out.push(DisplayItem::SshBlock {
                        ssh: i,
                        host: text[b.host_start..b.prefix_end].to_string(),
                        commands: ((i + 1)..=end_inclusive).collect(),
                    });
                    i = end_inclusive + 1;
                    continue;
                }
            }
        }
        out.push(DisplayItem::Local(i));
        i += 1;
    }
    out
}

/// One executable step of an action: a single shell line, or an SSH login plus
/// every command after it, which runs remotely inside that SSH session.
enum Step {
    Line(String),
    Remote {
        /// The original login line (used for the step label).
        label: String,
        /// `ssh ... -t [user@]host`, taken verbatim from the user's line up to the host.
        login: String,
        commands: Vec<String>,
    },
}

impl Step {
    fn label(&self) -> &str {
        match self {
            Step::Line(c) => c,
            Step::Remote { label, .. } => label,
        }
    }
}

struct Tok {
    text: String,
    start: usize,
    end: usize,
}

/// Split a shell line into tokens with their byte spans in the source, honoring
/// quotes and backslash escapes. None on an unterminated quote.
fn split_spans(s: &str) -> Option<Vec<Tok>> {
    #[derive(Clone, Copy, PartialEq)]
    enum St {
        Normal,
        Single,
        Double,
    }
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    let mut toks = Vec::new();
    let mut cur = String::new();
    let mut start: Option<usize> = None;
    let mut end = 0usize;
    let mut st = St::Normal;
    let mut i = 0;
    while i < chars.len() {
        let (idx, c) = chars[i];
        let clen = c.len_utf8();
        match st {
            St::Normal => match c {
                '\'' => {
                    start.get_or_insert(idx);
                    end = idx + clen;
                    st = St::Single;
                    i += 1;
                }
                '"' => {
                    start.get_or_insert(idx);
                    end = idx + clen;
                    st = St::Double;
                    i += 1;
                }
                '\\' => {
                    start.get_or_insert(idx);
                    if i + 1 < chars.len() {
                        let (nidx, n) = chars[i + 1];
                        cur.push(n);
                        end = nidx + n.len_utf8();
                        i += 2;
                    } else {
                        end = idx + clen;
                        i += 1;
                    }
                }
                c if c.is_whitespace() => {
                    if let Some(st0) = start.take() {
                        toks.push(Tok { text: std::mem::take(&mut cur), start: st0, end });
                    }
                    i += 1;
                }
                c => {
                    start.get_or_insert(idx);
                    cur.push(c);
                    end = idx + clen;
                    i += 1;
                }
            },
            St::Single => {
                if c == '\'' {
                    st = St::Normal;
                } else {
                    cur.push(c);
                }
                end = idx + clen;
                i += 1;
            }
            St::Double => match c {
                '"' => {
                    st = St::Normal;
                    end = idx + clen;
                    i += 1;
                }
                '\\' if i + 1 < chars.len() => {
                    let (nidx, n) = chars[i + 1];
                    if matches!(n, '"' | '\\') {
                        cur.push(n);
                    } else {
                        cur.push('\\');
                        cur.push(n);
                    }
                    end = nidx + n.len_utf8();
                    i += 2;
                }
                c => {
                    cur.push(c);
                    end = idx + clen;
                    i += 1;
                }
            },
        }
    }
    if st != St::Normal {
        return None;
    }
    if let Some(st0) = start {
        toks.push(Tok { text: cur, start: st0, end });
    }
    Some(toks)
}

/// OpenSSH ssh options that take an argument (the rest of the token or the next token).
const SSH_ARG_FLAGS: &str = "BbcDEeFIiJLlmOoPpQRSWw";

struct BareSsh {
    host_start: usize,
    prefix_end: usize,
    tty_flag_present: bool,
}

/// Detect a line that only opens an interactive SSH session:
/// `ssh [options] [user@]host`, with no remote command after the host.
fn bare_ssh_login(cmd: &str) -> Option<BareSsh> {
    let toks = split_spans(cmd)?;
    let first = toks.first()?;
    let bin = first.text.rsplit(['/', '\\']).next().unwrap_or("");
    if !bin.eq_ignore_ascii_case("ssh") && !bin.eq_ignore_ascii_case("ssh.exe") {
        return None;
    }
    let mut i = 1usize;
    let mut tty_flag_present = false;
    while i < toks.len() {
        let t = &toks[i].text;
        if t == "--" {
            i += 1;
            break;
        }
        if !t.starts_with('-') || t == "-" {
            break;
        }
        let mut takes_next = false;
        let mut iter = t[1..].chars().peekable();
        while let Some(f) = iter.next() {
            if f == 't' || f == 'T' {
                tty_flag_present = true;
            }
            if SSH_ARG_FLAGS.contains(f) {
                // only a bare flag needs the next token as its argument
                takes_next = iter.peek().is_none();
                break;
            }
        }
        i += if takes_next { 2 } else { 1 };
    }
    let host = toks.get(i)?;
    if host.text.is_empty() || host.text.starts_with('-') {
        return None;
    }
    if i + 1 != toks.len() {
        return None; // there is a remote command on the line, so ssh returns on its own
    }
    Some(BareSsh { host_start: host.start, prefix_end: host.end, tty_flag_present })
}

/// Group commands into steps: a bare `ssh host` line with more lines after it
/// turns into one SSH step running those lines on the remote host; an `exit`
/// line closes that step, so lines after it are ordinary steps again.
fn build_steps(cmds: &[String]) -> Vec<Step> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < cmds.len() {
        let cmd = &cmds[i];
        if i + 1 < cmds.len() {
            if let Some(b) = bare_ssh_login(cmd) {
                let login = if b.tty_flag_present {
                    cmd[..b.prefix_end].to_string()
                } else {
                    // -t before the host: ssh stops parsing options at the host
                    format!("{} -t {}", cmd[..b.host_start].trim_end(), &cmd[b.host_start..b.prefix_end])
                };
                let exit_idx = (i + 1..cmds.len()).find(|&j| is_exit_command(&cmds[j]));
                let remote_end = exit_idx.map(|j| j + 1).unwrap_or(cmds.len());
                // The closing `exit` is PullPilot syntax, not a remote command:
                // sending it would end the login shell early (and, with
                // stop-on-error off, bypass the wrapper's own exit status).
                let commands_end = if exit_idx.is_some() { remote_end - 1 } else { remote_end };
                out.push(Step::Remote {
                    label: cmd.clone(),
                    login,
                    commands: cmds[i + 1..commands_end].to_vec(),
                });
                i = remote_end;
                continue;
            }
        }
        out.push(Step::Line(cmd.clone()));
        i += 1;
    }
    out
}

/// Remote script body: one command per line; `set -e` makes the first failing
/// line end the session with that exit code when stop-on-error is on. With
/// stop-on-error off each line still runs (in the same shell, so `cd` persists)
/// and the session exits with the first failing line's code so the action is
/// reported as failed.
fn remote_body(commands: &[String], stop_on_error: bool) -> String {
    if stop_on_error {
        return format!("set -e\n{}", commands.join("\n"));
    }
    let mut body = String::new();
    body.push_str("__pp_fail=0\n");
    body.push_str("__pp_step() { eval \"$1\"; __pp_rc=$?; if [ $__pp_rc -ne 0 ] && [ $__pp_fail -eq 0 ]; then __pp_fail=$__pp_rc; fi; return 0; }\n");
    for c in commands {
        body.push_str(&format!("__pp_step {}\n", bash_sq(c)));
    }
    body.push_str("exit $__pp_fail");
    body
}

/// Command sent to the remote host: the body runs inside an interactive login
/// shell of the user's own shell, so the host's rc files load exactly as they do
/// for a manual ssh (pnpm, nvm, rbenv and friends add their PATH there).
fn remote_shell_command(body: &str) -> String {
    format!("\"$SHELL\" -lic {}", bash_sq(body))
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
    generate_script_for_run(group, action, distro, None)
}

/// Like `generate_script`, but embeds the path the script writes its exit code
/// to when the action finishes (`<run-id>.result`; for WSL this is the path
/// inside the distro, e.g. `/mnt/c/...`).
fn generate_script_for_run(
    group: &Group,
    action: &Action,
    distro: Option<&str>,
    result_path: Option<&str>,
) -> Result<String, String> {
    if action.wsl {
        let d = distro
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .ok_or_else(|| "No WSL distro selected for this action".to_string())?;
        Ok(wsl_script_for_run(group, action, d, result_path))
    } else {
        Ok(native_script_for_run(group, action, result_path))
    }
}

pub fn native_script(group: &Group, action: &Action) -> String {
    native_script_for_run(group, action, None)
}

fn native_script_for_run(group: &Group, action: &Action, result_path: Option<&str>) -> String {
    let cmds = clean_commands(action);
    let steps = build_steps(&cmds);
    let n = steps.len();
    let title = format!("=== PullPilot · {} / {} ===", single_line(&group.name), single_line(&action.name));
    let result_path = result_path.unwrap_or("");
    let mut s = String::new();
    s.push_str("# PullPilot generated script - do not edit (regenerated on every run)\n");
    s.push_str(&format!("# Action: {}\n", action_label(&group.name, &action.name)));
    s.push_str(&format!("# Generated: {}\n\n", util::utc_stamp(util::now_unix())));
    s.push_str("$ErrorActionPreference = 'Continue'\n");
    s.push_str(&format!("$__pp_stop_on_error = ${}\n", if action.stop_on_error { "true" } else { "false" }));
    s.push_str(&format!("$__pp_keep_open = ${}\n", if action.keep_open { "true" } else { "false" }));
    s.push_str(&format!("$__pp_result_path = {}\n", ps_sq(result_path)));
    s.push_str("$__pp_failed_rc = 0\n");
    s.push_str("$__pp_stopped = $false\n");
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
            ps_sq(&format!("Local directory not found: {cwd}"))
        ));
        s.push_str(&format!("    Set-Location -LiteralPath {}\n", ps_sq(cwd)));
    }

    for (i, step) in steps.iter().enumerate() {
        let prefix = format!("[{}/{}]", i + 1, n);
        s.push_str("\n    Write-Host ''\n");
        s.push_str(&format!(
            "    Write-Host {} -ForegroundColor Cyan\n",
            ps_sq(&step_label(i + 1, n, step.label()))
        ));
        s.push_str("    $global:LASTEXITCODE = 0\n");
        match step {
            Step::Line(cmd) => s.push_str(&format!("    {cmd}\n")),
            Step::Remote { login, commands, .. } => {
                let body = remote_body(commands, action.stop_on_error);
                s.push_str(&format!("    {login} {}\n", ps_sq(&remote_shell_command(&body))));
            }
        }
        s.push_str("    $__pp_step_rc = $LASTEXITCODE\n");
        s.push_str("    if ($null -eq $__pp_step_rc) { $__pp_step_rc = 0 }\n");
        s.push_str("    if ($__pp_step_rc -ne 0) {\n");
        s.push_str(&format!(
            "        Write-Host ({} + \" $__pp_step_rc\") -ForegroundColor Red\n",
            ps_sq(&format!("{prefix} failed with exit code"))
        ));
        s.push_str("        if ($script:__pp_failed_rc -eq 0) { $script:__pp_failed_rc = $__pp_step_rc }\n");
        s.push_str("        if ($__pp_stop_on_error) {\n");
        s.push_str(&format!(
            "            Write-Host {} -ForegroundColor Red\n",
            ps_sq("Stopped: stop-on-error is enabled for this action.")
        ));
        s.push_str("            $script:__pp_stopped = $true\n");
        s.push_str("            $script:__pp_rc = $__pp_step_rc\n            return\n        }\n    }\n");
    }

    s.push_str("\n    if ($script:__pp_failed_rc -ne 0) {\n");
    s.push_str("        $script:__pp_rc = $script:__pp_failed_rc\n");
    s.push_str("    } else {\n        $script:__pp_rc = 0\n    }\n");
    s.push_str("}\n\n");
    s.push_str("Invoke-PullPilotAction\n");
    s.push_str("Write-Host ''\n");
    s.push_str("if ($__pp_rc -eq 0) {\n");
    s.push_str("    Write-Host '=== Action finished successfully ===' -ForegroundColor Green\n");
    s.push_str("} elseif ($__pp_stopped) {\n");
    s.push_str("    Write-Host \"=== Action stopped (exit code $__pp_rc) ===\" -ForegroundColor Red\n");
    s.push_str("} else {\n");
    s.push_str("    Write-Host \"=== Action finished with errors (exit code $__pp_rc) ===\" -ForegroundColor Red\n");
    s.push_str("}\n");
    // Record the result before any keep-open wait: the tab may stay open for
    // minutes, but the action's status is known as soon as its commands finish.
    s.push_str("if ($__pp_result_path -ne '') {\n");
    s.push_str("    try {\n");
    s.push_str("        $__pp_result_tmp = \"$__pp_result_path.tmp\"\n");
    s.push_str("        $__pp_result_text = \"{0} {1}\" -f $__pp_rc, [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()\n");
    s.push_str("        [System.IO.File]::WriteAllText($__pp_result_tmp, $__pp_result_text)\n");
    s.push_str("        [System.IO.File]::Copy($__pp_result_tmp, $__pp_result_path, $true)\n");
    s.push_str("        Remove-Item -LiteralPath $__pp_result_tmp -Force -ErrorAction SilentlyContinue\n");
    s.push_str("    } catch { }\n");
    s.push_str("}\n");
    s.push_str("if ($__pp_keep_open) {\n");
    s.push_str("    Write-Host ''\n");
    s.push_str("    Read-Host 'Press Enter to close this tab' | Out-Null\n");
    s.push_str("}\n");
    s.push_str("exit $__pp_rc\n");
    s
}

pub fn wsl_script(group: &Group, action: &Action, distro: &str) -> String {
    wsl_script_for_run(group, action, distro, None)
}

fn wsl_script_for_run(
    group: &Group,
    action: &Action,
    distro: &str,
    result_path: Option<&str>,
) -> String {
    let cmds = clean_commands(action);
    let steps = build_steps(&cmds);
    let n = steps.len();
    let title = format!("=== PullPilot · {} / {} ===", single_line(&group.name), single_line(&action.name));
    let result_path = result_path.unwrap_or("");
    let mut s = String::new();
    s.push_str("#!/usr/bin/env bash\n");
    s.push_str("# PullPilot generated script - do not edit (regenerated on every run)\n");
    s.push_str(&format!("# Action: {} (WSL: {})\n", action_label(&group.name, &action.name), single_line(distro)));
    s.push_str(&format!("# Generated: {}\n\n", util::utc_stamp(util::now_unix())));
    s.push_str(&format!("__pp_stop_on_error={}\n", if action.stop_on_error { 1 } else { 0 }));
    s.push_str(&format!("__pp_keep_open={}\n", if action.keep_open { 1 } else { 0 }));
    s.push_str(&format!("__pp_result_path={}\n", bash_sq(result_path)));
    s.push_str("__pp_failed_rc=0\n");
    s.push_str("__pp_stopped=0\n\n");
    s.push_str("__pp_run() {\n");
    s.push_str("    echo \"\"\n");
    s.push_str(&format!("    printf '\\033[1;33m%s\\033[0m\\n' {}\n", bash_sq(&title)));

    if let Some(cwd) = action.cwd.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        s.push_str(&format!(
            "    cd -- {} || {{ printf '\\033[1;31m%s\\033[0m\\n' {}; return 1; }}\n",
            bash_cd_target(cwd),
            bash_sq(&format!("Local directory not found: {cwd}"))
        ));
    }

    for (i, step) in steps.iter().enumerate() {
        let prefix = format!("[{}/{}]", i + 1, n);
        s.push_str("\n    echo \"\"\n");
        s.push_str(&format!(
            "    printf '\\033[1;36m%s\\033[0m\\n' {}\n",
            bash_sq(&step_label(i + 1, n, step.label()))
        ));
        match step {
            Step::Line(cmd) => s.push_str(&format!("    {cmd}\n")),
            Step::Remote { login, commands, .. } => {
                let body = remote_body(commands, action.stop_on_error);
                s.push_str(&format!("    {login} {}\n", bash_sq(&remote_shell_command(&body))));
            }
        }
        s.push_str("    __pp_step_rc=$?\n");
        s.push_str("    if [ $__pp_step_rc -ne 0 ]; then\n");
        s.push_str(&format!(
            "        printf '\\033[1;31m%s\\033[0m\\n' \"{} failed with exit code $__pp_step_rc\"\n",
            prefix
        ));
        s.push_str("        if [ \"$__pp_failed_rc\" = \"0\" ]; then __pp_failed_rc=$__pp_step_rc; fi\n");
        s.push_str("        if [ \"$__pp_stop_on_error\" = \"1\" ]; then\n");
        s.push_str(&format!(
            "            printf '\\033[1;31m%s\\033[0m\\n' {}\n",
            bash_sq("Stopped: stop-on-error is enabled for this action.")
        ));
        s.push_str("            __pp_stopped=1\n");
        s.push_str("            return $__pp_step_rc\n        fi\n    fi\n");
    }

    s.push_str("\n    if [ \"$__pp_failed_rc\" != \"0\" ]; then\n");
    s.push_str("        return $__pp_failed_rc\n    fi\n");
    s.push_str("    return 0\n}\n\n");
    s.push_str("__pp_run\n");
    s.push_str("__pp_rc=$?\n");
    s.push_str("echo \"\"\n");
    s.push_str("if [ $__pp_rc -eq 0 ]; then\n");
    s.push_str("    printf '\\033[1;32m%s\\033[0m\\n' '=== Action finished successfully ==='\n");
    s.push_str("elif [ \"$__pp_stopped\" = \"1\" ]; then\n");
    s.push_str("    printf '\\033[1;31m%s\\033[0m\\n' \"=== Action stopped (exit code $__pp_rc) ===\"\n");
    s.push_str("else\n");
    s.push_str("    printf '\\033[1;31m%s\\033[0m\\n' \"=== Action finished with errors (exit code $__pp_rc) ===\"\n");
    s.push_str("fi\n");
    // Record the result before keep-open turns the tab into a bare bash shell:
    // the action's status is known as soon as its commands finish.
    s.push_str("if [ -n \"$__pp_result_path\" ]; then\n");
    s.push_str("    __pp_result_tmp=\"$__pp_result_path.tmp\"\n");
    s.push_str("    printf '%s %s\\n' \"$__pp_rc\" \"$(date +%s)\" > \"$__pp_result_tmp\" && mv -f \"$__pp_result_tmp\" \"$__pp_result_path\" || rm -f \"$__pp_result_tmp\"\n");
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
    pub run_id: String,
    pub script_path: PathBuf,
    pub result_path: PathBuf,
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

    let dir = crate::paths::runs_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    prune_runs(&dir, settings.keep_run_scripts_days);

    let ext = if action.wsl { "sh" } else { "ps1" };
    let stamp = util::utc_stamp(util::now_unix()).replace(' ', "-").replace(':', "");
    let seq = RUN_SEQ.fetch_add(1, Ordering::Relaxed);
    let run_id = format!("run-{}-{}-{}", stamp, std::process::id(), seq);
    let path = dir.join(format!("{run_id}.{ext}"));
    let result_path = dir.join(format!("{run_id}.result"));

    let result_target = if let Some(d) = &distro {
        Some(wsl::to_wsl_path(d, &result_path)?)
    } else {
        Some(result_path.to_string_lossy().to_string())
    };
    let script = generate_script_for_run(group, action, distro.as_deref(), result_target.as_deref())?;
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

    Ok(Prepared { title, run_id, script_path: path, result_path, script, argv, wsl_path })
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
    let started_at = util::now_unix();
    if let Err(e) = crate::runs::mark_running(&action.id, &prepared.run_id, started_at) {
        util::log_line(&format!("could not record run start for \"{label}\": {e}"));
    }
    let launch_failed = |msg: String| -> Result<String, String> {
        let _ = crate::runs::mark_launch_failed(&action.id, &prepared.run_id, started_at);
        Err(msg)
    };
    match find_wt() {
        Some(wt) => {
            let mut line = terminal_command_line(&prepared, settings, &wt);
            let program = line.remove(0);
            match Command::new(&program)
                .args(&line)
                .creation_flags(util::CREATE_NO_WINDOW)
                .spawn()
            {
                Ok(_) => {
                    util::log_line(&format!(
                        "run \"{label}\" via wt -w {} script={}",
                        settings.wt_window_mode.flag(),
                        prepared.script_path.display()
                    ));
                    Ok(format!("Started '{}' in Windows Terminal", label))
                }
                Err(e) => launch_failed(format!("could not start Windows Terminal ({program}): {e}")),
            }
        }
        None => {
            let Some(program) = prepared.argv.first().cloned() else {
                return launch_failed("WSL template expanded to an empty command".to_string());
            };
            match Command::new(&program)
                .args(&prepared.argv[1..])
                .creation_flags(util::CREATE_NEW_CONSOLE)
                .spawn()
            {
                Ok(_) => {
                    util::log_line(&format!(
                        "run \"{label}\" without wt (plain console) script={}",
                        prepared.script_path.display()
                    ));
                    Ok(format!(
                        "Started '{}' (Windows Terminal not found, used a plain console)",
                        label
                    ))
                }
                Err(e) => launch_failed(format!("could not start {program}: {e}")),
            }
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
                .map(|x| x == "ps1" || x == "sh" || x == "result")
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
            commands: commands.iter().map(|s| crate::config::Command::new(*s)).collect(),
        }
    }

    fn group() -> Group {
        Group { id: "g1".into(), name: "Example".into(), actions: vec![] }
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
    fn disabled_commands_are_skipped_in_both_generators() {
        let mut a = action(&["echo one", "cmd /c exit 1", "echo three"]);
        a.commands[1].enabled = false;
        let s = native_script(&group(), &a);
        assert!(s.contains("[1/2] echo one"));
        assert!(s.contains("[2/2] echo three"));
        assert!(!s.contains("exit 1"));

        let mut w = action(&["echo one", "exit 2", "echo three"]);
        w.wsl = true;
        w.commands[1].enabled = false;
        let s = wsl_script(&group(), &w, "Ubuntu");
        assert!(s.contains("[1/2] echo one"));
        assert!(s.contains("[2/2] echo three"));
        assert!(!s.contains("exit 2"));
    }

    #[test]
    fn wsl_script_cd_and_steps() {
        let mut a = action(&["git pull --rebase", "echo done"]);
        a.wsl = true;
        a.cwd = Some("~/example-project".into());
        let s = wsl_script(&group(), &a, "Ubuntu");
        assert!(s.starts_with("#!/usr/bin/env bash\n"));
        assert!(s.contains("cd -- \"$HOME\"/'example-project' ||"));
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

    fn bash() -> std::process::Command {
        // The Windows runner may also have a System32 WSL bash stub.
        let program = std::env::var_os("PULLPILOT_TEST_BASH").unwrap_or_else(|| "bash".into());
        std::process::Command::new(program)
    }

    fn have_bash() -> bool {
        bash().arg("--version").output().is_ok_and(|out| out.status.success())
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
        if !have_bash() {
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
        let out = bash().arg("run.sh").current_dir(&base).output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        assert_eq!(out.status.code(), Some(1), "script must exit with the failing code:\n{stdout}");
        assert!(stdout.contains("[1/3] echo 'x' \"y\""), "{stdout}");
        assert!(stdout.contains("[2/3] false"), "{stdout}");
        assert!(stdout.contains("failed with exit code 1"), "{stdout}");
        assert!(!stdout.contains("NEVER"), "step 3 must not run after a failure:\n{stdout}");
        assert!(stdout.contains("Action stopped (exit code 1)"), "{stdout}");

        // stop_on_error = false: all three run, but the action still ends as failed
        a.stop_on_error = false;
        std::fs::write(&path, wsl_script(&group(), &a, "Ubuntu")).unwrap();
        // run from the folder with a relative name: a native Windows process cannot hand
        // an MSYS bash a C:\... path
        let out = bash().arg("run.sh").current_dir(&base).output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        assert_eq!(out.status.code(), Some(1), "{stdout}");
        assert!(stdout.contains("NEVER"), "{stdout}");
        assert!(stdout.contains("Action finished with errors (exit code 1)"), "{stdout}");
        assert!(!stdout.contains("Action finished successfully"), "{stdout}");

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
        assert_eq!(out.status.code(), Some(3), "{stdout}");
        assert!(stdout.contains("NEVER"), "{stdout}");
        assert!(stdout.contains("Action finished with errors (exit code 3)"), "{stdout}");
        assert!(!stdout.contains("Action finished successfully"), "{stdout}");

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
            run_id: "run-test-1".into(),
            script_path: PathBuf::from(r"C:\x\run.ps1"),
            result_path: PathBuf::from(r"C:\x\run-test-1.result"),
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

    #[test]
    fn wsl_script_runs_commands_after_bare_ssh_on_the_remote() {
        let mut a = action(&["ssh example-host", "cd ~/example-project", "bin/server update"]);
        a.wsl = true;
        let s = wsl_script(&group(), &a, "Ubuntu");
        // one step: the login line, with the rest of the lines sent to ssh as the remote script
        assert!(s.contains("[1/1] ssh example-host"), "{s}");
        assert!(
            s.contains(
                "    ssh -t example-host '\"$SHELL\" -lic '\\''set -e\ncd ~/example-project\nbin/server update'\\'''\n"
            ),
            "{s}"
        );
        // the remote script runs in an interactive login shell so the host's rc files (PATH) load
        assert_eq!(
            remote_shell_command("set -e\nuptime"),
            "\"$SHELL\" -lic 'set -e\nuptime'"
        );
        // the following lines never run locally
        assert!(!s.contains("\n    cd ~/example-project\n"), "{s}");
        assert!(!s.contains("\n    bin/server update\n"), "{s}");
        assert_eq!(s.matches("__pp_step_rc=$?").count(), 1);
    }

    #[test]
    fn bare_ssh_keeps_options_and_quotes_the_remote_script() {
        let mut a = action(&[
            "ssh -p 2222 -o 'UserKnownHostsFile=/dev/null' deploy@host",
            "echo 'x'",
            "uptime",
        ]);
        a.wsl = true;
        let s = wsl_script(&group(), &a, "Ubuntu");
        assert_eq!(remote_shell_command("echo 'x'"), "\"$SHELL\" -lic 'echo '\\''x'\\'''");
        assert!(
            s.contains(&format!(
                "    ssh -p 2222 -o 'UserKnownHostsFile=/dev/null' -t deploy@host {}\n",
                bash_sq(&remote_shell_command("set -e\necho 'x'\nuptime"))
            )),
            "{s}"
        );

        // an explicit -t/-T is kept as-is, never duplicated
        a.commands = vec!["ssh -t deploy@host".into(), "uptime".into()];
        let s = wsl_script(&group(), &a, "Ubuntu");
        assert!(
            s.contains("    ssh -t deploy@host '\"$SHELL\" -lic '\\''set -e\nuptime'\\'''\n"),
            "{s}"
        );
    }

    #[test]
    fn ssh_line_with_remote_command_or_last_is_left_alone() {
        // a remote command on the ssh line returns on its own, so the next line stays local
        let mut a = action(&["ssh deploy@host \"cd /srv && git pull\"", "echo local"]);
        a.wsl = true;
        let s = wsl_script(&group(), &a, "Ubuntu");
        assert!(s.contains("[1/2] ssh deploy@host \"cd /srv && git pull\""), "{s}");
        assert!(s.contains("[2/2] echo local"), "{s}");
        assert!(s.contains("    ssh deploy@host \"cd /srv && git pull\"\n"), "{s}");
        assert!(s.contains("    echo local\n"), "{s}");
        assert!(!s.contains("-t "), "{s}");

        // a bare ssh as the last line stays an interactive session
        a.commands = vec!["echo before".into(), "ssh deploy@host".into()];
        let s = wsl_script(&group(), &a, "Ubuntu");
        assert_eq!(s.matches("ssh deploy@host").count(), 2); // label + command, no -t
        assert!(s.contains("    ssh deploy@host\n"), "{s}");
    }

    #[test]
    fn stop_on_error_off_drops_set_e_in_remote_script() {
        let mut a = action(&["ssh example-host", "false", "echo done"]);
        a.wsl = true;
        a.stop_on_error = false;
        let s = wsl_script(&group(), &a, "Ubuntu");
        // each remote line is run through __pp_step so a failure is remembered
        // while the rest still runs, and the session exits with the first failure
        assert!(s.contains("__pp_step"), "{s}");
        assert!(s.contains("exit $__pp_fail"), "{s}");
        assert!(!s.contains("set -e"), "{s}");
        assert_eq!(
            remote_body(&["false".into(), "echo done".into()], false),
            "__pp_fail=0\n__pp_step() { eval \"$1\"; __pp_rc=$?; if [ $__pp_rc -ne 0 ] && [ $__pp_fail -eq 0 ]; then __pp_fail=$__pp_rc; fi; return 0; }\n__pp_step 'false'\n__pp_step 'echo done'\nexit $__pp_fail"
        );
    }

    #[test]
    fn native_script_groups_bare_ssh_too() {
        let a = action(&["ssh deploy@host", "cd /srv/app", "git pull"]);
        let s = native_script(&group(), &a);
        assert!(s.contains("[1/1] ssh deploy@host"), "{s}");
        assert!(
            s.contains("    ssh -t deploy@host '\"$SHELL\" -lic ''set -e\ncd /srv/app\ngit pull'''\n"),
            "{s}"
        );
        assert_eq!(s.matches("$__pp_step_rc = $LASTEXITCODE").count(), 1);
    }

    #[test]
    fn disabled_ssh_line_skips_its_whole_block_in_both_generators() {
        let mut a = action(&["echo before", "ssh example-host", "echo remote-one", "echo remote-two"]);
        a.commands[1].enabled = false;
        assert_eq!(clean_commands(&a), vec!["echo before"]);
        let s = native_script(&group(), &a);
        assert!(s.contains("[1/1] echo before"), "{s}");
        assert!(!s.contains("ssh"), "disabled ssh line must not be emitted:\n{s}");
        assert!(!s.contains("remote-one"), "block line ran locally:\n{s}");
        assert!(!s.contains("remote-two"), "block line ran locally:\n{s}");

        let mut w = action(&["echo before", "ssh example-host", "echo remote-one", "echo remote-two"]);
        w.wsl = true;
        w.commands[1].enabled = false;
        let s = wsl_script(&group(), &w, "Ubuntu");
        assert!(s.contains("[1/1] echo before"), "{s}");
        assert!(!s.contains("ssh"), "disabled ssh line must not be emitted:\n{s}");
        assert!(!s.contains("remote-one"), "block line ran locally:\n{s}");
        assert!(!s.contains("remote-two"), "block line ran locally:\n{s}");
    }

    #[test]
    fn action_with_only_a_disabled_ssh_block_has_no_steps() {
        let mut a = action(&["ssh example-host", "echo remote"]);
        a.commands[0].enabled = false;
        assert!(clean_commands(&a).is_empty());
        let s = native_script(&group(), &a);
        assert!(!s.contains("ssh"), "{s}");
        assert!(!s.contains("echo remote"), "{s}");
        assert!(!s.contains("[1/"), "{s}");
    }

    #[test]
    fn disabled_command_inside_ssh_block_is_skipped_remotely() {
        let mut a = action(&["ssh example-host", "echo one", "echo skip-me", "echo two"]);
        a.wsl = true;
        a.commands[2].enabled = false;
        let s = wsl_script(&group(), &a, "Ubuntu");
        assert!(s.contains("set -e\necho one\necho two"), "{s}");
        assert!(!s.contains("skip-me"), "{s}");
        assert_eq!(s.matches("__pp_step_rc=$?").count(), 1);
    }

    #[test]
    fn display_plan_frames_ssh_blocks_and_matches_execution() {
        let cmds: Vec<ConfigCommand> = vec![
            "echo local".into(),
            "ssh -p 2222 deploy@example-host".into(),
            "cd /srv/app".into(),
            "git pull".into(),
        ];
        assert_eq!(
            display_plan(&cmds),
            vec![
                DisplayItem::Local(0),
                DisplayItem::SshBlock {
                    ssh: 1,
                    host: "deploy@example-host".into(),
                    commands: vec![2, 3],
                },
            ]
        );
        assert_eq!(ssh_block_header("deploy@example-host"), "On: deploy@example-host (SSH)");

        // a disabled ssh line still shows its block header so its skipped lines are clear
        let mut disabled = cmds.clone();
        disabled[1].enabled = false;
        assert_eq!(
            display_plan(&disabled)[1],
            DisplayItem::SshBlock {
                ssh: 1,
                host: "deploy@example-host".into(),
                commands: vec![2, 3],
            }
        );

        // ssh with a remote command, or a bare ssh as the last line, stays a local row
        let one_off: Vec<ConfigCommand> = vec!["ssh deploy@host \"uptime\"".into(), "echo local".into()];
        assert_eq!(display_plan(&one_off), vec![DisplayItem::Local(0), DisplayItem::Local(1)]);
        let last: Vec<ConfigCommand> = vec!["echo before".into(), "ssh deploy@host".into()];
        assert_eq!(display_plan(&last), vec![DisplayItem::Local(0), DisplayItem::Local(1)]);
    }

    #[test]
    fn wsl_script_disabled_ssh_block_never_runs_locally() {
        if !have_bash() {
            return;
        }
        let base = std::env::temp_dir().join(format!("pp-disabled-ssh-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let path = base.join("run.sh");
        let mut a = action(&["echo LOCAL_OK", "ssh example-host", "echo REMOTE_SHOULD_NOT_RUN"]);
        a.wsl = true;
        a.keep_open = false;
        a.commands[1].enabled = false;
        std::fs::write(&path, wsl_script(&group(), &a, "Ubuntu")).unwrap();
        let out = bash().arg("run.sh").current_dir(&base).output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        assert_eq!(out.status.code(), Some(0), "{stdout}");
        assert!(stdout.contains("LOCAL_OK"), "{stdout}");
        assert!(!stdout.contains("REMOTE_SHOULD_NOT_RUN"), "{stdout}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn ssh_exit_closes_the_block_and_later_lines_run_normally() {
        let a = action(&["echo before", "ssh example-host", "cd /srv/app", "exit", "echo after"]);
        let s = native_script(&group(), &a);
        assert!(s.contains("[1/3] echo before"), "{s}");
        assert!(s.contains("[2/3] ssh example-host"), "{s}");
        assert!(s.contains("[3/3] echo after"), "{s}");
        assert!(s.contains("set -e\ncd /srv/app'''"), "{s}");
        assert!(!s.contains("/srv/app\nexit"), "closing exit must not be sent to the remote shell:\n{s}");
        assert!(s.contains("    echo after\n"), "line after exit must be a local step:\n{s}");
        assert!(!s.contains("exit\necho after"), "line after exit leaked into remote body:\n{s}");
        assert_eq!(s.matches("$__pp_step_rc = $LASTEXITCODE").count(), 3);

        let mut w = a.clone();
        w.wsl = true;
        let s = wsl_script(&group(), &w, "Ubuntu");
        assert!(s.contains("[1/3] echo before"), "{s}");
        assert!(s.contains("[2/3] ssh example-host"), "{s}");
        assert!(s.contains("[3/3] echo after"), "{s}");
        assert!(s.contains("set -e\ncd /srv/app'"), "{s}");
        assert!(!s.contains("\nexit'"), "closing exit must not be sent to the remote shell:\n{s}");
        assert!(s.contains("    echo after\n"), "line after exit must be a local step:\n{s}");
        assert!(!s.contains("exit\necho after"), "line after exit leaked into remote body:\n{s}");
        assert_eq!(s.matches("__pp_step_rc=$?").count(), 3);
    }

    #[test]
    fn stray_local_exit_finishes_the_action_and_writes_the_result() {
        if !have_bash() || !have("powershell.exe", "-NoLogo") {
            return;
        }
        // Same shape as a real action: two ssh blocks closed with exit, plus a
        // leftover local exit at the end. The local exit must not terminate the
        // generated script before it records the run result.
        let mut a = action(&[
            "ssh example-host",
            "cd ~/example-project",
            "git pull",
            "bin/server update",
            "exit",
            "ssh example-backup",
            "exit",
            "exit",
        ]);
        a.wsl = true;
        a.keep_open = false;
        a.stop_on_error = false;
        let steps = build_steps(&clean_commands(&a));
        assert_eq!(steps.len(), 2);
        assert!(matches!(&steps[1], Step::Remote { commands, .. } if commands.is_empty()));
        let s = wsl_script_for_run(&group(), &a, "Ubuntu", Some("run.result"));
        assert!(!s.contains("    exit\n"), "local exit must not be emitted:\n{s}");

        let base = std::env::temp_dir().join(format!("pp-stray-exit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("run.sh"), &s).unwrap();
        std::fs::write(
            base.join("driver.sh"),
            "ssh() { return 0; }\n. ./run.sh\n",
        )
        .unwrap();
        let out = bash()
            .arg("driver.sh")
            .current_dir(&base)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        assert_eq!(out.status.code(), Some(0), "{stdout}");
        let result = std::fs::read_to_string(base.join("run.result"))
            .expect("run result file must be written despite the stray exit");
        assert_eq!(crate::runs::parse_result(&result).map(|(c, _)| c), Some(0), "{result}");

        // Native (PowerShell) actions get the same protection.
        let mut n = action(&["Write-Output done", "exit"]);
        n.keep_open = false;
        let result_path = base.join("native.result");
        let s = native_script_for_run(&group(), &n, Some(&result_path.to_string_lossy()));
        std::fs::write(base.join("run.ps1"), &s).unwrap();
        let out = std::process::Command::new("powershell.exe")
            .args(["-NoLogo", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(base.join("run.ps1"))
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0));
        let result = std::fs::read_to_string(&result_path)
            .expect("native run result file must be written despite the stray exit");
        assert_eq!(crate::runs::parse_result(&result).map(|(c, _)| c), Some(0), "{result}");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn closing_ssh_exit_is_only_a_block_delimiter() {
        let a = action(&["ssh example-host", "cd /srv/app", "exit"]);
        let steps = build_steps(&clean_commands(&a));
        assert_eq!(steps.len(), 1);
        match &steps[0] {
            Step::Remote { commands, .. } => assert_eq!(commands, &vec!["cd /srv/app".to_string()]),
            _ => panic!("expected a remote step"),
        }
        // stop-on-error off: an earlier failure is still reported even when the
        // block ends with a closing exit marker (the closing exit is not wrapped
        // in __pp_step, and the body's final `exit $__pp_fail` still runs).
        let mut b = action(&["ssh example-host", "false", "exit"]);
        b.wsl = true;
        b.stop_on_error = false;
        let cmds = match &build_steps(&clean_commands(&b))[0] {
            Step::Remote { commands, .. } => commands.clone(),
            _ => panic!("expected a remote step"),
        };
        assert_eq!(cmds, vec!["false".to_string()]);
        let body = remote_body(&cmds, false);
        assert!(body.contains("__pp_step 'false'"), "{body}");
        assert!(!body.contains("'exit'"), "{body}");
        assert_eq!(body.matches("exit $__pp_fail").count(), 1, "{body}");
    }

    #[test]
    fn disabled_ssh_block_stops_at_exit_so_later_lines_still_run() {
        let mut a = action(&["echo before", "ssh example-host", "echo remote", "exit", "echo after"]);
        a.commands[1].enabled = false;
        assert_eq!(clean_commands(&a), vec!["echo before", "echo after"]);
        let s = native_script(&group(), &a);
        assert!(s.contains("[1/2] echo before"), "{s}");
        assert!(s.contains("[2/2] echo after"), "{s}");
        assert!(!s.contains("ssh"), "{s}");
        assert!(!s.contains("echo remote"), "{s}");

        let mut w = a.clone();
        w.wsl = true;
        let s = wsl_script(&group(), &w, "Ubuntu");
        assert!(s.contains("[1/2] echo before"), "{s}");
        assert!(s.contains("[2/2] echo after"), "{s}");
        assert!(!s.contains("ssh"), "{s}");
        assert!(!s.contains("echo remote"), "{s}");
    }

    #[test]
    fn disabled_exit_inside_ssh_block_does_not_close_it() {
        let mut a = action(&["ssh example-host", "echo one", "exit", "echo two"]);
        a.commands[2].enabled = false;
        assert_eq!(clean_commands(&a), vec!["ssh example-host", "echo one", "echo two"]);
        let s = native_script(&group(), &a);
        assert!(s.contains("[1/1] ssh example-host"), "{s}");
        assert!(s.contains("set -e\necho one\necho two"), "{s}");
        assert!(!s.contains("\n    echo two\n"), "still-remote line must not run locally:\n{s}");
    }

    #[test]
    fn display_plan_closes_ssh_blocks_at_exit_and_keeps_later_rows_local() {
        let cmds: Vec<ConfigCommand> = vec![
            "echo local".into(),
            "ssh example-host".into(),
            "cd /srv/app".into(),
            "exit".into(),
            "echo between".into(),
            "ssh other-host".into(),
            "uptime".into(),
            "exit 0".into(),
            "echo end".into(),
        ];
        assert_eq!(
            display_plan(&cmds),
            vec![
                DisplayItem::Local(0),
                DisplayItem::SshBlock {
                    ssh: 1,
                    host: "example-host".into(),
                    commands: vec![2, 3],
                },
                DisplayItem::Local(4),
                DisplayItem::SshBlock {
                    ssh: 5,
                    host: "other-host".into(),
                    commands: vec![6, 7],
                },
                DisplayItem::Local(8),
            ]
        );

        // a disabled ssh block still ends at its exit, so what follows is local
        let mut disabled = vec![
            "ssh example-host".into(),
            "echo remote".into(),
            "exit".into(),
            "echo after".into(),
        ];
        disabled[0] = ConfigCommand { text: "ssh example-host".into(), enabled: false };
        assert_eq!(
            display_plan(&disabled),
            vec![
                DisplayItem::SshBlock {
                    ssh: 0,
                    host: "example-host".into(),
                    commands: vec![1, 2],
                },
                DisplayItem::Local(3),
            ]
        );
    }

    #[test]
    fn wsl_script_sends_remote_lines_through_ssh_and_propagates_its_exit_code() {
        if !have_bash() {
            return;
        }
        let base = std::env::temp_dir().join(format!("pp-ssh-script-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let path = base.join("run.sh");

        let mut a = action(&["ssh example-host", "cd ~/example-project", "bin/server update"]);
        a.wsl = true;
        a.keep_open = false;
        std::fs::write(&path, wsl_script(&group(), &a, "Ubuntu")).unwrap();
        // fake ssh: prints argv, fails with 7 when the remote script mentions "fail".
        // Written to a driver script so no quoting is lost on the way to bash.
        let driver = base.join("driver.sh");
        std::fs::write(
            &driver,
            concat!(
                "ssh() { printf 'ARGS:'; for x in \"$@\"; do printf '<%s>' \"$x\"; done; printf '\\n'; ",
                "case \"$*\" in *fail*) return 7 ;; esac; return 0; }\n",
                ". ./run.sh\n"
            ),
        )
        .unwrap();
        let out = bash().arg("driver.sh").current_dir(&base).output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        assert_eq!(out.status.code(), Some(0), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
        assert!(
            stdout.contains(
                "ARGS:<-t><example-host><\"$SHELL\" -lic 'set -e\ncd ~/example-project\nbin/server update'>"
            ),
            "{stdout}"
        );
        assert!(stdout.contains("[1/1] ssh example-host"), "{stdout}");
        assert!(stdout.contains("Action finished successfully"), "{stdout}");

        // a failing remote command stops the action with ssh's exit code
        a.commands = vec!["ssh example-host".into(), "cd ~/example-project".into(), "fail-here".into(), "echo NEVER".into()];
        std::fs::write(&path, wsl_script(&group(), &a, "Ubuntu")).unwrap();
        let out = bash().arg("driver.sh").current_dir(&base).output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        assert_eq!(out.status.code(), Some(7), "{stdout}");
        assert!(stdout.contains("failed with exit code 7"), "{stdout}");
        assert!(stdout.contains("Action stopped (exit code 7)"), "{stdout}");
        // echo NEVER is part of the remote script, not a locally run step
        assert!(!stdout.contains("[2/"), "{stdout}");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn native_script_writes_result_file_before_keep_open_and_marks_any_failure() {
        if !have("powershell.exe", "-NoLogo") {
            return;
        }
        let base = std::env::temp_dir().join(format!("pp-native-result-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let script_path = base.join("run.ps1");
        let result_path = base.join("run.result");
        let result_str = result_path.to_string_lossy().to_string();

        // keep-open stays on, but the result must be written before the Read-Host pause
        let mut a = action(&["Write-Output ok", "cmd /c exit 4", "Write-Output NEVER"]);
        a.keep_open = true;
        let s = native_script_for_run(&group(), &a, Some(&result_str));
        assert!(s.find("WriteAllText").unwrap() < s.find("Read-Host").unwrap(), "{s}");

        // stop-on-error on: stops at the failing step, writes exit code 4
        a.keep_open = false;
        std::fs::write(&script_path, native_script_for_run(&group(), &a, Some(&result_str))).unwrap();
        let out = std::process::Command::new("powershell.exe")
            .args(["-NoLogo", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&script_path)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(4));
        assert!(!String::from_utf8_lossy(&out.stdout).contains("NEVER"));
        let (code, ts) = crate::runs::parse_result(&std::fs::read_to_string(&result_path).unwrap()).unwrap();
        assert_eq!(code, 4);
        assert!(ts > 0);

        // stop-on-error off: later commands still run, result still records failed
        a.stop_on_error = false;
        a.commands = vec![
            crate::config::Command::new("Write-Output ok"),
            crate::config::Command::new("cmd /c exit 4"),
            crate::config::Command::new("Write-Output AFTER"),
        ];
        let _ = std::fs::remove_file(&result_path);
        std::fs::write(&script_path, native_script_for_run(&group(), &a, Some(&result_str))).unwrap();
        let out = std::process::Command::new("powershell.exe")
            .args(["-NoLogo", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&script_path)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        assert_eq!(out.status.code(), Some(4), "{stdout}");
        assert!(stdout.contains("AFTER"), "{stdout}");
        assert!(stdout.contains("Action finished with errors (exit code 4)"), "{stdout}");
        let (code, _) = crate::runs::parse_result(&std::fs::read_to_string(&result_path).unwrap()).unwrap();
        assert_eq!(code, 4);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn wsl_script_writes_result_file_before_keep_open_and_marks_any_failure() {
        if !have_bash() {
            return;
        }
        let base = std::env::temp_dir().join(format!("pp-wsl-result-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let script_path = base.join("run.sh");

        let mut a = action(&["echo ok", "false", "echo AFTER"]);
        a.wsl = true;
        a.stop_on_error = false;
        a.keep_open = true;
        let s = wsl_script_for_run(&group(), &a, "Ubuntu", Some("run.result"));
        assert!(s.find("mv -f").unwrap() < s.find("exec bash -i").unwrap(), "{s}");

        a.keep_open = false;
        std::fs::write(&script_path, wsl_script_for_run(&group(), &a, "Ubuntu", Some("run.result"))).unwrap();
        let out = bash()
            .arg("run.sh")
            .current_dir(&base)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        assert_eq!(out.status.code(), Some(1), "{stdout}");
        assert!(stdout.contains("AFTER"), "{stdout}");
        assert!(stdout.contains("Action finished with errors (exit code 1)"), "{stdout}");
        let (code, ts) = crate::runs::parse_result(&std::fs::read_to_string(base.join("run.result")).unwrap()).unwrap();
        assert_eq!(code, 1);
        assert!(ts > 0);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn remote_body_without_set_e_runs_every_line_and_exits_with_first_failure() {
        if !have_bash() {
            return;
        }
        let base = std::env::temp_dir().join(format!("pp-remote-body-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let path = base.join("remote.sh");
        let body = remote_body(&["false".into(), "echo AFTER".into()], false);
        std::fs::write(&path, format!("#!/usr/bin/env bash\n{body}\n")).unwrap();
        let out = bash()
            .arg("remote.sh")
            .current_dir(&base)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        assert_eq!(out.status.code(), Some(1), "{stdout}");
        assert!(stdout.contains("AFTER"), "{stdout}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn ssh_step_writes_the_remote_exit_code_to_the_result_file() {
        if !have_bash() {
            return;
        }
        let base = std::env::temp_dir().join(format!("pp-ssh-result-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let path = base.join("run.sh");
        let mut a = action(&["ssh example-host", "cd ~/example-project", "fail-here", "echo NEVER"]);
        a.wsl = true;
        a.keep_open = false;
        std::fs::write(
            &path,
            wsl_script_for_run(&group(), &a, "Ubuntu", Some("run.result")),
        )
        .unwrap();
        let driver = base.join("driver.sh");
        std::fs::write(
            &driver,
            concat!(
                "ssh() { case \"$*\" in *fail*) return 7 ;; esac; return 0; }\n",
                ". ./run.sh\n"
            ),
        )
        .unwrap();
        let out = bash()
            .arg("driver.sh")
            .current_dir(&base)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        assert_eq!(out.status.code(), Some(7), "{stdout}");
        let (code, _) = crate::runs::parse_result(&std::fs::read_to_string(base.join("run.result")).unwrap()).unwrap();
        assert_eq!(code, 7);
        let _ = std::fs::remove_dir_all(&base);
    }
}
