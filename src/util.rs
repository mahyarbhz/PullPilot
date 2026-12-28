use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

/// UTF-16, null-terminated, for Win32 `...W` APIs.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Run a helper process with no console window and no stdin.
pub fn run_hidden(program: &str, args: &[&str]) -> std::io::Result<Output> {
    use std::os::windows::process::CommandExt;
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
}

static ID_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Unique id for groups / actions created in the GUI.
pub fn new_id(prefix: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let n = ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}_{nanos:x}_{n:x}")
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// "2026-12-27 10:15:00Z" (UTC) from unix seconds.
pub fn utc_stamp(unix: u64) -> String {
    let days = (unix / 86_400) as i64;
    let secs = unix % 86_400;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 {
        y += 1;
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}Z",
        y,
        m,
        d,
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

/// Make a string safe for a Windows Terminal tab title and any single-line label:
/// no `;` (wt command delimiter), quotes or control characters.
pub fn sanitize_title(s: &str) -> String {
    let mut out = String::new();
    let mut last_space = false;
    for ch in s.chars() {
        let c = match ch {
            ';' | '"' | '\r' | '\n' | '\t' => ' ',
            c if c.is_control() => ' ',
            c => c,
        };
        if c == ' ' {
            if !last_space {
                out.push(' ');
            }
            last_space = true;
        } else {
            out.push(c);
            last_space = false;
        }
    }
    let t = out.trim();
    if t.chars().count() > 100 {
        t.chars().take(100).collect::<String>().trim_end().to_string()
    } else {
        t.to_string()
    }
}

pub struct IcoEntry<'a> {
    pub width: u32,
    pub height: u32,
    pub data: &'a [u8],
}

/// Pick the icon entry that best matches `prefer` pixels: the smallest entry that is
/// at least `prefer` wide, otherwise the largest one below it.
pub fn ico_entry(bytes: &[u8], prefer: u32) -> Option<IcoEntry<'_>> {
    if bytes.len() < 6 || u16::from_le_bytes([bytes[2], bytes[3]]) != 1 {
        return None;
    }
    let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
    let mut best: Option<(u64, IcoEntry)> = None;
    for i in 0..count {
        let off = 6 + i * 16;
        if off + 16 > bytes.len() {
            break;
        }
        let bw = if bytes[off] == 0 { 256u32 } else { bytes[off] as u32 };
        let bh = if bytes[off + 1] == 0 { 256u32 } else { bytes[off + 1] as u32 };
        let size = u32::from_le_bytes([bytes[off + 8], bytes[off + 9], bytes[off + 10], bytes[off + 11]]) as usize;
        let doff = u32::from_le_bytes([bytes[off + 12], bytes[off + 13], bytes[off + 14], bytes[off + 15]]) as usize;
        if size == 0 || doff + size > bytes.len() {
            continue;
        }
        let score = if bw >= prefer { (bw - prefer) as u64 } else { 5_000 + (prefer - bw) as u64 };
        if best.as_ref().map(|(s, _)| score < *s).unwrap_or(true) {
            best = Some((score, IcoEntry { width: bw, height: bh, data: &bytes[doff..doff + size] }));
        }
    }
    best.map(|(_, e)| e)
}

/// Decode a 32-bpp bottom-up DIB icon entry into top-down straight RGBA.
pub fn dib_to_rgba(dib: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if dib.len() < 40 {
        return None;
    }
    let hdr = u32::from_le_bytes(dib[0..4].try_into().ok()?) as usize;
    let w = i32::from_le_bytes(dib[4..8].try_into().ok()?);
    let h = i32::from_le_bytes(dib[8..12].try_into().ok()?);
    let bpp = u16::from_le_bytes(dib[14..16].try_into().ok()?);
    if w <= 0 || h <= 0 || bpp != 32 || hdr < 40 {
        return None;
    }
    let w = w as usize;
    let h = (h / 2) as usize;
    let need = hdr.checked_add(w.checked_mul(h)?.checked_mul(4)?)?;
    if dib.len() < need {
        return None;
    }
    let pix = &dib[hdr..need];
    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        let src_row = h - 1 - y;
        for x in 0..w {
            let s = (src_row * w + x) * 4;
            let d = (y * w + x) * 4;
            rgba[d] = pix[s + 2];
            rgba[d + 1] = pix[s + 1];
            rgba[d + 2] = pix[s];
            rgba[d + 3] = pix[s + 3];
        }
    }
    Some((w as u32, h as u32, rgba))
}

/// Local wall-clock parts (year, month, day, hour, minute) for unix seconds.
#[cfg(windows)]
pub fn local_parts(unix: u64) -> Option<(u16, u16, u16, u16, u16)> {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let ticks = (unix as u128 + 11_644_473_600u128).checked_mul(10_000_000)?;
    let ft = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    unsafe {
        FileTimeToSystemTime(&ft, &mut utc).ok()?;
    }
    let mut local = SYSTEMTIME::default();
    unsafe {
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    Some((local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute))
}

/// Display a unix timestamp in local time: just `HH:MM` when it is today,
/// `MM-DD HH:MM` within the same year, otherwise the full date and time.
pub fn format_run_time(unix: u64, now: u64) -> String {
    #[cfg(windows)]
    {
        if let (Some(a), Some(b)) = (local_parts(unix), local_parts(now)) {
            if (a.0, a.1, a.2) == (b.0, b.1, b.2) {
                return format!("{:02}:{:02}", a.3, a.4);
            }
            if a.0 == b.0 {
                return format!("{:02}-{:02} {:02}:{:02}", a.1, a.2, a.3, a.4);
            }
            return format!("{:04}-{:02}-{:02} {:02}:{:02}", a.0, a.1, a.2, a.3, a.4);
        }
    }
    let _ = now;
    utc_stamp(unix).get(11..16).unwrap_or("").to_string()
}

/// Append one line to `%LOCALAPPDATA%\PullPilot\pullpilot.log` (best effort).
pub fn log_line(msg: &str) {
    use std::io::Write;
    let p = crate::paths::log_path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        let _ = writeln!(f, "{} {}", utc_stamp(now_unix()), msg);
    }
}
