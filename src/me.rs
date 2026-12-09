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

/// LinkedIn stores some languages under legacy codes: Indonesian `in`, Hebrew `iw`.
pub fn linkedin_locale(locale: &str) -> String {
    match locale.split_once('_') {
        Some(("id", c)) => format!("in_{c}"),
        Some(("he", c)) => format!("iw_{c}"),
        _ => locale.to_string(),
    }
}

/// Add a new language version to the profile: the patch must also list the
/// language in `supportedLocales`, or LinkedIn answers 422. Name fields default
/// to the primary language's values; a headline is required.
pub fn add_language(patch: &mut Value, profile: &Profile, locale: &str) -> Result<()> {
    let set = patch["patch"]["$set"]
        .as_object_mut()
        .context("internal: patch has no $set")?;
    if !set.contains_key("multiLocaleHeadline") {
        bail!("a new language version needs a headline in that language: add --headline");
    }
    let primary = profile
        .primary_locale
        .clone()
        .unwrap_or_else(|| "en_US".into());
    for f in ["firstName", "lastName"] {
        let key = format!("multiLocale{}{}", f[..1].to_uppercase(), &f[1..]);
        if !set.contains_key(&key) {
            let Some(v) = profile.fields.get(f).and_then(|m| m.get(&primary)) else {
                bail!(
                    "no {primary} {f} to copy; pass --{} for the new language",
                    if f == "firstName" {
                        "first-name"
                    } else {
                        "last-name"
                    }
                );
            };
            let mut per: Map<String, Value> = profile.fields[f]
                .iter()
                .map(|(k, v)| (k.clone(), json!(v)))
                .collect();
            per.insert(locale.to_string(), json!(v));
            set.insert(key, Value::Object(per));
        }
    }
    let mut locales: Vec<Value> = profile
        .supported_locales
        .iter()
        .chain(std::iter::once(&locale.to_string()))
        .filter_map(|l| {
            let (lang, country) = l.split_once('_')?;
            Some(json!({"language": lang, "country": country}))
        })
        .collect();
    locales.dedup();
    set.insert("supportedLocales".into(), Value::Array(locales));
    Ok(())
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
    fn adding_a_language_lists_it_and_copies_the_name() {
        let p = parse_profile(&sample(), "ada").unwrap();
        let mut patch = build_patch(
            &p,
            "ja_JP",
            &[
                ("firstName", "Ada".into()),
                ("lastName", "L".into()),
                ("headline", "エンジニア".into()),
            ],
        );
        add_language(&mut patch, &p, "ja_JP").unwrap();
        let set = &patch["patch"]["$set"];
        assert_eq!(
            set["supportedLocales"],
            json!([{"language": "en", "country": "US"}, {"language": "in", "country": "ID"},
                   {"language": "ja", "country": "JP"}])
        );
        assert_eq!(set["multiLocaleHeadline"]["ja_JP"], "エンジニア");
        assert_eq!(set["multiLocaleHeadline"]["en_US"], "Engineer");
        // sample() has no firstName at all, so copying it must fail clearly.
        let mut bare = build_patch(&p, "ja_JP", &[("summary", "x".into())]);
        assert!(add_language(&mut bare, &p, "ja_JP")
            .unwrap_err()
            .to_string()
            .contains("--headline"));
        assert_eq!(linkedin_locale("id_ID"), "in_ID");
        assert_eq!(linkedin_locale("ja_JP"), "ja_JP");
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

/// LinkedIn's limits for position fields.
pub const MAX_POSITION_TITLE: usize = 100;
pub const MAX_POSITION_DESCRIPTION: usize = 2000;

/// The raw position object for `id`, as LinkedIn returns it.
pub fn fetch_position_raw(v: &Voyager, member_id: &str, id: &str) -> Result<Value> {
    let res = v.get(&format!(
        "/identity/dash/profilePositionGroups?q=viewee&profileUrn={}\
         &decorationId=com.linkedin.voyager.dash.deco.identity.profile.FullProfilePositionGroup-21",
        urlencoding::encode(&format!("urn:li:fsd_profile:{member_id}"))
    ))?;
    res.get("elements")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|g| {
            g.get("profilePositionInPositionGroup")?
                .get("elements")?
                .as_array()
        })
        .flatten()
        .find(|p| {
            p.get("entityUrn")
                .and_then(Value::as_str)
                .is_some_and(|u| u.trim_end_matches(')').rsplit([',', ':']).next() == Some(id))
        })
        .cloned()
        .with_context(|| format!("no position with id {id}; see `lugh me positions list`"))
}

/// `2025-07` → (2025, Some(7)); `2025` → (2025, None).
pub fn parse_month(s: &str) -> Result<(i64, Option<i64>)> {
    let s = s.trim();
    let (y, m) = match s.split_once('-') {
        Some((y, m)) => (y, Some(m)),
        None => (s, None),
    };
    let year: i64 = y
        .parse()
        .ok()
        .filter(|y| (1900..=2100).contains(y))
        .with_context(|| format!("'{s}' is not a date like 2025-07"))?;
    let month = match m {
        Some(m) => Some(
            m.parse::<i64>()
                .ok()
                .filter(|m| (1..=12).contains(m))
                .with_context(|| format!("'{s}' has no valid month"))?,
        ),
        None => None,
    };
    Ok((year, month))
}

fn date_json((y, m): (i64, Option<i64>)) -> Value {
    match m {
        Some(m) => json!({"year": y, "month": m}),
        None => json!({"year": y}),
    }
}

fn date_of(v: &Value) -> Option<(i64, Option<i64>)> {
    Some((
        v.get("year")?.as_i64()?,
        v.get("month").and_then(Value::as_i64),
    ))
}

#[derive(Default)]
pub struct PositionEdit {
    pub locale: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub geo_urn: Option<String>,
    pub start: Option<(i64, Option<i64>)>,
    /// Some(None) = present (no end date).
    pub end: Option<Option<(i64, Option<i64>)>>,
}

fn merged(raw: &Value, field: &str, locale: &str, value: &str) -> Value {
    let mut m = raw
        .get(field)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    m.retain(|k, _| !k.starts_with('$'));
    m.insert(locale.to_string(), json!(value));
    Value::Object(m)
}

/// The Rest.li partial-update patch for one position.
pub fn build_position_patch(raw: &Value, e: &PositionEdit) -> Result<Value> {
    let mut set = Map::new();
    if let Some(t) = &e.title {
        let n = t.chars().count();
        if n == 0 || n > MAX_POSITION_TITLE {
            bail!("title is {n} characters; LinkedIn allows 1 to {MAX_POSITION_TITLE}");
        }
        set.insert(
            "multiLocaleTitle".into(),
            merged(raw, "multiLocaleTitle", &e.locale, t),
        );
    }
    if let Some(d) = &e.description {
        let n = d.chars().count();
        if n > MAX_POSITION_DESCRIPTION {
            bail!("description is {n} characters; LinkedIn allows {MAX_POSITION_DESCRIPTION}. Shorten it by {}", n - MAX_POSITION_DESCRIPTION);
        }
        set.insert(
            "multiLocaleDescription".into(),
            merged(raw, "multiLocaleDescription", &e.locale, d),
        );
    }
    if let Some(g) = &e.geo_urn {
        set.insert("geoUrn".into(), json!(g));
    }
    if e.start.is_some() || e.end.is_some() {
        let range = raw.get("dateRange");
        let start = e
            .start
            .or_else(|| range.and_then(|r| r.get("start")).and_then(date_of))
            .context("this position has no start date; pass --start")?;
        let end = match e.end {
            Some(end) => end,
            None => range.and_then(|r| r.get("end")).and_then(date_of),
        };
        if let Some(end) = end {
            if (end.0, end.1.unwrap_or(12)) < (start.0, start.1.unwrap_or(1)) {
                bail!("the end date is before the start date");
            }
        }
        let mut r = json!({"start": date_json(start)});
        if let Some(end) = end {
            r["end"] = date_json(end);
        }
        set.insert("dateRange".into(), r);
    }
    if set.is_empty() {
        bail!("nothing to change: pass --title, --description, --location, --start or --end");
    }
    Ok(json!({ "patch": { "$set": set } }))
}

pub fn update_position(
    v: &Voyager,
    urn: &str,
    version_tag: Option<&str>,
    patch: &Value,
) -> Result<()> {
    let mut path = format!(
        "/identity/dash/profilePositions/{}",
        urlencoding::encode(urn)
    );
    if let Some(tag) = version_tag {
        path.push_str(&format!("?versionTag={}", urlencoding::encode(tag)));
    }
    v.post_with(&path, patch, &[("x-restli-method", "partial_update")])?;
    Ok(())
}

#[cfg(test)]
mod position_edit_tests {
    use super::*;

    fn raw() -> Value {
        json!({"entityUrn": "urn:li:fsd_profilePosition:(ACoAAB,222)",
               "multiLocaleTitle": {"en_US": "SRE", "$recipeType": "x"},
               "multiLocaleDescription": {"en_US": "Old"},
               "dateRange": {"$recipeType": "x", "start": {"$recipeType": "y", "year": 2024, "month": 4},
                             "end": {"year": 2025, "month": 6}}})
    }

    #[test]
    fn merges_locale_and_keeps_others() {
        let e = PositionEdit {
            locale: "ja_JP".into(),
            title: Some("SRE（日本語）".into()),
            ..Default::default()
        };
        let p = build_position_patch(&raw(), &e).unwrap();
        assert_eq!(
            p,
            json!({"patch": {"$set": {"multiLocaleTitle": {"en_US": "SRE", "ja_JP": "SRE（日本語）"}}}})
        );
    }

    #[test]
    fn dates_keep_the_other_end_and_support_present() {
        let e = PositionEdit {
            locale: "en_US".into(),
            start: Some((2024, Some(5))),
            ..Default::default()
        };
        let p = build_position_patch(&raw(), &e).unwrap();
        assert_eq!(
            p["patch"]["$set"]["dateRange"],
            json!({"start": {"year": 2024, "month": 5}, "end": {"year": 2025, "month": 6}})
        );
        let e = PositionEdit {
            locale: "en_US".into(),
            end: Some(None),
            ..Default::default()
        };
        let p = build_position_patch(&raw(), &e).unwrap();
        assert_eq!(
            p["patch"]["$set"]["dateRange"],
            json!({"start": {"year": 2024, "month": 4}})
        );
        let e = PositionEdit {
            locale: "en_US".into(),
            end: Some(Some((2023, Some(1)))),
            ..Default::default()
        };
        assert!(build_position_patch(&raw(), &e)
            .unwrap_err()
            .to_string()
            .contains("before the start"));
    }

    #[test]
    fn limits_are_errors_not_truncation() {
        let e = PositionEdit {
            locale: "en_US".into(),
            description: Some("x".repeat(2001)),
            ..Default::default()
        };
        let err = build_position_patch(&raw(), &e).unwrap_err().to_string();
        assert!(err.contains("2001 characters") && err.contains("by 1"));
        let e = PositionEdit {
            locale: "en_US".into(),
            description: Some("あ".repeat(2000)),
            ..Default::default()
        };
        assert!(
            build_position_patch(&raw(), &e).is_ok(),
            "limit counts characters, not bytes"
        );
        assert!(build_position_patch(&raw(), &PositionEdit::default()).is_err());
    }

    #[test]
    fn months() {
        assert_eq!(parse_month("2025-07").unwrap(), (2025, Some(7)));
        assert_eq!(parse_month("2025").unwrap(), (2025, None));
        assert!(parse_month("2025-13").is_err());
        assert!(parse_month("July").is_err());
    }
}
