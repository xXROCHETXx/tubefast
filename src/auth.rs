use crate::app_id;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub const ORIGIN: &str = "https://music.youtube.com";
pub const SESSION_KEPT: &str = if cfg!(windows) {
    "The session stays on this computer, encrypted with your Windows account."
} else {
    "The session stays on this computer, in a file only your user account can read."
};

fn pair_value<'a>(cookie: &'a str, name: &str) -> Option<&'a str> {
    cookie.split("; ").find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
}

fn sapisid(cookie: &str) -> Option<&str> {
    pair_value(cookie, "__Secure-3PAPISID").or_else(|| pair_value(cookie, "SAPISID"))
}

pub fn clean_cookie(pasted: &str) -> Result<String, String> {
    let raw = pasted.trim();
    let raw = match raw.split_once(':') {
        Some((name, value)) if name.eq_ignore_ascii_case("cookie") => value.trim(),
        _ => raw,
    };
    if raw.len() > 32_768 || !raw.is_ascii() || raw.chars().any(char::is_control) {
        return Err("Paste the Cookie value on a single line.".to_owned());
    }
    let cookie = raw
        .split(';')
        .map(str::trim)
        .filter(|pair| !pair.is_empty())
        .collect::<Vec<_>>()
        .join("; ");
    if sapisid(&cookie).is_none_or(str::is_empty)
        || ["__Secure-3PSID", "__Secure-1PSID"]
            .iter()
            .all(|name| pair_value(&cookie, name).is_none_or(str::is_empty))
    {
        return Err("This cookie does not contain a complete YouTube Music sign-in.".to_owned());
    }
    Ok(cookie)
}

pub fn same_login(first: &str, second: &str) -> bool {
    sapisid(first).is_some() && sapisid(first) == sapisid(second)
}

fn days_since_epoch(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    era * 146_097 + year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year - 719_468
}

fn expires_at(text: &str) -> Option<i64> {
    let parts: Vec<&str> = text.split([' ', ',', '-', ':']).filter(|part| !part.is_empty()).collect();
    let weekday = usize::from(parts.first().is_some_and(|part| part.parse::<u32>().is_err()));
    let [day, month, year, hour, minute, second, ..] = parts[weekday..] else {
        return None;
    };
    let month = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"]
        .iter()
        .position(|name| month.to_ascii_lowercase().starts_with(name))? as i64
        + 1;
    let year: i64 = year.parse().ok()?;
    let year = if year < 70 {
        year + 2000
    } else if year < 100 {
        year + 1900
    } else {
        year
    };
    let clock = hour.parse::<i64>().ok()? * 3600 + minute.parse::<i64>().ok()? * 60 + second.parse::<i64>().ok()?;
    Some(days_since_epoch(year, month, day.parse().ok()?) * 86_400 + clock)
}

fn live_update(header: &str, now: i64) -> Option<(String, String)> {
    let mut parts = header.split(';');
    let (name, value) = parts.next()?.split_once('=')?;
    let (name, value) = (name.trim(), value.trim());
    if name.is_empty() || value.is_empty() {
        return None;
    }
    for attribute in parts {
        let (key, text) = attribute
            .split_once('=')
            .map_or((attribute.trim(), ""), |(key, text)| (key.trim(), text.trim()));
        match key.to_ascii_lowercase().as_str() {
            "domain" => {
                let domain = text.trim_start_matches('.').to_ascii_lowercase();
                if domain != "youtube.com" && !domain.ends_with(".youtube.com") {
                    return None;
                }
            }
            "max-age" if text.parse::<i64>().is_ok_and(|seconds| seconds <= 0) => return None,
            "expires" if expires_at(text).is_some_and(|at| at <= now) => return None,
            _ => {}
        }
    }
    Some((name.to_owned(), value.to_owned()))
}

pub fn merge_set_cookies(cookie: &str, set_cookies: &[&str], now: i64) -> Option<String> {
    let mut pairs: Vec<(String, String)> = cookie
        .split("; ")
        .filter_map(|pair| pair.split_once('='))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect();
    let mut changed = false;
    for (name, value) in set_cookies.iter().filter_map(|header| live_update(header, now)) {
        match pairs.iter_mut().find(|(known, _)| *known == name) {
            Some((_, old)) if *old == value => {}
            Some((_, old)) => {
                *old = value;
                changed = true;
            }
            None => {
                pairs.push((name, value));
                changed = true;
            }
        }
    }
    changed.then(|| {
        pairs
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ")
    })
}

pub fn authorization(cookie: &str, unix_seconds: u64) -> Option<String> {
    let input = format!("{unix_seconds} {} {ORIGIN}", sapisid(cookie)?);
    let digest = ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, input.as_bytes());
    let hex: String = digest.as_ref().iter().map(|byte| format!("{byte:02x}")).collect();
    Some(format!("SAPISIDHASH {unix_seconds}_{hex}"))
}

fn rotate_stored(file: &Path, used: &str, set_cookies: &[&str], now: i64) {
    let Some(_lock) = lock_session(file) else { return };
    let Some(stored) = read_session(file).filter(|stored| same_login(stored, used)) else {
        return;
    };
    if let Some(merged) = merge_set_cookies(&stored, set_cookies, now) {
        let _ = write_session(file, &merged);
    }
}

