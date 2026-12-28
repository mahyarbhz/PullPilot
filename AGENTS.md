# AGENTS.md

Guidance for coding agents in this repo. `README.md` is the user-facing documentation — keep it in sync with behaviour changes.

## What this is

A single-binary Rust Windows tray app (~3,600 LOC, no runtime dependencies). A raw Win32 tray daemon (`Shell_NotifyIconW`) plus an egui editor that runs as `pullpilot.exe --gui`. Actions are ordered lists of plain PowerShell (local) or bash (*Run in WSL*) commands; PullPilot writes them to a script file and opens that file in Windows Terminal. No CI — verify locally.

## Commands

| Task | Command |
|---|---|
| Test | `cargo test` — 86 tests; the bash tests skip themselves if `bash` is not on PATH |
| Release exe | `cargo build --release` → `target/release/pullpilot.exe` |
| Release + installer | `powershell -ExecutionPolicy Bypass -File scripts\package.ps1` → `dist\PullPilot-Setup-<version>.exe` (needs Inno Setup `ISCC.exe`) |
| Inspect a generated action | `target/release/pullpilot.exe --list`, `--print-script <id>` (pipe the output — it is a GUI-subsystem binary) |
| Regenerate the icon | `python scripts/make_icon.py` (stdlib only) |

## Layout

- `src/runner.rs` — script generation (`native_script`, `wsl_script`), `build_steps`, `prepare`, `run_action`, most tests
- `src/tray.rs` — tray icon, popup menu, message loop, `focus_existing_gui`
- `src/gui.rs` — egui editor; `src/config.rs` — schema, seed, atomic save, normalization
- `src/theme.rs` — palette, egui `Visuals`, and shared tab/selection-row widgets
- `src/wsl.rs` — distro list, template parsing, `/mnt/<drive>` path mapping
- `src/autostart.rs`, `src/paths.rs`, `src/util.rs`, `src/main.rs` — Run key, `PULLPILOT_HOME`, logging/ICO helpers, CLI dispatch
- `build.rs` — embeds icon/version/manifest via `windres` (optional: warns and continues if missing)

## Conventions

- Match the surrounding style. The repo is not `rustfmt`-clean — do not run `cargo fmt` across it or reformat files you touch.
- Commands never go on `wt.exe`'s own command line; every run goes through a generated script file so `;` in user text cannot be split by Windows Terminal. Keep that invariant.
- Local actions are Windows PowerShell 5.1 syntax (no `&&`, no `??`, no PowerShell 7-only parameters). WSL actions are bash. Keep the two generators at parity for step labels, exit-code checks, stop-on-error and keep-open.
- Behaviour changes need a test that executes the generated script where possible (both shells are available on the dev machine), plus a `README.md` update.
- Record user-visible changes in `CHANGELOG.md` under `[Unreleased]`.
- The version is repeated in `Cargo.toml`, `installer/pullpilot.iss` (`#define AppVersion`) and `CHANGELOG.md` — bump all three together.
- Leave changes uncommitted unless asked.

## Host pitfalls (Windows + MSYS bash)

- `.cargo/config.toml` points crates.io at the `rsproxy.cn` mirror because crates.io times out here; leave it alone.
- Native Windows tools need `C:/...` paths, not `/c/...`.
- The installed copy lives in `%LOCALAPPDATA%\Programs\PullPilot\`, separate from `target/release`. Stop a running instance with `powershell.exe -NoProfile -Command "Stop-Process -Name pullpilot -Force"`; `taskkill //IM` from MSYS can leave the process alive and the exe locked.
- Tests that run `bash` must pass a relative script name with `Command::current_dir(...)`; a native Windows process cannot hand MSYS bash a `C:\...` path.
