//! A minimal cookie jar for one LinkedIn session.
//!
//! LinkedIn refreshes cookies (`JSESSIONID`, `lidc`, sometimes `li_at`) in
//! `Set-Cookie` headers on ordinary responses, the way it does in a browser.
//! lugh merges those into the profile so the saved session stays current.

/// Cookies in the order they were first seen, as `(name, value)`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Jar(pub Vec<(String, String)>);

impl Jar {
    /// Parse a `Cookie` request header (`a=1; b="2"`).
    pub fn parse(header: &str) -> Self {
        let mut jar = Jar::default();
        for part in header.split(';') {
            if let Some((k, v)) = part.trim().split_once('=') {
                let k = k.trim();
                if !k.is_empty() {
                    jar.set(k, v.trim());
                }
            }
        }
        jar
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    /// The value with any surrounding quotes removed (`JSESSIONID="ajax:1"` → `ajax:1`).
    pub fn get_unquoted(&self, name: &str) -> Option<&str> {
        self.get(name).map(|v| v.trim_matches('"'))
    }

    pub fn set(&mut self, name: &str, value: &str) {
        match self.0.iter_mut().find(|(k, _)| k == name) {
            Some(slot) => slot.1 = value.to_string(),
            None => self.0.push((name.to_string(), value.to_string())),
        }
    }

    pub fn remove(&mut self, name: &str) {
        self.0.retain(|(k, _)| k != name);
    }

    pub fn header(&self) -> String {
        self.0
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// Apply `Set-Cookie` header values. Returns true when the jar changed.
    pub fn apply(&mut self, set_cookies: &[&str]) -> bool {
        let before = self.clone();
        for sc in set_cookies {
            let mut parts = sc.split(';');
            let Some((name, value)) = parts.next().and_then(|nv| nv.split_once('=')) else {
                continue;
            };
            let (name, value) = (name.trim(), value.trim());
            if name.is_empty() {
                continue;
            }
            let mut foreign = false;
            let mut expired = false;
            for attr in parts {
                let (k, v) = attr.split_once('=').unwrap_or((attr, ""));
                let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
                match k.as_str() {
                    "domain" => {
                        let d = v.trim_start_matches('.').to_ascii_lowercase();
                        foreign = !(d == "linkedin.com" || d == "www.linkedin.com");
                    }
                    "max-age" => expired |= v.parse::<i64>().is_ok_and(|n| n <= 0),
                    "expires" => expired |= expires_in_past(v),
                    _ => {}
                }
            }
            if foreign {
                continue;
            }
            if expired
                || value.is_empty()
                || value == "\"\""
                || value.eq_ignore_ascii_case("delete me")
            {
                self.remove(name);
            } else {
                self.set(name, value);
            }
        }
        *self != before
    }
}

/// True for an `Expires` date before now. Only the year is checked: LinkedIn
/// deletes cookies with dates in 1970, and refreshes them with dates months ahead.
fn expires_in_past(v: &str) -> bool {
    let year = v
        .split(|c: char| !c.is_ascii_digit())
        .filter(|w| w.len() == 4)
        .find_map(|w| w.parse::<i32>().ok());
    match year {
        Some(y) => y < current_year(),
        None => false,
    }
}

fn current_year() -> i32 {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Close enough for comparing years: 365.2425 days a year.
    1970 + (secs / 31_556_952) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_header_round_trip() {
        let j = Jar::parse(r#"bcookie="v=2&a"; li_at=AQE; JSESSIONID="ajax:1""#);
        assert_eq!(j.get("li_at"), Some("AQE"));
        assert_eq!(j.get_unquoted("JSESSIONID"), Some("ajax:1"));
        assert_eq!(
            j.header(),
            r#"bcookie="v=2&a"; li_at=AQE; JSESSIONID="ajax:1""#
        );
    }

    #[test]
    fn applies_refreshes_and_deletions() {
        let mut j = Jar::parse(r#"li_at=OLD; JSESSIONID="ajax:1"; lidc="b=1""#);
        let changed = j.apply(&[
            r#"JSESSIONID="ajax:2"; Domain=.www.linkedin.com; Path=/; Secure"#,
            r#"lidc="b=2"; Expires=Wed, 16 Dec 2099 00:00:00 GMT; domain=.linkedin.com"#,
            "bscookie=x; Max-Age=0",
            "li_rm=gone; Expires=Thu, 01 Jan 1970 00:00:00 GMT",
            "new=1; Path=/",
        ]);
        assert!(changed);
        assert_eq!(
            j.header(),
            r#"li_at=OLD; JSESSIONID="ajax:2"; lidc="b=2"; new=1"#
        );
        assert!(!j.apply(&["new=1"]), "same value is not a change");
    }

    #[test]
    fn ignores_other_domains_and_junk() {
        let mut j = Jar::parse("li_at=A");
        assert!(!j.apply(&["x=1; Domain=.example.com", "novalue", "=3"]));
        assert!(j.apply(&["li_at=; Path=/"]));
        assert_eq!(j.get("li_at"), None);
    }
}
