//! HTTP clients.
//!
//! * [`Voyager`] talks to LinkedIn's internal web API (`/voyager/api`) with a
//!   profile's session cookies, the same way the LinkedIn website does.
//! * [`guest_agent`] is a plain agent for the public, signed-out job pages.

use crate::store::Profile;
use anyhow::{anyhow, bail, Result};
use serde_json::Value;
use std::io::Read;
use std::time::Duration;

pub const BASE: &str = "https://www.linkedin.com";
pub const UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 \
                      (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36";

pub fn guest_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(30))
        .user_agent(UA)
        .build()
}

/// GET a public page, backing off on 429 (LinkedIn rate-limits guest pages quickly).
pub fn guest_get(agent: &ureq::Agent, url: &str) -> Result<String> {
    let mut wait = 2;
    for attempt in 0..5 {
        match agent
            .get(url)
            .set("accept-language", "en-US,en;q=0.9")
            .call()
        {
            Ok(r) => return Ok(r.into_string()?),
            Err(ureq::Error::Status(429, _)) | Err(ureq::Error::Status(999, _)) if attempt < 4 => {
                eprintln!("LinkedIn is rate-limiting; retrying in {wait}s…");
                std::thread::sleep(Duration::from_secs(wait));
                wait *= 2;
            }
            Err(ureq::Error::Status(code @ (429 | 999), _)) => {
                bail!("LinkedIn is rate-limiting guest requests (HTTP {code})")
            }
            Err(ureq::Error::Status(code, _)) => bail!("LinkedIn returned HTTP {code} for {url}"),
            Err(e) => return Err(e.into()),
        }
    }
    bail!("LinkedIn is rate-limiting guest requests; try again in a minute")
}

pub fn debug(msg: &str) {
    if std::env::var_os("LUGH_DEBUG").is_some() {
        eprintln!("[lugh] {msg}");
    }
}

pub struct Voyager {
    agent: ureq::Agent,
    profile: Profile,
    /// Print mutating requests instead of sending them.
    pub dry_run: bool,
}

pub enum Accept {
    Json,
    Normalized,
}

