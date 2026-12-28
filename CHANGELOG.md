# Changelog

All notable changes to PullPilot are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/). Add new entries under `[Unreleased]` using the headings Added / Changed / Fixed / Removed.

## [Unreleased]

### Added
- Drag-and-drop reordering in the editor sidebar and command list: drag a group heading's grip to reorder groups, drag an action's grip to reorder it or move it to another group, and drag a command's grip to reorder commands. **Alt+Up/Down** still reorders the selected action (crossing group boundaries at the edges) or the focused command. A drop indicator line shows where the item will land.
- **Undo** notice after deleting a group, action or command: it appears near the bottom of the window for a few seconds and restores the deleted item (with its position, commands and settings) when clicked.
- Hover/focus-only row buttons: the sidebar group delete button and the command duplicate/delete buttons appear when the pointer hovers the row or the row has keyboard focus, with their space always reserved so the layout never shifts.
- Group headings in the sidebar are plain text headings; double-click one to rename it in place (Enter/blur commits, Escape cancels).
- Per-command enable/disable checkbox in the editor: an unchecked command stays in the list (dimmed) but is skipped by both the PowerShell and bash script generators. In `config.json` an enabled command stays a plain string and a disabled one is stored as `{"text": "...", "enabled": false}`; both forms load.
- Search box above the sidebar actions list, matching group names, action names and command text (case-insensitive).
- Duplicate command: a button on each command row and a right-click menu on command rows (**Duplicate command**, **Delete command**). A duplicate is inserted right below the original and keeps its enabled state. **Ctrl+D** while a command's text box is focused duplicates that command.
- **Duplicate action** button in the action editor header (and the sidebar right-click menu, formerly **Duplicate**): copies the action with all its commands and settings, gives it a new id and names it `<name> (copy)` (`(copy 2)`, `(copy 3)` for further copies), inserts it right below the original and selects it.
- Icon buttons across the editor (duplicate, move up/down, delete, add) now use the Phosphor icon set (`egui-phosphor` 0.7, matching egui 0.29) with tooltips on every icon button.
- MIT license (`LICENSE`) with `license = "MIT"` in `Cargo.toml` and a License section in the README.
- SSH blocks: a bare `ssh [options] host` line followed by more command lines now runs those lines on the remote host in one interactive login shell (`ssh -t user@host '"$SHELL" -lic …'`) instead of blocking in an interactive session. `-t` is inserted unless `-t`/`-T` is already present; with *Stop on first error* on, the remote script starts with `set -e` and ssh's exit code fails the action. Works for local (PowerShell) and WSL (bash) actions.

### Changed
- The sidebar and editor now use the term **Group** consistently: the sidebar title is **Groups**, the editor header says **Group:**, and the seeded example is **Example group** (no more "Projects" / "Project" wording in the UI).
- The editor now shows each SSH block visually: a framed group headed `On: <host> (SSH)` containing the ssh line and its commands indented below, while local commands stay unframed. A disabled ssh line dims the header and explains in a tooltip that its commands are skipped.
- Unchecked commands are dimmed more strongly, and disabling an ssh line dims the whole block below it (including still-checked sub-commands, with a tooltip explaining they are skipped).
- An `exit` line (`exit`, `exit 0`, `exit;`) closes an SSH block: it runs as the last remote command and the lines after it are treated as ordinary local commands again (or the start of another SSH block). Disabling an ssh line skips its block only up to the enabled `exit`, so later lines still run; a disabled `exit` does not close the block.
- The action field previously labelled **Working directory** is now **Local directory**, since it applies to local lines before the first SSH block (the `cwd` config key is unchanged).
- The **Delete action** button moved from the sidebar action row into the action editor page (still with a confirmation prompt), so the sidebar is for picking actions and the editor is where an action is edited or removed.
- **Run action** now shows a green play icon (in the sidebar right-click menu and the bottom run bar); the **Delete action** button is ~25% taller so it sits better beside the action name field.
- The seeded example group is now generic (`Example project` / `g_example`, working directory `~/example-project`) instead of a project-specific name, so a first-run config makes sense for any user.

### Fixed
- `scripts\package.ps1` no longer relies on the scoop `ISCC.exe` shim (which can fail with "Could not create process" when launched from the app's terminal): it prefers the real `scoop\apps\inno-setup\current\ISCC.exe` (using `USERPROFILE`, `HOME` or `HOMEDRIVE`/`HOMEPATH`) and resolves any scoop shim it finds to its `.shim` target before running it, keeping the standard Inno Setup install paths as fallbacks.
- Disabling a bare `ssh host` line now skips its entire block: the lines below it are no longer emitted as local commands in either the PowerShell or the bash script (previously they ran locally after the ssh line was filtered out). Covered by generator tests in both shells plus a real bash execution test.
- The sidebar search box no longer widens the resizable Projects panel when the "Clear" button appears: the button and field are laid out right-to-left in one row so the field takes the exact remaining width (panel capped at 520 px). Added a headless egui test asserting the panel width stays stable while the search text changes.
- The sidebar search box keeps focus after the first typed character: it now has a stable egui id, so the appearing "Clear" button no longer changes the auto-id and drops focus. Added a headless egui test typing "pull" one character per frame.
- The Start Menu shortcut no longer forces `--gui`: it starts the tray daemon so the tray icon appears; if PullPilot is already running, launching it again opens or focuses the editor instead of exiting silently.
- **Quit PullPilot** in the tray menu now also closes an open editor window (posted as `WM_CLOSE` so a pending config save is flushed first) instead of leaving the GUI process running.
- `--gui` now only focuses a window owned by `pullpilot.exe`; another application whose title contains "PullPilot" (for example an editor opened on the repo folder) can no longer swallow the editor launch.

## [0.1.0] - 2026-12-27

### Added
- Win32 tray daemon (`Shell_NotifyIconW` v4) with a context menu built from `config.json` (*Open PullPilot*, one submenu per group, *Start with Windows*, *Quit*), single instance, ~2 MB private memory.
- egui editor (`pullpilot.exe --gui`, separate process): groups → actions → ordered commands, *Run in WSL* toggle with optional distro override, working directory, *Stop on first error*, *Keep tab open*; autosaves to `%APPDATA%\PullPilot\config.json` with atomic writes (a corrupt file is kept as `config.invalid-<timestamp>.json` and a fresh one is seeded).
- Action runner: writes a `run-*.ps1` / `run-*.sh` script to `%LOCALAPPDATA%\PullPilot\runs\` and launches it in Windows Terminal (`wt -w new` or `wt -w 0`) — local actions in PowerShell 5.1, WSL actions in bash via a configurable template — with pruning of old run scripts.
- Autostart through `HKCU\…\Run` (`--autostart [on|off]`), CLI helpers (`--list`, `--print-script`, `--run-action`, `--version`, `--help`) and `PULLPILOT_HOME` to relocate config/data for tests.
- Per-user Inno Setup installer, icon generator (`scripts/make_icon.py`), `scripts/package.ps1` producing `dist\PullPilot-Setup-0.1.0.exe`.
- 30 tests, including end-to-end execution of generated PowerShell and bash scripts (step order, stop-on-error, exit codes).
