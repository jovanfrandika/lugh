//! End-to-end tests: run the built `lugh` binary against a throwaway
//! `LUGH_HOME`. None of these touch the network: profiles are seeded with
//! fake cookies, and job lists are seeded instead of searched.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Self {
        Home(tempfile::tempdir().unwrap())
    }

    fn path(&self) -> &Path {
        self.0.path()
    }

    fn cmd(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_lugh"));
        c.env("LUGH_HOME", self.path())
            .env_remove("LUGH_PROFILE")
            .env_remove("COMPLETE");
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd().args(args).output().unwrap()
    }

    /// Run and expect success; returns stdout.
    fn ok(&self, args: &[&str]) -> String {
        let o = self.run(args);
        assert!(
            o.status.success(),
            "lugh {args:?} failed: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8(o.stdout).unwrap()
    }

    /// Run and expect failure; returns stderr.
    fn fails(&self, args: &[&str]) -> String {
        let o = self.run(args);
        assert!(
            !o.status.success(),
            "lugh {args:?} should have failed, printed: {}",
            String::from_utf8_lossy(&o.stdout)
        );
        String::from_utf8(o.stderr).unwrap()
    }

    fn json(&self, args: &[&str]) -> serde_json::Value {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        serde_json::from_str(&self.ok(&all)).unwrap()
    }

    /// A profile with fake cookies, as `lugh profile add` would save it.
    fn seed_profile(&self, name: &str) {
        let dir = self.path().join("profiles");
        fs::create_dir_all(&dir).unwrap();
        let p = serde_json::json!({
            "name": name,
            "li_at": "fake",
            "jsessionid": "ajax:1",
            "display_name": format!("Test {name}"),
        });
        fs::write(dir.join(format!("{name}.json")), p.to_string()).unwrap();
    }

    /// The signed-out "last list", as `lugh jobs search` would leave it.
    fn seed_last_list(&self) {
        let dir = self.path().join("data").join(".guest");
        fs::create_dir_all(&dir).unwrap();
        let cards: Vec<_> = [
            ("4100000001", "SRE", "Acme"),
            ("4100000002", "Go dev", "Initech"),
        ]
        .iter()
        .map(|(id, title, company)| {
            serde_json::json!({
                "id": id, "title": title, "company": company, "location": "Tokyo",
                "posted": "2026-12-20", "salary": null,
                "url": format!("https://www.linkedin.com/jobs/view/{id}/"),
            })
        })
        .collect();
        fs::write(
            dir.join("last.json"),
            serde_json::to_string(&cards).unwrap(),
        )
        .unwrap();
    }

    /// Ask the dynamic completer for candidates, the way the bash script does.
    fn complete(&self, words: &[&str]) -> Vec<String> {
        let o = self
            .cmd()
            .env("COMPLETE", "bash")
            .env("_CLAP_COMPLETE_INDEX", (words.len() - 1).to_string())
            .env("_CLAP_COMPLETE_COMP_TYPE", "9")
            .env("_CLAP_COMPLETE_SPACE", "true")
            .arg("--")
            .args(words)
            .output()
            .unwrap();
        assert!(o.status.success());
        String::from_utf8(o.stdout)
            .unwrap()
            .split(['\n', '\x0b'])
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    }
}

