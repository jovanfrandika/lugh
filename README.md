# lugh

LinkedIn from the terminal. A small Rust binary (~5 MB, no browser, no runtime).

- **Profiles**: sign in several LinkedIn accounts and use any of them at the same time
- **Jobs**: search by keywords, location and description, read postings, get the link to apply;
  save searches that show only new jobs, and keep track of where you applied
- **Resume**: upload a resume to your account
- **Profile i18n**: edit name, headline and About for each language your profile is published in
- **Posts**: comment on and react to other people's posts
- **Messages**: read your inbox (across all accounts at once), read threads, reply

> lugh is not affiliated with or endorsed by LinkedIn. Except for job search, it uses
> LinkedIn's internal web API with your own session cookies, as the LinkedIn website does.
> Automating your account may break LinkedIn's User Agreement and can get the account
> restricted. Use it for your own accounts, at a human pace. See [Caveats](#caveats).

## Install

```sh
brew install jovanfrandika/tap/lugh      # installs tab completion too
# or
cargo install --git https://github.com/jovanfrandika/lugh
```

Tab completion completes commands, options, profile names and watch names. Homebrew sets
it up; otherwise add one line to your shell's startup file:

```sh
echo 'source <(COMPLETE=zsh lugh)' >> ~/.zshrc       # zsh
echo 'source <(COMPLETE=bash lugh)' >> ~/.bashrc     # bash
echo 'COMPLETE=fish lugh | source' >> ~/.config/fish/config.fish   # fish
```

## Profiles: many accounts at once

lugh signs in with your browser's session. It never sees your password, so 2FA and
login challenges are not an issue.

### From your browser (macOS)

Sign in to linkedin.com in Brave, Chrome, Edge, Arc or Chromium, then:

```sh
lugh profile add work --browser brave
lugh profile add personal --browser brave --browser-profile "Personal"
```

lugh reads the LinkedIn cookies from that browser profile. The first time, macOS asks
whether lugh may use the browser's "Safe Storage" key; enter your login password and
choose **Always Allow**. A Homebrew upgrade replaces the binary, so macOS asks once more.

The profile then looks after itself. LinkedIn's cookie updates are saved as they arrive,
and when LinkedIn ends the session lugh reads the browser again and retries the command.
It refuses to switch if that browser profile is now signed in as someone else. Use one
browser profile per LinkedIn account; `--browser-profile` takes its name from the
browser's profile menu, or its folder (`Default`, `Profile 1`).

Only `linkedin.com` cookies are read, and they're stored like any other lugh profile
(below). Signing in this way is tried on a live account with Brave; the refresh after
LinkedIn ends a session hasn't happened for real yet.

Run it from your own terminal. If macOS blocks lugh from the browser's files, lugh says
so; give the terminal app Full Disk Access in System Settings → Privacy & Security.

### Copying a request (any OS)

LinkedIn checks the session token against the browser's other cookies and its
User-Agent, so import the whole request:

1. Sign in to linkedin.com as the account. Use a separate private window, or a separate
   browser profile, for each account.
2. Open DevTools → Network and reload the page.
3. Right-click any request to `www.linkedin.com` → Copy → Copy as cURL (bash).

```sh
pbpaste | lugh profile add work --from-curl     # or run it, paste, then Ctrl-D
lugh profile add personal --from-curl
lugh profile list              # * marks the default
lugh profile use personal      # change the default
lugh profile location "Tokyo, Japan"   # default for `jobs search` on this profile
lugh profile status --all      # are all sessions still signed in? (refreshes browser ones)
lugh profile remove work
```

`lugh profile add work` without `--from-curl` prompts for just the `li_at` and
`JSESSIONID` cookies (DevTools → Application → Cookies). LinkedIn may reject that
pair on its own, so prefer `--from-curl`.

Every command takes `-p/--profile <name>`, or the `LUGH_PROFILE` environment variable,
so two terminals can act as two accounts at the same time:

```sh
lugh -p work messages list
LUGH_PROFILE=personal lugh me whoami
lugh messages list --all-profiles     # one inbox view for every account
```

Cookies are stored in `~/Library/Application Support/lugh` (macOS),
`~/.config/lugh` (Linux) or `%APPDATA%\lugh` (Windows). Set `LUGH_HOME` to use another
folder. The files are readable only by you (mode 0600). Signing out on linkedin.com
invalidates the cookies. A profile added with `--browser` refreshes itself; for others,
run `lugh profile add <name>` again.

## Jobs

Job commands work with or without a profile. With a signed-in profile they use
LinkedIn's signed-in API, which is rate-limited per account instead of per IP and gives
the company's own apply link. With no profile, or `--guest`, they use LinkedIn's public
job pages. If the profile's session has expired, lugh says so once and continues
signed out.

```sh
lugh jobs search rust engineer -l "Jakarta, Indonesia"
lugh jobs search backend -l Singapore --remote --hybrid --posted week --recent -n 10
lugh jobs search data --level entry --level associate --type full-time --easy-apply
lugh jobs search engineer -c apple -l "Tokyo, Japan"    # only jobs at Apple
# filter on the job description itself (all --desc-has must match, no --desc-not may)
lugh jobs search backend -l Indonesia --desc-has golang --desc-has kubernetes --desc-not php

lugh jobs show 3                          # number 3 from the last list
lugh jobs show 4488519893                 # full description, criteria, apply link
lugh jobs show "https://www.linkedin.com/jobs/view/senior-rust-engineer-4488519893"
lugh jobs apply 4488519893                # print the apply link and open it in the browser
lugh jobs apply 4488519893 --no-open
```

Put the place in `-l`. lugh looks it up as a LinkedIn location (printed as
`Location: …`, remembered afterwards); `-l` also takes a LinkedIn geo id such as
`-l 90000084` (San Francisco Bay Area). If LinkedIn doesn't know the place, lugh warns
and searches signed out, because signed-in search would otherwise use your own location. Keywords are matched against the whole posting, so
`lugh jobs search apple tokyo japan` finds Apple jobs anywhere that mention Tokyo. lugh
spots a trailing place name like that and suggests the `-l` form. To skip typing it,
set a default with `export LUGH_LOCATION="Tokyo, Japan"` or
`lugh profile location "Tokyo, Japan"` (per profile; `-l` still overrides).

`-c/--company` keeps only jobs whose company name contains that word (whole words:
`apple` matches "Apple Japan" but not "Pineapple Labs"). The same posting listed under
several ids or locations is shown once. If LinkedIn starts rate-limiting part-way
through, lugh retries with backoff, then shows what it already found with a warning.

Filters: `--posted 24h|week|month|<seconds>`, `--remote`, `--hybrid`, `--onsite`,
`--level internship|entry|associate|mid-senior|director|executive`,
`--type full-time|part-time|contract|temporary|internship|volunteer|other`,
`--easy-apply`, `--distance <miles>`, `--recent`, `-n <count>`.

Signed in, `show` and `apply` give the company's own application URL for jobs that
are applied for off LinkedIn. Signed out you get the LinkedIn posting, which forwards
you to it. Easy Apply jobs open on LinkedIn.

`show`, `apply`, `mark` and `unmark` take a number from the last list printed (by
`search`, `watch` or `tracked`), a job id, or a job URL.

### Watching a search

Save a search under a name; each run then shows only jobs it hasn't shown you before.

```sh
lugh jobs watch add sre-tokyo sre -l "Tokyo, Japan" --recent
lugh jobs watch add rust-remote rust --remote --posted week
lugh jobs watch                    # run every watch: only new jobs
lugh jobs watch run sre-tokyo      # just this one
lugh jobs watch list
lugh jobs watch remove rust-remote
```

A watch takes the same arguments as `jobs search`. Jobs you have marked (below) are
left out of watch results.

### Tracking applications

```sh
lugh jobs mark 2 applied --note "referred by Aiko"
lugh jobs mark 5 ignored           # not interested: hidden from watches
lugh jobs tracked                  # everything, most recent first
lugh jobs tracked --status applied
lugh jobs unmark 2
```

Statuses: `saved`, `applied`, `interviewing`, `offer`, `rejected`, `ignored`. Search
results show the status next to jobs you marked, so you don't apply twice. After
`lugh jobs apply`, lugh reminds you to mark the job. All of this is kept on your
computer, per profile, and is never sent to LinkedIn.

## Resume

```sh
lugh resume upload ~/cv.pdf --dry-run     # see what would be sent
lugh resume upload ~/cv.pdf               # .pdf/.doc/.docx, max 2 MB
lugh resume list                          # what lugh uploaded for this profile
```

## Your profile, per language

LinkedIn keeps a separate name, headline and About for each language your profile is
published in. lugh changes one language at a time and leaves the others untouched.

```sh
lugh me whoami
lugh me locales                           # e.g. en_US (primary), in_ID
lugh me show                              # every language
lugh me show --locale id_ID
lugh me update --locale en_US --headline "Rust engineer · distributed systems"
lugh me update --locale id_ID --headline "Insinyur Rust" --summary-file about.id.md
lugh me update --locale ja_JP --first-name 太郎 --last-name 山田 --dry-run
```

### Experience

```sh
lugh me positions list                    # id, company, dates, per-language title/location/description
lugh me positions list --locale ja_JP
lugh me positions update 1234567890 --title "Site Reliability Engineer" --start 2025-07 --end present
lugh me positions update 1234567890 --locale ja_JP --title "サイト信頼性エンジニア" --description-file sre.ja.md
lugh me positions update 1234567891 --location "Tokyo, Japan" --dry-run   # prints the exact request
```

Positions are picked by id, so two positions at the same company stay separate. Title and
description are per language and leave other languages untouched; `--start`/`--end` take
`YYYY-MM` (or `present`). Over-long text is an error, not cut: titles allow 100
characters, descriptions 2,000. Adding and removing positions is not supported yet; do it
on linkedin.com.

Locales are written like `en_US`, `id-ID`, `pt_BR`. LinkedIn's legacy codes
(`in_ID` for Indonesian, `iw_IL` for Hebrew) are matched automatically. To add a new
language version, add `--add-language` with a headline in that language; the name
defaults to your primary-language name:

```sh
lugh me update --locale ja_JP --add-language --headline "サイトリライアビリティエンジニア (SRE)"
lugh me update --locale id_ID --add-language --headline "Site Reliability Engineer" --dry-run
```

## Posts: comment and react

```sh
lugh post comment https://www.linkedin.com/posts/jane_rust-activity-7123456789-AbCd "Congrats, well deserved!"
lugh post comment urn:li:activity:7123456789 "Great write-up" --dry-run
lugh post react 7123456789 --as PRAISE    # LIKE PRAISE APPRECIATION EMPATHY INTEREST ENTERTAINMENT
lugh post comments 7123456789
```

## Messages

```sh
lugh messages list                        # alias: lugh msg ls
lugh messages list --preview              # also fetch each conversation's latest message
lugh messages list --unread --all-profiles
lugh messages show 2-YWJjZGVm             # id from `list`
lugh messages send 2-YWJjZGVm -t "Thanks, talk tomorrow!"
lugh messages send --to jane-doe -t "Hi Jane!"   # public id or profile URL
lugh messages mark-read 2-YWJjZGVm
```

## Invitations

```sh
lugh invitations list                     # who, their headline, and the note they wrote
lugh invitations accept 7000000000000000000   # or their public id, profile URL, or name
lugh invitations ignore "Jane Doe" --dry-run
```

After accepting, reply to the note with `lugh messages send --to <their public id> -t "…"`.

## Scripting

Add `--json` to any command for machine-readable output. When LinkedIn changes an
endpoint before lugh catches up, `lugh api get <path>` and
`lugh api post <path> --data '{…}'` call `/voyager/api/<path>` directly as the selected
profile. `LUGH_DEBUG=1` prints every request URL.

The inbox uses the LinkedIn web app's GraphQL query id, which LinkedIn changes from time
to time. If `messages list` starts failing, copy the `messengerConversations` request
from DevTools → Network and set `LUGH_QUERY_CONVERSATIONS` to its `queryId` value.

## Caveats

- Tried on a live account: job search (signed in and out), job details and apply links,
  the inbox, reading threads, replying in an existing conversation, invitations,
  editing your headline, positions and a new profile language, and signing in with
  `--browser brave`.
- Not yet tried on a live account: refreshing a `--browser` session after LinkedIn ends
  it, the first message to someone with `messages send --to`, comments,
  reactions and resume upload. Try them with `--dry-run` where there is one, and open an
  issue with the `LUGH_DEBUG=1` output if one fails.
- Everything except signed-out job search uses LinkedIn's undocumented internal API,
  which LinkedIn changes without notice.
- Be gentle: LinkedIn rate-limits and may restrict accounts that act like bots. lugh
  backs off on HTTP 429, spaces out description checks and waits between watches.

## Development

```sh
cargo test                                   # unit tests, plus tests/cli.rs
cargo clippy --all-targets -- -D warnings
```

`tests/cli.rs` runs the built binary against a throwaway `LUGH_HOME` (profiles, watches,
tracking, completion) and never touches the network. CI runs fmt, clippy and every test
on Linux, macOS and Windows for each push and pull request.

Releases: push a `vX.Y.Z` tag. The same checks run first and nothing is published if
they fail; then CI builds macOS, Linux and Windows binaries, publishes a
GitHub release and updates the formula in `jovanfrandika/homebrew-tap` (needs the
`HOMEBREW_TAP_DEPLOY_KEY` secret).

## License

MIT
