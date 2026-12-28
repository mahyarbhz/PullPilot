# PullPilot

A tiny Windows tray app that runs your pull / restart / server-update routines in Windows Terminal.

- Lives in the system tray (Windows 11 keeps new icons in the hidden-icons chevron; drag it to the taskbar if you prefer it visible) and starts with Windows.
- Right-click the tray icon to **open the editor**, **run an action directly** (one submenu per group), toggle **Start with Windows**, or **Quit**.
- **Groups → actions → commands.** An action runs its commands strictly one after another, checking the exit code after each line.
- Commands are plain shell lines: **PowerShell** for local actions, **bash** for actions with the **Run in WSL** toggle (wrapped with an editable WSL command template), and SSH works like any other command because it runs in a real terminal. A bare `ssh host` line with more commands below it runs those commands on the remote host in one session; disabling the `ssh` line skips that whole block.
- Shipped example actions: Example group → *Pull*, *Restart* (WSL) and Example server → *Server Update* (SSH).

## Memory footprint

Measured on Windows 11 x64 (release build):

| Process | What | Memory |
|---|---|---|
| Tray daemon (always running) | hidden Win32 window + `Shell_NotifyIconW`, no GUI toolkit initialised | **~2.0 MB private**; working set 0.3–4.6 MB (trimmed with `SetProcessWorkingSetSize` at startup); 4 threads, ~150 handles, 0 % CPU (blocked in `GetMessage`) |
| GUI (`pullpilot.exe --gui`, only while the window is open) | egui/glow window | ~60–90 MB; the process exits when you close the window, so the daemon is back to its baseline |
| Running an action | just writes a script and spawns `wt.exe`, then forgets it | ~0 |

Binary: 4.1 MB exe, 3.9 MB installer. No runtime dependencies (no .NET, no WebView2, no Node, no Python).

## Requirements

- Windows 10/11 x64
- Windows Terminal (`wt.exe`) recommended — without it actions fall back to a plain console window
- WSL only if you use WSL actions
- To build: Rust stable (built with the default `x86_64-pc-windows-gnu` toolchain). `build.rs` calls `windres` (MSYS2) to embed the icon, version info and DPI-aware manifest; if `windres` is missing the build still succeeds, only the exe icon is skipped.
- For the installer: Inno Setup (`scoop install inno-setup`)

> `.cargo/config.toml` points Cargo at the `rsproxy.cn` mirror because `index.crates.io` / `static.crates.io` can be unreachable on some networks. Delete that file if direct crates.io access works for you.

## Build and install

```powershell
# portable exe -> target\release\pullpilot.exe (just run it)
cargo build --release

# release + installer -> dist\PullPilot-Setup-0.1.0.exe
powershell -ExecutionPolicy Bypass -File scripts\package.ps1
```

The installer is per-user (no admin prompt):

- installs to `%LOCALAPPDATA%\Programs\PullPilot`
- Start Menu shortcut **PullPilot** (starts the tray daemon; if it is already running, opens or focuses the editor) and an uninstaller
- optional task **Start PullPilot automatically when I sign in** (default on) → `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\PullPilot`
- uninstall removes the files, shortcuts and the Run entry; `%APPDATA%\PullPilot\config.json` is kept

Silent install for scripting: `PullPilot-Setup-0.1.0.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /TASKS=autostart` (omit `/TASKS=autostart` to skip the startup entry).

## Using PullPilot

- Launch `pullpilot.exe` (no arguments): single instance, stays in the tray. A second launch exits silently.
- **Left-click** the tray icon → open the editor. If it is already open it is brought to the front.
- **Right-click** → menu:
  - **Open PullPilot** (default item, Enter)
  - one submenu per group → click an action to run it immediately
  - **Start with Windows** (checkmark reflects the real registry state)
  - **Quit PullPilot** (closes the editor window if open and removes the tray icon)
