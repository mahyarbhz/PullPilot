use std::fs;
use std::path::PathBuf;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::util;

pub const CONFIG_VERSION: u32 = 1;
pub const DEFAULT_WSL_TEMPLATE: &str = "wsl.exe -d {distro} -- bash -l {script}";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum WtWindowMode {
    Reuse,
    New,
}

impl Default for WtWindowMode {
    fn default() -> Self {
        WtWindowMode::New
    }
}

impl WtWindowMode {
    /// Argument passed to `wt.exe -w <flag>`.
    pub fn flag(&self) -> &'static str {
        match self {
            WtWindowMode::Reuse => "0",
            WtWindowMode::New => "new",
        }
    }
}

fn default_distro() -> String {
    "Ubuntu".to_string()
}

fn default_template() -> String {
    DEFAULT_WSL_TEMPLATE.to_string()
}

fn default_keep_days() -> u32 {
    7
}

fn default_true() -> bool {
    true
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Settings {
    #[serde(default)]
    pub wt_window_mode: WtWindowMode,
    #[serde(default = "default_distro")]
    pub default_wsl_distro: String,
    #[serde(default = "default_template")]
    pub wsl_template: String,
    #[serde(default = "default_keep_days")]
    pub keep_run_scripts_days: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            wt_window_mode: WtWindowMode::New,
            default_wsl_distro: default_distro(),
            wsl_template: default_template(),
            keep_run_scripts_days: default_keep_days(),
        }
    }
}

/// One command line of an action. Stored as a plain JSON string when enabled and
/// as `{"text": "...", "enabled": false}` when disabled; both forms deserialize.
#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub text: String,
    pub enabled: bool,
}

impl Command {
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into(), enabled: true }
    }
}

impl From<&str> for Command {
    fn from(s: &str) -> Self {
        Command::new(s)
    }
}

impl From<String> for Command {
    fn from(s: String) -> Self {
        Command::new(s)
    }
}

impl Serialize for Command {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if self.enabled {
            s.serialize_str(&self.text)
        } else {
            use serde::ser::SerializeStruct;
            let mut st = s.serialize_struct("Command", 2)?;
            st.serialize_field("text", &self.text)?;
            st.serialize_field("enabled", &self.enabled)?;
            st.end()
        }
    }
}

impl<'de> Deserialize<'de> for Command {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Plain(String),
            Full {
                text: String,
                #[serde(default = "default_true")]
                enabled: bool,
            },
        }
        Ok(match Repr::deserialize(d)? {
            Repr::Plain(text) => Command { text, enabled: true },
            Repr::Full { text, enabled } => Command { text, enabled },
        })
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Action {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub wsl: bool,
    #[serde(default)]
    pub wsl_distro: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default = "default_true")]
    pub stop_on_error: bool,
    #[serde(default = "default_true")]
    pub keep_open: bool,
    #[serde(default)]
    pub commands: Vec<Command>,
}

