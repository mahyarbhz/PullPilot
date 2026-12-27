use std::path::Path;

use crate::util;

/// Decode output of wsl.exe, which is UTF-16LE when writing to a pipe (older builds)
/// or UTF-8 (newer builds). Handles both.
pub fn decode_console(bytes: &[u8]) -> String {
    let looks_utf16 = bytes.len() >= 2 && (bytes[1] == 0 || (bytes[0] == 0xFF && bytes[1] == 0xFE));
    if looks_utf16 {
        let mut units = Vec::with_capacity(bytes.len() / 2);
        let mut i = 0;
        while i + 1 < bytes.len() {
            units.push(u16::from_le_bytes([bytes[i], bytes[i + 1]]));
            i += 2;
        }
        String::from_utf16_lossy(&units).replace('\0', "")
    } else {
        String::from_utf8_lossy(bytes).replace('\0', "")
    }
}

/// Installed WSL distro names (`wsl.exe -l -q`).
pub fn list_distros() -> Vec<String> {
    match util::run_hidden("wsl.exe", &["-l", "-q"]) {
        Ok(out) => decode_console(&out.stdout)
            .lines()
            .map(|l| l.trim().trim_start_matches('*').trim().trim_start_matches('\u{feff}').to_string())
            .filter(|l| !l.is_empty())
            .collect(),
        Err(_) => Vec::new(),
    }
}

fn manual_to_wsl_path(p: &str) -> Option<String> {
    let p = p.strip_prefix(r"\\?\").unwrap_or(p);
    let bytes = p.as_bytes();
    if bytes.len() >= 3 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() && (bytes[2] == b'\\' || bytes[2] == b'/') {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        let rest = p[2..].replace('\\', "/");
        let rest = rest.trim_start_matches('/');
        return Some(format!("/mnt/{}/{}", drive, rest));
    }
    None
}

/// Convert a Windows path to its WSL path. Drive-letter paths are mapped directly to
/// `/mnt/<drive>/...` (deterministic, no wsl.exe round-trip); other paths go through
/// `wslpath`.
pub fn to_wsl_path(distro: &str, win: &Path) -> Result<String, String> {
    let p = win.to_string_lossy().to_string();
    if let Some(mapped) = manual_to_wsl_path(&p) {
        return Ok(mapped);
    }
    if let Ok(out) = util::run_hidden("wsl.exe", &["-d", distro, "--", "wslpath", "-a", "-u", &p]) {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if s.starts_with('/') {
                return Ok(s);
            }
        }
    }
    Err(format!("could not convert '{}' to a WSL path", p))
}

/// Split a command template into argv. Whitespace separates arguments; single and
/// double quotes group; backslash only escapes whitespace, quotes and backslash.
pub fn shell_split(input: &str) -> Result<Vec<String>, String> {
    #[derive(Clone, Copy, PartialEq)]
    enum St {
        Normal,
        Single,
        Double,
    }
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut has_token = false;
    let mut chars = input.chars().peekable();
    let mut st = St::Normal;
    while let Some(c) = chars.next() {
        match st {
            St::Normal => match c {
                '\'' => {
                    st = St::Single;
                    has_token = true;
                }
                '"' => {
                    st = St::Double;
                    has_token = true;
                }
                '\\' => match chars.peek().copied() {
                    Some(n) if n.is_whitespace() || n == '"' || n == '\'' || n == '\\' => {
                        chars.next();
                        cur.push(n);
                        has_token = true;
                    }
                    _ => {
                        cur.push('\\');
                        has_token = true;
                    }
                },
                c if c.is_whitespace() => {
                    if has_token {
                        tokens.push(std::mem::take(&mut cur));
                        has_token = false;
                    }
                }
                c => {
                    cur.push(c);
                    has_token = true;
                }
            },
            St::Single => {
                if c == '\'' {
                    st = St::Normal;
                } else {
                    cur.push(c);
                }
            }
            St::Double => match c {
                '"' => st = St::Normal,
                '\\' => match chars.peek().copied() {
                    Some(n) if n == '"' || n == '\\' => {
                        chars.next();
                        cur.push(n);
                    }
                    _ => cur.push('\\'),
                },
                c => cur.push(c),
            },
        }
    }
    if st != St::Normal {
        return Err("unterminated quote in WSL template".to_string());
    }
    if has_token {
        tokens.push(cur);
    }
    Ok(tokens)
}

/// Expand the WSL template into an argv vector.
/// `{distro}` becomes the distro name, `{script}` the bash script path inside WSL.
/// If the template has no `{script}` placeholder the script is appended as the last argument.
pub fn expand_template(template: &str, distro: &str, script: &str) -> Result<Vec<String>, String> {
    let tokens = shell_split(template)?;
    if tokens.is_empty() {
        return Err("WSL template is empty".to_string());
    }
    let has_script = tokens.iter().any(|t| t.contains("{script}"));
    let mut out: Vec<String> = tokens
        .iter()
        .map(|t| t.replace("{distro}", distro).replace("{script}", script))
        .collect();
    if !has_script {
        out.push(script.to_string());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_template_expands_to_argv() {
        let argv = expand_template(
            "wsl.exe -d {distro} -- bash -l {script}",
            "Ubuntu",
            "/mnt/c/x/run.sh",
        )
        .unwrap();
        assert_eq!(
            argv,
            vec!["wsl.exe", "-d", "Ubuntu", "--", "bash", "-l", "/mnt/c/x/run.sh"]
        );
    }

    #[test]
    fn quoted_tokens_and_distro_spaces() {
        let argv = expand_template(
            "\"C:\\Program Files\\WSL\\wsl.exe\" -d \"{distro}\" -- bash -l {script}",
            "My Distro",
            "/mnt/c/x/run.sh",
        )
        .unwrap();
        assert_eq!(argv[0], r"C:\Program Files\WSL\wsl.exe");
        assert_eq!(argv[1], "-d");
        assert_eq!(argv[2], "My Distro");
        assert_eq!(argv[6], "/mnt/c/x/run.sh");
    }

    #[test]
    fn missing_script_placeholder_appends_script() {
        let argv = expand_template("wsl.exe -d {distro} -- bash -lc", "Ubuntu", "/tmp/run.sh").unwrap();
        assert_eq!(argv.last().unwrap(), "/tmp/run.sh");
    }

    #[test]
    fn shell_split_errors_on_unterminated_quote() {
        assert!(expand_template("wsl.exe -d \"{distro}", "Ubuntu", "x").is_err());
        assert!(expand_template("   ", "Ubuntu", "x").is_err());
    }

    #[test]
    fn manual_path_conversion() {
        assert_eq!(
            manual_to_wsl_path(r"C:\Users\me\AppData\Local\PullPilot\runs\run.sh").unwrap(),
            "/mnt/c/Users/me/AppData/Local/PullPilot/runs/run.sh"
        );
        assert_eq!(manual_to_wsl_path(r"\\?\D:\a b\run.sh").unwrap(), "/mnt/d/a b/run.sh");
        assert!(manual_to_wsl_path(r"relative\path").is_none());
    }

    #[test]
    fn decode_console_handles_utf16_and_utf8() {
        let mut utf16 = Vec::new();
        for u in "Ubuntu\r\0".encode_utf16() {
            utf16.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(decode_console(&utf16).replace('\0', ""), "Ubuntu\r");
        assert_eq!(decode_console(b"Ubuntu\n"), "Ubuntu\n");
    }
}
