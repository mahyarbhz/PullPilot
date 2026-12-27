use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, REG_VALUE_TYPE,
};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "PullPilot";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The raw `PullPilot` value in HKCU\...\Run, if any.
pub fn current_value() -> Option<String> {
    let key = wide(RUN_KEY);
    let name = wide(VALUE_NAME);
    unsafe {
        let mut hkey = HKEY::default();
        let rc = RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), 0, KEY_QUERY_VALUE, &mut hkey);
        if rc.0 != 0 {
            return None;
        }
        let mut buf = vec![0u16; 2048];
        let mut size = (buf.len() * 2) as u32;
        let mut ty = REG_VALUE_TYPE::default();
        let rc = RegQueryValueExW(
            hkey,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut size),
        );
        let _ = RegCloseKey(hkey);
        if rc.0 != 0 || ty != REG_SZ {
            return None;
        }
        let n = ((size as usize) / 2).min(buf.len());
        let s = String::from_utf16_lossy(&buf[..n]);
        Some(s.trim_end_matches('\0').to_string())
    }
}

/// True when the Run value points at a pullpilot.exe (this app).
pub fn is_enabled() -> bool {
    current_value()
        .map(|v| v.to_lowercase().contains("pullpilot.exe"))
        .unwrap_or(false)
}

/// Add or remove the per-user Run entry for the current executable.
pub fn set_enabled(on: bool) -> Result<(), String> {
    let key = wide(RUN_KEY);
    let name = wide(VALUE_NAME);
    unsafe {
        let mut hkey = HKEY::default();
        let rc = RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), 0, KEY_SET_VALUE, &mut hkey);
        if rc.0 != 0 {
            return Err(format!("could not open HKCU\\{RUN_KEY} (error {})", rc.0));
        }
        let result = if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let value = format!("\"{}\"", exe.display());
            let data = wide(&value);
            let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2);
            let rc = RegSetValueExW(hkey, PCWSTR(name.as_ptr()), 0, REG_SZ, Some(bytes));
            if rc.0 == 0 {
                Ok(())
            } else {
                Err(format!("RegSetValueExW failed (error {})", rc.0))
            }
        } else {
            let rc = RegDeleteValueW(hkey, PCWSTR(name.as_ptr()));
            // 2 = ERROR_FILE_NOT_FOUND: already absent, fine.
            if rc.0 == 0 || rc.0 == 2 {
                Ok(())
            } else {
                Err(format!("RegDeleteValueW failed (error {})", rc.0))
            }
        };
        let _ = RegCloseKey(hkey);
        result
    }
}
