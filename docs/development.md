# Development

Build on Windows with Rust stable for `x86_64-pc-windows-gnu`. Put a 64-bit MinGW GCC and `windres` on `PATH` (for example, from MSYS2). Packaging also needs `ISCC.exe` from Inno Setup 6 or 7. Use Git for Windows' Bash on `PATH` so the shell execution tests run without needing a WSL distribution.

From the repository root in PowerShell:

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu --profile minimal
rustup override set stable-x86_64-pc-windows-gnu
cargo test --locked
cargo build --release --locked
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\package.ps1
```

The release binary is `target\release\pullpilot.exe`. The per-user installer is `dist\PullPilot-Setup-<version>.exe`. `windres` embeds the icon, version information, and DPI manifest; packaging fails if the executable is missing the expected version metadata.

The checkout includes a Cargo mirror in `.cargo/config.toml` for networks that cannot reach crates.io. If the mirror is unavailable but crates.io is reachable, remove the override in your local checkout. The GitHub workflow uses crates.io directly.

For a bug report, include the PullPilot version, the shell you used, and a short action that reproduces the problem. Remove credentials, hostnames, and personal paths from any logs or scripts you share.

## Releases

1. Update the version in `Cargo.toml`, `installer/pullpilot.iss`, `assets/app.rc`, and `assets/pullpilot.manifest`. Refresh `Cargo.lock` and move the shipping changes from `[Unreleased]` to a dated entry in the [changelog](../CHANGELOG.md).
2. Push a tag matching the Cargo version, with a `v` prefix (for example, `v0.2.0`). The [Windows installer workflow](../.github/workflows/windows-installer.yml) tests the tagged commit and puts the setup EXE in the run's `pullpilot-windows-x64` artifact. Pushing a tag does not publish a release.
3. Publish a GitHub Release for that tag using the changelog for the notes. Publishing also works for prereleases: the workflow builds the tagged source and attaches the installer under **Assets**. If an installer with that filename is already attached, the workflow leaves it in place.

For immutable releases, download and unzip the tag build's artifact, then attach the setup EXE to the draft before publishing. To test packaging without tagging or publishing, run **Windows installer** from the Actions tab. A manual run only uploads an Actions artifact.
