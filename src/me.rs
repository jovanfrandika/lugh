//! The signed-in member: identity, and multi-language (i18n) profile edits.
//!
//! LinkedIn keeps one value per language for names, headline and summary
//! (`multiLocaleHeadline: {"en_US": "…", "id_ID": "…"}`). An update merges
//! the new value for one locale and leaves the others untouched.

use crate::client::{find, find_str, urn_id, Accept, Voyager};
use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

#[derive(Debug, Serialize)]
pub struct Identity {
    pub name: String,
    pub public_id: String,
    pub member_id: String,
    pub occupation: Option<String>,
}

pub fn whoami(v: &Voyager) -> Result<Identity> {
    parse_me(&v.get("/me")?)
}

pub fn parse_me(res: &Value) -> Result<Identity> {
    let mp = find(res, "miniProfile").unwrap_or(res);
    let urn = find_str(mp, "entityUrn").or_else(|| find_str(mp, "dashEntityUrn"));
    let public_id = find_str(mp, "publicIdentifier");
    let (Some(urn), Some(public_id)) = (urn, public_id) else {
        bail!("LinkedIn did not return your profile; the session is probably not signed in");
    };
    Ok(Identity {
        name: format!(
            "{} {}",
            find_str(mp, "firstName").unwrap_or(""),
            find_str(mp, "lastName").unwrap_or("")
        )
        .trim()
        .to_string(),
        public_id: public_id.to_string(),
        member_id: urn_id(urn).to_string(),
        occupation: find_str(mp, "occupation").map(str::to_owned),
    })
}

#[derive(Debug, Serialize)]
pub struct Profile {
    pub urn: String,
    pub version_tag: Option<String>,
    pub primary_locale: Option<String>,
    pub supported_locales: Vec<String>,
    /// field ("firstName", "lastName", "headline", "summary") → locale → value
    pub fields: BTreeMap<String, BTreeMap<String, String>>,
}

pub const FIELDS: [&str; 4] = ["firstName", "lastName", "headline", "summary"];

fn locale_of(v: &Value) -> Option<String> {
    Some(format!(
        "{}_{}",
        v.get("language")?.as_str()?,
        v.get("country")?.as_str()?
    ))
}

pub fn fetch_profile(v: &Voyager, public_id: &str) -> Result<Profile> {
    let res = v.get_with(
        &format!(
            "/identity/dash/profiles?q=memberIdentity&memberIdentity={}\
             &decorationId=com.linkedin.voyager.dash.deco.identity.profile.FullProfileWithEntities-93",
            urlencoding::encode(public_id)
        ),
        Accept::Normalized,
    )?;
    parse_profile(&res, public_id)
}

