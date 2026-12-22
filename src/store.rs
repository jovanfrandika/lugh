//! On-disk profile store.
//!
//! Layout (under `$LUGH_HOME`, default `<config dir>/lugh`):
//!
//! ```text
//! config.json            { "default": "work" }
//! profiles/<name>.json   session cookies + cached identity, mode 0600
//! ```
//!
//! Every profile is an independent session, so any number of them can be
//! used at the same time (different terminals, `--profile`, `--all-profiles`).

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Profile {
    pub name: String,
    /// `li_at` cookie: the long-lived LinkedIn session token.
    pub li_at: String,
    /// `JSESSIONID` cookie value without quotes, e.g. `ajax:123…`. Doubles as the CSRF token.
    pub jsessionid: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub public_id: Option<String>,
    /// Member id, the `ACoAA…` part of `urn:li:fsd_profile:ACoAA…`.
    #[serde(default)]
    pub member_id: Option<String>,
    /// Default location for `lugh jobs search`.
    #[serde(default)]
    pub location: Option<String>,
    /// The browser's full Cookie header, when imported with `--from-curl`.
    /// Sent as-is so LinkedIn sees the same cookies as the browser.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cookie: Option<String>,
    /// The browser's User-Agent, when imported with `--from-curl`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    /// The browser profile the cookies were read from with `--browser`; lugh
    /// reads it again when the session expires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<crate::browsers::Source>,
}

