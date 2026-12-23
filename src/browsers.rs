//! Reading a LinkedIn session straight from a Chromium-based browser on macOS
//! (Brave, Chrome, Edge, Arc, Chromium), so `lugh profile add --browser` needs
//! no copying, and an expired profile can refresh itself.
//!
//! The browser keeps cookies in an SQLite file, encrypted with a key stored in
//! the macOS Keychain ("Brave Safe Storage" and so on). macOS asks once before
//! lugh may read that key. Only `linkedin.com` cookies are read, and only kept
//! in the profile file (mode 0600), like cookies imported any other way.

use crate::browser::Session;
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Browser {
    Brave,
    Chrome,
    Edge,
    Arc,
    Chromium,
}

/// Where a profile's cookies come from, so lugh can read them again when they expire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub browser: Browser,
    /// The browser's profile folder, e.g. `Default` or `Profile 1`.
    pub profile_dir: String,
}

impl Browser {
    pub fn name(self) -> &'static str {
        match self {
            Browser::Brave => "Brave",
            Browser::Chrome => "Chrome",
            Browser::Edge => "Edge",
            Browser::Arc => "Arc",
            Browser::Chromium => "Chromium",
        }
    }

    /// User data folder under `~/Library/Application Support`.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn data_dir(self) -> &'static str {
        match self {
            Browser::Brave => "BraveSoftware/Brave-Browser",
            Browser::Chrome => "Google/Chrome",
            Browser::Edge => "Microsoft Edge",
            Browser::Arc => "Arc/User Data",
            Browser::Chromium => "Chromium",
        }
    }

    /// Keychain item holding the cookie key: (service, account).
    pub fn keychain(self) -> (&'static str, &'static str) {
        match self {
            Browser::Brave => ("Brave Safe Storage", "Brave"),
            Browser::Chrome => ("Chrome Safe Storage", "Chrome"),
            Browser::Edge => ("Microsoft Edge Safe Storage", "Microsoft Edge"),
            Browser::Arc => ("Arc Safe Storage", "Arc"),
            Browser::Chromium => ("Chromium Safe Storage", "Chromium"),
        }
    }

    /// The app bundle, for the Chromium version in the User-Agent.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn app(self) -> (&'static str, &'static str) {
        match self {
            Browser::Brave => ("Brave Browser.app", "Brave Browser Framework.framework"),
            Browser::Chrome => ("Google Chrome.app", "Google Chrome Framework.framework"),
            Browser::Edge => ("Microsoft Edge.app", "Microsoft Edge Framework.framework"),
            Browser::Arc => ("Arc.app", "ArcCore.framework"),
            Browser::Chromium => ("Chromium.app", "Chromium Framework.framework"),
        }
    }
}

/// A browser profile that has a LinkedIn session.
#[derive(Debug, Clone)]
pub struct Found {
    pub dir: String,
    /// The name shown in the browser's profile menu.
    pub label: String,
}

/// A Chrome-style User-Agent for the given Chromium major version. Chromium
/// browsers on macOS all send this "reduced" form.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn user_agent(major: Option<u32>) -> String {
    format!(
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 \
         (KHTML, like Gecko) Chrome/{}.0.0.0 Safari/537.36",
        major.unwrap_or(131)
    )
}

/// `131.1.73.97` or `131.0.6778.86` → 131. Anything below 80 is not a Chromium version.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn chromium_major(version: &str) -> Option<u32> {
    let major: u32 = version.trim().split('.').next()?.parse().ok()?;
    (major >= 80).then_some(major)
}

