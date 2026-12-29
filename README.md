# PullPilot

PullPilot is a Windows tray app for commands you run over and over. Save a Git pull, a local restart, or a few commands you usually run over SSH, then launch the whole routine from the tray. The output stays in your terminal so you can see what ran and where it failed.

[Releases](https://github.com/mahyarbhz/PullPilot/releases) · [User guide](docs/usage.md) · [Build from source](docs/development.md)

## Install

On Windows 10 or 11 (x64), download `PullPilot-Setup-<version>.exe` from the Assets section of a [release](https://github.com/mahyarbhz/PullPilot/releases). If no installer is listed yet, you can [build from source](docs/development.md).

Setup installs for your account without administrator rights. Windows Terminal is recommended; PullPilot falls back to a console if it can't find `wt.exe`. You only need WSL for actions that use it.

## Run your first action

1. Open **PullPilot** from the Start menu and click its tray icon. If you don't see the icon, check the tray's hidden-icons menu.
2. Add an action in the editor. Open **Edit** beside its run options, set **Local directory** to one of your Git repositories, and enter these on separate command rows:

   ```powershell
   git status --short
   git log -1 --oneline
   ```

3. Click **Run action**. Next time, right-click the tray icon and pick the action from its group's menu. In the editor, **Ctrl+K** searches and runs saved actions.

Local actions use Windows PowerShell. Turn on **Run in WSL** to use Bash instead. For remote routines, start a block with `ssh user@host` and put the remote commands on the rows below it. See [SSH actions](docs/usage.md#ssh-actions) for how to return to local commands.

## Project links

- [Report a bug or suggest a feature](https://github.com/mahyarbhz/PullPilot/issues)
- [Changelog](CHANGELOG.md)
- [MIT license](LICENSE)
