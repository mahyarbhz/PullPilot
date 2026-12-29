# Changelog

All notable changes to PullPilot are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/). Add new entries under `[Unreleased]` using the headings Added / Changed / Fixed / Removed.

## [Unreleased]

### Added

- GitHub Actions builds Windows installers for version tags and attaches them to published releases.
- Run actions from the sidebar, with `Ctrl+Enter`, or through the `Ctrl+K` search palette. The editor shows each action's last-run status and exit code.
- Search actions, reorder groups and commands by dragging, and drag actions between groups. Double-click a group heading to rename it.
- Disable commands without deleting them, duplicate actions or commands, and undo deletions.
- Run multiple remote commands in one SSH session by placing them below a bare `ssh` line.
- Include the MIT license in the source and installer.

### Changed

- Moved run options into an expandable summary, and moved action duplication and deletion into the editor's action menu.
- Enter splits a command row at the caret. Pasting multiple lines adds one row per line.
- Refreshed the app icon and editor theme. The editor now frames SSH blocks and dims skipped commands.
- An action reports a failure if any command fails, even when **Stop on first error** is off.
- Replaced project-specific examples with generic ones.
- Rewrote the README around installation and first use, with separate user and developer guides.

### Fixed

- Disabling an SSH opener skips the entire remote block instead of running the block locally. An enabled `exit` closes the block; a local `exit` ends the action without skipping the saved run result.
- Drag grips no longer select text, and the sidebar search keeps its focus and width while typing.
- The Start Menu shortcut starts the tray app. Launching again opens the editor. Quitting from the tray closes the editor too, and `--gui` no longer focuses another app with the same window title.
- Packaging resolves Scoop's Inno Setup shim to the actual compiler and rejects mismatched release versions.

## [0.1.0] - 2026-12-27

### Added
- Win32 tray daemon (`Shell_NotifyIconW` v4) with a context menu built from `config.json` (*Open PullPilot*, one submenu per group, *Start with Windows*, *Quit*), single instance, ~2 MB private memory.
- egui editor (`pullpilot.exe --gui`, separate process): groups → actions → ordered commands, *Run in WSL* toggle with optional distro override, working directory, *Stop on first error*, *Keep tab open*; autosaves to `%APPDATA%\PullPilot\config.json` with atomic writes (a corrupt file is kept as `config.invalid-<timestamp>.json` and a fresh one is seeded).
- Action runner: writes a `run-*.ps1` / `run-*.sh` script to `%LOCALAPPDATA%\PullPilot\runs\` and launches it in Windows Terminal (`wt -w new` or `wt -w 0`) — local actions in PowerShell 5.1, WSL actions in bash via a configurable template — with pruning of old run scripts.
- Autostart through `HKCU\…\Run` (`--autostart [on|off]`), CLI helpers (`--list`, `--print-script`, `--run-action`, `--version`, `--help`) and `PULLPILOT_HOME` to relocate config/data for tests.
- Per-user Inno Setup installer, icon generator (`scripts/make_icon.py`), `scripts/package.ps1` producing `dist\PullPilot-Setup-0.1.0.exe`.
- 30 tests, including end-to-end execution of generated PowerShell and bash scripts (step order, stop-on-error, exit codes).
