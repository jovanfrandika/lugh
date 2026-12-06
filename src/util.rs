use anyhow::{Context, Result};

/// Unix milliseconds → `YYYY-MM-DD HH:MM` (UTC).
pub fn fmt_ms(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    // Howard Hinnant's days_from_civil inverse.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        tod / 3600,
        tod % 3600 / 60
    )
}

pub fn open_in_browser(url: &str) -> Result<()> {
    #[cfg(target_os = "macos")]
    let mut cmd = std::process::Command::new("open");
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", ""]);
        c
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let mut cmd = std::process::Command::new("xdg-open");
    cmd.arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .context("could not launch a browser")?;
    Ok(())
}

pub fn print_json<T: serde::Serialize>(v: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

/// `id-ID`, `id_id`, `ID_id` → `id_ID`.
pub fn normalize_locale(s: &str) -> Option<String> {
    let mut parts = s.trim().split(['_', '-']);
    let lang = parts.next()?;
    let country = parts.next()?;
    if parts.next().is_some()
        || lang.len() != 2
        || country.len() != 2
        || !lang
            .chars()
            .chain(country.chars())
            .all(|c| c.is_ascii_alphabetic())
    {
        return None;
    }
    Some(format!(
        "{}_{}",
        lang.to_ascii_lowercase(),
        country.to_ascii_uppercase()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_epoch_millis() {
        assert_eq!(fmt_ms(0), "1970-01-01 00:00");
        assert_eq!(fmt_ms(1_796_558_580_000), "2026-12-06 12:03");
        assert_eq!(fmt_ms(951_782_400_000), "2000-02-29 00:00");
    }

    #[test]
    fn locales() {
        assert_eq!(normalize_locale("id-ID").as_deref(), Some("id_ID"));
        assert_eq!(normalize_locale("EN_us").as_deref(), Some("en_US"));
        assert_eq!(normalize_locale("english"), None);
        assert_eq!(normalize_locale("en"), None);
    }
}