impl Voyager {
    pub fn new(profile: Profile) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(30))
            .redirects(0)
            .build();
        Self {
            agent,
            profile,
            dry_run: false,
        }
    }

    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    pub fn url(path: &str) -> String {
        if path.starts_with("https://") {
            path.to_string()
        } else {
            let path = path.trim_start_matches("/voyager/api");
            format!("{BASE}/voyager/api/{}", path.trim_start_matches('/'))
        }
    }

    fn request(&self, method: &str, url: &str, accept: Accept) -> ureq::Request {
        let csrf = self.profile.jsessionid.trim_matches('"');
        let cookie = match &self.profile.cookie {
            Some(c) => c.clone(),
            None => format!("li_at={}; JSESSIONID=\"{csrf}\"", self.profile.li_at),
        };
        self.agent
            .request(method, url)
            .set(
                "user-agent",
                self.profile.user_agent.as_deref().unwrap_or(UA),
            )
            .set("cookie", &cookie)
            .set("csrf-token", csrf)
            .set("x-restli-protocol-version", "2.0.0")
            .set("x-li-lang", "en_US")
            .set(
                "accept",
                match accept {
                    Accept::Json => "application/json",
                    Accept::Normalized => "application/vnd.linkedin.normalized+json+2.1",
                },
            )
    }

    pub fn get(&self, path: &str) -> Result<Value> {
        self.get_with(path, Accept::Json)
    }

    pub fn get_with(&self, path: &str, accept: Accept) -> Result<Value> {
        let url = Self::url(path);
        debug(&format!("GET {url}"));
        self.finish(self.request("GET", &url, accept).call())
    }

    pub fn post(&self, path: &str, body: &Value) -> Result<Value> {
        self.post_with(path, body, &[])
    }

    pub fn post_with(&self, path: &str, body: &Value, headers: &[(&str, &str)]) -> Result<Value> {
        let url = Self::url(path);
        if self.dry_run {
            println!("[dry-run] POST {url}");
            for (k, v) in headers {
                println!("[dry-run] {k}: {v}");
            }
            println!("{}", serde_json::to_string_pretty(body)?);
            return Ok(Value::Null);
        }
        debug(&format!("POST {url}"));
        let mut req = self
            .request("POST", &url, Accept::Json)
            .set("content-type", "application/json; charset=UTF-8");
        for (k, v) in headers {
            req = req.set(k, v);
        }
        self.finish(req.send_string(&body.to_string()))
    }

    /// PUT raw bytes, e.g. to an upload URL LinkedIn handed out.
    pub fn put_bytes(&self, url: &str, content_type: &str, bytes: &[u8]) -> Result<()> {
        if self.dry_run {
            println!(
                "[dry-run] PUT {url} ({} bytes, {content_type})",
                bytes.len()
            );
            return Ok(());
        }
        debug(&format!("PUT {url}"));
        self.finish(
            self.request("PUT", url, Accept::Json)
                .set("content-type", content_type)
                .send_bytes(bytes),
        )
        .map(|_| ())
    }

    fn finish(&self, r: std::result::Result<ureq::Response, ureq::Error>) -> Result<Value> {
        let name = &self.profile.name;
        match r {
            Ok(resp) => {
                let status = resp.status();
                if (300..400).contains(&status) {
                    let revoked = resp
                        .all("set-cookie")
                        .iter()
                        .any(|c| c.trim_start().starts_with("li_at=") && c.contains("1970"));
                    let why = if revoked {
                        "LinkedIn rejected its li_at token and told the client to delete it"
                    } else {
                        "it is not signed in"
                    };
                    let hint = if self.profile.cookie.is_none() {
                        format!(
                            "If fresh cookies fail the same way, import the whole browser request instead: \
                             `pbpaste | lugh profile add {name} --from-curl`"
                        )
                    } else {
                        format!("Copy a fresh request and run `lugh profile add {name} --from-curl` again")
                    };
                    return Err(NotSignedIn(format!(
                        "profile '{name}': {why} (HTTP {status}). \
                         The browser session may have been signed out. {hint}"
                    ))
                    .into());
                }
                let mut body = String::new();
                resp.into_reader()
                    .take(32 * 1024 * 1024)
                    .read_to_string(&mut body)?;
                if body.trim().is_empty() {
                    return Ok(Value::Null);
                }
                serde_json::from_str(&body).map_err(|_| {
                    anyhow!(
                        "LinkedIn sent a non-JSON reply (HTTP {status}); the endpoint may have changed. \
                         Set LUGH_DEBUG=1 for the request URL"
                    )
                })
            }
            Err(ureq::Error::Status(code, resp)) => {
                let body = resp.into_string().unwrap_or_default();
                let detail = serde_json::from_str::<Value>(&body)
                    .ok()
                    .and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_owned))
                    .unwrap_or_default();
                match code {
                    401 | 403 => Err(NotSignedIn(format!(
                        "LinkedIn rejected the session for profile '{name}' (HTTP {code}). \
                         Refresh it with `lugh profile add {name}`{}",
                        suffix(&detail)
                    ))
                    .into()),
                    429 | 999 => bail!("LinkedIn is rate-limiting this account (HTTP {code}); slow down and retry later"),
                    _ => bail!("LinkedIn returned HTTP {code}{}", suffix(&detail)),
                }
            }
            Err(e) => Err(e.into()),
        }
    }
}

/// The profile's cookies are expired, signed out or wrong.
#[derive(Debug)]
pub struct NotSignedIn(pub String);

impl std::fmt::Display for NotSignedIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotSignedIn {}

pub fn is_not_signed_in(e: &anyhow::Error) -> bool {
    e.downcast_ref::<NotSignedIn>().is_some()
}

fn suffix(detail: &str) -> String {
    if detail.is_empty() {
        String::new()
    } else {
        format!(": {detail}")
    }
}

/// Depth-first search for the first value stored under `key` anywhere in `v`.
pub fn find<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(m) => m.get(key).or_else(|| m.values().find_map(|x| find(x, key))),
        Value::Array(a) => a.iter().find_map(|x| find(x, key)),
        _ => None,
    }
}

pub fn find_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    find(v, key).and_then(Value::as_str)
}

/// `urn:li:fs_miniProfile:ACoAA…` → `ACoAA…`
pub fn urn_id(urn: &str) -> &str {
    urn.rsplit(':').next().unwrap_or(urn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn url_building() {
        assert_eq!(
            Voyager::url("/me"),
            "https://www.linkedin.com/voyager/api/me"
        );
        assert_eq!(
            Voyager::url("me"),
            "https://www.linkedin.com/voyager/api/me"
        );
        assert_eq!(
            Voyager::url("/voyager/api/me"),
            "https://www.linkedin.com/voyager/api/me"
        );
    }

    #[test]
    fn find_is_depth_first() {
        let v = json!({"a": [{"b": 1}, {"c": {"text": "hi"}}]});
        assert_eq!(find_str(&v, "text"), Some("hi"));
        assert!(find(&v, "zzz").is_none());
        assert_eq!(urn_id("urn:li:fs_miniProfile:ACoAAB"), "ACoAAB");
    }
}
