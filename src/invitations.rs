//! Received connection invitations: list, accept, ignore.

use crate::client::{find_str, urn_id, Voyager};
use anyhow::{bail, Result};
use serde::Serialize;
use serde_json::{json, Value};

#[derive(Debug, Serialize)]
pub struct Invitation {
    /// Numeric invitation id (from `urn:li:fs_relInvitation:<id>`).
    pub id: String,
    #[serde(skip)]
    pub shared_secret: String,
    pub from_name: String,
    pub from_headline: Option<String>,
    pub from_public_id: Option<String>,
    pub message: Option<String>,
    pub sent_at: Option<i64>,
    pub status: Option<String>,
}

pub fn list(v: &Voyager, count: usize) -> Result<Vec<Invitation>> {
    Ok(parse(&v.get(&format!(
        "/relationships/invitationViews?start=0&count={}&includeInsights=true&q=receivedInvitation",
        count.clamp(1, 100)
    ))?))
}

pub fn parse(res: &Value) -> Vec<Invitation> {
    let Some(els) = res.get("elements").and_then(Value::as_array) else {
        return vec![];
    };
    els.iter()
        .filter_map(|e| {
            let inv = e.get("invitation").unwrap_or(e);
            let id = urn_id(inv.get("entityUrn")?.as_str()?).to_string();
            let from = inv.get("fromMember");
            let name = from
                .map(|m| {
                    format!(
                        "{} {}",
                        find_str(m, "firstName").unwrap_or(""),
                        find_str(m, "lastName").unwrap_or("")
                    )
                    .trim()
                    .to_string()
                })
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "(unknown)".into());
            Some(Invitation {
                id,
                shared_secret: inv.get("sharedSecret")?.as_str()?.to_string(),
                from_name: name,
                from_headline: from
                    .and_then(|m| find_str(m, "occupation"))
                    .map(str::to_owned),
                from_public_id: from
                    .and_then(|m| find_str(m, "publicIdentifier"))
                    .map(str::to_owned),
                message: inv
                    .get("message")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|m| !m.is_empty())
                    .map(str::to_owned),
                sent_at: inv.get("sentTime").and_then(Value::as_i64),
                status: inv
                    .get("invitationType")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
        })
        .collect()
}

/// Find an invitation by id, sender public id, or sender name (case-insensitive).
pub fn pick<'a>(invs: &'a [Invitation], key: &str) -> Result<&'a Invitation> {
    let k = key.trim().trim_start_matches("urn:li:fs_relInvitation:");
    let k_low = k.to_lowercase();
    let public = crate::messages::public_id_from(k).to_lowercase();
    let hits: Vec<&Invitation> = invs
        .iter()
        .filter(|i| {
            i.id == k
                || i.from_public_id
                    .as_deref()
                    .map(str::to_lowercase)
                    .as_deref()
                    == Some(public.as_str())
                || i.from_name.to_lowercase() == k_low
        })
        .collect();
    match hits.as_slice() {
        [one] => Ok(one),
        [] => bail!("no pending invitation matches '{key}'. See `lugh invitations list`"),
        _ => bail!("'{key}' matches several invitations; use the id from `lugh invitations list`"),
    }
}

pub enum Action {
    Accept,
    Ignore,
}

pub fn respond(v: &Voyager, inv: &Invitation, action: Action) -> Result<()> {
    let action = match action {
        Action::Accept => "accept",
        Action::Ignore => "ignore",
    };
    v.post(
        &format!("/relationships/invitations/{}?action={action}", inv.id),
        &json!({
            "invitationId": inv.id,
            "invitationSharedSecret": inv.shared_secret,
            "isGenericInvitation": false
        }),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Value {
        json!({"elements": [
            {"entityUrn": "urn:li:fs_relInvitationView:1", "invitation": {
                "entityUrn": "urn:li:fs_relInvitation:7123", "sharedSecret": "s3cr",
                "message": "  Hi! Met you at RustConf. ", "sentTime": 1_796_558_580_000_i64,
                "invitationType": "CONNECTION",
                "fromMember": {"firstName": "Ada", "lastName": "Lovelace",
                    "occupation": "Engineer at Acme", "publicIdentifier": "ada-l"}}},
            {"invitation": {"entityUrn": "urn:li:fs_relInvitation:8", "sharedSecret": "x",
                "message": null, "fromMember": {"firstName": "Bob", "lastName": "",
                "publicIdentifier": "bob"}}},
            {"invitation": {"entityUrn": "urn:li:fs_relInvitation:9"}}
        ]})
    }

    #[test]
    fn parses_invitations() {
        let invs = parse(&sample());
        assert_eq!(invs.len(), 2, "the one without a shared secret is unusable");
        assert_eq!(invs[0].id, "7123");
        assert_eq!(invs[0].from_name, "Ada Lovelace");
        assert_eq!(invs[0].from_headline.as_deref(), Some("Engineer at Acme"));
        assert_eq!(invs[0].message.as_deref(), Some("Hi! Met you at RustConf."));
        assert_eq!(invs[1].message, None);
    }

    #[test]
    fn picks_by_id_public_id_or_name() {
        let invs = parse(&sample());
        assert_eq!(pick(&invs, "7123").unwrap().id, "7123");
        assert_eq!(pick(&invs, "urn:li:fs_relInvitation:8").unwrap().id, "8");
        assert_eq!(
            pick(&invs, "https://www.linkedin.com/in/ada-l/")
                .unwrap()
                .id,
            "7123"
        );
        assert_eq!(pick(&invs, "bob").unwrap().id, "8");
        assert_eq!(pick(&invs, "ada lovelace").unwrap().id, "7123");
        assert!(pick(&invs, "nobody").is_err());
    }
}
