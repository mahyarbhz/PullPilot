# Changelog

All notable changes to PullPilot are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/). Add new entries under `[Unreleased]` using the headings Added / Changed / Fixed / Removed.

## [Unreleased]

### Added
- MIT license (`LICENSE`) with `license = "MIT"` in `Cargo.toml` and a License section in the README.
- SSH blocks: a bare `ssh [options] host` line followed by more command lines now runs those lines on the remote host in one interactive login shell (`ssh -t user@host '"$SHELL" -lic …'`) instead of blocking in an interactive session. `-t` is inserted unless `-t`/`-T` is already present; with *Stop on first error* on, the remote script starts with `set -e` and ssh's exit code fails the action. Works for local (PowerShell) and WSL (bash) actions.

### Changed
- The seeded example group is now generic (`Example project` / `g_example`, working directory `~/example-project`) instead of a project-specific name, so a first-run config makes sense for any user.

### Fixed
- `--gui` now only focuses a window owned by `pullpilot.exe`; another application whose title contains "PullPilot" (for example an editor opened on the repo folder) can no longer swallow the editor launch.

## [0.1.0] - 2026-12-27

### Added
- Win32 tray daemon (`Shell_NotifyIconW` v4) with a context menu built from `config.json` (*Open PullPilot*, one submenu per group, *Start with Windows*, *Quit*), single instance, ~2 MB private memory.
- egui editor (`pullpilot.exe --gui`, separate process): groups → actions → ordered commands, *Run in WSL* toggle with optional distro override, working directory, *Stop on first error*, *Keep tab open*; autosaves to `%APPDATA%\PullPilot\config.json` with atomic writes (a corrupt file is kept as `config.invalid-<timestamp>.json` and a fresh one is seeded).
- Action runner: writes a `run-*.ps1` / `run-*.sh` script to `%LOCALAPPDATA%\PullPilot\runs\` and launches it in Windows Terminal (`wt -w new` or `wt -w 0`) — local actions in PowerShell 5.1, WSL actions in bash via a configurable template — with pruning of old run scripts.
- Autostart through `HKCU\…\Run` (`--autostart [on|off]`), CLI helpers (`--list`, `--print-script`, `--run-action`, `--version`, `--help`) and `PULLPILOT_HOME` to relocate config/data for tests.
- Per-user Inno Setup installer, icon generator (`scripts/make_icon.py`), `scripts/package.ps1` producing `dist\PullPilot-Setup-0.1.0.exe`.
- 30 tests, including end-to-end execution of generated PowerShell and bash scripts (step order, stop-on-error, exit codes).