impl Action {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: util::new_id("a"),
            name: name.into(),
            wsl: false,
            wsl_distro: None,
            cwd: None,
            stop_on_error: true,
            keep_open: true,
            commands: Vec::new(),
        }
    }

    /// A copy of this action with a fresh id and a " (copy)" suffix on the name.
    pub fn duplicate(&self) -> Self {
        let mut copy = self.clone();
        copy.id = util::new_id("a");
        copy.name = next_copy_name(&self.name);
        copy
    }

    /// Insert a copy of the command at `index` right below it, keeping its
    /// enabled state. Returns whether the index was valid.
    pub fn duplicate_command(&mut self, index: usize) -> bool {
        if index >= self.commands.len() {
            return false;
        }
        let copy = self.commands[index].clone();
        self.commands.insert(index + 1, copy);
        true
    }

    /// Move the command at `from` so it sits just before the command currently
    /// at `before` (or at the end when `None`). Returns true when the order changed.
    pub fn move_command_before(&mut self, from: usize, before: Option<usize>) -> bool {
        let len = self.commands.len();
        if from >= len {
            return false;
        }
        if before == Some(from) || before == Some(from + 1) {
            return false;
        }
        if let Some(b) = before {
            if b > len {
                return false;
            }
        }
        let cmd = self.commands.remove(from);
        let mut insert_at = match before {
            Some(b) if b > from => b - 1,
            Some(b) => b,
            None => self.commands.len(),
        };
        insert_at = insert_at.min(self.commands.len());
        self.commands.insert(insert_at, cmd);
        insert_at != from
    }

    /// Move a command one position up (`delta = -1`) or down (`+1`).
    pub fn move_command_step(&mut self, from: usize, delta: isize) -> bool {
        let len = self.commands.len();
        if from >= len {
            return false;
        }
        let to = from as isize + delta;
        if to < 0 || to >= len as isize {
            return false;
        }
        self.commands.swap(from, to as usize);
        true
    }

    /// Remove and return the command at `index` (used by undo).
    pub fn remove_command(&mut self, index: usize) -> Option<Command> {
        if index < self.commands.len() {
            Some(self.commands.remove(index))
        } else {
            None
        }
    }

    pub fn insert_command(&mut self, index: usize, cmd: Command) {
        let index = index.min(self.commands.len());
        self.commands.insert(index, cmd);
    }

    /// Pressing Enter in a command row: drop the selected range (`start..end`
    /// in chars) and move everything after the caret into a new command row
    /// inserted right below, keeping the enabled state. Returns the new row
    /// index (where the caret should go, at offset 0).
    pub fn split_command_at(&mut self, index: usize, start: usize, end: usize) -> Option<usize> {
        if index >= self.commands.len() {
            return None;
        }
        let enabled = self.commands[index].enabled;
        let chars: Vec<char> = self.commands[index].text.chars().collect();
        let start = start.min(chars.len());
        let end = end.clamp(start, chars.len());
        let prefix: String = chars[..start].iter().collect();
        let suffix: String = chars[end..].iter().collect();
        self.commands[index].text = prefix;
        self.commands.insert(index + 1, Command { text: suffix, enabled });
        Some(index + 1)
    }

    /// Pasting into a command row: replace the selected char range with `text`
    /// and spread the result over one command row per line (the first line
    /// stays in `index`, each following line becomes a new row below it,
    /// inheriting the enabled state). A trailing line break in the pasted text
    /// only terminates the last line. Returns `(row, char_offset)` for the
    /// caret at the end of the pasted text.
    pub fn paste_command_lines(
        &mut self,
        index: usize,
        start: usize,
        end: usize,
        text: &str,
    ) -> Option<(usize, usize)> {
        if index >= self.commands.len() {
            return None;
        }
        let enabled = self.commands[index].enabled;
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let paste = normalized.strip_suffix('\n').unwrap_or(&normalized);
        let chars: Vec<char> = self.commands[index].text.chars().collect();
        let start = start.min(chars.len());
        let end = end.clamp(start, chars.len());
        let prefix: String = chars[..start].iter().collect();
        let suffix: String = chars[end..].iter().collect();
        let combined = format!("{prefix}{paste}{suffix}");
        let caret = start + paste.chars().count();
        let lines: Vec<&str> = combined.split('\n').collect();
        // Find which line and column the caret lands on after pasting.
        let mut row = 0;
        let mut offset = caret;
        for (i, line) in lines.iter().enumerate() {
            let len = line.chars().count();
            if offset <= len {
                row = i;
                break;
            }
            offset -= len + 1;
            row = i + 1;
        }
        self.commands[index].text = lines[0].to_string();
        for (i, line) in lines.iter().enumerate().skip(1) {
            self.commands.insert(index + i, Command { text: (*line).to_string(), enabled });
        }
        Some((index + row, offset))
    }
}