/// Build a session from decrypted cookies `(host, name, value)`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn session_from(cookies: &[(String, String, String)], ua: String) -> Result<Session> {
    let mut jar = crate::cookies::Jar::default();
    for (host, name, value) in cookies {
        let h = host.trim_start_matches('.');
        if (h == "linkedin.com" || h == "www.linkedin.com") && !value.is_empty() {
            jar.set(name, value);
        }
    }
    let Some(li_at) = jar.get("li_at").map(str::to_string) else {
        bail!("no li_at cookie: this browser profile is not signed in to linkedin.com");
    };
    let Some(jsessionid) = jar.get_unquoted("JSESSIONID").map(str::to_string) else {
        bail!("no JSESSIONID cookie: open linkedin.com in the browser once, then try again");
    };
    Ok(Session {
        cookie: jar.header(),
        li_at,
        jsessionid,
        user_agent: Some(ua),
    })
}

#[cfg(target_os = "macos")]
pub use mac::{find, read};

#[cfg(not(target_os = "macos"))]
pub fn find(b: Browser) -> Result<Vec<Found>> {
    bail!(
        "reading cookies from {} works on macOS only for now; use `--from-curl` instead",
        b.name()
    )
}

#[cfg(not(target_os = "macos"))]
pub fn read(src: &Source) -> Result<Session> {
    find(src.browser).map(|_| unreachable!())
}