impl Profile {
    pub fn new(name: &str) -> Self {
        Profile {
            name: name.to_string(),
            li_at: String::new(),
            jsessionid: String::new(),
            display_name: None,
            public_id: None,
            member_id: None,
            location: None,
            cookie: None,
            user_agent: None,
            source: None,
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Config {
    #[serde(default)]
    default: Option<String>,
}

#[derive(Clone)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn open() -> Result<Self> {
        let root = match std::env::var_os("LUGH_HOME") {
            Some(p) if !p.is_empty() => PathBuf::from(p),
            _ => dirs::config_dir()
                .context("cannot find a config directory; set LUGH_HOME")?
                .join("lugh"),
        };
        Self::at(root)
    }

    pub fn at(root: PathBuf) -> Result<Self> {
        fs::create_dir_all(root.join("profiles"))
            .with_context(|| format!("creating {}", root.display()))?;
        restrict_dir(&root)?;
        restrict_dir(&root.join("profiles"))?;
        Ok(Self { root })
    }

    fn profile_path(&self, name: &str) -> PathBuf {
        self.root.join("profiles").join(format!("{name}.json"))
    }

    fn config(&self) -> Result<Config> {
        let p = self.root.join("config.json");
        if !p.exists() {
            return Ok(Config::default());
        }
        serde_json::from_slice(&fs::read(&p)?).with_context(|| format!("parsing {}", p.display()))
    }

    fn save_config(&self, c: &Config) -> Result<()> {
        write_private(
            &self.root.join("config.json"),
            &serde_json::to_vec_pretty(c)?,
        )
    }

    pub fn list(&self) -> Result<Vec<Profile>> {
        let mut out = Vec::new();
        for entry in fs::read_dir(self.root.join("profiles"))? {
            let path = entry?.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json") {
                let p: Profile = serde_json::from_slice(&fs::read(&path)?)
                    .with_context(|| format!("parsing {}", path.display()))?;
                out.push(p);
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    pub fn get(&self, name: &str) -> Result<Profile> {
        validate_name(name)?;
        let path = self.profile_path(name);
        if !path.exists() {
            bail!("no profile named '{name}'. Add it with `lugh profile add {name}`");
        }
        Ok(serde_json::from_slice(&fs::read(&path)?)?)
    }

    pub fn save(&self, p: &Profile) -> Result<()> {
        validate_name(&p.name)?;
        write_private(&self.profile_path(&p.name), &serde_json::to_vec_pretty(p)?)?;
        let mut c = self.config()?;
        if c.default.is_none() {
            c.default = Some(p.name.clone());
            self.save_config(&c)?;
        }
        Ok(())
    }

    pub fn remove(&self, name: &str) -> Result<()> {
        validate_name(name)?;
        let path = self.profile_path(name);
        if !path.exists() {
            bail!("no profile named '{name}'");
        }
        fs::remove_file(path)?;
        let mut c = self.config()?;
        if c.default.as_deref() == Some(name) {
            c.default = self.list()?.first().map(|p| p.name.clone());
            self.save_config(&c)?;
        }
        Ok(())
    }

    pub fn default_name(&self) -> Result<Option<String>> {
        Ok(self.config()?.default)
    }

    pub fn set_default(&self, name: &str) -> Result<()> {
        self.get(name)?;
        let mut c = self.config()?;
        c.default = Some(name.to_string());
        self.save_config(&c)
    }

    /// Store fresh session cookies, keeping everything else in the saved profile
    /// (it may have changed since this command started).
    pub fn save_session(&self, p: &Profile) -> Result<()> {
        let mut saved = self.get(&p.name).unwrap_or_else(|_| p.clone());
        saved.li_at = p.li_at.clone();
        saved.jsessionid = p.jsessionid.clone();
        saved.cookie = p.cookie.clone();
        saved.user_agent = p.user_agent.clone();
        write_private(
            &self.profile_path(&p.name),
            &serde_json::to_vec_pretty(&saved)?,
        )
    }

    /// The profile a command runs as: `--profile`/`LUGH_PROFILE`, else the default.
    pub fn resolve(&self, requested: Option<&str>) -> Result<Profile> {
        match requested {
            Some(n) => self.get(n),
            None => match self.default_name()? {
                Some(n) => self.get(&n),
                None => bail!("no profile yet. Add one with `lugh profile add <name>`"),
            },
        }
    }

    /// A cache file shared by all profiles (e.g. resolved job-search locations).
    pub fn cache_file(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    /// Per-profile data directory (resume upload log, etc).
    pub fn data_dir(&self, name: &str) -> Result<PathBuf> {
        let d = self.root.join("data").join(name);
        fs::create_dir_all(&d)?;
        restrict_dir(&self.root.join("data"))?;
        restrict_dir(&d)?;
        Ok(d)
    }
}

pub fn validate_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        && !name.starts_with('.');
    if !ok {
        bail!("profile names may use letters, digits, '-', '_' and '.' (max 64), and may not start with '.'");
    }
    Ok(())
}

pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    {
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            f.write_all(bytes)?;
        }
        #[cfg(not(unix))]
        fs::write(&tmp, bytes)?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

fn restrict_dir(_p: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(_p, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(name: &str) -> Profile {
        Profile {
            li_at: "AQE".into(),
            jsessionid: "ajax:1".into(),
            ..Profile::new(name)
        }
    }

    #[test]
    fn first_profile_becomes_default_and_removal_moves_default() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::at(dir.path().to_path_buf()).unwrap();
        s.save(&profile("work")).unwrap();
        s.save(&profile("personal")).unwrap();
        assert_eq!(s.default_name().unwrap().as_deref(), Some("work"));
        assert_eq!(s.resolve(Some("personal")).unwrap().name, "personal");
        s.remove("work").unwrap();
        assert_eq!(s.default_name().unwrap().as_deref(), Some("personal"));
        assert_eq!(s.list().unwrap().len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn profile_files_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let s = Store::at(dir.path().to_path_buf()).unwrap();
        s.save(&profile("a")).unwrap();
        let mode = fs::metadata(dir.path().join("profiles/a.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn save_session_keeps_other_fields() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::at(dir.path().to_path_buf()).unwrap();
        s.save(&profile("w")).unwrap();
        let mut stale = s.get("w").unwrap();
        let mut newer = stale.clone();
        newer.location = Some("Tokyo".into());
        s.save(&newer).unwrap();
        stale.cookie = Some("li_at=NEW".into());
        stale.li_at = "NEW".into();
        s.save_session(&stale).unwrap();
        let got = s.get("w").unwrap();
        assert_eq!(
            (got.li_at.as_str(), got.location.as_deref()),
            ("NEW", Some("Tokyo"))
        );
    }

    #[test]
    fn rejects_path_like_names() {
        assert!(validate_name("../x").is_err());
        assert!(validate_name(".hidden").is_err());
        assert!(validate_name("work-1").is_ok());
    }
}