pub fn persist_rotation(used: &str, set_cookies: &[&str], now: i64) {
    if let Some(file) = session_file() {
        rotate_stored(&file, used, set_cookies, now);
    }
}

fn session_file() -> Option<PathBuf> {
    Some(eframe::storage_dir(app_id())?.join("session.bin"))
}

fn private_dir(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir)?.permissions().mode();
        if mode & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode & 0o700))?;
        }
    }
    Ok(())
}

fn lock_session(file: &Path) -> Option<std::fs::File> {
    private_dir(file.parent()?).ok()?;
    let mut options = std::fs::OpenOptions::new();
    options.create(true).write(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let lock = options.open(file.with_extension("lock")).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = lock.metadata().ok()?.permissions().mode();
        if mode & 0o077 != 0 {
            lock.set_permissions(std::fs::Permissions::from_mode(mode & 0o700)).ok()?;
        }
    }
    lock.lock().ok()?;
    Some(lock)
}

pub fn secure_session_storage() {
    if let Some(file) = session_file() {
        drop(lock_session(&file));
    }
}

fn read_session(file: &Path) -> Option<String> {
    String::from_utf8(seal(&std::fs::read(file).ok()?, false)?).ok()
}

fn write_session(file: &Path, cookie: &str) -> Result<(), String> {
    let sealed = seal(cookie.as_bytes(), true).ok_or("This sign-in cannot be kept after a restart on this system.")?;
    let staged = file.with_extension("tmp");
    let mut private = std::fs::OpenOptions::new();
    private.create_new(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut private, 0o600);
    let _ = std::fs::remove_file(&staged);
    private_dir(file.parent().unwrap_or(Path::new(".")))
        .and_then(|()| private.open(&staged)?.write_all(&sealed))
        .and_then(|()| std::fs::rename(&staged, file))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&staged);
        })
        .map_err(|e| e.to_string())
}

pub fn store(cookie: &str) -> Result<(), String> {
    let file = session_file().ok_or("There is no folder to keep the sign-in in.")?;
    let _lock = lock_session(&file);
    write_session(&file, cookie)
}

pub fn load() -> Option<String> {
    read_session(&session_file()?)
}

fn translation_key_file() -> Option<PathBuf> {
    Some(eframe::storage_dir(app_id())?.join("deepl.bin"))
}

pub fn store_translation_key(key: &str) -> Result<(), String> {
    let file = translation_key_file().ok_or("There is no folder to keep the key in.")?;
    let _lock = lock_session(&file);
    if key.is_empty() {
        let _ = std::fs::remove_file(file);
        return Ok(());
    }
    write_session(&file, key).map_err(|_| "The key could not be kept on this system.".to_owned())
}

pub fn load_translation_key() -> Option<String> {
    read_session(&translation_key_file()?)
}

pub fn forget() {
    if let Some(file) = session_file() {
        let _lock = lock_session(&file);
        let _ = std::fs::remove_file(file);
    }
}

pub fn forget_if_stored(cookie: &str) {
    let Some(file) = session_file() else { return };
    let _lock = lock_session(&file);
    if read_session(&file).as_deref() == Some(cookie) {
        let _ = std::fs::remove_file(file);
    }
}

#[cfg(windows)]
fn seal(data: &[u8], protect: bool) -> Option<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CryptProtectData, CryptUnprotectData};
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    unsafe {
        let done = if protect {
            CryptProtectData(&input, null(), null(), null(), null(), 0, &mut output)
        } else {
            CryptUnprotectData(&input, null_mut(), null(), null(), null(), 0, &mut output)
        };
        if done == 0 || output.pbData.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Some(bytes)
    }
}

#[cfg(not(windows))]
fn seal(data: &[u8], _protect: bool) -> Option<Vec<u8>> {
    Some(data.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_a_complete_local_session_and_rejects_multiline_headers() {
        let cookie = "SAPISID=example; __Secure-3PSID=example";
        assert_eq!(clean_cookie(&format!("Cookie: {cookie}")).unwrap(), cookie);
        assert!(clean_cookie("SAPISID=example").is_err());
        assert!(clean_cookie(&format!("{cookie}\r\nX-Other: example")).is_err());
    }

    #[test]
    fn signs_requests_the_way_youtube_expects() {
        let cookie = "SID=a; SAPISID=first; __Secure-3PAPISID=abc/123; LOGIN_INFO=x";
        assert_eq!(sapisid(cookie), Some("abc/123"));
        assert_eq!(sapisid("SID=a; SAPISIDX=no"), None);
        let expected = "SAPISIDHASH 1700000000_149e3c5c81746e107a88a2e0103de8a4b63040a3";
        assert_eq!(authorization(cookie, 1_700_000_000).as_deref(), Some(expected));
        assert_eq!(authorization("SID=a", 1_700_000_000), None);
    }

    #[cfg(windows)]
    #[test]
    fn sealed_sessions_round_trip_and_are_not_plain_text() {
        let sealed = seal(b"SAPISID=secret", true).unwrap();
        assert!(!sealed.windows(6).any(|window| window == b"secret"));
        assert_eq!(seal(&sealed, false).unwrap(), b"SAPISID=secret");
        assert!(seal(b"not a sealed blob", false).is_none());
    }
}