- **Editor → Actions**:
  - left: search box (filters groups and actions by group name, action name or command text); groups are shown as headings (double-click a heading to rename it), with drag handles to reorder groups and delete (on hover, with confirmation); each group lists its actions with drag handles (drag an action to reorder it or move it to another group, or **Alt+Up/Down** on the selected action), a hover-only play button to run that action, a compact last-run label (`14:32 ok`, `14:32 failed`, or `running`) after an action has run, right-click menu (**Duplicate action**, **Run action**) and **Add action**; **Ctrl+Enter** runs the selected action from anywhere in the editor, and **Ctrl+K** opens a search palette over all actions (matches group name, action name or command text — Up/Down moves, Enter runs, Esc closes, or click a result)
  - right: action name with a **…** menu (**Duplicate action** — copies the action, its commands and settings, named `<name> (copy)` — and **Delete action**, with confirmation); a one-line summary of how the action runs with an **Edit** toggle that expands aligned fields for **Run in WSL** (+ optional distro override), **Local directory**, **Stop on first error** and **Keep terminal tab open when done**; ordered commands list — each row has a checkbox to skip that command without deleting it, a drag handle to reorder it (or **Alt+Up/Down** while its text box is focused), a duplicate button (also **Ctrl+D** while the command's text box is focused) and a right-click menu (**Duplicate command**, **Delete command**), plus duplicate/delete row buttons that appear on hover or keyboard focus without shifting the layout; all icon buttons use the same Phosphor icon set and have tooltips. **Enter** in a command row adds a new row below the caret, and pasting multi-line text creates one row per line. Local commands are unframed; each SSH block is shown in a framed group with an **On: host (SSH)** header, its ssh line and the commands that run on that host. Disabled commands are dimmed more strongly, and disabling an ssh line also dims the whole block below it — and **▶ Run action**. The bottom bar shows the selected action's last run status, e.g. `Last run 14:32 · succeeded`, `Last run 14:32 · failed (exit 3)`, or `Running since 14:32…` (hover for the exit code)
  - deleting a group, action or command shows an **Undo** notice for a few seconds; clicking **Undo** restores the deleted item in place
  - changes are saved automatically (`%APPDATA%\PullPilot\config.json`)
- **Editor → Settings**:
  - **Startup**: Start PullPilot when I sign in (HKCU Run key)
  - **Windows Terminal**: open a new window per action (`wt -w new`, default) or reuse the last used window as a new tab (`wt -w 0`)
  - **WSL**: default distro (picked from `wsl.exe -l -q`), WSL template, run-script retention
  - **Files**: config and data folder paths with "Open folder" buttons

### How an action runs

1. The action's non-empty *enabled* commands (unchecked commands are skipped) are written to a script in `%LOCALAPPDATA%\PullPilot\runs\` — `run-*.ps1` (local) or `run-*.sh` (WSL). Old scripts are pruned after N days (default 7).
2. Windows Terminal is opened with a tab titled `PullPilot · Group / Action`:
   - local: `wt -w new new-tab --title … powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File run-….ps1`
   - WSL: `wt -w new new-tab --title … wsl.exe -d Ubuntu -- bash -l /mnt/c/.../run-….sh`
   - the WSL argv comes from the template in Settings (`{distro}` and `{script}` placeholders; default `wsl.exe -d {distro} -- bash -l {script}`)
3. The script echoes `[i/n] command`, runs it, checks the exit code, and on failure either stops (stop-on-error on) or continues. At the end it prints the result and writes a tiny `<run-id>.result` file with the exit code and finish time *before* "Keep tab open" waits for Enter (PowerShell) or drops into `bash -i` (WSL), so the editor shows the finished status while the tab is still open. With "Stop on first error" off, every command still runs, but the action is reported as **failed** if any command returned a non-zero exit code (including lines sent to a remote SSH host).
4. The editor polls the result file (about every 0.7 s), reconciles it with the "running" record it saved at launch, and shows the last run time and result on the sidebar row and in the bottom run bar. A run still marked "running" with no result after 12 hours is treated as failed. The daemon still does not wait for the terminal; each run is independent, and the last-run map lives in `%LOCALAPPDATA%\PullPilot\last-runs.json`.

Notes:

- Command text is never placed on `wt.exe`'s own command line — it always goes through a script file, so Windows Terminal's `;` command delimiter cannot be triggered by your commands.
- Native actions are PowerShell syntax (Windows PowerShell 5.1 is on every Windows). WSL actions are bash syntax. Remote commands are just commands, e.g. `ssh deploy@host "cd /srv/app && git pull --rebase"`; interactive password/passphrase prompts work because the tab is a real terminal.
- **SSH blocks:** a bare `ssh [options] user@host` line (no remote command on it) with more command lines after it is turned into one ssh step — `ssh -t user@host '"$SHELL" -lic 'set -e` + the following lines — so those lines run on the remote host instead of blocking in an interactive shell or running locally after you exit it. The remote script runs in an interactive login shell of the account's own shell, exactly like a manual `ssh` login, so rc-file PATH entries (pnpm, nvm, rbenv, …) are available. `-t` is added unless the line already has `-t`/`-T`; with *Stop on first error* on, the remote script starts with `set -e` and ssh's exit code stops the action. A bare `ssh host` as the last line stays an ordinary interactive session. **Disabling the ssh line skips its whole block** rather than letting the lines below run locally. An `exit` line (also `exit 0` / `exit;`) **closes the block** and is a PullPilot marker only — it is not sent to the host; the remote shell ends naturally after the commands above it, with the status of those commands, and the lines after `exit` are ordinary commands again (local, or another ssh block). A leftover `exit` outside any SSH block ends the action cleanly without being emitted into the generated script, so the run result is still recorded.
- If a run fails and "Keep tab open" is off, Windows Terminal keeps the tab visible with the non-zero exit code (its default "close on graceful exit" behaviour).

## Configuration

`%APPDATA%\PullPilot\config.json` (pretty-printed; the editor writes it atomically). First run seeds:

```json
{
  "version": 1,
  "settings": {
    "wt_window_mode": "new",
    "default_wsl_distro": "Ubuntu",
    "wsl_template": "wsl.exe -d {distro} -- bash -l {script}",
    "keep_run_scripts_days": 7
  },
  "groups": [
    {
      "id": "g_example",
      "name": "Example group",
      "actions": [
        {
          "id": "a_example_pull",
          "name": "Pull",
          "wsl": true,
          "cwd": "~/example-project",
          "stop_on_error": true,
          "keep_open": true,
          "commands": ["git pull --rebase", "git log -1 --oneline"]
        }
      ]
    }
  ]
}
```

- `wt_window_mode`: `"new"` (`wt -w new`) or `"reuse"` (`wt -w 0`).
- `wsl_distro` per action: `null` = use `default_wsl_distro`.
- `cwd`: optional local directory, applied before the action's steps (`~` / `~/x` expand to `$HOME` for WSL actions; PowerShell paths for local actions). Lines inside an SSH block run on the remote host, so `cwd` only affects local lines before that block (and the ssh client itself).
- Missing fields fall back to defaults. A corrupt `config.json` is moved to `config.invalid-<timestamp>.json` and a fresh example config is seeded (never silently overwritten).
- Set `PULLPILOT_HOME=<dir>` to keep config (`<dir>\config`) and data (`<dir>\data`) somewhere else — used by the tests.

## Command line (scripting / debugging)

The exe is a GUI-subsystem binary, so text output only appears when stdout is redirected/piped (bash, or PowerShell `| Out-Host`).

```
pullpilot                          start the tray daemon
pullpilot --gui                    open the editor window
pullpilot --list                   list groups/actions with ids
pullpilot --print-script ID        print generated script + launch command line (no launch)
pullpilot --run-action ID          run an action through Windows Terminal
pullpilot --autostart [on|off]     show or change the Run-key autostart entry
pullpilot --version | --help
```

## Project layout

```
Cargo.toml, build.rs               build + windres resource embedding (icon, version, manifest)
.cargo/config.toml                 crates.io mirror override (see note above)
src/main.rs                        argument dispatch (tray | --gui | CLI helpers)
src/tray.rs                        Win32 tray icon (Shell_NotifyIconW v4), popup menu, message loop
src/config.rs                      config schema, seed, atomic save, normalization
src/runner.rs                      PowerShell / bash script generation, prepare(), run_action()
src/wsl.rs                         distro listing, template shell-splitting, /mnt path mapping
src/autostart.rs                   HKCU\...\Run get/set/remove
src/gui.rs                         egui editor (runs as a separate process)
src/util.rs                        timestamps, title sanitizing, ICO parsing, logging
assets/pullpilot.ico               generated by scripts/make_icon.py
assets/app.rc, pullpilot.manifest  icon + version resource, PerMonitorV2 DPI manifest
installer/pullpilot.iss            Inno Setup script (per-user, optional autostart task)
scripts/make_icon.py               regenerates the multi-size ICO and preview PNG (stdlib only)
scripts/package.ps1                cargo build --release + ISCC -> dist\
```

## Tests

`cargo test` → 86 tests. Besides unit tests for config, script generation/quoting, SSH block detection, WSL template parsing and `wt` argv they actually execute generated scripts: the PowerShell and bash tests run a step that fails and assert that the next step never ran, the exit code is preserved and ordering/labels are correct; a fake `ssh` shell function checks that the lines after a bare `ssh host` are passed to ssh as the remote script and that ssh's exit code stops the action; disabled `ssh` lines skip their blocks in both generators and in a real bash run; `exit` closes a block so later lines run normally (and a disabled `exit` does not); and the editor's SSH-block display plan maps local rows and framed blocks (including multiple blocks separated by `exit`) to the right command indices. The last-run tests execute generated PowerShell and bash scripts and check that `<run-id>.result` is written before the keep-open wait, records a non-zero code when stop-on-error is off but a command failed, and comes from ssh's exit code for SSH blocks; unit tests cover the last-run store reconciliation/staleness and the status display text/colours. Headless egui tests check Ctrl+D duplication, Ctrl+Enter running the selected action (also from a command field), the Ctrl+K action palette (filtering, arrow selection, Enter runs, Escape closes), the sidebar row run button (hover-only, same label position, runs that row), the run bar keeping the last-run label and launch status from overlapping at narrow widths, hover-only row buttons (same layout when hidden/shown), drag-and-drop of actions between groups and commands within an action, Alt+Up/Down keyboard reordering, double-click group rename, the Undo notice button and selection states (the theme's selected/hover fills and tab underline render while row and tab text never shifts); config tests cover command duplication, drag-and-drop/Alt+arrow move helpers, deletion undo snapshots and the `<name> (copy)` naming. (The bash tests skip themselves if no `bash` is on PATH.)

