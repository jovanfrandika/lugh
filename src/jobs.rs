//! Job search and job details.
//!
//! With a signed-in profile, search and details use LinkedIn's signed-in API,
//! which is rate-limited per account and also returns the company's own apply
//! URL. Without one, or when that session fails, they use the public
//! (signed-out) job pages, which LinkedIn rate-limits per IP.

use crate::client::{self, find, find_str, guest_get, Accept, Voyager};
use crate::html;
use anyhow::{bail, Result};
use scraper::{Html, Selector};
use serde::Serialize;

#[derive(Debug, Default, Clone)]
pub struct SearchQuery {
    pub keywords: Option<String>,
    pub location: Option<String>,
    /// LinkedIn geo id for `location` (see [`Jobs::resolve_geo`]). Signed-in
    /// search ignores a location given only by name.
    pub geo_id: Option<String>,
    /// `r86400` style seconds range.
    pub posted_within: Option<u64>,
    /// 1 on-site, 2 remote, 3 hybrid.
    pub workplace: Vec<u8>,
    /// 1 internship … 6 executive.
    pub experience: Vec<u8>,
    /// F full-time, P part-time, C contract, T temporary, I internship, V volunteer, O other.
    pub job_type: Vec<char>,
    pub easy_apply: bool,
    pub sort_recent: bool,
    pub distance_miles: Option<u32>,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct JobCard {
    pub id: String,
    pub title: String,
    pub company: String,
    pub location: String,
    pub posted: Option<String>,
    pub salary: Option<String>,
    pub url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobDetail {
    pub id: String,
    pub title: String,
    pub company: String,
    pub location: String,
    pub posted: Option<String>,
    pub applicants: Option<String>,
    pub criteria: Vec<(String, String)>,
    /// "offsite" (company site), "easy_apply" (on LinkedIn) or "unknown".
    pub apply_kind: String,
    pub url: String,
    /// The company's own application URL (signed-in only, off-LinkedIn jobs).
    pub apply_url: Option<String>,
    pub description: String,
}

pub fn view_url(id: &str) -> String {
    format!("{}/jobs/view/{id}/", client::BASE)
}

pub fn search_url(q: &SearchQuery, start: usize) -> String {
    let mut params: Vec<(String, String)> = Vec::new();
    if let Some(k) = &q.keywords {
        params.push(("keywords".into(), k.clone()));
    }
    if let Some(l) = &q.location {
        params.push(("location".into(), l.clone()));
    }
    if let Some(g) = &q.geo_id {
        params.push(("geoId".into(), g.clone()));
    }
    if let Some(s) = q.posted_within {
        params.push(("f_TPR".into(), format!("r{s}")));
    }
    let join = |v: Vec<String>| v.join(",");
    if !q.workplace.is_empty() {
        params.push((
            "f_WT".into(),
            join(q.workplace.iter().map(u8::to_string).collect()),
        ));
    }
    if !q.experience.is_empty() {
        params.push((
            "f_E".into(),
            join(q.experience.iter().map(u8::to_string).collect()),
        ));
    }
    if !q.job_type.is_empty() {
        params.push((
            "f_JT".into(),
            join(q.job_type.iter().map(char::to_string).collect()),
        ));
    }
    if q.easy_apply {
        params.push(("f_AL".into(), "true".into()));
    }
    if q.sort_recent {
        params.push(("sortBy".into(), "DD".into()));
    }
    if let Some(d) = q.distance_miles {
        params.push(("distance".into(), d.to_string()));
    }
    params.push(("start".into(), start.to_string()));
    let qs: Vec<String> = params
        .iter()
        .map(|(k, v)| format!("{k}={}", urlencoding::encode(v)))
        .collect();
    format!(
        "{}/jobs-guest/jobs/api/seeMoreJobPostings/search?{}",
        client::BASE,
        qs.join("&")
    )
}

pub struct SearchOutcome {
    pub cards: Vec<JobCard>,
    /// Why paging stopped early (e.g. rate limited), when some results were already loaded.
    pub stopped: Option<String>,
    pub scanned: usize,
}

/// Job search and details, signed in when possible.
pub struct Jobs {
    signed: std::cell::RefCell<Option<Voyager>>,
    guest: ureq::Agent,
    /// JSON map of lowercased place name → [geo id, LinkedIn's display name].
    geo_cache: Option<std::path::PathBuf>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Geo {
    pub id: String,
    pub name: String,
}

const GEO_TYPEAHEAD: &str = "https://www.linkedin.com/jobs-guest/api/typeaheadHits?origin=jserp\
     &typeaheadType=GEO&geoTypes=POPULATED_PLACE,ADMIN_DIVISION_2,MARKET_AREA,COUNTRY_REGION&query=";

/// Typeahead reply: `[{"id":"103689695","type":"GEO","displayName":"Tokyo, Tokyo, Japan"}, …]`.
pub fn parse_geo_hits(v: &serde_json::Value) -> Option<Geo> {
    let hit = v.as_array()?.first()?;
    Some(Geo {
        id: hit.get("id")?.as_str()?.to_string(),
        name: hit
            .get("displayName")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_string(),
    })
}

impl Jobs {
    pub fn new(signed: Option<Voyager>, geo_cache: Option<std::path::PathBuf>) -> Self {
        Self {
            signed: std::cell::RefCell::new(signed),
            guest: client::guest_agent(),
            geo_cache,
        }
    }

    /// Turn a place name into LinkedIn's geo id. A number is taken as a geo id
    /// as-is. Results are cached on disk. Ok(None) means LinkedIn knows no such place.
    pub fn resolve_geo(&self, place: &str) -> Result<Option<Geo>> {
        let place = place.trim();
        if !place.is_empty() && place.chars().all(|c| c.is_ascii_digit()) {
            return Ok(Some(Geo {
                id: place.to_string(),
                name: place.to_string(),
            }));
        }
        let key = place.to_lowercase();
        let mut cache: std::collections::BTreeMap<String, (String, String)> = self
            .geo_cache
            .as_ref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if let Some((id, name)) = cache.get(&key) {
            return Ok(Some(Geo {
                id: id.clone(),
                name: name.clone(),
            }));
        }
        let url = format!("{GEO_TYPEAHEAD}{}", urlencoding::encode(place));
        // Signed-in requests pass LinkedIn's bot check; guest ones fail about half the time.
        let signed = self.signed.borrow().as_ref().map(|v| v.get(&url));
        let reply = match signed {
            Some(Ok(v)) => v,
            _ => {
                let mut wait = 2;
                let mut attempt = 0;
                loop {
                    let body = guest_get(&self.guest, &url)?;
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&body) {
                        break v;
                    }
                    attempt += 1;
                    if attempt >= 4 {
                        bail!("LinkedIn's location lookup kept answering with a bot check; try again shortly or pass a geo id with -l");
                    }
                    client::debug(&format!(
                        "location lookup got a bot check, retrying in {wait}s"
                    ));
                    std::thread::sleep(std::time::Duration::from_secs(wait));
                    wait *= 2;
                }
            }
        };
        let geo = parse_geo_hits(&reply);
        if let (Some(g), Some(path)) = (&geo, &self.geo_cache) {
            cache.insert(key, (g.id.clone(), g.name.clone()));
            if let Ok(bytes) = serde_json::to_vec_pretty(&cache) {
                let _ = crate::store::write_private(path, &bytes);
            }
        }
        Ok(geo)
    }

    /// Stop using the session for the rest of this run, with this note if it was in use.
    pub fn use_guest(&self, note: &str) {
        if self.signed.borrow_mut().take().is_some() {
            eprintln!("note: {note}");
        }
    }

    /// Stop using the session for the rest of this run, saying why once.
    fn fall_back(&self, e: &anyhow::Error) {
        if let Some(v) = self.signed.borrow_mut().take() {
            let name = &v.profile().name;
            if client::is_not_signed_in(e) {
                eprintln!(
                    "note: profile '{name}' is not signed in (expired or wrong cookies); using guest job search.\n      \
                     Refresh it with `lugh profile add {name}`."
                );
            } else {
                eprintln!("note: signed-in job search failed ({e:#}); using guest job search.");
            }
        }
    }

    fn page(&self, q: &SearchQuery, start: usize) -> Result<Vec<JobCard>> {
        let signed = self.signed.borrow().as_ref().map(|v| {
            v.get_with(&signed_search_path(q, start, 25), Accept::Normalized)
                .map(|res| parse_signed_search(&res))
        });
        match signed {
            Some(Ok(cards)) if !cards.is_empty() || start > 0 => return Ok(cards),
            Some(Ok(_)) => {
                // An empty first page may mean LinkedIn changed the reply shape; check guest.
                client::debug("signed-in search returned nothing; checking guest search");
                return self.guest_page(q, start);
            }
            Some(Err(e)) if start > 0 => return Err(e),
            Some(Err(e)) => self.fall_back(&e),
            None => {}
        }
        self.guest_page(q, start)
    }

    fn guest_page(&self, q: &SearchQuery, start: usize) -> Result<Vec<JobCard>> {
        Ok(parse_search(&guest_get(
            &self.guest,
            &search_url(q, start),
        )?))
    }

    /// Page through results, keeping cards that pass `keep`, until `limit` are kept,
    /// `max_scan` cards were looked at, or results run out. Repeat postings (same id,
    /// or same title and company under another id/location) are dropped. An error on
    /// a later page ends the search but keeps what was already found.
    pub fn search(
        &self,
        q: &SearchQuery,
        limit: usize,
        max_scan: usize,
        mut keep: impl FnMut(&JobCard) -> bool,
    ) -> Result<SearchOutcome> {
        let mut out: Vec<JobCard> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut start = 0;
        let mut stopped = None;
        while out.len() < limit && start < max_scan {
            if start > 0 {
                // Spacing pages out avoids most rate limiting.
                std::thread::sleep(std::time::Duration::from_millis(1200));
            }
            let page = match self.page(q, start) {
                Ok(p) => p,
                Err(e) if start == 0 => return Err(e),
                Err(e) => {
                    stopped = Some(format!("{e:#}"));
                    break;
                }
            };
            if page.is_empty() {
                break;
            }
            start += page.len();
            for card in page {
                if !seen.insert(card.id.clone()) || !seen.insert(dedupe_key(&card)) {
                    continue;
                }
                if keep(&card) {
                    out.push(card);
                }
            }
        }
        out.truncate(limit);
        Ok(SearchOutcome {
            cards: out,
            stopped,
            scanned: start,
        })
    }

    pub fn detail(&self, input: &str) -> Result<JobDetail> {
        let id = parse_job_id(input)?;
        let signed = self.signed.borrow().as_ref().map(|v| {
            v.get(&signed_detail_path(&id))
                .and_then(|r| parse_signed_detail(&id, &r))
        });
        match signed {
            Some(Ok(d)) => return Ok(d),
            Some(Err(e)) => self.fall_back(&e),
            None => {}
        }
        let body = guest_get(
            &self.guest,
            &format!("{}/jobs-guest/jobs/api/jobPosting/{id}", client::BASE),
        )?;
        Ok(parse_detail(&id, &body))
    }

    /// The company's application URL, when signed in and the job is applied for off LinkedIn.
    pub fn apply_url(&self, id: &str) -> Option<String> {
        let res = self
            .signed
            .borrow()
            .as_ref()
            .map(|v| v.get(&signed_detail_path(id)))?;
        match res {
            Ok(r) => apply_url_from(&r),
            Err(e) => {
                self.fall_back(&e);
                None
            }
        }
    }
}

/// Rest.li tuple values must have `(),:'` and spaces percent-encoded.
fn restli(v: &str) -> String {
    urlencoding::encode(v).into_owned()
}

pub fn signed_search_path(q: &SearchQuery, start: usize, count: usize) -> String {
    let mut parts = vec!["origin:JOB_SEARCH_PAGE_OTHER_ENTRY".to_string()];
    if let Some(k) = &q.keywords {
        parts.push(format!("keywords:{}", restli(k)));
    }
    if let Some(g) = &q.geo_id {
        parts.push(format!("locationUnion:(geoId:{g})"));
    } else if let Some(l) = &q.location {
        parts.push(format!("locationFallback:{}", restli(l)));
    }
    let list = |v: Vec<String>| format!("List({})", v.join(","));
    let mut filters = Vec::new();
    if let Some(s) = q.posted_within {
        filters.push(format!("timePostedRange:List(r{s})"));
    }
    if !q.workplace.is_empty() {
        filters.push(format!(
            "workplaceType:{}",
            list(q.workplace.iter().map(u8::to_string).collect())
        ));
    }
    if !q.experience.is_empty() {
        filters.push(format!(
            "experience:{}",
            list(q.experience.iter().map(u8::to_string).collect())
        ));
    }
    if !q.job_type.is_empty() {
        filters.push(format!(
            "jobType:{}",
            list(q.job_type.iter().map(char::to_string).collect())
        ));
    }
    if q.easy_apply {
        filters.push("applyWithLinkedin:List(true)".into());
    }
    if q.sort_recent {
        filters.push("sortBy:List(DD)".into());
    }
    if let Some(d) = q.distance_miles {
        filters.push(format!("distance:List({d})"));
    }
    if !filters.is_empty() {
        parts.push(format!("selectedFilters:({})", filters.join(",")));
    }
    parts.push("spellCorrectionEnabled:true".into());
    format!(
        "/voyagerJobsDashJobCards?decorationId=com.linkedin.voyager.dash.deco.jobs.search.JobSearchCardsCollection-174\
         &count={count}&q=jobSearch&query=({})&start={start}",
        parts.join(",")
    )
}

fn signed_detail_path(id: &str) -> String {
    format!(
        "/jobs/jobPostings/{id}?decorationId=com.linkedin.voyager.deco.jobs.web.shared.WebLightJobPosting-23"
    )
}

/// The first run of digits in the last `:` segment of a job URN, e.g.
/// `urn:li:fsd_jobPostingCard:(4421598343,JOBS_SEARCH)` → `4421598343`.
fn job_id_in_urn(urn: &str) -> Option<String> {
    let last = urn.rsplit(':').next()?;
    let digits: String = last
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(char::is_ascii_digit)
        .collect();
    (!digits.is_empty()).then_some(digits)
}

fn text_of<'a>(v: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    let x = v.get(key)?;
    x.as_str()
        .or_else(|| x.get("text").and_then(serde_json::Value::as_str))
}

fn date_of_ms(ms: i64) -> String {
    crate::util::fmt_ms(ms)[..10].to_string()
}

/// Cards from a normalized `voyagerJobsDashJobCards` reply, in result order.
pub fn parse_signed_search(res: &serde_json::Value) -> Vec<JobCard> {
    use serde_json::Value;
    let included: Vec<&Value> = res
        .get("included")
        .and_then(Value::as_array)
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    let ty = |v: &Value| {
        v.get("$type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let urn = |v: &Value| {
        v.get("entityUrn")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };

    let titles: std::collections::HashMap<String, String> = included
        .iter()
        .filter(|v| ty(v).ends_with("jobs.JobPosting"))
        .filter_map(|v| {
            Some((
                job_id_in_urn(&urn(v))?,
                v.get("title")?.as_str()?.to_string(),
            ))
        })
        .collect();

    let order: Vec<String> = res
        .get("data")
        .and_then(|d| d.get("elements"))
        .and_then(Value::as_array)
        .map(|els| {
            els.iter()
                .filter_map(|e| find_str(e, "*jobPostingCard").map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let mut cards: Vec<&Value> = included
        .iter()
        .copied()
        .filter(|v| ty(v).ends_with("jobs.JobPostingCard"))
        .collect();
    if !order.is_empty() {
        cards.sort_by_key(|c| {
            order
                .iter()
                .position(|u| *u == urn(c))
                .unwrap_or(usize::MAX)
        });
    }

    let mut out = Vec::new();
    for c in cards {
        let Some(id) = c
            .get("jobPostingUrn")
            .and_then(Value::as_str)
            .and_then(job_id_in_urn)
            .or_else(|| job_id_in_urn(&urn(c)))
        else {
            continue;
        };
        if out.iter().any(|x: &JobCard| x.id == id) {
            continue;
        }
        let title = text_of(c, "jobPostingTitle")
            .or_else(|| text_of(c, "title"))
            .map(str::to_owned)
            .or_else(|| titles.get(&id).cloned())
            .unwrap_or_default();
        let posted = c
            .get("footerItems")
            .and_then(Value::as_array)
            .and_then(|items| {
                items.iter().find_map(|i| {
                    (i.get("type").and_then(Value::as_str) == Some("LISTED_DATE"))
                        .then(|| i.get("timeAt").and_then(Value::as_i64))
                        .flatten()
                })
            })
            .map(date_of_ms);
        out.push(JobCard {
            url: view_url(&id),
            title: html::squash(&title),
            company: html::squash(text_of(c, "primaryDescription").unwrap_or("")),
            location: html::squash(text_of(c, "secondaryDescription").unwrap_or("")),
            posted,
            salary: text_of(c, "tertiaryDescription")
                .filter(|t| t.chars().any(|ch| ch.is_ascii_digit()))
                .map(html::squash),
            id,
        });
    }
    if out.is_empty() {
        // Older shape: postings only.
        for (id, title) in titles {
            out.push(JobCard {
                url: view_url(&id),
                title,
                company: String::new(),
                location: String::new(),
                posted: None,
                salary: None,
                id,
            });
        }
    }
    out
}

/// A job from `/jobs/jobPostings/{id}` (WebLightJobPosting decoration).
pub fn parse_signed_detail(id: &str, v: &serde_json::Value) -> Result<JobDetail> {
    use serde_json::Value;
    let Some(title) = v.get("title").and_then(Value::as_str) else {
        bail!("unexpected job reply from LinkedIn");
    };
    let company = v
        .get("companyDetails")
        .and_then(|c| {
            find_str(c, "companyName")
                .or_else(|| find(c, "companyResolutionResult").and_then(|r| find_str(r, "name")))
        })
        .unwrap_or("");
    let mut criteria = Vec::new();
    for (key, label) in [
        ("formattedExperienceLevel", "Seniority level"),
        ("formattedEmploymentStatus", "Employment type"),
    ] {
        if let Some(x) = v.get(key).and_then(Value::as_str) {
            criteria.push((label.to_string(), x.to_string()));
        }
    }
    for (key, label) in [
        ("formattedJobFunctions", "Job function"),
        ("formattedIndustries", "Industries"),
    ] {
        if let Some(a) = v.get(key).and_then(Value::as_array) {
            let joined: Vec<&str> = a.iter().filter_map(Value::as_str).collect();
            if !joined.is_empty() {
                criteria.push((label.to_string(), joined.join(", ")));
            }
        }
    }
    let method = v
        .get("applyMethod")
        .map(|m| m.to_string())
        .unwrap_or_default();
    let apply_kind = if method.contains("OffsiteApply") {
        "offsite"
    } else if method.contains("OnsiteApply") {
        "easy_apply"
    } else {
        "unknown"
    };
    Ok(JobDetail {
        id: id.to_string(),
        title: title.to_string(),
        company: company.to_string(),
        location: v
            .get("formattedLocation")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        posted: v.get("listedAt").and_then(Value::as_i64).map(date_of_ms),
        applicants: v
            .get("applies")
            .and_then(Value::as_u64)
            .map(|n| format!("{n} applicants")),
        criteria,
        apply_kind: apply_kind.into(),
        url: view_url(id),
        apply_url: apply_url_from(v),
        description: v
            .get("description")
            .and_then(|d| text_of(d, "text").or_else(|| d.as_str()))
            .unwrap_or("")
            .trim()
            .to_string(),
    })
}

fn dedupe_key(c: &JobCard) -> String {
    format!(
        "\u{1}{}\u{1}{}",
        norm_words(&c.title),
        norm_words(&c.company)
    )
}

/// Lowercase, punctuation to spaces, single-spaced.
pub fn norm_words(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whole-word match of `wanted` inside a company name: "apple" matches
/// "Apple" and "Apple Japan", but not "Pineapple Labs".
pub fn company_matches(company: &str, wanted: &str) -> bool {
    let c = format!(" {} ", norm_words(company));
    let w = norm_words(wanted);
    !w.is_empty() && c.contains(&format!(" {w} "))
}

fn sel(s: &str) -> Selector {
    Selector::parse(s).expect("static selector")
}

fn first_text(root: scraper::ElementRef, s: &str) -> Option<String> {
    root.select(&sel(s))
        .next()
        .map(|e| html::squash(&e.text().collect::<String>()))
        .filter(|t| !t.is_empty())
}

pub fn parse_search(body: &str) -> Vec<JobCard> {
    let doc = Html::parse_fragment(body);
    let mut out = Vec::new();
    for card in doc.select(&sel("[data-entity-urn]")) {
        let Some(urn) = card.value().attr("data-entity-urn") else {
            continue;
        };
        if !urn.starts_with("urn:li:jobPosting:") {
            continue;
        }
        let id = client::urn_id(urn).to_string();
        out.push(JobCard {
            url: view_url(&id),
            title: first_text(card, ".base-search-card__title").unwrap_or_default(),
            company: first_text(card, ".base-search-card__subtitle").unwrap_or_default(),
            location: first_text(card, ".job-search-card__location").unwrap_or_default(),
            posted: card
                .select(&sel("time"))
                .next()
                .and_then(|t| t.value().attr("datetime"))
                .map(str::to_owned),
            salary: first_text(card, ".job-search-card__salary-info"),
            id,
        });
    }
    out
}

pub fn parse_detail(id: &str, body: &str) -> JobDetail {
    let doc = Html::parse_document(body);
    let root = doc.root_element();
    let criteria = root
        .select(&sel(".description__job-criteria-item"))
        .filter_map(|item| {
            Some((
                first_text(item, ".description__job-criteria-subheader")?,
                first_text(item, ".description__job-criteria-text")?,
            ))
        })
        .collect();
    let description = root
        .select(&sel(".show-more-less-html__markup"))
        .next()
        .or_else(|| root.select(&sel(".description__text")).next())
        .map(html::to_text)
        .unwrap_or_default();
    let apply_kind = if body.contains("apply-link-offsite") {
        "offsite"
    } else if body.contains("apply-link-onsite") || body.contains("easy-apply") {
        "easy_apply"
    } else {
        "unknown"
    };
    JobDetail {
        id: id.to_string(),
        title: first_text(root, ".top-card-layout__title").unwrap_or_default(),
        company: first_text(root, ".topcard__org-name-link")
            .or_else(|| first_text(root, ".topcard__flavor"))
            .unwrap_or_default(),
        location: first_text(root, ".topcard__flavor--bullet").unwrap_or_default(),
        posted: first_text(root, ".posted-time-ago__text"),
        applicants: first_text(root, ".num-applicants__figure")
            .or_else(|| first_text(root, ".num-applicants__caption")),
        criteria,
        apply_kind: apply_kind.into(),
        url: view_url(id),
        apply_url: None,
        description,
    }
}

/// Accepts `4421598343`, `urn:li:jobPosting:4421598343`, or any job URL
/// (`/jobs/view/<slug>-4421598343`, `?currentJobId=4421598343`).
pub fn parse_job_id(input: &str) -> Result<String> {
    let s = input.trim();
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) {
        return Ok(s.to_string());
    }
    if let Some(rest) = s.strip_prefix("urn:li:jobPosting:") {
        return parse_job_id(rest);
    }
    if let Some(i) = s.find("currentJobId=") {
        let digits: String = s[i + 13..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        if !digits.is_empty() {
            return Ok(digits);
        }
    }
    if let Some(i) = s.find("/jobs/view/") {
        let seg = s[i + 11..].split(['/', '?', '#']).next().unwrap_or("");
        let digits: String = seg
            .rsplit('-')
            .next()
            .unwrap_or("")
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        if !digits.is_empty() {
            return Ok(digits);
        }
    }
    bail!("'{input}' is not a job id, job URN or LinkedIn job URL")
}

/// Every word must appear (case-insensitively) in `text`.
pub fn contains_all(text: &str, terms: &[String]) -> bool {
    let t = text.to_lowercase();
    terms.iter().all(|w| t.contains(&w.to_lowercase()))
}

pub fn contains_any(text: &str, terms: &[String]) -> bool {
    let t = text.to_lowercase();
    terms.iter().any(|w| t.contains(&w.to_lowercase()))
}

pub fn apply_url_from(job: &serde_json::Value) -> Option<String> {
    find_str(job, "companyApplyUrl")
        .map(str::to_owned)
        .or_else(|| {
            find(job, "applyMethod")
                .and_then(|m| find_str(m, "url"))
                .map(str::to_owned)
        })
        .filter(|u| u.starts_with("http"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEARCH: &str = r##"<li><div class="base-card job-search-card" data-entity-urn="urn:li:jobPosting:4421598343">
      <a class="base-card__full-link" href="https://id.linkedin.com/jobs/view/x-4421598343?position=1"></a>
      <div class="base-search-card__info">
        <h3 class="base-search-card__title">
            AI Software Engineering   Consultant
        </h3>
        <h4 class="base-search-card__subtitle"><a href="#">  EY </a></h4>
        <div class="base-search-card__metadata">
          <span class="job-search-card__location"> Jakarta, Indonesia </span>
          <time class="job-search-card__listdate" datetime="2026-11-27">1 week ago</time>
        </div></div></div></li>
      <li><div class="base-card" data-entity-urn="urn:li:jobPosting:42">
        <h3 class="base-search-card__title">Rust Dev</h3>
        <span class="job-search-card__salary-info">$1 - $2</span></div></li>"##;

    #[test]
    fn parses_search_cards() {
        let cards = parse_search(SEARCH);
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].id, "4421598343");
        assert_eq!(cards[0].title, "AI Software Engineering Consultant");
        assert_eq!(cards[0].company, "EY");
        assert_eq!(cards[0].location, "Jakarta, Indonesia");
        assert_eq!(cards[0].posted.as_deref(), Some("2026-11-27"));
        assert_eq!(
            cards[0].url,
            "https://www.linkedin.com/jobs/view/4421598343/"
        );
        assert_eq!(cards[1].salary.as_deref(), Some("$1 - $2"));
    }

    #[test]
    fn parses_detail() {
        let body = r#"<html><body>
          <h2 class="top-card-layout__title topcard__title">Rust Engineer</h2>
          <a class="topcard__org-name-link">Acme</a>
          <span class="topcard__flavor topcard__flavor--bullet">Jakarta</span>
          <span class="posted-time-ago__text">2 days ago</span>
          <span class="num-applicants__figure">Over 200 applicants</span>
          <icon data-svg-class-name="apply-button__offsite-apply-icon-svg"></icon>
          <div data-impression-id="public_jobs_apply-link-offsite_x"></div>
          <div class="show-more-less-html__markup">
            <p>We use <strong>Rust</strong>.</p><ul><li>Tokio</li><li>Kubernetes</li></ul>Thanks<br>Team
          </div>
          <ul class="description__job-criteria-list">
            <li class="description__job-criteria-item">
              <h3 class="description__job-criteria-subheader">Seniority level</h3>
              <span class="description__job-criteria-text">Mid-Senior level</span></li>
          </ul></body></html>"#;
        let d = parse_detail("7", body);
        assert_eq!(d.title, "Rust Engineer");
        assert_eq!(d.company, "Acme");
        assert_eq!(d.location, "Jakarta");
        assert_eq!(d.apply_kind, "offsite");
        assert_eq!(
            d.criteria,
            vec![("Seniority level".into(), "Mid-Senior level".into())]
        );
        assert_eq!(
            d.description,
            "We use Rust.\n\n• Tokio\n• Kubernetes\n\nThanks\nTeam"
        );
    }

    #[test]
    fn job_ids() {
        assert_eq!(parse_job_id("4421598343").unwrap(), "4421598343");
        assert_eq!(parse_job_id("urn:li:jobPosting:12").unwrap(), "12");
        assert_eq!(
            parse_job_id(
                "https://id.linkedin.com/jobs/view/ai-engineer-at-ey-4421598343?position=1"
            )
            .unwrap(),
            "4421598343"
        );
        assert_eq!(
            parse_job_id("https://www.linkedin.com/jobs/view/99/").unwrap(),
            "99"
        );
        assert_eq!(
            parse_job_id(
                "https://www.linkedin.com/jobs/collections/recommended/?currentJobId=55&x=1"
            )
            .unwrap(),
            "55"
        );
        assert!(parse_job_id("hello").is_err());
    }

    #[test]
    fn search_url_has_filters() {
        let q = SearchQuery {
            keywords: Some("rust engineer".into()),
            location: Some("Jakarta, Indonesia".into()),
            posted_within: Some(86400),
            workplace: vec![2, 3],
            experience: vec![4],
            job_type: vec!['F', 'C'],
            easy_apply: true,
            sort_recent: true,
            distance_miles: None,
            geo_id: None,
        };
        let u = search_url(&q, 20);
        assert!(u.contains("keywords=rust%20engineer"));
        assert!(u.contains("location=Jakarta%2C%20Indonesia"));
        assert!(u.contains("f_TPR=r86400"));
        assert!(u.contains("f_WT=2%2C3"));
        assert!(u.contains("f_E=4"));
        assert!(u.contains("f_JT=F%2CC"));
        assert!(u.contains("f_AL=true"));
        assert!(u.contains("sortBy=DD"));
        assert!(u.ends_with("start=20"));
    }

    #[test]
    fn company_filter_is_whole_word() {
        assert!(company_matches("Apple", "apple"));
        assert!(company_matches("Apple Japan, Inc.", "Apple"));
        assert!(company_matches("Dealls – Jobs, CV & Mentoring", "dealls"));
        assert!(!company_matches("Pineapple Labs", "apple"));
        assert!(!company_matches("Alpaca", "apple"));
    }

    #[test]
    fn duplicate_postings_share_a_key() {
        let card = |id: &str, loc: &str| JobCard {
            id: id.into(),
            title: "Head of Developer Relations - Japan".into(),
            company: "Apple".into(),
            location: loc.into(),
            posted: None,
            salary: None,
            url: String::new(),
        };
        assert_eq!(
            dedupe_key(&card("4496274807", "Minato, Tokyo")),
            dedupe_key(&card("4496295114", "Tokyo, Tokyo"))
        );
    }

    #[test]
    fn description_filters() {
        let terms = vec!["rust".to_string(), "KUBERNETES".to_string()];
        assert!(contains_all("We use Rust on Kubernetes", &terms));
        assert!(!contains_all("We use Rust", &terms));
        assert!(contains_any("We use Rust", &terms));
    }

    #[test]
    fn apply_url_from_voyager_job() {
        let v = serde_json::json!({"applyMethod": {"com.linkedin.voyager.jobs.OffsiteApply":
            {"companyApplyUrl": "https://careers.acme.com/42"}}});
        assert_eq!(
            apply_url_from(&v).as_deref(),
            Some("https://careers.acme.com/42")
        );
        let easy = serde_json::json!({"applyMethod": {"com.linkedin.voyager.jobs.ComplexOnsiteApply": {}}});
        assert_eq!(apply_url_from(&easy), None);
    }

    #[test]
    fn signed_search_query_is_restli_encoded() {
        let q = SearchQuery {
            keywords: Some("rust (senior)".into()),
            location: Some("Tokyo, Japan".into()),
            posted_within: Some(604800),
            workplace: vec![2],
            experience: vec![],
            job_type: vec!['F'],
            easy_apply: true,
            sort_recent: false,
            distance_miles: None,
            geo_id: None,
        };
        let p = signed_search_path(&q, 25, 25);
        assert!(p.starts_with("/voyagerJobsDashJobCards?decorationId="));
        assert!(p.contains("keywords:rust%20%28senior%29,"));
        assert!(p.contains("locationFallback:Tokyo%2C%20Japan,"));
        let with_geo = SearchQuery {
            geo_id: Some("103689695".into()),
            ..q.clone()
        };
        let pg = signed_search_path(&with_geo, 0, 25);
        assert!(pg.contains("locationUnion:(geoId:103689695),"));
        assert!(!pg.contains("locationFallback"));
        assert!(search_url(&with_geo, 0).contains("geoId=103689695"));
        assert!(p.contains(
            "selectedFilters:(timePostedRange:List(r604800),workplaceType:List(2),jobType:List(F),applyWithLinkedin:List(true))"
        ));
        assert!(p.ends_with("&start=25"));
    }

    #[test]
    fn parses_signed_search_in_result_order() {
        let res = serde_json::json!({
            "data": {"elements": [
                {"jobCardUnion": {"*jobPostingCard": "urn:li:fsd_jobPostingCard:(222,JOBS_SEARCH)"}},
                {"jobCardUnion": {"*jobPostingCard": "urn:li:fsd_jobPostingCard:(111,JOBS_SEARCH)"}}
            ]},
            "included": [
                {"$type": "com.linkedin.voyager.dash.jobs.JobPosting",
                 "entityUrn": "urn:li:fsd_jobPosting:111", "title": "Rust Engineer"},
                {"$type": "com.linkedin.voyager.dash.jobs.JobPostingCard",
                 "entityUrn": "urn:li:fsd_jobPostingCard:(111,JOBS_SEARCH)",
                 "jobPostingUrn": "urn:li:fsd_jobPosting:111",
                 "primaryDescription": {"text": "Apple"},
                 "secondaryDescription": {"text": "Minato, Tokyo, Japan (Hybrid)"},
                 "footerItems": [{"type": "PROMOTED"}, {"type": "LISTED_DATE", "timeAt": 1_796_558_580_000_i64}]},
                {"$type": "com.linkedin.voyager.dash.jobs.JobPostingCard",
                 "entityUrn": "urn:li:fsd_jobPostingCard:(222,JOBS_SEARCH)",
                 "jobPostingTitle": "Backend  Engineer",
                 "primaryDescription": {"text": "Mercari"},
                 "secondaryDescription": {"text": "Tokyo, Japan"},
                 "tertiaryDescription": {"text": "¥8M/yr - ¥12M/yr"}}
            ]
        });
        let cards = parse_signed_search(&res);
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].id, "222");
        assert_eq!(cards[0].title, "Backend Engineer");
        assert_eq!(cards[0].salary.as_deref(), Some("¥8M/yr - ¥12M/yr"));
        assert_eq!(cards[1].id, "111");
        assert_eq!(cards[1].title, "Rust Engineer"); // from the JobPosting entity
        assert_eq!(cards[1].company, "Apple");
        assert_eq!(cards[1].posted.as_deref(), Some("2026-12-06"));
        assert_eq!(cards[1].url, "https://www.linkedin.com/jobs/view/111/");
    }

    #[test]
    fn parses_signed_detail() {
        let v = serde_json::json!({
            "title": "Rust Engineer",
            "companyDetails": {"com.linkedin.voyager.jobs.JobPostingCompany": {
                "companyResolutionResult": {"name": "Apple"}}},
            "formattedLocation": "Tokyo, Japan",
            "listedAt": 1_796_558_580_000_i64,
            "applies": 42,
            "formattedExperienceLevel": "Mid-Senior level",
            "formattedIndustries": ["Computers", "Software"],
            "description": {"text": "  Build things.\n"},
            "applyMethod": {"com.linkedin.voyager.jobs.OffsiteApply": {
                "companyApplyUrl": "https://jobs.apple.com/123"}}
        });
        let d = parse_signed_detail("9", &v).unwrap();
        assert_eq!(d.company, "Apple");
        assert_eq!(d.location, "Tokyo, Japan");
        assert_eq!(d.posted.as_deref(), Some("2026-12-06"));
        assert_eq!(d.applicants.as_deref(), Some("42 applicants"));
        assert_eq!(d.apply_kind, "offsite");
        assert_eq!(d.apply_url.as_deref(), Some("https://jobs.apple.com/123"));
        assert_eq!(d.description, "Build things.");
        assert_eq!(
            d.criteria,
            vec![
                ("Seniority level".into(), "Mid-Senior level".into()),
                ("Industries".into(), "Computers, Software".into())
            ]
        );
        assert!(parse_signed_detail("9", &serde_json::json!({"status": 404})).is_err());
    }

    #[test]
    fn job_ids_in_urns() {
        assert_eq!(
            job_id_in_urn("urn:li:fsd_jobPostingCard:(4421598343,JOBS_SEARCH)").as_deref(),
            Some("4421598343")
        );
        assert_eq!(
            job_id_in_urn("urn:li:fsd_jobPosting:12").as_deref(),
            Some("12")
        );
        assert_eq!(job_id_in_urn("urn:li:fsd_jobPosting:x"), None);
    }

    #[test]
    fn geo_hits() {
        let v = serde_json::json!([{"id": "103689695", "type": "GEO", "displayName": "Tokyo, Tokyo, Japan"},
                                   {"id": "107056877", "type": "GEO", "displayName": "Minato"}]);
        assert_eq!(
            parse_geo_hits(&v),
            Some(Geo {
                id: "103689695".into(),
                name: "Tokyo, Tokyo, Japan".into()
            })
        );
        assert_eq!(parse_geo_hits(&serde_json::json!([])), None);
    }

    #[test]
    fn numeric_location_is_a_geo_id_and_cache_is_used() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("geo.json");
        std::fs::write(
            &cache,
            r#"{"san francisco bay area": ["90000084", "San Francisco Bay Area"]}"#,
        )
        .unwrap();
        let j = Jobs::new(None, Some(cache));
        assert_eq!(j.resolve_geo("90000084").unwrap().unwrap().id, "90000084");
        // Served from the cache, no network.
        assert_eq!(
            j.resolve_geo(" San Francisco Bay Area ")
                .unwrap()
                .unwrap()
                .id,
            "90000084"
        );
    }
}
