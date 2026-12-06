//! Messaging inbox: list conversations, read a thread, send, mark as read.

use crate::client::{find, find_str, urn_id, Voyager};
use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};

#[derive(Debug, Serialize)]
pub struct Conversation {
    pub id: String,
    pub participants: Vec<String>,
    pub unread: u64,
    pub last_activity: Option<i64>,
    pub last_from: Option<String>,
    pub last_text: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Message {
    pub from: String,
    pub at: Option<i64>,
    pub text: String,
}

pub fn list(v: &Voyager) -> Result<Vec<Conversation>> {
    Ok(parse_conversations(
        &v.get("/messaging/conversations?keyVersion=LEGACY_INBOX")?,
    ))
}

pub fn thread(v: &Voyager, id: &str) -> Result<Vec<Message>> {
    let mut msgs = parse_events(&v.get(&format!(
        "/messaging/conversations/{}/events",
        conversation_id(id)
    ))?);
    msgs.sort_by_key(|m| m.at);
    Ok(msgs)
}

fn message_event(text: &str) -> Value {
    json!({
        "eventCreate": {
            "originToken": origin_token(),
            "value": {
                "com.linkedin.voyager.messaging.create.MessageCreate": {
                    "attributedBody": { "text": text, "attributes": [] },
                    "attachments": []
                }
            }
        },
        "dedupeByClientGeneratedToken": false
    })
}

pub fn send(v: &Voyager, id: &str, text: &str) -> Result<()> {
    check_text(text)?;
    v.post(
        &format!(
            "/messaging/conversations/{}/events?action=create",
            conversation_id(id)
        ),
        &message_event(text),
    )?;
    Ok(())
}

/// Start (or continue) a 1:1 conversation with a member by public id.
pub fn send_to(v: &Voyager, public_id: &str, text: &str) -> Result<()> {
    check_text(text)?;
    let member = member_id_of(v, public_id)?;
    let mut ev = message_event(text);
    ev["recipients"] = json!([member]);
    ev["subtype"] = json!("MEMBER_TO_MEMBER");
    v.post(
        "/messaging/conversations?action=create",
        &json!({ "keyVersion": "LEGACY_INBOX", "conversationCreate": ev }),
    )?;
    Ok(())
}

pub fn mark_read(v: &Voyager, id: &str) -> Result<()> {
    v.post(
        &format!("/messaging/conversations/{}", conversation_id(id)),
        &json!({"patch": {"$set": {"read": true}}}),
    )?;
    Ok(())
}

/// `ACoAA…` member id for a public id (the part after linkedin.com/in/).
pub fn member_id_of(v: &Voyager, public_id: &str) -> Result<String> {
    let public_id = public_id_from(public_id);
    let res = v.get(&format!(
        "/identity/profiles/{}/profileView",
        urlencoding::encode(&public_id)
    ))?;
    let urn = find(&res, "miniProfile")
        .and_then(|m| find_str(m, "entityUrn"))
        .context("could not find that member's id")?;
    Ok(urn_id(urn).to_string())
}

/// `https://www.linkedin.com/in/jane-doe/` → `jane-doe`
pub fn public_id_from(s: &str) -> String {
    let s = s.trim();
    match s.find("/in/") {
        Some(i) => s[i + 4..]
            .split(['/', '?', '#'])
            .next()
            .unwrap_or("")
            .to_string(),
        None => s.trim_matches('/').to_string(),
    }
}

/// `urn:li:fs_conversation:2-abc` or `urn:li:msg_conversation:(…,2-abc)` → `2-abc`
pub fn conversation_id(s: &str) -> String {
    let s = s.trim().trim_end_matches(')');
    s.rsplit([':', ',']).next().unwrap_or(s).to_string()
}

fn check_text(text: &str) -> Result<()> {
    if text.trim().is_empty() {
        bail!("message text is empty");
    }
    Ok(())
}

fn origin_token() -> String {
    // A random-enough v4-shaped token; LinkedIn only uses it for de-duplication.
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
        ^ (std::process::id() as u128) << 64;
    let h = format!("{n:032x}");
    format!(
        "{}-{}-4{}-a{}-{}",
        &h[0..8],
        &h[8..12],
        &h[13..16],
        &h[17..20],
        &h[20..32]
    )
}

fn member_name(v: &Value) -> Option<String> {
    let mp = find(v, "miniProfile")?;
    let first = find_str(mp, "firstName").unwrap_or("");
    let last = find_str(mp, "lastName").unwrap_or("");
    let name = format!("{first} {last}").trim().to_string();
    (!name.is_empty()).then_some(name)
}

fn event_text(ev: &Value) -> Option<String> {
    find(ev, "attributedBody")
        .and_then(|b| find_str(b, "text"))
        .or_else(|| find_str(ev, "body"))
        .map(str::to_owned)
}

pub fn parse_conversations(res: &Value) -> Vec<Conversation> {
    let Some(elements) = res.get("elements").and_then(Value::as_array) else {
        return vec![];
    };
    elements
        .iter()
        .map(|c| {
            let last = c
                .get("events")
                .and_then(Value::as_array)
                .and_then(|e| e.first());
            Conversation {
                id: conversation_id(c.get("entityUrn").and_then(Value::as_str).unwrap_or("")),
                participants: c
                    .get("participants")
                    .and_then(Value::as_array)
                    .map(|ps| ps.iter().filter_map(member_name).collect())
                    .unwrap_or_default(),
                unread: c.get("unreadCount").and_then(Value::as_u64).unwrap_or(0),
                last_activity: c.get("lastActivityAt").and_then(Value::as_i64),
                last_from: last.and_then(|e| e.get("from")).and_then(member_name),
                last_text: last.and_then(event_text),
            }
        })
        .collect()
}

pub fn parse_events(res: &Value) -> Vec<Message> {
    res.get("elements")
        .and_then(Value::as_array)
        .map(|evs| {
            evs.iter()
                .filter_map(|e| {
                    Some(Message {
                        text: event_text(e)?,
                        from: e
                            .get("from")
                            .and_then(member_name)
                            .unwrap_or_else(|| "?".into()),
                        at: e.get("createdAt").and_then(Value::as_i64),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(first: &str, last: &str) -> Value {
        json!({"com.linkedin.voyager.messaging.MessagingMember": {
            "miniProfile": {"firstName": first, "lastName": last, "publicIdentifier": "x"}}})
    }

    #[test]
    fn parses_inbox() {
        let res = json!({"elements": [{
            "entityUrn": "urn:li:fs_conversation:2-YWJj",
            "unreadCount": 2,
            "lastActivityAt": 1_796_558_580_000_i64,
            "participants": [member("Ada", "Lovelace")],
            "events": [{
                "createdAt": 1_796_558_580_000_i64,
                "from": member("Ada", "Lovelace"),
                "eventContent": {"com.linkedin.voyager.messaging.event.MessageEvent": {
                    "attributedBody": {"text": "Hi there"}}}
            }]
        }]});
        let c = &parse_conversations(&res)[0];
        assert_eq!(c.id, "2-YWJj");
        assert_eq!(c.participants, vec!["Ada Lovelace"]);
        assert_eq!(c.unread, 2);
        assert_eq!(c.last_from.as_deref(), Some("Ada Lovelace"));
        assert_eq!(c.last_text.as_deref(), Some("Hi there"));
    }

    #[test]
    fn parses_thread_and_skips_non_messages() {
        let res = json!({"elements": [
            {"createdAt": 2, "from": member("B", ""), "eventContent": {"x": {"attributedBody": {"text": "second"}}}},
            {"createdAt": 1, "from": member("A", ""), "eventContent": {"x": {"attributedBody": {"text": "first"}}}},
            {"createdAt": 3, "eventContent": {"participantChange": {}}}
        ]});
        let m = parse_events(&res);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].from, "B");
    }

    #[test]
    fn ids() {
        assert_eq!(conversation_id("urn:li:fs_conversation:2-abc"), "2-abc");
        assert_eq!(
            conversation_id("urn:li:msg_conversation:(urn:li:fsd_profile:ACo,2-abc)"),
            "2-abc"
        );
        assert_eq!(conversation_id("2-abc"), "2-abc");
        assert_eq!(
            public_id_from("https://www.linkedin.com/in/jane-doe/?x=1"),
            "jane-doe"
        );
        assert_eq!(public_id_from("jane-doe"), "jane-doe");
    }

    #[test]
    fn origin_token_is_uuid_shaped() {
        let t = origin_token();
        assert_eq!(t.len(), 36);
        assert_eq!(t.matches('-').count(), 4);
    }
}