pub fn parse_profile(res: &Value, public_id: &str) -> Result<Profile> {
    let candidates = ["included", "elements"]
        .iter()
        .filter_map(|k| {
            res.get(*k)
                .or_else(|| res.get("data").and_then(|d| d.get(*k)))
        })
        .filter_map(Value::as_array)
        .flatten();
    let p = candidates
        .into_iter()
        .find(|o| {
            o.get("publicIdentifier").and_then(Value::as_str) == Some(public_id)
                && o.get("entityUrn")
                    .and_then(Value::as_str)
                    .is_some_and(|u| u.starts_with("urn:li:fsd_profile:"))
        })
        .context("your profile was not in LinkedIn's reply; the endpoint may have changed")?;

    let mut fields = BTreeMap::new();
    for f in FIELDS {
        let key = format!("multiLocale{}{}", f[..1].to_uppercase(), &f[1..]);
        let mut per: BTreeMap<String, String> = p
            .get(&key)
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(l, v)| Some((l.clone(), v.as_str()?.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        if per.is_empty() {
            if let (Some(val), Some(loc)) = (
                p.get(f).and_then(Value::as_str),
                p.get("primaryLocale").and_then(locale_of),
            ) {
                per.insert(loc, val.to_string());
            }
        }
        fields.insert(f.to_string(), per);
    }
    Ok(Profile {
        urn: p["entityUrn"].as_str().unwrap_or_default().to_string(),
        version_tag: p
            .get("versionTag")
            .and_then(Value::as_str)
            .map(str::to_owned),
        primary_locale: p.get("primaryLocale").and_then(locale_of),
        supported_locales: p
            .get("supportedLocales")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(locale_of).collect())
            .unwrap_or_default(),
        fields,
    })
}

/// Build the Rest.li partial-update patch that sets `changes` (field → value)
/// for `locale`, keeping every other locale's existing value.
pub fn build_patch(profile: &Profile, locale: &str, changes: &[(&str, String)]) -> Value {
    let mut set = Map::new();
    for (field, value) in changes {
        let mut per: Map<String, Value> = profile
            .fields
            .get(*field)
            .map(|m| m.iter().map(|(k, v)| (k.clone(), json!(v))).collect())
            .unwrap_or_default();
        per.insert(locale.to_string(), json!(value));
        set.insert(
            format!("multiLocale{}{}", field[..1].to_uppercase(), &field[1..]),
            Value::Object(per),
        );
    }
    json!({ "patch": { "$set": set } })
}

pub fn update(v: &Voyager, profile: &Profile, patch: &Value) -> Result<()> {
    let mut path = format!(
        "/identity/dash/profiles/{}",
        urlencoding::encode(&profile.urn)
    );
    if let Some(tag) = &profile.version_tag {
        path.push_str(&format!("?versionTag={}", urlencoding::encode(tag)));
    }
    v.post_with(&path, patch, &[("x-restli-method", "partial_update")])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_me() {
        let res = json!({"plainId": 1, "miniProfile": {
            "firstName": "Ada", "lastName": "Lovelace", "publicIdentifier": "ada",
            "occupation": "Engineer", "entityUrn": "urn:li:fs_miniProfile:ACoAAB"}});
        let me = parse_me(&res).unwrap();
        assert_eq!(me.name, "Ada Lovelace");
        assert_eq!(me.public_id, "ada");
        assert_eq!(me.member_id, "ACoAAB");
        assert!(parse_me(&json!({})).is_err());
    }

    fn sample() -> Value {
        json!({"data": {}, "included": [
            {"entityUrn": "urn:li:fsd_profile:OTHER", "publicIdentifier": "someone-else"},
            {"entityUrn": "urn:li:fsd_profile:ACoAAB", "publicIdentifier": "ada",
             "versionTag": "123",
             "primaryLocale": {"country": "US", "language": "en"},
             "supportedLocales": [{"country": "US", "language": "en"}, {"country": "ID", "language": "in"}],
             "headline": "Engineer",
             "multiLocaleHeadline": {"en_US": "Engineer", "in_ID": "Insinyur"},
             "summary": "Hello"}
        ]})
    }

    #[test]
    fn parses_profile_and_falls_back_to_primary_locale() {
        let p = parse_profile(&sample(), "ada").unwrap();
        assert_eq!(p.urn, "urn:li:fsd_profile:ACoAAB");
        assert_eq!(p.version_tag.as_deref(), Some("123"));
        assert_eq!(p.supported_locales, vec!["en_US", "in_ID"]);
        assert_eq!(p.fields["headline"]["in_ID"], "Insinyur");
        assert_eq!(p.fields["summary"]["en_US"], "Hello");
        assert!(parse_profile(&sample(), "nobody").is_err());
    }

    #[test]
    fn patch_keeps_other_locales() {
        let p = parse_profile(&sample(), "ada").unwrap();
        let patch = build_patch(&p, "in_ID", &[("headline", "Insinyur Rust".into())]);
        assert_eq!(
            patch,
            json!({"patch": {"$set": {"multiLocaleHeadline": {
                "en_US": "Engineer", "in_ID": "Insinyur Rust"}}}})
        );
    }
}

// ---------------------------------------------------------------- positions

#[derive(Debug, Serialize, Clone)]
pub struct Position {
    /// Numeric id, the last part of `urn:li:fsd_profilePosition:(ACoAA…,<id>)`.
    pub id: String,
    pub urn: String,
    pub company: String,
    pub employment_type: Option<String>,
    /// `YYYY-MM` (or `YYYY`).
    pub start: Option<String>,
    /// None means present.
    pub end: Option<String>,
    /// locale → value
    pub title: BTreeMap<String, String>,
    pub description: BTreeMap<String, String>,
    pub location: BTreeMap<String, String>,
}

pub fn fetch_positions(v: &Voyager, member_id: &str) -> Result<Vec<Position>> {
    let res = v.get(&format!(
        "/identity/dash/profilePositionGroups?q=viewee&profileUrn={}\
         &decorationId=com.linkedin.voyager.dash.deco.identity.profile.FullProfilePositionGroup-21",
        urlencoding::encode(&format!("urn:li:fsd_profile:{member_id}"))
    ))?;
    Ok(parse_positions(&res))
}

fn ym(d: &Value) -> Option<String> {
    let y = d.get("year")?.as_i64()?;
    Some(match d.get("month").and_then(Value::as_i64) {
        Some(m) => format!("{y:04}-{m:02}"),
        None => format!("{y:04}"),
    })
}

fn locale_map(p: &Value, multi: &str, plain: &str) -> BTreeMap<String, String> {
    let mut m: BTreeMap<String, String> = p
        .get(multi)
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                .filter(|(_, v)| !v.trim().is_empty())
                .collect()
        })
        .unwrap_or_default();
    if m.is_empty() {
        if let Some(s) = p
            .get(plain)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            m.insert("default".into(), s.to_string());
        }
    }
    m
}

