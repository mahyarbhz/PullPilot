# User guide

[Install PullPilot](../README.md#install) before following this guide.

## Tray and editor

- Left-click the tray icon to open the editor. Opening PullPilot again from the Start menu also opens the editor if the tray app is already running.
- Right-click to run an action from its group's submenu, toggle **Start with Windows**, or quit PullPilot.
- The editor saves changes automatically. Drag rows by their handles to reorder groups, actions, or commands. Uncheck a command to skip it without deleting it. If you delete something by mistake, click **Undo** before the notice disappears.

| Shortcut | What it does |
| --- | --- |
| `Ctrl+K` | Find actions by group, name, or command. Use the arrow keys to select and Enter to run. |
| `Ctrl+Enter` | Run the selected action. |
| `Alt+↑` / `Alt+↓` | Move the focused command or selected action. |
| `Ctrl+D` | Duplicate the focused command. |
| `Enter` in a command row | Split the row at the caret. Pasting multiple lines also creates separate rows. |

## Run options

Open **Edit** in the action's run options to change its shell, working directory, or error handling. Local actions use Windows PowerShell 5.1. **Run in WSL** runs Bash in the action's selected distribution or the default from **Settings**. **Local directory** sets the working directory on the machine that starts the action; set a remote directory with `cd` inside an SSH block instead.

PullPilot runs the checked commands in order. With **Stop on first error** on, the action stops at the first failure. With it off, remaining commands run and the action still reports the first failing exit code. The editor shows the last result even if the terminal is left open.

In **Settings**, choose whether actions open a new Windows Terminal window or a tab in the most recently used window. If you change the WSL command template, `{distro}` and `{script}` stand for the distribution and generated script path. The default is `wsl.exe -d {distro} -- bash -l {script}` and uses WSL's `/mnt/<drive>/...` mapping for Windows files.

## SSH actions

To run several commands on one host, add a bare SSH login as one row and the remote commands as the following rows. Put `exit` on its own row if you want to resume running commands locally:

```text
ssh deploy@example-host
cd /srv/app
git status --short
exit
echo Back on the local machine
```

PullPilot sends the block over one SSH connection in the remote account's interactive login shell. `exit` ends the block in PullPilot; it isn't sent to the server. Unchecking the `ssh` row skips the whole block, so remote commands can't accidentally run locally. A bare SSH login on the last row stays interactive. A line such as `ssh deploy@example-host uptime` runs as a single command and doesn't start a block.

## Files and troubleshooting

| Path | Contents |
| --- | --- |
| `%APPDATA%\PullPilot\config.json` | Groups, actions, and settings. Uninstalling keeps this file. |
| `%LOCALAPPDATA%\PullPilot\runs\` | Generated scripts and result files. The default retention is seven days. |
| `%LOCALAPPDATA%\PullPilot\last-runs.json` | Last-run status for each action. |
| `%LOCALAPPDATA%\PullPilot\pullpilot.log` | Troubleshooting log. |

The **Files** section in Settings opens these folders. If PullPilot can't read its configuration, it keeps an invalid JSON file as `config.invalid-<timestamp>.json` and creates a fresh example config. Generated scripts repeat your commands verbatim, so don't paste passwords or tokens into command rows, and review scripts and logs before attaching them to a bug report.

To inspect an action without launching it, run these from the folder containing `pullpilot.exe` in PowerShell:

```powershell
.\pullpilot.exe --list | Out-Host
.\pullpilot.exe --print-script ACTION_ID | Out-Host
.\pullpilot.exe --help | Out-Host
```

PullPilot is a GUI executable; pipe its output to make PowerShell wait and show it. To test with separate settings and data, set `PULLPILOT_HOME` to an empty folder before launching the executable. PullPilot uses `config` and `data` subfolders there.