/// "Pull" -> "Pull (copy)", "Pull (copy)" -> "Pull (copy 2)",
/// "Pull (copy 2)" -> "Pull (copy 3)".
fn next_copy_name(name: &str) -> String {
    let base = name.trim();
    let base = if base.is_empty() { "Untitled action" } else { base };
    if let Some(prefix) = base.strip_suffix(" (copy)") {
        return format!("{prefix} (copy 2)");
    }
    if let Some((prefix, n)) = base.rsplit_once(" (copy ") {
        if let Some(num) = n.strip_suffix(')').and_then(|n| n.parse::<u32>().ok()) {
            return format!("{prefix} (copy {})", num + 1);
        }
    }
    format!("{base} (copy)")
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Group {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub actions: Vec<Action>,
}

impl Group {
    pub fn new(name: impl Into<String>) -> Self {
        Self { id: util::new_id("g"), name: name.into(), actions: Vec::new() }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Config {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub settings: Settings,
    #[serde(default = "seed_groups")]
    pub groups: Vec<Group>,
}

impl Default for Config {
    fn default() -> Self {
        Self { version: CONFIG_VERSION, settings: Settings::default(), groups: seed_groups() }
    }
}

impl Config {
    /// Insert a copy of an action right after the original. Returns the new
    /// (group id, action id) so the editor can select it.
    pub fn duplicate_action(&mut self, gid: &str, aid: &str) -> Option<(String, String)> {
        let g = self.groups.iter_mut().find(|g| g.id == gid)?;
        let i = g.actions.iter().position(|a| a.id == aid)?;
        let copy = g.actions[i].duplicate();
        let new_id = copy.id.clone();
        g.actions.insert(i + 1, copy);
        Some((gid.to_string(), new_id))
    }

    /// Move a group so it sits just before `before_gid` (or at the end when
    /// `None`). Returns true when the order changed.
    pub fn move_group_before(&mut self, gid: &str, before_gid: Option<&str>) -> bool {
        let Some(from) = self.groups.iter().position(|g| g.id == gid) else {
            return false;
        };
        if before_gid == Some(gid) {
            return false;
        }
        let group = self.groups.remove(from);
        let to = match before_gid {
            Some(b) => self
                .groups
                .iter()
                .position(|g| g.id == b)
                .unwrap_or(self.groups.len()),
            None => self.groups.len(),
        };
        self.groups.insert(to, group);
        to != from
    }

    /// Move an action to another group (or the same group), just before
    /// `before_aid` or appended when `None`. Returns true when the order changed.
    pub fn move_action_before(
        &mut self,
        from_gid: &str,
        aid: &str,
        to_gid: &str,
        before_aid: Option<&str>,
    ) -> bool {
        if from_gid == to_gid && before_aid == Some(aid) {
            return false;
        }
        let Some(sg) = self.groups.iter().position(|g| g.id == from_gid) else {
            return false;
        };
        let Some(fi) = self.groups[sg].actions.iter().position(|a| a.id == aid) else {
            return false;
        };
        let Some(tg) = self.groups.iter().position(|g| g.id == to_gid) else {
            return false;
        };
        let action = self.groups[sg].actions.remove(fi);
        let insert_at = match before_aid {
            Some(b) => self.groups[tg]
                .actions
                .iter()
                .position(|a| a.id == b)
                .unwrap_or(self.groups[tg].actions.len()),
            None => self.groups[tg].actions.len(),
        };
        let insert_at = insert_at.min(self.groups[tg].actions.len());
        self.groups[tg].actions.insert(insert_at, action);
        !(sg == tg && insert_at == fi)
    }

    /// Move an action one step up (`delta = -1`) or down (`+1`). At a group edge
    /// the action moves into the neighbouring group. Returns the new selection.
    pub fn move_action_step(
        &mut self,
        gid: &str,
        aid: &str,
        delta: isize,
    ) -> Option<(String, String)> {
        let gi = self.groups.iter().position(|g| g.id == gid)?;
        let ai = self.groups[gi].actions.iter().position(|a| a.id == aid)?;
        let to = ai as isize + delta;
        if to >= 0 && (to as usize) < self.groups[gi].actions.len() {
            self.groups[gi].actions.swap(ai, to as usize);
            return Some((gid.to_string(), aid.to_string()));
        }
        if delta < 0 {
            if gi == 0 {
                return None;
            }
            let action = self.groups[gi].actions.remove(ai);
            let prev = gi - 1;
            self.groups[prev].actions.push(action);
            Some((self.groups[prev].id.clone(), aid.to_string()))
        } else if delta > 0 {
            if gi + 1 >= self.groups.len() {
                return None;
            }
            let action = self.groups[gi].actions.remove(ai);
            let next = gi + 1;
            self.groups[next].actions.insert(0, action);
            Some((self.groups[next].id.clone(), aid.to_string()))
        } else {
            None
        }
    }

    /// Remove a group and return its index together with the group (for undo).
    pub fn take_group(&mut self, gid: &str) -> Option<(usize, Group)> {
        let i = self.groups.iter().position(|g| g.id == gid)?;
        Some((i, self.groups.remove(i)))
    }

    pub fn insert_group(&mut self, index: usize, group: Group) {
        let index = index.min(self.groups.len());
        self.groups.insert(index, group);
    }

    /// Remove an action and return its index together with the action (for undo).
    pub fn take_action(&mut self, gid: &str, aid: &str) -> Option<(usize, Action)> {
        let g = self.groups.iter_mut().find(|g| g.id == gid)?;
        let i = g.actions.iter().position(|a| a.id == aid)?;
        Some((i, g.actions.remove(i)))
    }

    pub fn insert_action(&mut self, gid: &str, index: usize, action: Action) -> bool {
        let Some(g) = self.groups.iter_mut().find(|g| g.id == gid) else {
            return false;
        };
        let index = index.min(g.actions.len());
        g.actions.insert(index, action);
        true
    }

    /// Repair anything that would break the tray menu or the runner: missing /
    /// duplicate ids, empty names, zero values.
    pub fn normalize(&mut self) {
        use std::collections::HashSet;
        if self.version == 0 {
            self.version = CONFIG_VERSION;
        }
        if self.settings.default_wsl_distro.trim().is_empty() {
            self.settings.default_wsl_distro = default_distro();
        }
        if self.settings.wsl_template.trim().is_empty() {
            self.settings.wsl_template = default_template();
        }
        if self.settings.keep_run_scripts_days == 0 {
            self.settings.keep_run_scripts_days = default_keep_days();
        }
        let mut seen: HashSet<String> = HashSet::new();
        for g in &mut self.groups {
            if g.id.trim().is_empty() || !seen.insert(g.id.clone()) {
                g.id = util::new_id("g");
                seen.insert(g.id.clone());
            }
            if g.name.trim().is_empty() {
                g.name = "Untitled group".to_string();
            }
            for a in &mut g.actions {
                if a.id.trim().is_empty() || !seen.insert(a.id.clone()) {
                    a.id = util::new_id("a");
                    seen.insert(a.id.clone());
                }
                if a.name.trim().is_empty() {
                    a.name = "Untitled action".to_string();
                }
            }
        }
    }
}

/// Example groups shown on first launch; everything here is editable and removable.
pub fn seed_groups() -> Vec<Group> {
    vec![
        Group {
            id: "g_example".to_string(),
            name: "Example group".to_string(),
            actions: vec![
                Action {
                    id: "a_example_pull".to_string(),
                    name: "Pull".to_string(),
                    wsl: true,
                    wsl_distro: None,
                    cwd: Some("~/example-project".to_string()),
                    stop_on_error: true,
                    keep_open: true,
                    commands: vec!["git pull --rebase".into(), "git log -1 --oneline".into()],
                },
                Action {
                    id: "a_example_restart".to_string(),
                    name: "Restart".to_string(),
                    wsl: true,
                    wsl_distro: None,
                    cwd: Some("~/example-project".to_string()),
                    stop_on_error: true,
                    keep_open: true,
                    commands: vec![
                        "echo 'Replace these example commands with your real restart steps'".into(),
                        "echo 'e.g. ./restart.sh'".into(),
                    ],
                },
            ],
        },
        Group {
            id: "g_server".to_string(),
            name: "Example server".to_string(),
            actions: vec![Action {
                id: "a_server_update".to_string(),
                name: "Server Update".to_string(),
                wsl: false,
                wsl_distro: None,
                cwd: None,
                stop_on_error: true,
                keep_open: true,
                commands: vec![
                    "ssh deploy@your-server \"cd /srv/app && git pull --rebase\"".into(),
                    "ssh deploy@your-server \"sudo systemctl restart app\"".into(),
                ],
            }],
        },
    ]
}

pub fn config_path() -> PathBuf {
    crate::paths::config_dir().join("config.json")
}

pub fn mtime() -> Option<SystemTime> {
    fs::metadata(config_path()).and_then(|m| m.modified()).ok()
}

/// Load config.json if it exists and parses; never writes anything.
pub fn try_load() -> Option<Config> {
    let s = fs::read_to_string(config_path()).ok()?;
    let mut c: Config = serde_json::from_str(&s).ok()?;
    c.normalize();
    Some(c)
}

/// Load config.json, seeding the example config on first launch. A corrupt file is
/// moved aside (never silently overwritten).
pub fn load_or_seed() -> Config {
    let p = config_path();
    if p.exists() {
        if let Some(c) = try_load() {
            return c;
        }
        let backup = crate::paths::config_dir().join(format!("config.invalid-{}.json", util::now_unix()));
        let _ = fs::rename(&p, &backup);
        util::log_line(&format!("config.json was not valid; moved to {}", backup.display()));
    }
    let c = Config::default();
    if let Err(e) = save(&c) {
        util::log_line(&format!("failed to seed config: {e}"));
    }
    c
}

/// Atomic save: write config.json.tmp, then rename over config.json.
pub fn save(c: &Config) -> Result<(), String> {
    let dir = crate::paths::config_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    let mut clean = c.clone();
    clean.normalize();
    clean.version = CONFIG_VERSION;
    let json = serde_json::to_string_pretty(&clean).map_err(|e| e.to_string())?;
    let tmp = dir.join("config.json.tmp");
    fs::write(&tmp, json.as_bytes()).map_err(|e| format!("could not write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, config_path()).map_err(|e| format!("could not replace config.json: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_is_consistent_and_normalizes() {
        let mut c = Config::default();
        c.normalize();
        assert_eq!(c.groups.len(), 2);
        assert_eq!(c.settings.wt_window_mode, WtWindowMode::New);
        assert_eq!(c.settings.default_wsl_distro, "Ubuntu");
        assert!(c.groups.iter().any(|g| g.name == "Example group"));
        let names: Vec<&str> = c.groups[0].actions.iter().map(|a| a.name.as_str()).collect();
        assert!(names.contains(&"Pull"));
        assert!(names.contains(&"Restart"));
        assert!(c.groups[1].actions.iter().any(|a| a.name == "Server Update"));
        let mut ids = std::collections::HashSet::new();
        for g in &c.groups {
            assert!(ids.insert(g.id.clone()));
            for a in &g.actions {
                assert!(ids.insert(a.id.clone()));
            }
        }
    }

    #[test]
    fn disabled_command_roundtrips_and_plain_strings_load() {
        let mut c = Config::default();
        c.groups[0].actions[0].commands.push(Command { text: "skip me".into(), enabled: false });
        let json = serde_json::to_string_pretty(&c).unwrap();
        assert!(json.contains("\"git pull --rebase\""));
        assert!(json.contains("\"enabled\": false"));
        let back: Config = serde_json::from_str(&json).unwrap();
        let cmds = &back.groups[0].actions[0].commands;
        assert!(cmds[0].enabled);
        assert_eq!(cmds[2].text, "skip me");
        assert!(!cmds[2].enabled);
        let v: Command = serde_json::from_str(r#"{"text":"x"}"#).unwrap();
        assert!(v.enabled);
        let v: Command = serde_json::from_str(r#""plain""#).unwrap();
        assert_eq!(v.text, "plain");
        assert!(v.enabled);
    }

    #[test]
    fn json_roundtrip_and_defaults() {
        let c = Config::default();
        let json = serde_json::to_string(&c).unwrap();
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back.groups.len(), 2);
        assert_eq!(back.settings.wsl_template, DEFAULT_WSL_TEMPLATE);

        // partial config: missing fields fall back to defaults
        let minimal = r#"{ "groups": [ { "id": "g1", "name": "G", "actions": [ { "id": "a1", "name": "A", "commands": ["echo hi"] } ] } ] }"#;
        let parsed: Config = serde_json::from_str(minimal).unwrap();
        let a = &parsed.groups[0].actions[0];
        assert!(a.stop_on_error);
        assert!(a.keep_open);
        assert!(!a.wsl);
        assert_eq!(parsed.settings.wt_window_mode, WtWindowMode::New);
        assert_eq!(parsed.settings.keep_run_scripts_days, 7);
    }

    #[test]
    fn window_mode_serializes_lowercase() {
        let s = serde_json::to_string(&WtWindowMode::Reuse).unwrap();
        assert_eq!(s, "\"reuse\"");
        let s = serde_json::to_string(&WtWindowMode::New).unwrap();
        assert_eq!(s, "\"new\"");
        assert_eq!(WtWindowMode::Reuse.flag(), "0");
        assert_eq!(WtWindowMode::New.flag(), "new");
    }

    #[test]
    fn duplicate_action_gets_new_id_and_copy_name() {
        let a = Action {
            id: "a1".into(),
            name: "Pull".into(),
            wsl: true,
            wsl_distro: Some("Ubuntu".into()),
            cwd: Some("~/x".into()),
            stop_on_error: false,
            keep_open: false,
            commands: vec!["git pull".into()],
        };
        let mut a = a;
        a.commands.push(Command { text: "skipped step".into(), enabled: false });
        let b = a.duplicate();
        assert_ne!(a.id, b.id);
        assert_eq!(b.name, "Pull (copy)");
        assert_eq!(b.wsl, a.wsl);
        assert_eq!(b.wsl_distro, a.wsl_distro);
        assert_eq!(b.cwd, a.cwd);
        assert_eq!(b.stop_on_error, a.stop_on_error);
        assert_eq!(b.keep_open, a.keep_open);
        assert_eq!(b.commands, a.commands);
        assert!(!b.commands[1].enabled);
        assert_eq!(b.duplicate().name, "Pull (copy 2)");
        assert_eq!(b.duplicate().duplicate().name, "Pull (copy 3)");
        let blank = Action::new("   ");
        assert_eq!(blank.duplicate().name, "Untitled action (copy)");
        // A name that already ends in a number is not mistaken for a copy counter.
        assert_eq!(Action::new("Deploy 2").duplicate().name, "Deploy 2 (copy)");
    }

    #[test]
    fn duplicate_command_inserts_copy_below_and_keeps_enabled() {
        let mut a = Action::new("Deploy");
        a.commands.push(Command { text: "git pull".into(), enabled: true });
        a.commands.push(Command { text: "skipped".into(), enabled: false });
        assert!(a.duplicate_command(0));
        assert_eq!(a.commands.len(), 3);
        assert_eq!(a.commands[0].text, "git pull");
        assert_eq!(a.commands[1].text, "git pull");
        assert!(a.commands[1].enabled);
        assert_eq!(a.commands[2].text, "skipped");
        assert!(a.duplicate_command(2));
        assert_eq!(a.commands.len(), 4);
        assert_eq!(a.commands[3].text, "skipped");
        assert!(!a.commands[3].enabled);
        assert!(!a.duplicate_command(4));
        assert_eq!(a.commands.len(), 4);
    }

    #[test]
    fn enter_splits_command_at_caret_and_keeps_enabled() {
        let mut a = Action::new("Deploy");
        a.commands.push(Command { text: "git pull --rebase".into(), enabled: true });
        a.commands.push(Command { text: "skipped".into(), enabled: false });
        // Pressing Enter after "git " moves the rest into a new row below.
        assert_eq!(a.split_command_at(0, 4, 4), Some(1));
        assert_eq!(a.commands.len(), 3);
        assert_eq!(a.commands[0].text, "git ");
        assert_eq!(a.commands[1].text, "pull --rebase");
        assert!(a.commands[1].enabled);
        assert_eq!(a.commands[2].text, "skipped");
        // Enter at the end adds an empty row below (disabled row keeps state).
        assert_eq!(a.split_command_at(2, 7, 7), Some(3));
        assert_eq!(a.commands[3].text, "");
        assert!(!a.commands[3].enabled);
        // A selection is dropped before splitting.
        assert_eq!(a.split_command_at(1, 0, 4), Some(2));
        assert_eq!(a.commands[1].text, "");
        assert_eq!(a.commands[2].text, " --rebase");
        assert_eq!(a.split_command_at(99, 0, 0), None);
    }

    #[test]
    fn multi_line_paste_creates_one_command_per_line() {
        let mut a = Action::new("Deploy");
        a.commands.push(Command { text: String::new(), enabled: true });
        a.commands.push(Command { text: "tail".into(), enabled: false });
        // CRLF input, an empty middle line and one trailing newline terminator.
        let pos = a.paste_command_lines(0, 0, 0, "echo a\r\n\r\necho c\n").unwrap();
        assert_eq!(a.commands.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), [
            "echo a",
            "",
            "echo c",
            "tail"
        ]);
        assert!(a.commands[2].enabled);
        assert!(!a.commands[3].enabled);
        // Caret lands at the end of the last pasted line.
        assert_eq!(pos, (2, 6));
        // Inserting in the middle of existing text splits around the caret.
        let mut b = Action::new("Deploy");
        b.commands.push(Command { text: "ab".into(), enabled: true });
        let pos = b.paste_command_lines(0, 1, 1, "x\nyz").unwrap();
        assert_eq!(b.commands.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), ["ax", "yzb"]);
        assert_eq!(pos, (1, 2));
        // Pasting over a selection replaces it.
        let mut c = Action::new("Deploy");
        c.commands.push(Command { text: "old text".into(), enabled: true });
        let pos = c.paste_command_lines(0, 0, 8, "one\ntwo").unwrap();
        assert_eq!(c.commands.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), ["one", "two"]);
        assert_eq!(pos, (1, 3));
        assert_eq!(c.paste_command_lines(9, 0, 0, "x"), None);
    }

    #[test]
    fn duplicate_action_inserts_copy_after_original() {
        let mut c = Config::default();
        let gid = c.groups[0].id.clone();
        let aid = c.groups[0].actions[0].id.clone();
        let sel = c.duplicate_action(&gid, &aid).unwrap();
        assert_eq!(sel.0, gid);
        let actions = &c.groups[0].actions;
        assert_eq!(actions.len(), 3);
        assert_eq!(actions[0].id, aid);
        assert_eq!(actions[1].id, sel.1);
        assert_ne!(sel.1, aid);
        assert_eq!(actions[1].name, "Pull (copy)");
        assert_eq!(actions[1].commands, actions[0].commands);
        assert_eq!(actions[2].name, "Restart");
        assert!(c.duplicate_action(&gid, "missing").is_none());
    }

    #[test]
    fn normalize_repairs_duplicate_ids() {
        let mut c = Config::default();
        c.groups[1].id = c.groups[0].id.clone();
        c.groups[0].actions[0].name = "  ".into();
        c.normalize();
        assert_ne!(c.groups[0].id, c.groups[1].id);
        assert_eq!(c.groups[0].actions[0].name, "Untitled action");
    }

    #[test]
    fn move_command_before_and_step() {
        let mut a = Action::new("Deploy");
        for t in ["a", "b", "c"] {
            a.commands.push(t.into());
        }
        let texts = |a: &Action| a.commands.iter().map(|c| c.text.clone()).collect::<Vec<_>>();
        // already in place: no change
        assert!(!a.move_command_before(0, Some(0)));
        assert!(!a.move_command_before(0, Some(1)));
        assert!(!a.move_command_before(2, None));
        assert_eq!(texts(&a), ["a", "b", "c"]);
        // a before c
        assert!(a.move_command_before(0, Some(2)));
        assert_eq!(texts(&a), ["b", "a", "c"]);
        // c before b
        assert!(a.move_command_before(2, Some(0)));
        assert_eq!(texts(&a), ["c", "b", "a"]);
        // append to end
        assert!(a.move_command_before(0, None));
        assert_eq!(texts(&a), ["b", "a", "c"]);
        // step swaps, refuses at edges
        assert!(a.move_command_step(0, 1));
        assert_eq!(texts(&a), ["a", "b", "c"]);
        assert!(!a.move_command_step(0, -1));
        assert!(!a.move_command_step(2, 1));
        assert!(a.move_command_step(2, -1));
        assert_eq!(texts(&a), ["a", "c", "b"]);
        // out of range is ignored
        assert!(!a.move_command_before(9, None));
    }

    #[test]
    fn move_action_within_and_between_groups() {
        let mut c = Config::default();
        let g0 = c.groups[0].id.clone();
        let g1 = c.groups[1].id.clone();
        let pull = c.groups[0].actions[0].id.clone();
        let restart = c.groups[0].actions[1].id.clone();
        let server = c.groups[1].actions[0].id.clone();

        // within a group: Pull before Restart is already the case; Restart before Pull moves it
        assert!(!c.move_action_before(&g0, &pull, &g0, Some(&restart)));
        assert!(c.move_action_before(&g0, &restart, &g0, Some(&pull)));
        assert_eq!(
            c.groups[0]
                .actions
                .iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>(),
            vec![restart.as_str(), pull.as_str()]
        );
        // between groups: Pull goes before Server Update in group 1
        assert!(c.move_action_before(&g0, &pull, &g1, Some(&server)));
        assert_eq!(c.groups[0].actions.len(), 1);
        assert_eq!(c.groups[0].actions[0].id, restart);
        assert_eq!(
            c.groups[1]
                .actions
                .iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>(),
            vec![pull.as_str(), server.as_str()]
        );
        // append to an empty-ish target: Restart after Pull
        assert!(c.move_action_before(&g0, &restart, &g1, None));
        assert!(c.groups[0].actions.is_empty());
        assert_eq!(c.groups[1].actions.last().unwrap().id, restart);
        // unknown ids are ignored
        assert!(!c.move_action_before(&g0, "missing", &g1, None));
        assert!(!c.move_action_before(&g1, &pull, "missing-group", None));
    }

    #[test]
    fn move_action_step_crosses_group_boundary() {
        let mut c = Config::default();
        let g0 = c.groups[0].id.clone();
        let g1 = c.groups[1].id.clone();
        let pull = c.groups[0].actions[0].id.clone();
        let restart = c.groups[0].actions[1].id.clone();
        let server = c.groups[1].actions[0].id.clone();
        // first action up: no previous group -> no move
        assert_eq!(c.move_action_step(&g0, &pull, -1), None);
        // second action down: at end of group 0 -> moves to top of group 1
        let sel = c.move_action_step(&g0, &restart, 1).unwrap();
        assert_eq!(sel, (g1.clone(), restart.clone()));
        assert_eq!(c.groups[0].actions.len(), 1);
        assert_eq!(c.groups[1].actions[0].id, restart);
        assert_eq!(c.groups[1].actions[1].id, server);
        // and back up to the end of group 0
        let sel = c.move_action_step(&g1, &restart, -1).unwrap();
        assert_eq!(sel, (g0.clone(), restart.clone()));
        assert_eq!(c.groups[0].actions[1].id, restart);
        // last action in last group down: no move
        assert_eq!(c.move_action_step(&g1, &server, 1), None);
    }

    #[test]
    fn move_group_before_reorders_and_ignores_noops() {
        let mut c = Config::default();
        let g0 = c.groups[0].id.clone();
        let g1 = c.groups[1].id.clone();
        assert!(!c.move_group_before(&g0, Some(&g0)));
        assert!(!c.move_group_before(&g0, Some(&g1)));
        assert!(c.move_group_before(&g1, Some(&g0)));
        assert_eq!(c.groups[0].id, g1);
        assert_eq!(c.groups[1].id, g0);
        assert!(c.move_group_before(&g1, None));
        assert_eq!(c.groups[1].id, g1);
        assert!(!c.move_group_before("missing", None));
    }

    #[test]
    fn take_and_insert_restore_deleted_items() {
        let mut c = Config::default();
        let g0 = c.groups[0].id.clone();
        let aid = c.groups[0].actions[0].id.clone();
        // action undo restores position and content
        let (index, action) = c.take_action(&g0, &aid).unwrap();
        assert_eq!(index, 0);
        assert_eq!(c.groups[0].actions.len(), 1);
        assert!(c.insert_action(&g0, index, action));
        assert_eq!(c.groups[0].actions[0].id, aid);
        assert!(!c.insert_action("missing", 0, Action::new("x")));
        // group undo restores position and content
        let (index, group) = c.take_group(&g1()).unwrap();
        assert_eq!(index, 1);
        assert_eq!(c.groups.len(), 1);
        c.insert_group(index, group);
        assert_eq!(c.groups.len(), 2);
        assert_eq!(c.groups[1].id, g1());
        // command undo
        let mut a = Action::new("A");
        a.commands.push("one".into());
        a.commands.push("two".into());
        let removed = a.remove_command(1).unwrap();
        assert_eq!(removed.text, "two");
        a.insert_command(1, removed);
        assert_eq!(a.commands[1].text, "two");
        assert!(a.remove_command(5).is_none());
    }

    fn g1() -> String {
        "g_server".to_string()
    }
}