## Verified behaviour

- Tray icon appears in the hidden-icons overflow; left-click opens the editor; right-click menu shows Open / group submenu / Start with Windows / Quit.
- **Open PullPilot** from the context menu opens the GUI; clicking an action in the group submenu runs it in Windows Terminal (verified by marker files); **Quit** exits the process and removes the icon.
- WSL action: `--run-action` and GUI run both executed bash commands inside Ubuntu via `wt -w new … wsl.exe -d Ubuntu -- bash -l /mnt/c/.../run-*.sh`.
- Stop-on-error and exit codes verified in real PowerShell 5.1 and bash runs, and from the tray/GUI.
- GUI: group creation, action selection, editing pages, Settings page, **Run action** button, autostart checkbox writing/removing the Run key; window fits the screen (work-area clamp) and is DPI-aware.
- Installer: silent install with and without the autostart task, installed copy seeds `%APPDATA%\PullPilot\config.json`, uninstall removes files, shortcuts, Run entry and uninstall entry.
- Not verified: actual sign-in autostart launch (needs a logoff/reboot), and the `-w 0` reuse mode end-to-end (unit-tested argv only).

## Notes and limitations

- No secrets are stored. Config and generated scripts live in your user profile; SSH keys/passphrases are handled by the terminal.
- Local actions run Windows PowerShell 5.1, not PowerShell 7, so every Windows machine can run them.
- WSL scripts are started from a Windows path mapped to `/mnt/<drive>/...`. With modern WSL the path is passed as a single argument, but a Windows user name containing spaces has not been tested.
- The Win32 tray code uses raw `windows` crate bindings; the GUI is egui 0.29 (glow). Both are pinned in `Cargo.toml`.

## Related documents

- [`CHANGELOG.md`](CHANGELOG.md) — version history ([Keep a Changelog](https://keepachangelog.com/en/1.1.0/)).
- [`AGENTS.md`](AGENTS.md) — build/test commands, conventions and host pitfalls for coding agents.

## License

[MIT](LICENSE) © 2026 Mahyar Behzadi
