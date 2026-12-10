//! Messaging inbox: list conversations, read a thread, send, mark as read.

use crate::client::{find, find_str, urn_id, Voyager};
use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};

#[derive(Debug, Serialize)]
pub struct Conversation {
    pub id: String,
    pub participants: Vec<String>,
    /// Headline of the other person, in 1:1 conversations.
    pub headline: Option<String>,
    pub group: bool,
    pub categories: Vec<String>,
    pub unread: u64,
    pub last_activity: Option<i64>,
    pub url: Option<String>,
    pub last_from: Option<String>,
    pub last_text: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Message {
    pub from: String,
    pub at: Option<i64>,
    pub text: String,
}

/// GraphQL query id the LinkedIn web app uses for the inbox. LinkedIn changes these
/// when it redeploys; override with LUGH_QUERY_CONVERSATIONS if it stops working.
const CONVERSATIONS_QUERY: &str = "messengerConversations.0927f00fa97317df0d030beccab4ac6a";

pub fn list(v: &Voyager) -> Result<Vec<Conversation>> {
    let me = match &v.profile().member_id {
        Some(m) => m.clone(),
        None => crate::me::whoami(v)?.member_id,
    };
    let query = std::env::var("LUGH_QUERY_CONVERSATIONS")
        .unwrap_or_else(|_| CONVERSATIONS_QUERY.to_string());
    let res = v
        .get(&format!(
            "/voyagerMessagingGraphQL/graphql?queryId={query}&variables=(mailboxUrn:{})",
            urlencoding::encode(&format!("urn:li:fsd_profile:{me}"))
        ))
        .map_err(|e| {
            e.context(
                "LinkedIn's inbox query failed; its query id may have changed \
                 (copy the messengerConversations request from DevTools and set LUGH_QUERY_CONVERSATIONS)",
            )
        })?;
    let mut convs = parse_conversations(&res, &me);
    convs.sort_by_key(|c| std::cmp::Reverse(c.last_activity));
    Ok(convs)
}

/// The latest message of a conversation, for previews.
pub fn last_message(v: &Voyager, id: &str) -> Result<Option<Message>> {
    Ok(thread(v, id)?.pop())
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
/// The legacy `identity/profiles/{id}/profileView` endpoint now answers 410.
pub fn member_id_of(v: &Voyager, public_id: &str) -> Result<String> {
    let public_id = public_id_from(public_id);
    let res = v.get(&format!(
        "/identity/dash/profiles?q=memberIdentity&memberIdentity={}",
        urlencoding::encode(&public_id)
    ))?;
    member_id_from(&res)
        .with_context(|| format!("LinkedIn has no member with public id '{public_id}'"))
}

pub fn member_id_from(res: &Value) -> Option<String> {
    res.get("elements")?
        .as_array()?
        .iter()
        .find_map(|e| {
            e.get("entityUrn")?
                .as_str()
                .filter(|u| u.starts_with("urn:li:fsd_profile:"))
        })
        .map(|u| urn_id(u).to_string())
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

fn text_field(v: &Value, key: &str) -> Option<String> {
    let x = v.get(key)?;
    x.as_str()
        .or_else(|| x.get("text").and_then(Value::as_str))
        .map(str::to_owned)
}

/// Conversations from the `messengerConversations` GraphQL reply. `me` is the
/// signed-in member id, left out of the participant list.
pub fn parse_conversations(res: &Value, me: &str) -> Vec<Conversation> {
    let Some(elements) = find(res, "elements").and_then(Value::as_array) else {
        return vec![];
    };
    elements
        .iter()
        .map(|c| {
            let others: Vec<&Value> = c
                .get("conversationParticipants")
                .and_then(Value::as_array)
                .map(|ps| {
                    ps.iter()
                        .filter(|p| {
                            p.get("hostIdentityUrn")
                                .and_then(Value::as_str)
                                .is_none_or(|u| urn_id(u) != me)
                        })
                        .collect()
                })
                .unwrap_or_default();
            let names: Vec<String> = others
                .iter()
                .filter_map(|p| {
                    let t = p.get("participantType")?;
                    if let Some(m) = t.get("member").filter(|m| !m.is_null()) {
                        let n = format!(
                            "{} {}",
                            text_field(m, "firstName").unwrap_or_default(),
                            text_field(m, "lastName").unwrap_or_default()
                        );
                        return Some(n.trim().to_string()).filter(|n| !n.is_empty());
                    }
                    ["organization", "custom", "agent"]
                        .iter()
                        .filter_map(|k| t.get(*k).filter(|x| !x.is_null()))
                        .find_map(|x| text_field(x, "name"))
                })
                .collect();
            let group = c.get("groupChat").and_then(Value::as_bool).unwrap_or(false);
            let headline = (!group && others.len() == 1)
                .then(|| {
                    others[0]
                        .get("participantType")
                        .and_then(|t| t.get("member"))
                        .and_then(|m| text_field(m, "headline"))
                })
                .flatten();
            Conversation {
                id: conversation_id(c.get("entityUrn").and_then(Value::as_str).unwrap_or("")),
                participants: match text_field(c, "title") {
                    Some(t) if group => vec![t],
                    _ => names,
                },
                headline,
                group,
                categories: c
                    .get("categories")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default(),
                unread: c.get("unreadCount").and_then(Value::as_u64).unwrap_or(0),
                last_activity: c.get("lastActivityAt").and_then(Value::as_i64),
                url: c
                    .get("conversationUrl")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                last_from: None,
                last_text: None,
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
    fn parses_graphql_inbox() {
        let person = |id: &str, first: &str, last: &str, headline: &str| {
            json!({"hostIdentityUrn": format!("urn:li:fsd_profile:{id}"),
                   "participantType": {"member": {
                        "firstName": {"text": first}, "lastName": {"text": last},
                        "headline": {"text": headline}},
                     "organization": null}})
        };
        let res = json!({"data": {"messengerConversationsBySyncToken": {"elements": [
            {"entityUrn": "urn:li:msg_conversation:(urn:li:fsd_profile:ME,2-old==)",
             "lastActivityAt": 1, "unreadCount": 0, "groupChat": false,
             "categories": ["INBOX", "PRIMARY_INBOX"],
             "conversationUrl": "https://www.linkedin.com/messaging/thread/2-old==/",
             "conversationParticipants": [person("ME", "Me", "Self", "x"), person("ADA", "Ada", "Lovelace", "Engineer")]},
            {"entityUrn": "urn:li:msg_conversation:(urn:li:fsd_profile:ME,2-new==)",
             "lastActivityAt": 9, "unreadCount": 2, "groupChat": true, "title": "Rust meetup",
             "categories": ["INBOX"],
             "conversationParticipants": [person("ME", "Me", "Self", ""), person("A", "A", "", ""), person("B", "B", "", "")]},
            {"entityUrn": "urn:li:msg_conversation:(urn:li:fsd_profile:ME,2-org==)",
             "lastActivityAt": 5, "categories": ["INMAIL"],
             "conversationParticipants": [
                {"hostIdentityUrn": "urn:li:fsd_company:1",
                 "participantType": {"member": null, "organization": {"name": {"text": "Acme Corp"}}}}]}
        ]}}});
        let c = parse_conversations(&res, "ME");
        assert_eq!(c[0].id, "2-old==");
        assert_eq!(c[0].participants, vec!["Ada Lovelace"]);
        assert_eq!(c[0].headline.as_deref(), Some("Engineer"));
        assert!(c[0].url.as_deref().unwrap().ends_with("/2-old==/"));
        assert_eq!(c[1].participants, vec!["Rust meetup"]);
        assert!(c[1].group);
        assert_eq!(c[1].unread, 2);
        assert_eq!(c[1].headline, None);
        assert_eq!(c[2].participants, vec!["Acme Corp"]);
        assert_eq!(c[2].categories, vec!["INMAIL"]);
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
    fn member_id_from_dash_profile() {
        let res = json!({"elements": [{"entityUrn": "urn:li:fsd_profile:ACoAAX", "publicIdentifier": "jane"}]});
        assert_eq!(member_id_from(&res).as_deref(), Some("ACoAAX"));
        assert_eq!(member_id_from(&json!({"elements": []})), None);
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
