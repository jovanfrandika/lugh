//! Engaging with other people's posts: comment, react, read comments.

use crate::client::{find, find_str, Voyager};
use anyhow::{bail, Result};
use serde::Serialize;
use serde_json::{json, Value};

/// Accepts a post URL (`/feed/update/urn:li:activity:N/`, `/posts/name_slug-activity-N-xyz`),
/// a URN (`urn:li:activity:N`, `urn:li:share:N`, `urn:li:ugcPost:N`) or a bare activity id.
pub fn parse_post_urn(input: &str) -> Result<String> {
    let s = urlencoding::decode(input.trim())
        .map(|c| c.into_owned())
        .unwrap_or_else(|_| input.trim().to_string());
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) {
        return Ok(format!("urn:li:activity:{s}"));
    }
    for kind in ["activity", "ugcPost", "share"] {
        for marker in [format!("urn:li:{kind}:"), format!("{kind}-")] {
            if let Some(i) = s.find(&marker) {
                let digits: String = s[i + marker.len()..]
                    .chars()
                    .take_while(char::is_ascii_digit)
                    .collect();
                if !digits.is_empty() {
                    return Ok(format!("urn:li:{kind}:{digits}"));
                }
            }
        }
    }
    bail!("'{input}' is not a LinkedIn post URL, post URN or activity id")
}

pub fn comment(v: &Voyager, post_urn: &str, text: &str) -> Result<()> {
    if text.trim().is_empty() {
        bail!("comment text is empty");
    }
    v.post(
        "/voyagerSocialDashNormComments?decorationId=com.linkedin.voyager.dash.deco.social.NormComment-43",
        &json!({
            "commentary": {
                "text": text,
                "attributesV2": [],
                "$type": "com.linkedin.voyager.dash.common.text.TextViewModel"
            },
            "threadUrn": post_urn
        }),
    )?;
    Ok(())
}

pub const REACTIONS: [&str; 6] = [
    "LIKE",
    "PRAISE",
    "APPRECIATION",
    "EMPATHY",
    "INTEREST",
    "ENTERTAINMENT",
];

pub fn react(v: &Voyager, post_urn: &str, reaction: &str) -> Result<()> {
    v.post(
        &format!(
            "/voyagerSocialDashReactions?threadUrn={}",
            urlencoding::encode(post_urn)
        ),
        &json!({ "reactionType": reaction }),
    )?;
    Ok(())
}

#[derive(Debug, Serialize)]
pub struct Comment {
    pub author: String,
    pub text: String,
    pub at: Option<i64>,
}

pub fn comments(v: &Voyager, post_urn: &str, count: usize) -> Result<Vec<Comment>> {
    let Some(id) = post_urn.strip_prefix("urn:li:activity:") else {
        bail!("listing comments needs an activity post (urn:li:activity:…)");
    };
    Ok(parse_comments(&v.get(&format!(
        "/feed/comments?count={}&start=0&q=comments&sortOrder=RELEVANCE&updateId=activity:{id}",
        count.clamp(1, 100)
    ))?))
}

pub fn parse_comments(res: &Value) -> Vec<Comment> {
    res.get("elements")
        .and_then(Value::as_array)
        .map(|els| {
            els.iter()
                .filter_map(|c| {
                    let text = find(c, "commentV2")
                        .and_then(|x| find_str(x, "text"))
                        .or_else(|| find(c, "comment").and_then(|x| find_str(x, "text")))?;
                    let author = find(c, "commenter")
                        .and_then(|m| {
                            let f = find_str(m, "firstName")?;
                            Some(format!("{f} {}", find_str(m, "lastName").unwrap_or("")))
                        })
                        .map(|n| n.trim().to_string())
                        .unwrap_or_else(|| "?".into());
                    Some(Comment {
                        author,
                        text: text.to_string(),
                        at: c.get("createdTime").and_then(Value::as_i64),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn post_refs() {
        let a = "urn:li:activity:7123";
        assert_eq!(parse_post_urn("7123").unwrap(), a);
        assert_eq!(parse_post_urn(a).unwrap(), a);
        assert_eq!(
            parse_post_urn("https://www.linkedin.com/feed/update/urn:li:activity:7123/").unwrap(),
            a
        );
        assert_eq!(
            parse_post_urn("https://www.linkedin.com/feed/update/urn%3Ali%3Aactivity%3A7123/")
                .unwrap(),
            a
        );
        assert_eq!(
            parse_post_urn("https://www.linkedin.com/posts/jane_rust-activity-7123-AbCd?utm=x")
                .unwrap(),
            a
        );
        assert_eq!(
            parse_post_urn("urn:li:ugcPost:55").unwrap(),
            "urn:li:ugcPost:55"
        );
        assert!(parse_post_urn("https://example.com").is_err());
    }

    #[test]
    fn parses_comments() {
        let res = json!({"elements": [{
            "createdTime": 5,
            "commenter": {"com.linkedin.voyager.feed.MemberActor": {"miniProfile": {"firstName": "Ada", "lastName": "L"}}},
            "commentV2": {"text": "Great post"}
        }]});
        let c = parse_comments(&res);
        assert_eq!(c[0].author, "Ada L");
        assert_eq!(c[0].text, "Great post");
    }
}