/// Pick the browser profile to use: the one asked for (folder or menu name),
/// else the only one signed in to LinkedIn.
pub fn choose(b: Browser, wanted: Option<&str>) -> Result<Found> {
    let found = find(b)?;
    let names = |f: &[Found]| {
        f.iter()
            .map(|p| format!("\"{}\" ({})", p.label, p.dir))
            .collect::<Vec<_>>()
            .join(", ")
    };
    if let Some(w) = wanted {
        return found
            .iter()
            .find(|p| p.dir.eq_ignore_ascii_case(w) || p.label.eq_ignore_ascii_case(w))
            .cloned()
            .ok_or_else(|| {
                if found.is_empty() {
                    anyhow::anyhow!("no {} profile is signed in to linkedin.com", b.name())
                } else {
                    anyhow::anyhow!(
                        "no {} profile named \"{w}\" is signed in to linkedin.com. Signed in: {}",
                        b.name(),
                        names(&found)
                    )
                }
            });
    }
    match found.len() {
        0 => bail!(
            "no {} profile is signed in to linkedin.com. Sign in there first, then run this again",
            b.name()
        ),
        1 => Ok(found[0].clone()),
        _ => bail!(
            "several {} profiles are signed in to linkedin.com: {}. Pick one with --browser-profile",
            b.name(),
            names(&found)
        ),
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use anyhow::Context;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn root(b: Browser) -> Result<PathBuf> {
        let base = dirs::data_dir().context("no Application Support folder")?;
        let root = base.join(b.data_dir());
        if !root.is_dir() {
            bail!(
                "{} doesn't seem to be installed (no {})",
                b.name(),
                root.display()
            );
        }
        Ok(root)
    }

    fn cookie_db(profile: &Path) -> Option<PathBuf> {
        [profile.join("Network/Cookies"), profile.join("Cookies")]
            .into_iter()
            .find(|p| p.is_file())
    }

    /// Browser profiles (folder, menu name) from `Local State`, or every folder with cookies.
    /// An I/O error, with what to do about the common macOS privacy refusal.
    fn read_error(path: &Path, e: std::io::Error) -> anyhow::Error {
        let hint = if e.kind() == std::io::ErrorKind::PermissionDenied {
            ". macOS (or a sandbox) is blocking access to the browser's files: run lugh in your own \
             terminal, and if it still fails, give that terminal app Full Disk Access in System \
             Settings → Privacy & Security"
        } else {
            ""
        };
        anyhow::anyhow!("can't read {}: {e}{hint}", path.display())
    }

    /// Browser profiles (folder, menu name) from `Local State`, or every folder with cookies.
    fn profiles(root: &Path) -> Result<Vec<(String, String)>> {
        // Listing the folder first turns a privacy refusal into a clear error
        // instead of "no profiles".
        let entries = std::fs::read_dir(root).map_err(|e| read_error(root, e))?;
        let state_path = root.join("Local State");
        let state: Option<serde_json::Value> = match std::fs::read(&state_path) {
            Ok(b) => serde_json::from_slice(&b).ok(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(read_error(&state_path, e)),
        };
        let mut out: Vec<(String, String)> = state
            .as_ref()
            .and_then(|s| s.pointer("/profile/info_cache"))
            .and_then(|c| c.as_object())
            .map(|m| {
                m.iter()
                    .map(|(dir, v)| {
                        let label = v.get("name").and_then(|n| n.as_str()).unwrap_or(dir);
                        (dir.clone(), label.to_string())
                    })
                    .collect()
            })
            .unwrap_or_default();
        if out.is_empty() {
            for e in entries.flatten() {
                let dir = e.file_name().to_string_lossy().into_owned();
                if cookie_db(&e.path()).is_some() {
                    out.push((dir.clone(), dir));
                }
            }
        }
        out.sort();
        Ok(out)
    }

    /// A private copy of the cookie database: the browser keeps the original locked.
    struct TempCopy(PathBuf);

    impl TempCopy {
        fn new(db: &Path) -> Result<Self> {
            use std::os::unix::fs::DirBuilderExt;
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos())
                .unwrap_or(0);
            let dir = std::env::temp_dir().join(format!("lugh-{}-{nanos}", std::process::id()));
            std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
            let me = TempCopy(dir);
            std::fs::copy(db, me.0.join("Cookies")).map_err(|e| read_error(db, e))?;
            for ext in ["-journal", "-wal"] {
                let side = PathBuf::from(format!("{}{ext}", db.display()));
                if side.is_file() {
                    let _ = std::fs::copy(&side, me.0.join(format!("Cookies{ext}")));
                }
            }
            Ok(me)
        }

        fn db(&self) -> PathBuf {
            self.0.join("Cookies")
        }
    }

    impl Drop for TempCopy {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn sqlite_json(db: &Path, sql: &str) -> Result<Vec<serde_json::Value>> {
        let out = Command::new("/usr/bin/sqlite3")
            .arg("-readonly")
            .arg("-json")
            .arg(db)
            .arg(sql)
            .output()
            .context("running /usr/bin/sqlite3")?;
        if !out.status.success() {
            bail!(
                "sqlite3 could not read the cookie database: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        let text = String::from_utf8_lossy(&out.stdout);
        if text.trim().is_empty() {
            return Ok(Vec::new());
        }
        Ok(serde_json::from_str(&text)?)
    }

    const HOSTS: &str =
        "host_key IN ('.linkedin.com','linkedin.com','www.linkedin.com','.www.linkedin.com')";

    /// (li_at cookies, all linkedin.com cookies) in a cookie database.
    fn count_linkedin(db: &Path) -> Result<(i64, i64)> {
        let copy = TempCopy::new(db)?;
        let rows = sqlite_json(
            &copy.db(),
            &format!("SELECT sum(name='li_at') AS li_at, count(*) AS n FROM cookies WHERE {HOSTS}"),
        )?;
        let get = |k: &str| {
            rows.first()
                .and_then(|r| r.get(k))
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
        };
        Ok((get("li_at"), get("n")))
    }

    /// Browser profiles signed in to LinkedIn. When there are none, the error
    /// says what was found in each profile, so "signed out" and "could not
    /// read" look different.
    pub fn find(b: Browser) -> Result<Vec<Found>> {
        let root = root(b)?;
        let mut found = Vec::new();
        let mut notes = Vec::new();
        let all = profiles(&root)?;
        for (dir, label) in &all {
            let name = format!("\"{label}\" ({dir})");
            let Some(db) = cookie_db(&root.join(dir)) else {
                notes.push(format!("{name}: no cookie file"));
                continue;
            };
            match count_linkedin(&db) {
                Ok((li_at, _)) if li_at > 0 => found.push(Found {
                    dir: dir.clone(),
                    label: label.clone(),
                }),
                Ok((_, 0)) => notes.push(format!("{name}: no linkedin.com cookies")),
                Ok((_, n)) => notes.push(format!(
                    "{name}: {n} linkedin.com cookies but no li_at, so it is signed out"
                )),
                Err(e) => notes.push(format!("{name}: could not read {}: {e:#}", db.display())),
            }
        }
        if found.is_empty() {
            if all.is_empty() {
                bail!("found no {} profiles in {}", b.name(), root.display());
            }
            bail!(
                "no {} profile is signed in to linkedin.com. What lugh found:\n  {}\n\
                 Sign in to linkedin.com in {} (or pick the browser you use with --browser), then run this again",
                b.name(),
                notes.join("\n  "),
                b.name()
            );
        }
        Ok(found)
    }

    fn keychain_key(b: Browser) -> Result<[u8; 16]> {
        let (service, account) = b.keychain();
        let password = security_framework::passwords::get_generic_password(service, account)
            .map_err(|e| {
                anyhow::anyhow!(
                    "macOS Keychain did not give lugh the \"{service}\" key ({e}). \
                     When macOS asks, enter your login password and choose Always Allow"
                )
            })?;
        let mut key = [0u8; 16];
        pbkdf2::pbkdf2_hmac::<sha1::Sha1>(&password, b"saltysalt", 1003, &mut key);
        Ok(key)
    }

    /// Decrypt one `encrypted_value` (`v10` + AES-128-CBC). Databases from
    /// version 24 on put a SHA-256 of the host in front of the value.
    pub fn decrypt(key: &[u8; 16], blob: &[u8], db_version: i64) -> Option<String> {
        use aes::cipher::{block_padding::Pkcs7, BlockModeDecrypt, KeyIvInit};
        let body = blob.strip_prefix(b"v10")?;
        let plain = cbc::Decryptor::<aes::Aes128>::new(key.into(), &[b' '; 16].into())
            .decrypt_padded_vec::<Pkcs7>(body)
            .ok()?;
        let plain = if db_version >= 24 && plain.len() >= 32 {
            &plain[32..]
        } else {
            &plain[..]
        };
        String::from_utf8(plain.to_vec()).ok()
    }

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len() / 2)
            .filter_map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok())
            .collect()
    }

    /// Chromium major version, from the app's framework folder (`Versions/131.1.73.97`).
    fn browser_major(b: Browser) -> Option<u32> {
        let (app, framework) = b.app();
        let dirs = [
            PathBuf::from("/Applications"),
            dirs::home_dir()?.join("Applications"),
        ];
        dirs.iter().find_map(|d| {
            let versions = d
                .join(app)
                .join("Contents/Frameworks")
                .join(framework)
                .join("Versions");
            std::fs::read_dir(versions)
                .ok()?
                .flatten()
                .filter_map(|e| chromium_major(&e.file_name().to_string_lossy()))
                .max()
        })
    }

    pub fn read(src: &Source) -> Result<Session> {
        let b = src.browser;
        let root = root(b)?;
        let Some(db) = cookie_db(&root.join(&src.profile_dir)) else {
            bail!("{} has no profile folder \"{}\"", b.name(), src.profile_dir);
        };
        let copy = TempCopy::new(&db)?;
        let version = sqlite_json(&copy.db(), "SELECT value FROM meta WHERE key='version'")?
            .first()
            .and_then(|r| r.get("value"))
            .and_then(|v| {
                v.as_str()
                    .map(str::to_string)
                    .or_else(|| Some(v.to_string()))
            })
            .and_then(|v| v.trim_matches('"').parse::<i64>().ok())
            .unwrap_or(0);
        let now_chrome = {
            // Chromium counts microseconds from 1601-01-01.
            let unix = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_micros() as i64)
                .unwrap_or(0);
            unix + 11_644_473_600_000_000
        };
        let rows = sqlite_json(
            &copy.db(),
            &format!(
                "SELECT host_key, name, value, hex(encrypted_value) AS enc, expires_utc \
                 FROM cookies WHERE {HOSTS} ORDER BY length(path) DESC, creation_utc"
            ),
        )?;
        drop(copy);
        let mut key = None;
        let mut cookies = Vec::new();
        for r in rows {
            let s = |k: &str| r.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
            let expires = r.get("expires_utc").and_then(|v| v.as_i64()).unwrap_or(0);
            if expires != 0 && expires < now_chrome {
                continue;
            }
            let (host, name, mut value, enc) = (s("host_key"), s("name"), s("value"), s("enc"));
            if value.is_empty() && !enc.is_empty() {
                if key.is_none() {
                    key = Some(keychain_key(b)?);
                }
                match decrypt(key.as_ref().unwrap(), &unhex(&enc), version) {
                    Some(v) => value = v,
                    None => continue,
                }
            }
            // Keep the most specific path's value (rows come longest path first).
            if !cookies
                .iter()
                .any(|(h, n, _): &(String, String, String)| h == &host && n == &name)
            {
                cookies.push((host, name, value));
            }
        }
        session_from(&cookies, user_agent(browser_major(b)))
            .map_err(|e| anyhow::anyhow!("{} profile \"{}\": {e}", b.name(), src.profile_dir))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use aes::cipher::{block_padding::Pkcs7, BlockModeEncrypt, KeyIvInit};

        fn encrypt(key: &[u8; 16], plain: &[u8]) -> Vec<u8> {
            let ct = cbc::Encryptor::<aes::Aes128>::new(key.into(), &[b' '; 16].into())
                .encrypt_padded_vec::<Pkcs7>(plain);
            [b"v10".as_slice(), &ct].concat()
        }

        #[test]
        fn decrypts_old_and_new_formats() {
            let mut key = [0u8; 16];
            pbkdf2::pbkdf2_hmac::<sha1::Sha1>(b"peanuts", b"saltysalt", 1003, &mut key);
            assert_eq!(
                decrypt(&key, &encrypt(&key, b"AQEdata"), 23).as_deref(),
                Some("AQEdata")
            );
            let with_hash = [[7u8; 32].as_slice(), b"ajax:1"].concat();
            assert_eq!(
                decrypt(&key, &encrypt(&key, &with_hash), 24).as_deref(),
                Some("ajax:1")
            );
            assert_eq!(decrypt(&key, b"v11xxxx", 24), None);
            assert_eq!(unhex("7631300a"), b"v10\n");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_and_user_agent() {
        assert_eq!(chromium_major("131.1.73.97"), Some(131));
        assert_eq!(chromium_major("1.73.97"), None);
        assert_eq!(chromium_major("Current"), None);
        assert!(user_agent(Some(143)).contains("Chrome/143.0.0.0"));
    }

    #[test]
    fn session_keeps_only_linkedin_cookies() {
        let c = |h: &str, n: &str, v: &str| (h.to_string(), n.to_string(), v.to_string());
        let s = session_from(
            &[
                c(".linkedin.com", "bcookie", "\"v=2\""),
                c(".www.linkedin.com", "li_at", "AQE"),
                c(".www.linkedin.com", "JSESSIONID", "\"ajax:5\""),
                c(".ads.linkedin.com", "x", "1"),
            ],
            user_agent(None),
        )
        .unwrap();
        assert_eq!(
            s.cookie,
            "bcookie=\"v=2\"; li_at=AQE; JSESSIONID=\"ajax:5\""
        );
        assert_eq!((s.li_at.as_str(), s.jsessionid.as_str()), ("AQE", "ajax:5"));
        assert!(session_from(&[c(".linkedin.com", "bcookie", "1")], user_agent(None)).is_err());
    }
}
