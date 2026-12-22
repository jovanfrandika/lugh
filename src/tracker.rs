//! Local job-hunting state, per profile: jobs you marked (saved, applied…),
//! saved searches that show only new jobs (`lugh jobs watch`), and the last
//! list of results, so `lugh jobs show 3` means "number 3 from that list".
//!
//! Nothing here is sent to LinkedIn.

use crate::jobs::JobCard;
use crate::store::write_private;
use anyhow::{bail, Context, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Interesting, apply later
    Saved,
    Applied,
    Interviewing,
    Offer,
    Rejected,
    /// Not interested: hidden from watched searches
    Ignored,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Saved => "saved",
            Status::Applied => "applied",
            Status::Interviewing => "interviewing",
            Status::Offer => "offer",
            Status::Rejected => "rejected",
            Status::Ignored => "ignored",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tracked {
    pub id: String,
    pub status: Status,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub company: String,
    #[serde(default)]
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Unix seconds of the last change.
    pub updated: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Watch {
    /// `lugh jobs search` arguments, re-parsed on every run.
    pub args: Vec<String>,
    /// Job ids already shown, newest last.
    #[serde(default)]
    pub seen: Vec<String>,
    #[serde(default)]
    pub last_run: Option<u64>,
}

/// How many seen ids a watch remembers.
const SEEN_CAP: usize = 5000;

pub struct Book {
    dir: PathBuf,
    pub jobs: BTreeMap<String, Tracked>,
    pub watches: BTreeMap<String, Watch>,
}

fn load<T: DeserializeOwned + Default>(path: &Path) -> Result<T> {
    match std::fs::read(path) {
        Ok(b) => serde_json::from_slice(&b).with_context(|| format!("parsing {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e.into()),
    }
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Book {
    pub fn open(dir: PathBuf) -> Result<Self> {
        Ok(Self {
            jobs: load(&dir.join("tracked.json"))?,
            watches: load(&dir.join("watches.json"))?,
            dir,
        })
    }

    pub fn save_jobs(&self) -> Result<()> {
        write_private(
            &self.dir.join("tracked.json"),
            &serde_json::to_vec_pretty(&self.jobs)?,
        )
    }

    pub fn save_watches(&self) -> Result<()> {
        write_private(
            &self.dir.join("watches.json"),
            &serde_json::to_vec_pretty(&self.watches)?,
        )
    }

    pub fn status(&self, id: &str) -> Option<Status> {
        self.jobs.get(id).map(|t| t.status)
    }

    /// Record a status; title etc. are kept from before when `card` is None.
    pub fn mark(
        &mut self,
        id: &str,
        status: Status,
        card: Option<&JobCard>,
        note: Option<String>,
    ) -> &Tracked {
        let t = self.jobs.entry(id.to_string()).or_insert_with(|| Tracked {
            id: id.to_string(),
            status,
            title: String::new(),
            company: String::new(),
            url: crate::jobs::view_url(id),
            note: None,
            updated: 0,
        });
        t.status = status;
        t.updated = now();
        if let Some(c) = card {
            t.title = c.title.clone();
            t.company = c.company.clone();
            t.url = c.url.clone();
        }
        if note.is_some() {
            t.note = note;
        }
        t
    }

    /// The last list of results printed, numbered from 1.
    pub fn last_list(&self) -> Vec<JobCard> {
        load(&self.dir.join("last.json")).unwrap_or_default()
    }

    pub fn set_last_list(&self, cards: &[JobCard]) -> Result<()> {
        write_private(&self.dir.join("last.json"), &serde_json::to_vec(cards)?)
    }

    /// Cards in `cards` not shown by this watch before, remembering all of them
    /// as seen. Jobs you marked are left out; the second value counts those.
    pub fn take_new(&mut self, watch: &str, cards: Vec<JobCard>) -> (Vec<JobCard>, usize) {
        let marked: Vec<String> = cards
            .iter()
            .filter(|c| self.jobs.contains_key(&c.id))
            .map(|c| c.id.clone())
            .collect();
        let w = self.watches.entry(watch.to_string()).or_default();
        let mut new = Vec::new();
        let mut hidden = 0;
        for c in cards {
            if w.seen.contains(&c.id) {
                continue;
            }
            w.seen.push(c.id.clone());
            if marked.contains(&c.id) {
                hidden += 1;
            } else {
                new.push(c);
            }
        }
        if w.seen.len() > SEEN_CAP {
            let extra = w.seen.len() - SEEN_CAP;
            w.seen.drain(..extra);
        }
        w.last_run = Some(now());
        (new, hidden)
    }
}

/// A watch name: letters, digits, '-', '_' and '.'.
pub fn validate_watch_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > 64
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        bail!("watch names may use letters, digits, '-', '_' and '.' (max 64)");
    }
    Ok(())
}

/// `3` → the third job of the last list. Job ids are much longer, so a
/// number of up to 3 digits is always a list position.
pub fn list_position(input: &str) -> Option<usize> {
    let s = input.trim();
    (!s.is_empty() && s.len() <= 3 && s.chars().all(|c| c.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
        .filter(|n| *n >= 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(id: &str) -> JobCard {
        JobCard {
            id: id.into(),
            title: format!("Job {id}"),
            company: "Acme".into(),
            location: "Tokyo".into(),
            posted: None,
            salary: None,
            url: crate::jobs::view_url(id),
        }
    }

    #[test]
    fn watches_show_each_job_once_and_skip_marked() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = Book::open(dir.path().to_path_buf()).unwrap();
        b.mark("3", Status::Ignored, None, None);
        let (first, hidden) = b.take_new("sre", vec![card("1"), card("2"), card("3")]);
        assert_eq!(hidden, 1);
        assert_eq!(
            first.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            ["1", "2"]
        );
        let (second, _) = b.take_new("sre", vec![card("2"), card("4")]);
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].id, "4");
        b.save_watches().unwrap();
        b.save_jobs().unwrap();
        let again = Book::open(dir.path().to_path_buf()).unwrap();
        assert_eq!(again.watches["sre"].seen, ["1", "2", "3", "4"]);
        assert_eq!(again.status("3"), Some(Status::Ignored));
    }

    #[test]
    fn mark_keeps_details_and_note() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = Book::open(dir.path().to_path_buf()).unwrap();
        b.mark(
            "7",
            Status::Applied,
            Some(&card("7")),
            Some("via referral".into()),
        );
        let t = b.mark("7", Status::Interviewing, None, None).clone();
        assert_eq!(
            (t.title.as_str(), t.note.as_deref()),
            ("Job 7", Some("via referral"))
        );
        assert_eq!(t.status, Status::Interviewing);
    }

    #[test]
    fn positions_are_short_numbers() {
        assert_eq!(list_position("3"), Some(3));
        assert_eq!(list_position("0"), None);
        assert_eq!(list_position("4421598343"), None);
        assert_eq!(list_position("abc"), None);
        assert!(validate_watch_name("sre-tokyo").is_ok());
        assert!(validate_watch_name("a b").is_err());
    }
}
