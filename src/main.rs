mod browser;
mod browsers;
mod client;
mod cookies;
mod html;
mod invitations;
mod jobs;
mod me;
mod messages;
mod places;
mod posts;
mod resume;
mod store;
mod tracker;
mod util;

use anyhow::{bail, Context, Result};
use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::engine::{ArgValueCandidates, CompletionCandidate};
use client::Voyager;
use std::path::PathBuf;
use store::{Profile, Store};
use util::{fmt_ms, print_json};

/// LinkedIn from the terminal: several accounts at once, job search with
/// apply links, resume and multi-language profile updates, comments and messages.
#[derive(Parser)]
#[command(name = "lugh", version, propagate_version = true)]
struct Cli {
    /// Profile to act as (defaults to the one set with `lugh profile use`)
    #[arg(short, long, global = true, env = "LUGH_PROFILE", add = ArgValueCandidates::new(profile_names))]
    profile: Option<String>,

    /// Print machine-readable JSON
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Manage signed-in LinkedIn accounts
    #[command(subcommand)]
    Profile(ProfileCmd),
    /// Search jobs, read them, and get the link to apply
    Jobs(JobsArgs),
    /// Upload your resume
    #[command(subcommand)]
    Resume(ResumeCmd),
    /// Show or edit your own profile, per language
    #[command(subcommand)]
    Me(MeCmd),
    /// Comment on and react to other people's posts
    #[command(subcommand)]
    Post(PostCmd),
    /// Read and send messages
    #[command(subcommand, alias = "msg")]
    Messages(MsgCmd),
    /// Connection invitations you received: list, accept, ignore
    #[command(subcommand, alias = "inv")]
    Invitations(InvCmd),
    /// Raw signed-in API call, for endpoints lugh does not cover yet
    #[command(subcommand)]
    Api(ApiCmd),
}

