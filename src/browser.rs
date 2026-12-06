//! Importing a browser session from DevTools: either a request copied with
//! "Copy as cURL", or just the request's `Cookie` header.
//!
//! LinkedIn may check `li_at` against the browser's other cookies (bcookie,
//! bscookie, lidc…) and its User-Agent, so lugh keeps and resends all of them.

use anyhow::{bail, Result};

#[derive(Debug, PartialEq)]
pub struct Session {
    /// The full Cookie header, as the browser sent it.
    pub cookie: String,
    pub li_at: String,
    /// JSESSIONID without quotes (the CSRF token).
    pub jsessionid: String,
    pub user_agent: Option<String>,
}

/// Parse "Copy as cURL" output (bash flavour) or a bare Cookie header.
pub fn parse(input: &str) -> Result<Session> {
    let input = input.trim();
    let (cookie, user_agent) = if input.starts_with("curl") {
        from_curl(input)
    } else {
        let c = input
            .strip_prefix("Cookie:")
            .or_else(|| input.strip_prefix("cookie:"))
            .unwrap_or(input);
        (Some(c.trim().to_string()), None)
    };
    let Some(cookie) = cookie.filter(|c| !c.is_empty()) else {
        bail!("no Cookie header found. Copy a request to www.linkedin.com from DevTools → Network (right-click → Copy → Copy as cURL)");
    };
    let get = |name: &str| {
        cookie.split(';').find_map(|kv| {
            let (k, v) = kv.trim().split_once('=')?;
            (k.trim() == name).then(|| v.trim().trim_matches('"').to_string())
        })
    };
    let Some(li_at) = get("li_at").filter(|v| !v.is_empty()) else {
        bail!("the cookies have no li_at: the request must come from a signed-in linkedin.com tab");
    };
    let Some(jsessionid) = get("JSESSIONID").filter(|v| !v.is_empty()) else {
        bail!("the cookies have no JSESSIONID: copy a request to www.linkedin.com, not to another domain");
    };
    Ok(Session {
        cookie: cookie.trim().trim_end_matches(';').to_string(),
        li_at,
        jsessionid,
        user_agent,
    })
}

fn from_curl(cmd: &str) -> (Option<String>, Option<String>) {
    let words = shell_words(cmd);
    let mut cookie = None;
    let mut ua = None;
    let mut it = words.iter();
    while let Some(w) = it.next() {
        match w.as_str() {
            "-H" | "--header" => {
                if let Some((k, v)) = it.next().and_then(|h| h.split_once(':')) {
                    match k.trim().to_ascii_lowercase().as_str() {
                        "cookie" => cookie = Some(v.trim().to_string()),
                        "user-agent" => ua = Some(v.trim().to_string()),
                        _ => {}
                    }
                }
            }
            "-b" | "--cookie" => cookie = it.next().cloned(),
            "-A" | "--user-agent" => ua = it.next().cloned(),
            _ => {}
        }
    }
    (cookie, ua)
}

/// Minimal POSIX-shell word splitting: '…', "…" with \ escapes, $'…' and
/// `\`+newline continuations.
fn shell_words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if matches!(chars.peek(), Some('\n') | Some('\r')) => {
                while matches!(chars.peek(), Some('\n') | Some('\r')) {
                    chars.next();
                }
            }
            c if c.is_whitespace() => {
                if in_word {
                    out.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            '$' if chars.peek() == Some(&'\'') => {
                chars.next();
                in_word = true;
                while let Some(c) = chars.next() {
                    match c {
                        '\'' => break,
                        '\\' => {
                            if let Some(n) = chars.next() {
                                cur.push(match n {
                                    'n' => '\n',
                                    't' => '\t',
                                    other => other,
                                });
                            }
                        }
                        c => cur.push(c),
                    }
                }
            }
            '\'' => {
                in_word = true;
                for c in chars.by_ref() {
                    if c == '\'' {
                        break;
                    }
                    cur.push(c);
                }
            }
            '"' => {
                in_word = true;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => {
                            if let Some(n) = chars.next() {
                                cur.push(n);
                            }
                        }
                        c => cur.push(c),
                    }
                }
            }
            '\\' => {
                in_word = true;
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            c => {
                in_word = true;
                cur.push(c);
            }
        }
    }
    if in_word {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const CURL: &str = r#"curl 'https://www.linkedin.com/voyager/api/me' \
  -H 'accept: application/vnd.linkedin.normalized+json+2.1' \
  -b 'bcookie="v=2&abc"; li_at=AQEtoken; JSESSIONID="ajax:123"; lidc="b=1"' \
  -H 'csrf-token: ajax:123' \
  -H 'user-agent: Mozilla/5.0 (Macintosh) Chrome/131.0.0.0 Safari/537.36'"#;

    #[test]
    fn parses_chrome_curl() {
        let s = parse(CURL).unwrap();
        assert_eq!(s.li_at, "AQEtoken");
        assert_eq!(s.jsessionid, "ajax:123");
        assert_eq!(
            s.cookie,
            r#"bcookie="v=2&abc"; li_at=AQEtoken; JSESSIONID="ajax:123"; lidc="b=1""#
        );
        assert_eq!(
            s.user_agent.as_deref(),
            Some("Mozilla/5.0 (Macintosh) Chrome/131.0.0.0 Safari/537.36")
        );
    }

    #[test]
    fn parses_firefox_cookie_header() {
        let firefox = "curl 'https://www.linkedin.com/feed/' -H 'Cookie: li_at=A; JSESSIONID=\"ajax:9\"' -H 'User-Agent: Firefox'";
        let s = parse(firefox).unwrap();
        assert_eq!((s.li_at.as_str(), s.jsessionid.as_str()), ("A", "ajax:9"));
        assert_eq!(s.user_agent.as_deref(), Some("Firefox"));
    }

    #[test]
    fn parses_bare_cookie_header() {
        let s = parse("Cookie: lang=v=2; li_at=C; JSESSIONID=\"ajax:5\";").unwrap();
        assert_eq!(s.li_at, "C");
        assert_eq!(s.jsessionid, "ajax:5");
        assert_eq!(s.cookie, "lang=v=2; li_at=C; JSESSIONID=\"ajax:5\"");
    }

    #[test]
    fn explains_missing_pieces() {
        assert!(parse("curl 'https://x' -H 'accept: */*'")
            .unwrap_err()
            .to_string()
            .contains("Copy as cURL"));
        assert!(parse("JSESSIONID=x")
            .unwrap_err()
            .to_string()
            .contains("li_at"));
        assert!(parse("li_at=x")
            .unwrap_err()
            .to_string()
            .contains("JSESSIONID"));
    }
}
