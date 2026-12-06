//! Job search and job details.
//!
//! Search and details use LinkedIn's public (signed-out) job pages, so they
//! work without any profile. When a profile is available, `apply_url` also asks
//! the signed-in API for the company's own application URL.

use crate::client::{self, find, find_str, guest_get, Voyager};
use crate::html;
use anyhow::{bail, Result};
use scraper::{Html, Selector};
use serde::Serialize;

#[derive(Debug, Default, Clone)]
pub struct SearchQuery {
    pub keywords: Option<String>,
    pub location: Option<String>,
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

#[derive(Debug, Clone, Serialize)]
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

/// Page through results, keeping cards that pass `keep`, until `limit` are kept,
/// `max_scan` cards were looked at, or results run out. Repeat postings (same id,
/// or same title and company under another id/location) are dropped. An error on
/// a later page ends the search but keeps what was already found.
pub fn search(
    q: &SearchQuery,
    limit: usize,
    max_scan: usize,
    mut keep: impl FnMut(&JobCard) -> bool,
) -> Result<SearchOutcome> {
    let agent = client::guest_agent();
    let mut out: Vec<JobCard> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut start = 0;
    let mut stopped = None;
    while out.len() < limit && start < max_scan {
        if start > 0 {
            // Spacing pages out avoids most of LinkedIn's guest rate limiting.
            std::thread::sleep(std::time::Duration::from_millis(1200));
        }
        let page = match guest_get(&agent, &search_url(q, start)) {
            Ok(body) => parse_search(&body),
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

pub fn detail(id: &str) -> Result<JobDetail> {
    let id = parse_job_id(id)?;
    let agent = client::guest_agent();
    let body = guest_get(
        &agent,
        &format!("{}/jobs-guest/jobs/api/jobPosting/{id}", client::BASE),
    )?;
    Ok(parse_detail(&id, &body))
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

/// The company's own application URL, when the job is applied for off LinkedIn.
pub fn apply_url(v: &Voyager, id: &str) -> Result<Option<String>> {
    let res = v.get(&format!(
        "/jobs/jobPostings/{id}?decorationId=com.linkedin.voyager.deco.jobs.web.shared.WebLightJobPosting-23"
    ))?;
    Ok(apply_url_from(&res))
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
}