#[derive(Subcommand)]
enum ProfileCmd {
    /// Sign in a profile: read it from your browser (--browser), or paste its cookies
    #[command(alias = "login")]
    Add {
        #[arg(add = ArgValueCandidates::new(profile_names))]
        name: String,
        /// Read the LinkedIn session from this browser on macOS. The profile then
        /// refreshes itself from the browser when LinkedIn ends the session
        #[arg(long, value_enum, conflicts_with_all = ["li_at", "jsessionid", "from_curl"])]
        browser: Option<browsers::Browser>,
        /// Which browser profile (its menu name or folder, e.g. "Work" or "Profile 1");
        /// needed only when several are signed in to LinkedIn
        #[arg(long, requires = "browser")]
        browser_profile: Option<String>,
        /// The `li_at` cookie (prompted for when omitted)
        #[arg(long, env = "LUGH_LI_AT", hide_env_values = true)]
        li_at: Option<String>,
        /// The `JSESSIONID` cookie, e.g. ajax:123… (prompted for when omitted)
        #[arg(long, env = "LUGH_JSESSIONID", hide_env_values = true)]
        jsessionid: Option<String>,
        /// Read a request copied from DevTools ("Copy as cURL") or its Cookie
        /// header from stdin, and reuse all of the browser's cookies and User-Agent.
        /// Most reliable: e.g. `pbpaste | lugh profile add work --from-curl`
        #[arg(long, conflicts_with_all = ["li_at", "jsessionid"])]
        from_curl: bool,
        /// Save without checking the cookies against LinkedIn
        #[arg(long)]
        no_verify: bool,
    },
    /// List profiles
    #[command(alias = "ls")]
    List,
    /// Make a profile the default
    Use {
        #[arg(add = ArgValueCandidates::new(profile_names))]
        name: String,
    },
    /// Forget a profile and its cookies
    #[command(alias = "rm", alias = "logout")]
    Remove {
        #[arg(add = ArgValueCandidates::new(profile_names))]
        name: String,
    },
    /// Set or show the default job-search location for the selected profile
    Location {
        /// e.g. "Tokyo, Japan"; omit to show the current one
        location: Option<String>,
        /// Remove the default location
        #[arg(long, conflicts_with = "location")]
        clear: bool,
    },
    /// Check that sessions are still signed in
    Status {
        /// Check every profile, not just the selected one
        #[arg(long)]
        all: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Level {
    Internship,
    Entry,
    Associate,
    MidSenior,
    Director,
    Executive,
}

#[derive(Clone, Copy, ValueEnum)]
enum JobType {
    FullTime,
    PartTime,
    Contract,
    Temporary,
    Internship,
    Volunteer,
    Other,
}

#[derive(Args)]
struct SearchArgs {
    /// Keywords: title, skills, company… (matched against the whole posting)
    keywords: Vec<String>,
    /// City, region or country, e.g. "Jakarta, Indonesia". Defaults to
    /// $LUGH_LOCATION, then the profile's `lugh profile location`
    #[arg(short, long, env = "LUGH_LOCATION")]
    location: Option<String>,
    /// Only jobs at this company (whole-word match on the company name)
    #[arg(short, long)]
    company: Option<String>,
    /// Posted within: 24h, week, month, or a number of seconds
    #[arg(long)]
    posted: Option<String>,
    #[arg(long)]
    remote: bool,
    #[arg(long)]
    hybrid: bool,
    #[arg(long)]
    onsite: bool,
    /// Experience level (repeatable)
    #[arg(long, value_enum)]
    level: Vec<Level>,
    /// Job type (repeatable)
    #[arg(long = "type", value_enum)]
    job_type: Vec<JobType>,
    /// Only jobs with LinkedIn Easy Apply
    #[arg(long)]
    easy_apply: bool,
    /// Newest first instead of most relevant (looks at up to 50 matches, or -n if larger)
    #[arg(long)]
    recent: bool,
    /// Radius around --location, in miles
    #[arg(long)]
    distance: Option<u32>,
    /// Keep only jobs whose description contains this word (repeatable; all must match)
    #[arg(long = "desc-has")]
    desc_has: Vec<String>,
    /// Drop jobs whose description contains this word (repeatable)
    #[arg(long = "desc-not")]
    desc_not: Vec<String>,
    /// Number of jobs to show
    #[arg(short = 'n', long, default_value_t = 25)]
    limit: usize,
}

#[derive(Args)]
struct JobsArgs {
    /// Use LinkedIn's signed-out job pages even when a profile is signed in
    #[arg(long, global = true)]
    guest: bool,
    #[command(subcommand)]
    cmd: JobsCmd,
}

#[derive(Subcommand)]
enum JobsCmd {
    /// Search jobs by keywords, location and description
    #[command(alias = "find")]
    Search(SearchArgs),
    /// Show a job's full description and apply link (number from the last list, id or URL)
    Show { job: String },
    /// Print the best link to apply and open it in the browser
    Apply {
        job: String,
        /// Only print the link
        #[arg(long)]
        no_open: bool,
    },
    /// Saved searches that show only jobs you haven't seen yet; runs them all when
    /// no subcommand is given
    Watch {
        #[command(subcommand)]
        cmd: Option<WatchCmd>,
    },
    /// Track a job: saved, applied, interviewing, offer, rejected, or ignored
    Mark {
        /// Number from the last list, job id or URL
        job: String,
        #[arg(value_enum)]
        status: tracker::Status,
        /// A note to keep with it, e.g. who referred you
        #[arg(long)]
        note: Option<String>,
    },
    /// Stop tracking a job
    Unmark { job: String },
    /// Jobs you are tracking, most recently changed first
    #[command(alias = "applied")]
    Tracked {
        /// Only this status
        #[arg(long, value_enum)]
        status: Option<tracker::Status>,
    },
}

#[derive(Subcommand)]
enum WatchCmd {
    /// Save a search under a name, e.g. `lugh jobs watch add sre-tokyo sre -l Tokyo --recent`
    Add {
        name: String,
        /// The same arguments as `lugh jobs search`
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        search: Vec<String>,
    },
    /// Run saved searches (all, or the ones named) and show only new jobs
    Run {
        #[arg(add = ArgValueCandidates::new(watch_names))]
        names: Vec<String>,
    },
    /// Saved searches
    #[command(alias = "ls")]
    List,
    /// Delete a saved search
    #[command(alias = "rm")]
    Remove {
        #[arg(add = ArgValueCandidates::new(watch_names))]
        name: String,
    },
}

#[derive(Subcommand)]
enum ResumeCmd {
    /// Upload a .pdf/.doc/.docx resume (max 2 MB)
    Upload {
        file: PathBuf,
        #[arg(long)]
        dry_run: bool,
        /// LinkedIn media upload type (change only if LinkedIn renames it)
        #[arg(long, default_value = "RESUME", hide = true)]
        upload_type: String,
    },
    /// Resumes uploaded with lugh for this profile
    #[command(alias = "ls")]
    List,
}

#[derive(Subcommand)]
enum MeCmd {
    /// Who this profile is signed in as
    Whoami,
    /// Show name, headline and summary in every language
    Show {
        /// Only this language, e.g. en_US, id_ID
        #[arg(long)]
        locale: Option<String>,
    },
    /// Languages your profile is published in
    Locales,
    /// Experience entries
    #[command(subcommand)]
    Positions(PosCmd),
    /// Set name, headline or summary for one language
    Update {
        /// Language to edit, e.g. en_US, id_ID, ja_JP
        #[arg(long)]
        locale: String,
        #[arg(long)]
        first_name: Option<String>,
        #[arg(long)]
        last_name: Option<String>,
        #[arg(long)]
        headline: Option<String>,
        #[arg(long, conflicts_with = "summary_file")]
        summary: Option<String>,
        /// Read the summary ("About") from a file
        #[arg(long)]
        summary_file: Option<PathBuf>,
        /// Create this language version of your profile if it doesn't exist yet
        /// (needs --headline; the name defaults to your primary-language name)
        #[arg(long, alias = "force")]
        add_language: bool,
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
enum PosCmd {
    /// Each position's id, title, company, dates, location and description, per language
    #[command(alias = "ls")]
    List {
        /// Only this language, e.g. en_US, ja_JP
        #[arg(long)]
        locale: Option<String>,
    },
    /// Change one position (id from `list`); title and description are per language
    Update {
        id: String,
        /// Language of --title/--description (default: the profile's primary language)
        #[arg(long)]
        locale: Option<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long, conflicts_with = "description_file")]
        description: Option<String>,
        /// Read the description from a file
        #[arg(long)]
        description_file: Option<PathBuf>,
        /// Place name or LinkedIn geo id, e.g. "Tokyo, Japan"
        #[arg(long)]
        location: Option<String>,
        /// Start month, YYYY-MM
        #[arg(long)]
        start: Option<String>,
        /// End month, YYYY-MM, or "present"
        #[arg(long)]
        end: Option<String>,
        /// Allow a language that is not on your profile yet
        #[arg(long)]
        force: bool,
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
enum PostCmd {
    /// Comment on a post (URL, URN or activity id)
    Comment {
        post: String,
        text: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Read a post's comments
    Comments {
        post: String,
        #[arg(short = 'n', long, default_value_t = 20)]
        limit: usize,
    },
    /// React to a post
    React {
        post: String,
        /// LIKE, PRAISE (celebrate), APPRECIATION (support), EMPATHY (love), INTEREST (insightful), ENTERTAINMENT (funny)
        #[arg(long = "as", default_value = "LIKE")]
        reaction: String,
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
enum MsgCmd {
    /// List recent conversations
    #[command(alias = "ls")]
    List {
        #[arg(short = 'n', long, default_value_t = 20)]
        limit: usize,
        /// Only conversations with unread messages
        #[arg(long)]
        unread: bool,
        /// Check the inbox of every profile
        #[arg(long)]
        all_profiles: bool,
        /// Also fetch each conversation's latest message (one request each)
        #[arg(long)]
        preview: bool,
    },
    /// Read a conversation
    #[command(alias = "read")]
    Show {
        conversation: String,
        #[arg(short = 'n', long, default_value_t = 30)]
        limit: usize,
    },
    /// Reply in a conversation, or message someone with --to
    Send {
        /// Conversation id (omit when using --to)
        #[arg(required_unless_present = "to")]
        conversation: Option<String>,
        /// Public id or profile URL of the person to message
        #[arg(long, conflicts_with = "conversation")]
        to: Option<String>,
        /// Message text
        #[arg(short, long)]
        text: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Mark a conversation as read
    MarkRead { conversation: String },
}

#[derive(Subcommand)]
enum InvCmd {
    /// Pending invitations, with the sender's headline and note
    #[command(alias = "ls")]
    List {
        #[arg(short = 'n', long, default_value_t = 20)]
        limit: usize,
    },
    /// Accept an invitation (id from `list`, sender's public id/profile URL, or name)
    Accept {
        who: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Ignore (decline) an invitation
    Ignore {
        who: String,
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
enum ApiCmd {
    /// GET /voyager/api/<path>
    Get { path: String },
    /// POST JSON to /voyager/api/<path>
    Post {
        path: String,
        #[arg(long)]
        data: String,
        #[arg(long)]
        dry_run: bool,
    },
}

fn main() {
    // Shell completion: `source <(COMPLETE=zsh lugh)` (Homebrew installs this).
    clap_complete::CompleteEnv::with_factory(Cli::command).complete();
    if let Err(e) = run(Cli::parse()) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    let store = Store::open()?;
    let pick = cli.profile.as_deref();
    let session = || -> Result<Voyager> { Ok(Voyager::saved(store.resolve(pick)?, &store)) };
    match cli.cmd {
        Cmd::Profile(c) => profile_cmd(&store, pick, cli.json, c),
        Cmd::Jobs(j) => {
            // An explicit --profile must exist; otherwise use the default if there is one.
            let signed = if j.guest {
                None
            } else if pick.is_some() {
                Some(Voyager::saved(store.resolve(pick)?, &store))
            } else {
                store.resolve(None).ok().map(|p| Voyager::saved(p, &store))
            };
            let client = jobs::Jobs::new(signed, Some(store.cache_file("geo.json")));
            jobs_cmd(&store, pick, &client, cli.json, j.cmd)
        }
        Cmd::Resume(c) => resume_cmd(&store, session()?, cli.json, c),
        Cmd::Me(c) => me_cmd(session()?, cli.json, c),
        Cmd::Post(c) => post_cmd(session()?, cli.json, c),
        Cmd::Messages(c) => msg_cmd(&store, pick, cli.json, c),
        Cmd::Invitations(c) => inv_cmd(session()?, cli.json, c),
        Cmd::Api(c) => {
            let mut v = session()?;
            let res = match c {
                ApiCmd::Get { path } => v.get(&path)?,
                ApiCmd::Post {
                    path,
                    data,
                    dry_run,
                } => {
                    v.dry_run = dry_run;
                    let body = serde_json::from_str(&data).context("--data is not valid JSON")?;
                    v.post(&path, &body)?
                }
            };
            print_json(&res)
        }
    }
}

// ---------------------------------------------------------------- profiles

/// Profile names, for shell completion.
fn profile_names() -> Vec<CompletionCandidate> {
    Store::open()
        .and_then(|s| s.list())
        .unwrap_or_default()
        .into_iter()
        .map(|p| {
            let help = p.display_name.unwrap_or_default();
            CompletionCandidate::new(p.name).help(Some(help.into()))
        })
        .collect()
}

fn prompt_secret(label: &str) -> Result<String> {
    let v = rpassword::prompt_password(format!("{label}: "))?;
    let v = v.trim().trim_matches('"').to_string();
    if v.is_empty() {
        bail!("{label} is required");
    }
    Ok(v)
}

fn profile_cmd(store: &Store, pick: Option<&str>, json: bool, c: ProfileCmd) -> Result<()> {
    match c {
        ProfileCmd::Add {
            name,
            browser,
            browser_profile,
            li_at,
            jsessionid,
            from_curl,
            no_verify,
        } => {
            store::validate_name(&name)?;
            let mut source = None;
            let imported = if let Some(b) = browser {
                let found = browsers::choose(b, browser_profile.as_deref())?;
                eprintln!(
                    "Reading the LinkedIn session from {} profile \"{}\". If macOS asks for the \"{}\" key,\n\
                     enter your login password and choose Always Allow, so lugh can refresh it later.",
                    b.name(),
                    found.label,
                    b.keychain().0
                );
                let src = browsers::Source {
                    browser: b,
                    profile_dir: found.dir,
                };
                let s = browsers::read(&src)?;
                source = Some(src);
                Some(s)
            } else if from_curl {
                use std::io::{IsTerminal, Read};
                if std::io::stdin().is_terminal() {
                    eprintln!(
                        "In a signed-in linkedin.com tab open DevTools → Network, reload, right-click any\n\
                         request to www.linkedin.com → Copy → Copy as cURL (bash). Paste it here, then\n\
                         press Enter and Ctrl-D."
                    );
                }
                let mut buf = String::new();
                std::io::stdin().read_to_string(&mut buf)?;
                Some(browser::parse(&buf)?)
            } else {
                None
            };
            if imported.is_none() && (li_at.is_none() || jsessionid.is_none()) {
                eprintln!(
                    "Sign in to linkedin.com in your browser as this account, open DevTools →\n\
                     Application (Storage) → Cookies → https://www.linkedin.com and copy the\n\
                     values of `li_at` and `JSESSIONID`. Input is hidden.\n\
                     Use a private window per account so each profile keeps its own session.\n\
                     LinkedIn often rejects this pair on its own; `--from-curl` is more reliable."
                );
            }
            let (li_at, jsessionid, cookie, user_agent) = match imported {
                Some(s) => (s.li_at, s.jsessionid, Some(s.cookie), s.user_agent),
                None => (
                    match li_at {
                        Some(v) => v.trim().to_string(),
                        None => prompt_secret("li_at")?,
                    },
                    match jsessionid {
                        Some(v) => v.trim().trim_matches('"').to_string(),
                        None => prompt_secret("JSESSIONID")?,
                    },
                    None,
                    None,
                ),
            };
            let mut p = Profile {
                li_at,
                jsessionid,
                location: store.get(&name).ok().and_then(|old| old.location),
                cookie,
                user_agent,
                source,
                ..Profile::new(&name)
            };
            if !no_verify {
                let id = me::whoami(&Voyager::new(p.clone()))?;
                p.display_name = Some(id.name);
                p.public_id = Some(id.public_id);
                p.member_id = Some(id.member_id);
            }
            store.save(&p)?;
            match &p.display_name {
                Some(n) => println!("Signed in '{name}' as {n}."),
                None => println!("Saved '{name}' (not verified)."),
            }
            if let Some(src) = &p.source {
                println!(
                    "When LinkedIn ends this session, lugh reads {} again by itself.",
                    src.browser.name()
                );
            }
            if store.default_name()?.as_deref() == Some(name.as_str()) {
                println!("'{name}' is the default profile.");
            }
            Ok(())
        }
        ProfileCmd::List => {
            let def = store.default_name()?;
            let list = store.list()?;
            if json {
                let rows: Vec<_> = list
                    .iter()
                    .map(|p| {
                        serde_json::json!({
                            "name": p.name, "default": def.as_deref() == Some(&p.name),
                            "display_name": p.display_name, "public_id": p.public_id,
                        })
                    })
                    .collect();
                return print_json(&rows);
            }
            if list.is_empty() {
                println!("No profiles. Add one with `lugh profile add <name>`.");
            }
            for p in list {
                let mark = if def.as_deref() == Some(&p.name) {
                    "*"
                } else {
                    " "
                };
                println!(
                    "{mark} {:<16} {}{}",
                    p.name,
                    p.display_name.as_deref().unwrap_or("(unverified)"),
                    p.public_id
                        .as_deref()
                        .map(|id| format!("  linkedin.com/in/{id}"))
                        .unwrap_or_default()
                );
            }
            Ok(())
        }
        ProfileCmd::Use { name } => {
            store.set_default(&name)?;
            println!("Default profile is now '{name}'.");
            Ok(())
        }
        ProfileCmd::Remove { name } => {
            store.remove(&name)?;
            println!("Removed '{name}'.");
            Ok(())
        }
        ProfileCmd::Location { location, clear } => {
            let mut p = store.resolve(pick)?;
            if clear || location.is_some() {
                p.location = location
                    .map(|l| l.trim().to_string())
                    .filter(|l| !l.is_empty());
                store.save(&p)?;
            }
            match &p.location {
                Some(l) => println!("Default job location for '{}': {l}", p.name),
                None => println!("No default job location for '{}'.", p.name),
            }
            Ok(())
        }
        ProfileCmd::Status { all } => {
            let profiles = if all {
                store.list()?
            } else {
                vec![store.resolve(pick)?]
            };
            let mut rows = Vec::new();
            for p in profiles {
                let name = p.name.clone();
                let source = p.source.clone();
                let r = me::whoami(&Voyager::saved(p, store));
                if !json {
                    match &r {
                        Ok(id) => println!(
                            "{name:<16} ok   {}{}",
                            id.name,
                            source
                                .as_ref()
                                .map(|s| format!(
                                    "  (refreshes from {}: {})",
                                    s.browser.name(),
                                    s.profile_dir
                                ))
                                .unwrap_or_default()
                        ),
                        Err(e) => println!("{name:<16} FAIL {e:#}"),
                    }
                }
                rows.push(serde_json::json!({
                    "name": name, "ok": r.is_ok(),
                    "error": r.as_ref().err().map(|e| format!("{e:#}")),
                }));
            }
            if json {
                print_json(&rows)?;
            }
            Ok(())
        }
    }
}

// ---------------------------------------------------------------- jobs

fn parse_posted(s: &str) -> Result<u64> {
    Ok(match s.to_ascii_lowercase().as_str() {
        "24h" | "day" | "1d" => 86_400,
        "week" | "7d" | "1w" => 604_800,
        "month" | "30d" | "1m" => 2_592_000,
        other => other
            .trim_end_matches('s')
            .parse()
            .with_context(|| format!("--posted '{s}': use 24h, week, month or seconds"))?,
    })
}

fn search_query(a: &SearchArgs) -> Result<jobs::SearchQuery> {
    let mut workplace = Vec::new();
    if a.onsite {
        workplace.push(1);
    }
    if a.remote {
        workplace.push(2);
    }
    if a.hybrid {
        workplace.push(3);
    }
    Ok(jobs::SearchQuery {
        keywords: (!a.keywords.is_empty()).then(|| a.keywords.join(" ")),
        location: a.location.clone(),
        posted_within: a.posted.as_deref().map(parse_posted).transpose()?,
        workplace,
        experience: a.level.iter().map(|l| *l as u8 + 1).collect(),
        job_type: a
            .job_type
            .iter()
            .map(|t| match t {
                JobType::FullTime => 'F',
                JobType::PartTime => 'P',
                JobType::Contract => 'C',
                JobType::Temporary => 'T',
                JobType::Internship => 'I',
                JobType::Volunteer => 'V',
                JobType::Other => 'O',
            })
            .collect(),
        easy_apply: a.easy_apply,
        sort_recent: a.recent,
        distance_miles: a.distance,
        geo_id: None,
    })
}

fn jobs_cmd(
    store: &Store,
    pick: Option<&str>,
    client: &jobs::Jobs,
    json: bool,
    c: JobsCmd,
) -> Result<()> {
    match c {
        JobsCmd::Search(a) => {
            let cards = run_search(store, pick, client, json, &a)?;
            let book = open_book(store, pick)?;
            book.set_last_list(&cards)?;
            if json {
                return print_json(&with_status(&cards, &book));
            }
            if cards.is_empty() {
                println!("No jobs found.");
                return Ok(());
            }
            print_cards(&cards, &book, 0);
            println!(
                "\nDetails: lugh jobs show <number>   Apply: lugh jobs apply <number>   \
                 Track: lugh jobs mark <number> applied"
            );
            Ok(())
        }
        JobsCmd::Show { job } => {
            let book = open_book(store, pick)?;
            let (id, _) = resolve_job(&book, &job)?;
            let d = client.detail(&id)?;
            let external = d.apply_url.clone();
            if json {
                let mut v = serde_json::to_value(&d)?;
                v["apply_url"] =
                    serde_json::json!(external.clone().unwrap_or_else(|| d.url.clone()));
                return print_json(&v);
            }
            println!("{}\n{} · {}", d.title, d.company, d.location);
            let meta: Vec<&str> = [d.posted.as_deref(), d.applicants.as_deref()]
                .into_iter()
                .flatten()
                .collect();
            if !meta.is_empty() {
                println!("{}", meta.join(" · "));
            }
            for (k, v) in &d.criteria {
                println!("{k}: {v}");
            }
            if let Some(t) = book.jobs.get(&d.id) {
                println!(
                    "You marked it: {} ({}){}",
                    t.status.as_str(),
                    fmt_ms(t.updated as i64 * 1000),
                    t.note
                        .as_deref()
                        .map(|n| format!(" — {n}"))
                        .unwrap_or_default()
                );
            }
            println!("\n{}\n", d.description);
            print_apply(&d, external.as_deref());
            Ok(())
        }
        JobsCmd::Apply { job, no_open } => {
            let book = open_book(store, pick)?;
            let (id, _) = resolve_job(&book, &job)?;
            let external = client.apply_url(&id);
            let link = external.unwrap_or_else(|| jobs::view_url(&id));
            if json {
                return print_json(&serde_json::json!({ "id": id, "apply_url": link }));
            }
            println!("{link}");
            if !no_open {
                util::open_in_browser(&link)?;
            }
            if book.status(&id).is_none() && std::io::IsTerminal::is_terminal(&std::io::stderr()) {
                eprintln!("Once you've applied: lugh jobs mark {id} applied");
            }
            Ok(())
        }
        JobsCmd::Mark { job, status, note } => {
            let mut book = open_book(store, pick)?;
            let (id, mut card) = resolve_job(&book, &job)?;
            if card.is_none() && !book.jobs.contains_key(&id) {
                // Fetch the title and company once, so the list is readable.
                card = client.detail(&id).ok().map(|d| jobs::JobCard {
                    id: d.id,
                    title: d.title,
                    company: d.company,
                    location: d.location,
                    posted: d.posted,
                    salary: None,
                    url: d.url,
                });
            }
            let t = book.mark(&id, status, card.as_ref(), note).clone();
            book.save_jobs()?;
            if json {
                return print_json(&t);
            }
            let what = if t.title.is_empty() {
                id.clone()
            } else {
                format!("{} — {}", t.title, t.company)
            };
            println!("Marked {}: {what}", status.as_str());
            Ok(())
        }
        JobsCmd::Unmark { job } => {
            let mut book = open_book(store, pick)?;
            let (id, _) = resolve_job(&book, &job)?;
            match book.jobs.remove(&id) {
                Some(t) => {
                    book.save_jobs()?;
                    println!(
                        "No longer tracking {}",
                        if t.title.is_empty() { id } else { t.title }
                    );
                }
                None => println!("{id} was not tracked."),
            }
            Ok(())
        }
        JobsCmd::Tracked { status } => {
            let book = open_book(store, pick)?;
            let mut list: Vec<&tracker::Tracked> = book
                .jobs
                .values()
                .filter(|t| status.is_none_or(|s| t.status == s))
                .collect();
            list.sort_by(|a, b| b.updated.cmp(&a.updated));
            let cards: Vec<jobs::JobCard> = list
                .iter()
                .map(|t| jobs::JobCard {
                    id: t.id.clone(),
                    title: t.title.clone(),
                    company: t.company.clone(),
                    location: String::new(),
                    posted: None,
                    salary: None,
                    url: t.url.clone(),
                })
                .collect();
            book.set_last_list(&cards)?;
            if json {
                return print_json(&list);
            }
            if list.is_empty() {
                println!("Nothing tracked yet. Mark a job with `lugh jobs mark <number> applied`.");
            }
            for (i, t) in list.iter().enumerate() {
                let title = if t.title.is_empty() {
                    t.id.as_str()
                } else {
                    t.title.as_str()
                };
                let company = if t.company.is_empty() {
                    String::new()
                } else {
                    format!(" — {}", t.company)
                };
                println!("{:>2}. [{}] {title}{company}", i + 1, t.status.as_str());
                println!(
                    "    id {} · {}{}",
                    t.id,
                    fmt_ms(t.updated as i64 * 1000),
                    t.note
                        .as_deref()
                        .map(|n| format!(" · {n}"))
                        .unwrap_or_default()
                );
                println!("    {}", t.url);
            }
            Ok(())
        }
        JobsCmd::Watch { cmd } => watch_cmd(
            store,
            pick,
            client,
            json,
            cmd.unwrap_or(WatchCmd::Run { names: vec![] }),
        ),
    }
}

/// Run a job search, printing warnings and progress to stderr.
fn run_search(
    store: &Store,
    pick: Option<&str>,
    client: &jobs::Jobs,
    json: bool,
    a: &SearchArgs,
) -> Result<Vec<jobs::JobCard>> {
    let mut q = search_query(a)?;
    if q.location.is_none() {
        if let Some(l) = store.resolve(pick).ok().and_then(|p| p.location) {
            eprintln!("Searching in {l} (profile default; change with -l)");
            q.location = Some(l);
        }
    }
    if q.location.is_none() {
        if let Some((loc, rest)) = q.keywords.as_deref().and_then(places::split_trailing_place) {
            let place = q.keywords.as_deref().unwrap_or("")[rest.len()..]
                .trim()
                .to_string();
            eprintln!(
                "hint: without -l, \"{place}\" only matches posting text, so results can be anywhere.\n      \
                 Try: lugh jobs search {rest} -l \"{loc}\""
            );
        }
    }
    if let Some(place) = q.location.clone() {
        let unresolved = |why: String| {
            eprintln!("warning: {why}");
            // Signed-in search would quietly use the member's own location instead.
            client.use_guest(&format!(
                "searching signed out so the location \"{place}\" still applies"
            ));
        };
        match client.resolve_geo(&place) {
            Ok(Some(g)) => {
                if !json && jobs::norm_words(&g.name) != jobs::norm_words(&place) {
                    eprintln!("Location: {} (geo id {})", g.name, g.id);
                }
                q.geo_id = Some(g.id);
            }
            Ok(None) => unresolved(format!(
                "LinkedIn has no place matching \"{place}\"; check the spelling or pass a geo id with -l"
            )),
            Err(e) => unresolved(format!("could not look up \"{place}\": {e:#}")),
        }
    }
    if let Some(c) = &a.company {
        // Name the company in the query too, then filter on the company field.
        q.keywords = Some(match q.keywords.take() {
            Some(k) if jobs::norm_words(&k).contains(&jobs::norm_words(c)) => k,
            Some(k) => format!("{k} {c}"),
            None => c.clone(),
        });
    }
    let filtering_desc = !a.desc_has.is_empty() || !a.desc_not.is_empty();
    let max_scan = if filtering_desc || a.company.is_some() {
        (a.limit * 4).clamp(50, 200)
    } else {
        usize::MAX
    };
    let company = a.company.clone();
    // LinkedIn's signed-in search doesn't reliably apply the date sort, so for
    // --recent fetch a wider batch and sort it here before cutting to -n.
    let want = if filtering_desc {
        max_scan
    } else if a.recent {
        a.limit.max(50)
    } else {
        a.limit
    };
    let outcome = client.search(&q, want, max_scan, |c| {
        company
            .as_deref()
            .is_none_or(|w| jobs::company_matches(&c.company, w))
    })?;
    let mut stopped = outcome.stopped;
    let mut found = outcome.cards;
    if a.recent {
        // Newest first; undated last. Dates are ISO, so they sort as text.
        found.sort_by(|x, y| {
            y.posted
                .is_some()
                .cmp(&x.posted.is_some())
                .then(y.posted.cmp(&x.posted))
        });
    }
    let show_progress = !json && std::io::IsTerminal::is_terminal(&std::io::stderr());
    let cards = if filtering_desc {
        // Descriptions are only on the detail page.
        let mut kept = Vec::new();
        for (i, card) in found.into_iter().enumerate() {
            if kept.len() >= a.limit {
                break;
            }
            if show_progress {
                eprint!("\rchecking descriptions… {}", i + 1);
            }
            if i > 0 {
                std::thread::sleep(std::time::Duration::from_millis(600));
            }
            match client.detail(&card.id) {
                Ok(d) => {
                    if jobs::contains_all(&d.description, &a.desc_has)
                        && !jobs::contains_any(&d.description, &a.desc_not)
                    {
                        kept.push(card);
                    }
                }
                Err(e) if format!("{e:#}").contains("rate-limit") => {
                    stopped = Some(format!("{e:#}"));
                    break;
                }
                Err(e) => client::debug(&format!("skipping {}: {e:#}", card.id)),
            }
        }
        if show_progress {
            eprint!("\r\x1b[2K");
        }
        kept
    } else {
        found.truncate(a.limit);
        found
    };
    if let Some(why) = &stopped {
        eprintln!(
            "warning: stopped early with {} of {} jobs: {why}\n         Showing what was found; try again in a minute for more.",
            cards.len(),
            a.limit
        );
    }
    if cards.is_empty() && stopped.is_none() {
        if let Some(c) = &a.company {
            eprintln!(
                "No jobs at a company matching \"{c}\" in the first {} results.",
                outcome.scanned
            );
        }
    }
    Ok(cards)
}

/// `search` arguments as saved by `lugh jobs watch add`.
#[derive(Parser)]
#[command(name = "lugh jobs search", no_binary_name = true)]
struct SavedSearch {
    #[command(flatten)]
    search: SearchArgs,
}

fn parse_saved(args: &[String]) -> Result<SearchArgs> {
    SavedSearch::try_parse_from(args)
        .map(|s| s.search)
        .map_err(|e| {
            let msg = e.render().to_string();
            anyhow::anyhow!("{}", msg.trim().trim_start_matches("error: "))
        })
}

fn open_book(store: &Store, pick: Option<&str>) -> Result<tracker::Book> {
    // Per profile; signed-out use shares one book.
    let name = store
        .resolve(pick)
        .map(|p| p.name)
        .unwrap_or_else(|_| ".guest".to_string());
    tracker::Book::open(store.data_dir(&name)?)
}

/// Watch names, for shell completion.
fn watch_names() -> Vec<CompletionCandidate> {
    let pick = std::env::var("LUGH_PROFILE").ok();
    Store::open()
        .and_then(|s| open_book(&s, pick.as_deref()))
        .map(|b| {
            b.watches
                .into_keys()
                .map(CompletionCandidate::new)
                .collect()
        })
        .unwrap_or_default()
}

fn with_status(cards: &[jobs::JobCard], book: &tracker::Book) -> Vec<serde_json::Value> {
    cards
        .iter()
        .map(|c| {
            let mut v = serde_json::to_value(c).unwrap_or_default();
            v["status"] = serde_json::json!(book.status(&c.id).map(|s| s.as_str()));
            v
        })
        .collect()
}

fn print_cards(cards: &[jobs::JobCard], book: &tracker::Book, offset: usize) {
    for (i, c) in cards.iter().enumerate() {
        let tag = book
            .status(&c.id)
            .map(|s| format!("  [{}]", s.as_str()))
            .unwrap_or_default();
        println!("{:>2}. {} — {}{tag}", offset + i + 1, c.title, c.company);
        let meta: Vec<&str> = [
            Some(c.location.as_str()),
            c.posted.as_deref(),
            c.salary.as_deref(),
        ]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .collect();
        if !meta.is_empty() {
            println!("    {}", meta.join(" · "));
        }
        println!("    {}", c.url);
    }
}

/// A job argument: a number from the last list, a job id, URN or URL.
fn resolve_job(book: &tracker::Book, input: &str) -> Result<(String, Option<jobs::JobCard>)> {
    let last = book.last_list();
    if let Some(n) = tracker::list_position(input) {
        if last.is_empty() {
            bail!(
                "'{input}' looks like a list number, but there is no list to pick from; \
                 run `lugh jobs search` or `lugh jobs tracked` first, or use the job id"
            );
        }
        let card = last.get(n - 1).cloned().with_context(|| {
            format!(
                "the last list has {} jobs, so there is no number {n}",
                last.len()
            )
        })?;
        return Ok((card.id.clone(), Some(card)));
    }
    let id = jobs::parse_job_id(input)?;
    let card = last.into_iter().find(|c| c.id == id);
    Ok((id, card))
}

fn watch_cmd(
    store: &Store,
    pick: Option<&str>,
    client: &jobs::Jobs,
    json: bool,
    c: WatchCmd,
) -> Result<()> {
    let mut book = open_book(store, pick)?;
    match c {
        WatchCmd::Add { name, search } => {
            tracker::validate_watch_name(&name)?;
            let a = parse_saved(&search)?;
            let replaced = book.watches.contains_key(&name);
            book.watches.insert(
                name.clone(),
                tracker::Watch {
                    args: search,
                    ..Default::default()
                },
            );
            book.save_watches()?;
            println!(
                "{} watch '{name}'. Run `lugh jobs watch` to see its jobs; after that, only new ones.",
                if replaced { "Replaced" } else { "Saved" }
            );
            if !a.recent && a.posted.is_none() {
                println!("Tip: add --recent or --posted week so new postings show up first.");
            }
            Ok(())
        }
        WatchCmd::List => {
            if json {
                return print_json(&book.watches.iter().map(|(n, w)| {
                    serde_json::json!({ "name": n, "search": w.args, "seen": w.seen.len(), "last_run": w.last_run })
                }).collect::<Vec<_>>());
            }
            if book.watches.is_empty() {
                println!("No watches. Add one with `lugh jobs watch add <name> <search…>`.");
            }
            for (n, w) in &book.watches {
                let last = w
                    .last_run
                    .map(|t| format!("last run {}", fmt_ms(t as i64 * 1000)))
                    .unwrap_or_else(|| "not run yet".into());
                println!(
                    "{n:<20} {}   ({last}, {} seen)",
                    w.args
                        .iter()
                        .map(|x| if x.contains(' ') {
                            format!("\"{x}\"")
                        } else {
                            x.clone()
                        })
                        .collect::<Vec<_>>()
                        .join(" "),
                    w.seen.len()
                );
            }
            Ok(())
        }
        WatchCmd::Remove { name } => {
            if book.watches.remove(&name).is_none() {
                bail!("no watch named '{name}'");
            }
            book.save_watches()?;
            println!("Removed watch '{name}'.");
            Ok(())
        }
        WatchCmd::Run { names } => {
            let names: Vec<String> = if names.is_empty() {
                book.watches.keys().cloned().collect()
            } else {
                for n in &names {
                    if !book.watches.contains_key(n) {
                        bail!("no watch named '{n}'. See `lugh jobs watch list`");
                    }
                }
                names
            };
            if names.is_empty() {
                if json {
                    return print_json(&serde_json::json!({}));
                }
                println!("No watches yet. Add one: lugh jobs watch add sre-tokyo sre -l \"Tokyo, Japan\" --recent");
                return Ok(());
            }
            let mut shown: Vec<jobs::JobCard> = Vec::new();
            let mut out = serde_json::Map::new();
            for (i, name) in names.iter().enumerate() {
                if i > 0 {
                    std::thread::sleep(std::time::Duration::from_secs(2));
                }
                let args = book.watches[name].args.clone();
                let first = book.watches[name].last_run.is_none();
                let cards = parse_saved(&args)
                    .and_then(|a| run_search(store, pick, client, true, &a))
                    .with_context(|| format!("watch '{name}'"))?;
                let total = cards.len();
                let (new, hidden) = book.take_new(name, cards);
                book.save_watches()?;
                if json {
                    out.insert(name.clone(), serde_json::json!(with_status(&new, &book)));
                } else {
                    let hidden = match hidden {
                        0 => String::new(),
                        n => format!(", {n} you already marked left out"),
                    };
                    if first {
                        println!("== {name}: first run, {} jobs{hidden} ==", new.len());
                    } else {
                        println!("== {name}: {} new of {total}{hidden} ==", new.len());
                    }
                    print_cards(&new, &book, shown.len());
                    println!();
                }
                shown.extend(new);
            }
            if !shown.is_empty() {
                // Keep the previous list's numbers when nothing new was shown.
                book.set_last_list(&shown)?;
            }
            if json {
                return print_json(&out);
            }
            if !shown.is_empty() {
                println!("Details: lugh jobs show <number>   Track: lugh jobs mark <number> applied|ignored");
            }
            Ok(())
        }
    }
}

fn print_apply(d: &jobs::JobDetail, external: Option<&str>) {
    match (external, d.apply_kind.as_str()) {
        (Some(u), _) => {
            println!("Apply on the company site: {u}");
            println!("LinkedIn posting:          {}", d.url);
        }
        (None, "easy_apply") => println!("Easy Apply on LinkedIn: {}", d.url),
        (None, "offsite") => println!(
            "Apply (LinkedIn forwards you to the company site): {}\n\
             Tip: with a signed-in profile lugh prints the company link directly.",
            d.url
        ),
        _ => println!("Apply: {}", d.url),
    }
}

// ---------------------------------------------------------------- resume

fn resume_cmd(store: &Store, mut v: Voyager, json: bool, c: ResumeCmd) -> Result<()> {
    let dir = store.data_dir(&v.profile().name)?;
    match c {
        ResumeCmd::Upload {
            file,
            dry_run,
            upload_type,
        } => {
            v.dry_run = dry_run;
            let up = resume::upload(&v, &file, &upload_type)?;
            if dry_run {
                return Ok(());
            }
            if json {
                print_json(&up)?;
            } else {
                println!(
                    "Uploaded {} ({} KB) to '{}'{}.",
                    up.file,
                    up.size.div_ceil(1024),
                    v.profile().name,
                    up.media_urn
                        .as_deref()
                        .map(|u| format!(" as {u}"))
                        .unwrap_or_default()
                );
                println!("Check it at https://www.linkedin.com/jobs/application-settings/");
            }
            resume::append_log(&dir, up)
        }
        ResumeCmd::List => {
            let log = resume::load_log(&dir)?;
            if json {
                return print_json(&log);
            }
            if log.is_empty() {
                println!("No resumes uploaded with lugh for '{}'.", v.profile().name);
            }
            for u in log {
                println!(
                    "{}  {:>5} KB  {}",
                    fmt_ms(u.uploaded_at_ms),
                    u.size.div_ceil(1024),
                    u.file
                );
            }
            println!("All resumes: https://www.linkedin.com/jobs/application-settings/");
            Ok(())
        }
    }
}

// ---------------------------------------------------------------- me

fn my_public_id(v: &Voyager) -> Result<String> {
    match &v.profile().public_id {
        Some(id) => Ok(id.clone()),
        None => Ok(me::whoami(v)?.public_id),
    }
}

/// LinkedIn still uses the legacy `in` code for Indonesian (`in_ID`).
fn match_locale(wanted: &str, supported: &[String]) -> String {
    if supported.iter().any(|s| s == wanted) {
        return wanted.to_string();
    }
    let alt = match wanted.split_once('_') {
        Some(("id", c)) => format!("in_{c}"),
        Some(("in", c)) => format!("id_{c}"),
        Some(("he", c)) => format!("iw_{c}"),
        _ => return wanted.to_string(),
    };
    if supported.contains(&alt) {
        alt
    } else {
        wanted.to_string()
    }
}

fn me_cmd(mut v: Voyager, json: bool, c: MeCmd) -> Result<()> {
    match c {
        MeCmd::Whoami => {
            let id = me::whoami(&v)?;
            if json {
                return print_json(&id);
            }
            println!("{} ({})", id.name, v.profile().name);
            if let Some(o) = &id.occupation {
                println!("{o}");
            }
            println!("https://www.linkedin.com/in/{}/", id.public_id);
            Ok(())
        }
        MeCmd::Show { locale } => {
            let p = me::fetch_profile(&v, &my_public_id(&v)?)?;
            let only = locale
                .map(|l| util::normalize_locale(&l).context("locale looks like en_US or id_ID"))
                .transpose()?
                .map(|l| match_locale(&l, &p.supported_locales));
            if json {
                return print_json(&p);
            }
            let locales: Vec<String> = match &only {
                Some(l) => vec![l.clone()],
                None => {
                    let mut ls = p.supported_locales.clone();
                    for per in p.fields.values() {
                        for l in per.keys() {
                            if !ls.contains(l) {
                                ls.push(l.clone());
                            }
                        }
                    }
                    ls
                }
            };
            for l in locales {
                let primary = if p.primary_locale.as_deref() == Some(&l) {
                    " (primary)"
                } else {
                    ""
                };
                println!("[{l}]{primary}");
                let get = |f: &str| {
                    p.fields
                        .get(f)
                        .and_then(|m| m.get(&l))
                        .cloned()
                        .unwrap_or_default()
                };
                println!("  Name:     {} {}", get("firstName"), get("lastName"));
                println!("  Headline: {}", get("headline"));
                let summary = get("summary");
                if !summary.is_empty() {
                    println!("  About:\n    {}", summary.replace('\n', "\n    "));
                }
                println!();
            }
            Ok(())
        }
        MeCmd::Positions(PosCmd::List { locale }) => {
            let member = match &v.profile().member_id {
                Some(m) => m.clone(),
                None => me::whoami(&v)?.member_id,
            };
            let positions = me::fetch_positions(&v, &member)?;
            if json {
                return print_json(&positions);
            }
            let only = locale
                .map(|l| util::normalize_locale(&l).context("locale looks like en_US or ja_JP"))
                .transpose()?;
            if positions.is_empty() {
                println!("No positions on this profile.");
            }
            for p in &positions {
                let range = format!(
                    "{} – {}",
                    p.start.as_deref().unwrap_or("?"),
                    p.end.as_deref().unwrap_or("present")
                );
                let mut locales: Vec<&String> = p
                    .title
                    .keys()
                    .chain(p.description.keys())
                    .chain(p.location.keys())
                    .collect();
                locales.sort();
                locales.dedup();
                if let Some(l) = &only {
                    locales.retain(|x| *x == l);
                }
                println!("{}  {} · {range}", p.id, p.company);
                if let Some(t) = &p.employment_type {
                    println!("  {t}");
                }
                for l in locales {
                    let get = |m: &std::collections::BTreeMap<String, String>| {
                        m.get(l).cloned().unwrap_or_default()
                    };
                    println!("  [{l}] {}", get(&p.title));
                    let loc = get(&p.location);
                    if !loc.is_empty() {
                        println!("    Location: {loc}");
                    }
                    let d = get(&p.description);
                    if !d.is_empty() {
                        println!("    {}", d.trim().replace('\n', "\n    "));
                    }
                }
                println!();
            }
            Ok(())
        }
        MeCmd::Positions(PosCmd::Update {
            id,
            locale,
            title,
            description,
            description_file,
            location,
            start,
            end,
            force,
            dry_run,
        }) => {
            let member = match &v.profile().member_id {
                Some(m) => m.clone(),
                None => me::whoami(&v)?.member_id,
            };
            let description = match description_file {
                Some(f) => Some(
                    std::fs::read_to_string(&f)
                        .with_context(|| format!("reading {}", f.display()))?,
                ),
                None => description,
            };
            let profile = me::fetch_profile(&v, &my_public_id(&v)?)?;
            let wanted = match &locale {
                Some(l) => util::normalize_locale(l)
                    .with_context(|| format!("'{l}' is not a locale like en_US or ja_JP"))?,
                None => profile
                    .primary_locale
                    .clone()
                    .unwrap_or_else(|| "en_US".into()),
            };
            let loc = match_locale(&wanted, &profile.supported_locales);
            if (title.is_some() || description.is_some())
                && !profile.supported_locales.contains(&loc)
                && !force
            {
                bail!(
                    "your profile has no {loc} version (it has: {}). Create it first with \
                     `lugh me update --locale {loc} --add-language --headline \"…\"`, or pass --force to try anyway",
                    profile.supported_locales.join(", ")
                );
            }
            let geo_urn = match &location {
                Some(place) => {
                    let lookup = jobs::Jobs::new(Some(Voyager::new(v.profile().clone())), None);
                    let g = lookup
                        .resolve_geo(place)?
                        .with_context(|| format!("LinkedIn has no place matching \"{place}\""))?;
                    if jobs::norm_words(&g.name) != jobs::norm_words(place) {
                        eprintln!("Location: {} (geo id {})", g.name, g.id);
                    }
                    Some(format!("urn:li:fsd_geo:{}", g.id))
                }
                None => None,
            };
            let edit = me::PositionEdit {
                locale: loc.clone(),
                title: title.map(|t| t.trim().to_string()),
                description: description.map(|d| d.trim().to_string()),
                geo_urn,
                start: start.as_deref().map(me::parse_month).transpose()?,
                end: match end.as_deref().map(str::trim) {
                    None => None,
                    Some(e) if e.eq_ignore_ascii_case("present") => Some(None),
                    Some(e) => Some(Some(me::parse_month(e)?)),
                },
            };
            let raw = me::fetch_position_raw(&v, &member, &id)?;
            let patch = me::build_position_patch(&raw, &edit)?;
            let urn = raw["entityUrn"].as_str().unwrap_or_default().to_string();
            v.dry_run = dry_run;
            me::update_position(&v, &urn, profile.version_tag.as_deref(), &patch)?;
            if !dry_run {
                let fields: Vec<&str> = patch["patch"]["$set"]
                    .as_object()
                    .map(|m| m.keys().map(String::as_str).collect())
                    .unwrap_or_default();
                println!("Updated position {id} ({}) for {loc}.", fields.join(", "));
            }
            Ok(())
        }
        MeCmd::Locales => {
            let p = me::fetch_profile(&v, &my_public_id(&v)?)?;
            if json {
                return print_json(&serde_json::json!({
                    "primary": p.primary_locale, "supported": p.supported_locales }));
            }
            for l in &p.supported_locales {
                let mark = if p.primary_locale.as_deref() == Some(l) {
                    " (primary)"
                } else {
                    ""
                };
                println!("{l}{mark}");
            }
            Ok(())
        }
        MeCmd::Update {
            locale,
            first_name,
            last_name,
            headline,
            summary,
            summary_file,
            add_language,
            dry_run,
        } => {
            let wanted = util::normalize_locale(&locale)
                .with_context(|| format!("'{locale}' is not a locale like en_US or id_ID"))?;
            let summary = match summary_file {
                Some(f) => Some(
                    std::fs::read_to_string(&f)
                        .with_context(|| format!("reading {}", f.display()))?,
                ),
                None => summary,
            };
            let mut changes: Vec<(&str, String)> = Vec::new();
            for (field, val) in [
                ("firstName", first_name),
                ("lastName", last_name),
                ("headline", headline),
                ("summary", summary),
            ] {
                if let Some(val) = val {
                    changes.push((field, val.trim().to_string()));
                }
            }
            if changes.is_empty() {
                bail!("nothing to change: pass --first-name, --last-name, --headline, --summary or --summary-file");
            }
            if let Some((_, h)) = changes.iter().find(|(f, _)| *f == "headline") {
                if h.chars().count() > 220 {
                    bail!(
                        "headline is {} characters; LinkedIn allows 220",
                        h.chars().count()
                    );
                }
            }
            if let Some((_, s)) = changes.iter().find(|(f, _)| *f == "summary") {
                if s.chars().count() > 2600 {
                    bail!(
                        "summary is {} characters; LinkedIn allows 2600",
                        s.chars().count()
                    );
                }
            }
            let p = me::fetch_profile(&v, &my_public_id(&v)?)?;
            let mut loc = match_locale(&wanted, &p.supported_locales);
            let is_new = !p.supported_locales.contains(&loc);
            if is_new && !add_language {
                bail!(
                    "your profile has no {loc} version (it has: {}). Create it with \
                     `lugh me update --locale {loc} --add-language --headline \"…\"`",
                    p.supported_locales.join(", ")
                );
            }
            if is_new {
                loc = me::linkedin_locale(&loc);
            }
            let mut patch = me::build_patch(&p, &loc, &changes);
            if is_new {
                me::add_language(&mut patch, &p, &loc)?;
            }
            v.dry_run = dry_run;
            me::update(&v, &p, &patch)?;
            if !dry_run {
                let names: Vec<&str> = changes.iter().map(|(f, _)| *f).collect();
                if is_new {
                    println!(
                        "Added the {loc} version of your profile ({}).",
                        names.join(", ")
                    );
                } else {
                    println!("Updated {} for {loc}.", names.join(", "));
                }
            }
            Ok(())
        }
    }
}

// ---------------------------------------------------------------- posts

fn post_cmd(mut v: Voyager, json: bool, c: PostCmd) -> Result<()> {
    match c {
        PostCmd::Comment {
            post,
            text,
            dry_run,
        } => {
            let urn = posts::parse_post_urn(&post)?;
            v.dry_run = dry_run;
            posts::comment(&v, &urn, &text)?;
            if !dry_run {
                println!("Commented on {urn} as {}.", who(&v));
            }
            Ok(())
        }
        PostCmd::Comments { post, limit } => {
            let urn = posts::parse_post_urn(&post)?;
            let list = posts::comments(&v, &urn, limit)?;
            if json {
                return print_json(&list);
            }
            if list.is_empty() {
                println!("No comments.");
            }
            for c in list {
                let at = c.at.map(fmt_ms).unwrap_or_default();
                println!("{}  {at}\n  {}\n", c.author, c.text.replace('\n', "\n  "));
            }
            Ok(())
        }
        PostCmd::React {
            post,
            reaction,
            dry_run,
        } => {
            let urn = posts::parse_post_urn(&post)?;
            let r = reaction.to_ascii_uppercase();
            if !posts::REACTIONS.contains(&r.as_str()) {
                bail!("reaction must be one of {}", posts::REACTIONS.join(", "));
            }
            v.dry_run = dry_run;
            posts::react(&v, &urn, &r)?;
            if !dry_run {
                println!("Reacted {r} to {urn} as {}.", who(&v));
            }
            Ok(())
        }
    }
}

fn who(v: &Voyager) -> String {
    let p = v.profile();
    match &p.display_name {
        Some(n) => format!("{n} ({})", p.name),
        None => p.name.clone(),
    }
}

// ---------------------------------------------------------------- invitations

fn inv_cmd(mut v: Voyager, json: bool, c: InvCmd) -> Result<()> {
    match c {
        InvCmd::List { limit } => {
            let invs = invitations::list(&v, limit)?;
            if json {
                return print_json(&invs);
            }
            if invs.is_empty() {
                println!("No pending invitations.");
            }
            for i in &invs {
                let at = i.sent_at.map(fmt_ms).unwrap_or_default();
                println!("{}  {at}", i.from_name);
                if let Some(h) = &i.from_headline {
                    println!("  {h}");
                }
                if let Some(id) = &i.from_public_id {
                    println!("  https://www.linkedin.com/in/{id}/");
                }
                if let Some(m) = &i.message {
                    println!("  Note: \"{}\"", m.replace('\n', "\n        "));
                }
                println!("  id: {}\n", i.id);
            }
            if !invs.is_empty() {
                println!("Accept: lugh invitations accept <id or name>   Ignore: lugh invitations ignore <id or name>");
            }
            Ok(())
        }
        c @ (InvCmd::Accept { .. } | InvCmd::Ignore { .. }) => {
            let accept = matches!(c, InvCmd::Accept { .. });
            let (InvCmd::Accept {
                who: target,
                dry_run,
            }
            | InvCmd::Ignore {
                who: target,
                dry_run,
            }) = c
            else {
                unreachable!()
            };
            let invs = invitations::list(&v, 100)?;
            let inv = invitations::pick(&invs, &target)?;
            v.dry_run = dry_run;
            invitations::respond(
                &v,
                inv,
                if accept {
                    invitations::Action::Accept
                } else {
                    invitations::Action::Ignore
                },
            )?;
            if dry_run {
                return Ok(());
            }
            if accept {
                println!("Accepted {}'s invitation as {}.", inv.from_name, who(&v));
                // A note with the invitation becomes a conversation; reply there.
                let existing = if inv.message.is_some() {
                    messages::list(&v).ok().and_then(|cs| {
                        cs.into_iter().find(|c| {
                            c.participants.len() == 1 && c.participants[0] == inv.from_name
                        })
                    })
                } else {
                    None
                };
                match (existing, &inv.from_public_id) {
                    (Some(c), _) => println!("Reply: lugh messages send {} -t \"…\"", c.id),
                    (None, Some(id)) => println!("Message: lugh messages send --to {id} -t \"…\""),
                    (None, None) => {}
                }
            } else {
                println!("Ignored {}'s invitation.", inv.from_name);
            }
            Ok(())
        }
    }
}

// ---------------------------------------------------------------- messages

fn print_conversations(convs: &[messages::Conversation]) {
    for c in convs {
        let unread = if c.unread > 0 {
            format!(" [{} unread]", c.unread)
        } else {
            String::new()
        };
        let at = c.last_activity.map(fmt_ms).unwrap_or_default();
        let who = if c.participants.is_empty() {
            "(unknown)".to_string()
        } else {
            c.participants.join(", ")
        };
        let tag = if c.categories.iter().any(|x| x == "INMAIL") {
            " [InMail]"
        } else if c.group {
            " [group]"
        } else {
            ""
        };
        println!("{who}{tag}{unread}  {at}");
        if let Some(h) = &c.headline {
            let h: String = h.chars().take(100).collect();
            println!("  {h}");
        }
        if let Some(t) = &c.last_text {
            let t = html::squash(t);
            let short: String = t.chars().take(100).collect();
            let ell = if t.chars().count() > 100 { "…" } else { "" };
            match &c.last_from {
                Some(f) => println!("  {f}: {short}{ell}"),
                None => println!("  {short}{ell}"),
            }
        }
        println!("  id: {}", c.id);
    }
    if !convs.is_empty() {
        println!("\nRead: lugh messages show <id>   Reply: lugh messages send <id> -t \"…\"");
    }
}

fn msg_cmd(store: &Store, pick: Option<&str>, json: bool, c: MsgCmd) -> Result<()> {
    match c {
        MsgCmd::List {
            limit,
            unread,
            all_profiles,
            preview,
        } => {
            let profiles = if all_profiles {
                store.list()?
            } else {
                vec![store.resolve(pick)?]
            };
            if profiles.is_empty() {
                bail!("no profiles yet. Add one with `lugh profile add <name>`");
            }
            let mut out = serde_json::Map::new();
            let many = profiles.len() > 1;
            let mut failed = 0;
            for p in profiles {
                let name = p.name.clone();
                let v = Voyager::saved(p, store);
                let mut convs = match messages::list(&v) {
                    Ok(c) => c,
                    Err(e) if many => {
                        failed += 1;
                        eprintln!("{name}: {e:#}");
                        continue;
                    }
                    Err(e) => return Err(e),
                };
                if unread {
                    convs.retain(|c| c.unread > 0);
                }
                convs.truncate(limit);
                if preview {
                    for (i, c) in convs.iter_mut().enumerate() {
                        if i > 0 {
                            std::thread::sleep(std::time::Duration::from_millis(500));
                        }
                        match messages::last_message(&v, &c.id) {
                            Ok(Some(m)) => {
                                c.last_from = Some(m.from);
                                c.last_text = Some(m.text);
                            }
                            Ok(None) => {}
                            Err(e) => client::debug(&format!("preview {}: {e:#}", c.id)),
                        }
                    }
                }
                if json {
                    out.insert(name, serde_json::to_value(&convs)?);
                    continue;
                }
                if many {
                    println!("== {name} ==");
                }
                if convs.is_empty() {
                    println!(
                        "{}",
                        if unread {
                            "No unread messages."
                        } else {
                            "No conversations."
                        }
                    );
                }
                print_conversations(&convs);
                if many {
                    println!();
                }
            }
            if json {
                if many {
                    print_json(&out)?;
                } else if let Some((_, v)) = out.into_iter().next() {
                    print_json(&v)?;
                }
            }
            if failed > 0 {
                bail!("{failed} profile(s) could not be read");
            }
            Ok(())
        }
        MsgCmd::Show {
            conversation,
            limit,
        } => {
            let v = Voyager::saved(store.resolve(pick)?, store);
            let mut msgs = messages::thread(&v, &conversation)?;
            if msgs.len() > limit {
                msgs.drain(..msgs.len() - limit);
            }
            if json {
                return print_json(&msgs);
            }
            for m in msgs {
                println!("{}  {}", m.from, m.at.map(fmt_ms).unwrap_or_default());
                println!("  {}\n", m.text.replace('\n', "\n  "));
            }
            Ok(())
        }
        MsgCmd::Send {
            conversation,
            to,
            text,
            dry_run,
        } => {
            let mut v = Voyager::saved(store.resolve(pick)?, store);
            v.dry_run = dry_run;
            match (conversation, to) {
                (Some(c), _) => messages::send(&v, &c, &text)?,
                (None, Some(t)) => messages::send_to(&v, &t, &text)?,
                (None, None) => bail!("give a conversation id or --to <person>"),
            }
            if !dry_run {
                println!("Sent as {}.", who(&v));
            }
            Ok(())
        }
        MsgCmd::MarkRead { conversation } => {
            let v = Voyager::saved(store.resolve(pick)?, store);
            messages::mark_read(&v, &conversation)?;
            println!("Marked as read.");
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_is_well_formed() {
        Cli::command().debug_assert();
    }

    #[test]
    fn posted_ranges() {
        assert_eq!(parse_posted("24h").unwrap(), 86_400);
        assert_eq!(parse_posted("week").unwrap(), 604_800);
        assert_eq!(parse_posted("3600").unwrap(), 3600);
        assert!(parse_posted("soon").is_err());
    }

    #[test]
    fn indonesian_legacy_code() {
        let sup = vec!["en_US".to_string(), "in_ID".to_string()];
        assert_eq!(match_locale("id_ID", &sup), "in_ID");
        assert_eq!(match_locale("en_US", &sup), "en_US");
        assert_eq!(match_locale("ja_JP", &sup), "ja_JP");
    }

    #[test]
    fn levels_map_to_linkedin_codes() {
        let a = SearchArgs::parse_from_args(&[
            "x",
            "--level",
            "entry",
            "--level",
            "executive",
            "--type",
            "contract",
            "--remote",
        ]);
        let q = search_query(&a).unwrap();
        assert_eq!(q.experience, vec![2, 6]);
        assert_eq!(q.job_type, vec!['C']);
        assert_eq!(q.workplace, vec![2]);
    }

    impl SearchArgs {
        fn parse_from_args(args: &[&str]) -> Self {
            #[derive(Parser)]
            struct W {
                #[command(flatten)]
                a: SearchArgs,
            }
            W::parse_from(args).a
        }
    }
}