pub fn parse_positions(res: &Value) -> Vec<Position> {
    let groups = res.get("elements").and_then(Value::as_array);
    groups
        .into_iter()
        .flatten()
        .flat_map(|g| {
            g.get("profilePositionInPositionGroup")
                .and_then(|x| x.get("elements"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        })
        .filter_map(|p| {
            let urn = p.get("entityUrn")?.as_str()?.to_string();
            let id: String = urn
                .trim_end_matches(')')
                .rsplit([',', ':'])
                .next()?
                .to_string();
            let range = p.get("dateRange");
            Some(Position {
                id,
                company: p
                    .get("companyName")
                    .and_then(Value::as_str)
                    .or_else(|| {
                        p.get("company")
                            .and_then(|c| c.get("name"))
                            .and_then(Value::as_str)
                    })
                    .unwrap_or("")
                    .to_string(),
                employment_type: p
                    .get("employmentType")
                    .and_then(|e| e.get("name"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                start: range.and_then(|r| r.get("start")).and_then(ym),
                end: range.and_then(|r| r.get("end")).and_then(ym),
                title: locale_map(&p, "multiLocaleTitle", "title"),
                description: locale_map(&p, "multiLocaleDescription", "description"),
                location: {
                    let l = locale_map(&p, "multiLocaleLocationName", "locationName");
                    if l.is_empty() {
                        locale_map(&p, "multiLocaleGeoLocationName", "geoLocationName")
                    } else {
                        l
                    }
                },
                urn,
            })
        })
        .collect()
}

#[cfg(test)]
mod position_tests {
    use super::*;

    #[test]
    fn parses_grouped_positions() {
        let pos = |id: &str, title: &str, start: (i64, i64), end: Option<(i64, i64)>| {
            let mut range = json!({"start": {"year": start.0, "month": start.1}});
            if let Some(e) = end {
                range["end"] = json!({"year": e.0, "month": e.1});
            }
            json!({"entityUrn": format!("urn:li:fsd_profilePosition:(ACoAAB,{id})"),
                   "companyName": "Rakuten", "title": title,
                   "multiLocaleTitle": {"en_US": title, "ja_JP": format!("{title} (ja)")},
                   "multiLocaleDescription": {"en_US": "Kept things up."},
                   "multiLocaleLocationName": {"en_US": ""},
                   "multiLocaleGeoLocationName": {"en_US": "Tokyo, Japan"},
                   "employmentType": {"name": "Full-time"},
                   "dateRange": range})
        };
        let res = json!({"elements": [
            {"companyName": "Rakuten", "profilePositionInPositionGroup": {"elements": [
                pos("222", "Site Reliability Engineer", (2025, 7), None),
                pos("111", "Associate SRE", (2024, 4), Some((2025, 6)))]}},
            {"companyName": "Acme", "profilePositionInPositionGroup": {"elements": [
                {"entityUrn": "urn:li:fsd_profilePosition:(ACoAAB,333)", "companyName": "Acme",
                 "title": "Intern", "dateRange": {"start": {"year": 2022}}}]}}
        ]});
        let p = parse_positions(&res);
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].id, "222");
        assert_eq!(p[0].end, None);
        assert_eq!(p[0].start.as_deref(), Some("2025-07"));
        assert_eq!(p[0].title["ja_JP"], "Site Reliability Engineer (ja)");
        assert_eq!(p[0].location["en_US"], "Tokyo, Japan"); // empty LocationName falls back to geo
        assert_eq!(p[1].end.as_deref(), Some("2025-06"));
        assert_eq!(p[2].start.as_deref(), Some("2022"));
        assert_eq!(p[2].title["default"], "Intern");
        assert!(p[2].description.is_empty());
    }
}