#[test]
fn version_matches_cargo() {
    let h = Home::new();
    assert_eq!(
        h.ok(&["--version"]).trim(),
        format!("lugh {}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn bad_usage_exits_2() {
    let h = Home::new();
    let o = h.run(&["no-such-command"]);
    assert_eq!(o.status.code(), Some(2));
}

#[test]
fn empty_home() {
    let h = Home::new();
    assert!(h.ok(&["profile", "list"]).contains("No profiles"));
    assert_eq!(h.json(&["profile", "list"]), serde_json::json!([]));
    assert!(h
        .fails(&["profile", "use", "nobody"])
        .contains("no profile named 'nobody'"));
    assert!(h.fails(&["profile", "location"]).contains("no profile yet"));
}

#[test]
fn profiles_default_location_and_remove() {
    let h = Home::new();
    h.seed_profile("work");
    h.seed_profile("home");

    let list = h.ok(&["profile", "list"]);
    assert!(list.contains("Test work") && list.contains("Test home"));

    h.ok(&["profile", "use", "home"]);
    assert!(h.ok(&["profile", "list"]).contains("* home"));
    let json = h.json(&["profile", "list"]);
    let default: Vec<_> = json
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["default"] == true)
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(default, ["home"]);

    h.ok(&["profile", "location", "Tokyo, Japan"]);
    assert!(h.ok(&["profile", "location"]).contains("Tokyo, Japan"));
    assert!(h
        .ok(&["-p", "work", "profile", "location"])
        .contains("No default job location"));

    assert_eq!(
        h.complete(&["lugh", "profile", "use", ""])[..2],
        ["home", "work"]
    );

    h.ok(&["profile", "remove", "work"]);
    let list = h.ok(&["profile", "list"]);
    assert!(!list.contains("work") && list.contains("home"));
    assert!(h
        .fails(&["-p", "work", "profile", "location"])
        .contains("work"));
}

#[test]
fn rejects_path_like_profile_names() {
    let h = Home::new();
    h.fails(&["profile", "use", "../etc"]);
    assert!(!h.path().join("etc.json").exists());
}

#[test]
fn watches() {
    let h = Home::new();
    // No watches yet is not an error.
    assert!(h.ok(&["jobs", "watch"]).contains("No watches yet"));
    assert_eq!(h.json(&["jobs", "watch"]), serde_json::json!({}));

    h.ok(&[
        "jobs",
        "watch",
        "add",
        "sre-tokyo",
        "sre",
        "-l",
        "Tokyo, Japan",
        "--recent",
    ]);
    h.ok(&["jobs", "watch", "add", "go-remote", "go"]);
    assert!(h
        .fails(&["jobs", "watch", "add", "bad name", "x"])
        .contains("watch names may use"));
    assert!(h
        .fails(&["jobs", "watch", "add", "x", "--bogus"])
        .contains("--bogus"));

    let list = h.json(&["jobs", "watch", "list"]);
    let sre = list
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["name"] == "sre-tokyo")
        .unwrap();
    assert_eq!(
        sre["search"],
        serde_json::json!(["sre", "-l", "Tokyo, Japan", "--recent"])
    );
    assert_eq!(sre["seen"], 0);
    // Arguments with spaces are quoted in the text listing.
    assert!(h
        .ok(&["jobs", "watch", "list"])
        .contains("\"Tokyo, Japan\""));

    assert_eq!(
        h.complete(&["lugh", "jobs", "watch", "remove", ""])[..2],
        ["go-remote", "sre-tokyo"]
    );

    h.ok(&["jobs", "watch", "remove", "sre-tokyo"]);
    assert!(h
        .fails(&["jobs", "watch", "remove", "sre-tokyo"])
        .contains("no watch named"));
    assert!(!h.ok(&["jobs", "watch", "list"]).contains("sre-tokyo"));
}

#[test]
fn tracking_applications() {
    let h = Home::new();
    assert!(h
        .fails(&["jobs", "mark", "2", "applied"])
        .contains("no list to pick from"));

    h.seed_last_list();
    assert!(h
        .fails(&["jobs", "mark", "9", "applied"])
        .contains("no number 9"));
    assert!(h
        .ok(&["jobs", "mark", "2", "applied", "--note", "via site"])
        .contains("Go dev"));
    // A job from the last list, by URL this time.
    h.ok(&[
        "jobs",
        "mark",
        "https://www.linkedin.com/jobs/view/4100000001/",
        "ignored",
    ]);

    let text = h.ok(&["jobs", "tracked", "--status", "applied"]);
    assert!(text.contains("[applied] Go dev"), "{text}");
    assert!(text.contains("id 4100000002") && text.contains("via site"));
    assert!(!text.contains("SRE"));

    let all = h.json(&["jobs", "tracked"]);
    assert_eq!(all.as_array().unwrap().len(), 2);
    let go = all
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "4100000002")
        .unwrap();
    assert_eq!(go["status"], "applied");
    assert_eq!(go["company"], "Initech");

    // `tracked` becomes the list numbers refer to.
    h.ok(&["jobs", "tracked", "--status", "applied"]);
    h.ok(&["jobs", "mark", "1", "interviewing"]);
    assert!(h
        .ok(&["jobs", "tracked", "--status", "interviewing"])
        .contains("Go dev"));

    h.ok(&["jobs", "unmark", "4100000002"]);
    h.ok(&["jobs", "unmark", "4100000001"]);
    assert_eq!(h.json(&["jobs", "tracked"]), serde_json::json!([]));
}

#[test]
fn completion_scripts() {
    let h = Home::new();
    let zsh = h.cmd().env("COMPLETE", "zsh").output().unwrap();
    assert!(String::from_utf8_lossy(&zsh.stdout).starts_with("#compdef lugh"));
    assert!(h
        .complete(&["lugh", "jobs", "wa"])
        .contains(&"watch".to_owned()));
}
