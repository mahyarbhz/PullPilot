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
            name: "Example project".to_string(),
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
        assert!(c.groups.iter().any(|g| g.name == "Example project"));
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
}
