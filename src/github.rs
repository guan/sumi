//! Reads and updates issues on GitHub. Requests block the calling thread, so call this in the background.

use std::{collections::HashSet, time::Duration};

use serde::{Deserialize, Serialize};
use ureq::{Agent, RequestBuilder, config::RedirectAuthHeaders};

use crate::{
    INBOX_LABEL,
    auth::{self, AuthError, Source},
    drafts::Draft,
};

const PER_PAGE: usize = 100;
const API: &str = "https://api.github.com";

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    pub state: State,
    pub closed_at: Option<String>,
    /// Changes with comments too, so it tells whether the page is still current.
    #[serde(default)]
    pub updated_at: Option<String>,
    pub labels: Vec<Label>,
    /// Not cached: it is only compared with drafts, right after fetching.
    #[serde(skip_serializing)]
    body: Option<String>,
    /// Present only for PRs, which the issue list API also returns.
    #[serde(skip_serializing)]
    pull_request: Option<serde::de::IgnoredAny>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Open,
    Closed,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Label {
    pub name: String,
}

/// A change to one aspect of an issue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    State(State),
    /// Whether the issue has the inbox label.
    Inbox(bool),
    /// `from` is the title when editing started, to notice edits made elsewhere.
    Title {
        from: String,
        to: String,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum EditError {
    Failed(String),
    /// The title was changed elsewhere, to the one given here. Nothing was sent.
    TitleChanged(String),
}

/// Why the list could not be read.
#[derive(Debug, PartialEq, Eq)]
pub enum LoadError {
    /// `refused` is true if there was a login, but GitHub no longer accepts it.
    SignedOut {
        refused: bool,
    },
    /// The repository does not exist, or this login may not see it.
    NoAccess(Source),
    /// The OS did not let us read the saved login.
    Locked,
    Failed(String),
}

impl From<String> for LoadError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

impl From<AuthError> for LoadError {
    fn from(error: AuthError) -> Self {
        match error {
            AuthError::SignedOut => Self::SignedOut { refused: false },
            AuthError::Locked => Self::Locked,
            AuthError::Failed(message) => Self::Failed(message),
        }
    }
}

fn load_error(error: &ureq::Error, repo: &str, token: &str, source: Source) -> LoadError {
    match (error, source) {
        (ureq::Error::StatusCode(401), Source::Environment) => {
            LoadError::Failed(tr!("error.token_refused"))
        }
        (ureq::Error::StatusCode(401), _) => {
            auth::reject(token);
            LoadError::SignedOut { refused: true }
        }
        (ureq::Error::StatusCode(404), _) => LoadError::NoAccess(source),
        _ => LoadError::Failed(describe(error, repo)),
    }
}

impl From<String> for EditError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

impl Issue {
    pub fn set_inbox(&mut self, inbox: bool) {
        self.labels.retain(|label| label.name != INBOX_LABEL);
        if inbox {
            self.labels.push(Label {
                name: INBOX_LABEL.into(),
            });
        }
    }

    pub fn has_label(&self, name: &str) -> bool {
        self.labels.iter().any(|label| label.name == name)
    }

    pub fn is_from(&self, draft: &Draft) -> bool {
        self.body
            .as_ref()
            .is_some_and(|body| body.contains(&draft.marker()))
    }
}

pub fn issue_url(repo: &str, number: u64) -> String {
    format!("https://github.com/{repo}/issues/{number}")
}

/// The repository in `SUMI_REPO`, which overrides the one chosen in the app.
pub fn repo_from_env() -> Result<Option<String>, String> {
    match std::env::var("SUMI_REPO") {
        Ok(repo) if !repo.trim().is_empty() => parse_repo(repo.trim())
            .map(Some)
            .ok_or_else(|| tr!("error.repo_format")),
        _ => Ok(None),
    }
}

pub fn parse_repo(repo: &str) -> Option<String> {
    let valid = |part: &str| {
        !matches!(part, "" | "." | "..")
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    match repo.split_once('/') {
        Some((owner, name)) if valid(owner) && valid(name) => Some(repo.into()),
        _ => None,
    }
}

/// Fetches every open issue, and up to 100 of the most recently updated closed ones.
pub fn fetch_issues(repo: &str) -> Result<Vec<Issue>, LoadError> {
    let (token, source) = auth::token()?;
    let agent = agent();
    let failed = |error| load_error(&error, repo, &token, source);

    let mut issues = Vec::new();
    for page in 1.. {
        let batch = fetch_page(&agent, API, &token, repo, "state=open", page).map_err(failed)?;
        let last = batch.len() < PER_PAGE;
        issues.extend(batch);
        if last {
            break;
        }
    }
    let mut closed =
        fetch_page(&agent, API, &token, repo, "state=closed&sort=updated", 1).map_err(failed)?;
    // Timestamps are ISO 8601, so they can be compared as strings.
    closed.sort_by(|a, b| b.closed_at.cmp(&a.closed_at));
    issues.extend(closed);

    Ok(tidy(issues))
}

/// A repository that can hold todos.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Repo {
    pub full_name: String,
    pub private: bool,
    #[serde(default)]
    archived: bool,
    #[serde(default = "yes")]
    has_issues: bool,
    #[serde(default)]
    permissions: Permissions,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
struct Permissions {
    push: bool,
}

impl Default for Permissions {
    fn default() -> Self {
        Self { push: true }
    }
}

fn yes() -> bool {
    true
}

/// Enough to choose from. Other repositories can still be typed in.
const REPO_PAGES: usize = 5;

/// Repositories this login can write to, with likely ones first.
pub fn fetch_repos() -> Result<(Vec<Repo>, Source), LoadError> {
    let (token, source) = auth::token()?;
    fetch_repos_with(API, &token, source).map(|repos| (repos, source))
}

fn fetch_repos_with(api: &str, token: &str, source: Source) -> Result<Vec<Repo>, LoadError> {
    #[derive(Deserialize)]
    struct Installations {
        installations: Vec<Installation>,
    }
    #[derive(Deserialize)]
    struct Installation {
        id: u64,
    }
    #[derive(Deserialize)]
    struct Repositories {
        repositories: Vec<Repo>,
    }

    let agent = agent();
    let failed = |error| load_error(&error, &tr!("repo.list"), token, source);
    let mut repos = Vec::new();
    if source == Source::Browser {
        // The app sees only the repositories it was given.
        let url = format!("{api}/user/installations?per_page={PER_PAGE}");
        let found: Installations = get_json(&agent, &url, token).map_err(failed)?;
        for Installation { id } in found.installations {
            for page in 1..=REPO_PAGES {
                let url = format!(
                    "{api}/user/installations/{id}/repositories?per_page={PER_PAGE}&page={page}"
                );
                let batch: Repositories = get_json(&agent, &url, token).map_err(failed)?;
                let last = batch.repositories.len() < PER_PAGE;
                repos.extend(batch.repositories);
                if last {
                    break;
                }
            }
        }
        if repos.is_empty() {
            return Err(LoadError::NoAccess(source));
        }
    } else {
        for page in 1..=REPO_PAGES {
            let url = format!("{api}/user/repos?sort=pushed&per_page={PER_PAGE}&page={page}");
            let batch: Vec<Repo> = get_json(&agent, &url, token).map_err(failed)?;
            let last = batch.len() < PER_PAGE;
            repos.extend(batch);
            if last {
                break;
            }
        }
    }
    repos.retain(|repo| repo.has_issues && !repo.archived && repo.permissions.push);
    repos.sort_by_key(|repo| !repo.full_name.to_lowercase().contains("todo"));
    Ok(repos)
}

/// Sends only what changed, so edits made elsewhere are left alone.
pub fn edit(repo: &str, number: u64, edit: &Edit) -> Result<(), EditError> {
    let (token, _) = auth::token().map_err(String::from)?;
    match edit {
        Edit::State(state) => patch_state(API, &token, repo, number, *state)?,
        Edit::Inbox(inbox) => set_inbox(API, &token, repo, number, *inbox)?,
        Edit::Title { from, to } => patch_title(API, &token, repo, number, from, to)?,
    }
    Ok(())
}

/// GitHub cannot update a title only if it is unchanged, so this checks right before sending.
/// A change made in between is overwritten.
fn patch_title(
    api: &str,
    token: &str,
    repo: &str,
    number: u64,
    from: &str,
    to: &str,
) -> Result<(), EditError> {
    #[derive(Serialize)]
    struct Body<'a> {
        title: &'a str,
    }
    let agent = agent();
    let url = format!("{api}/repos/{repo}/issues/{number}");
    let current: Issue = get(&agent, &url, token, repo)?;
    if current.title == to {
        // An earlier request went through without its response reaching us.
        return Ok(());
    }
    if current.title != from {
        return Err(EditError::TitleChanged(current.title));
    }
    let updated: Issue = with_headers(agent.patch(&url), token)
        .send_json(Body { title: to })
        .and_then(|mut response| response.body_mut().read_json())
        .map_err(|error| describe(&error, repo))?;
    if updated.title == from {
        return Err(EditError::Failed(tr!("error.unconfirmed")));
    }
    Ok(())
}

/// Adds or removes the inbox label alone, without replacing the others.
fn set_inbox(api: &str, token: &str, repo: &str, number: u64, inbox: bool) -> Result<(), String> {
    #[derive(Serialize)]
    struct Body {
        labels: [&'static str; 1],
    }
    let agent = agent();
    let url = format!("{api}/repos/{repo}/issues/{number}/labels");
    let result = if inbox {
        with_headers(agent.post(&url), token).send_json(Body {
            labels: [INBOX_LABEL],
        })
    } else {
        with_headers(agent.delete(format!("{url}/{INBOX_LABEL}")), token).call()
    };
    let labels: Vec<Label> = match result {
        Ok(mut response) => response
            .body_mut()
            .read_json()
            .map_err(|error| describe(&error, repo))?,
        // Also returned when the label is already gone, so look at what is there now.
        Err(ureq::Error::StatusCode(404)) if !inbox => get(&agent, &url, token, repo)?,
        Err(error) => return Err(describe(&error, repo)),
    };
    if labels.iter().any(|label| label.name == INBOX_LABEL) == inbox {
        Ok(())
    } else {
        Err(tr!("error.unconfirmed"))
    }
}

fn patch_state(
    api: &str,
    token: &str,
    repo: &str,
    number: u64,
    state: State,
) -> Result<(), String> {
    #[derive(Serialize)]
    struct Body {
        state: State,
    }
    let request = agent().patch(format!("{api}/repos/{repo}/issues/{number}"));
    let issue: Issue = with_headers(request, token)
        .send_json(Body { state })
        .and_then(|mut response| response.body_mut().read_json())
        .map_err(|error| describe(&error, repo))?;
    // Redirects and the like can look successful without changing anything.
    if issue.number == number && issue.state == state {
        Ok(())
    } else {
        Err(tr!("error.unconfirmed"))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct SendError {
    pub message: String,
    /// The issue may exist even though the request failed.
    pub maybe_sent: bool,
}

impl SendError {
    fn not_sent(message: String) -> Self {
        Self {
            message,
            maybe_sent: false,
        }
    }

    fn unknown(message: String) -> Self {
        Self {
            message,
            maybe_sent: true,
        }
    }
}

/// Creates an issue from a draft. Never creates it twice: whenever an earlier request may have
/// gone through, this looks for its issue instead of sending blindly.
pub fn create(repo: &str, draft: &Draft) -> Result<Issue, SendError> {
    let (token, _) = auth::token().map_err(|error| SendError {
        message: error.into(),
        maybe_sent: draft.maybe_sent,
    })?;
    create_with(API, &token, repo, draft)
}

fn create_with(api: &str, token: &str, repo: &str, draft: &Draft) -> Result<Issue, SendError> {
    #[derive(Serialize)]
    struct Body<'a> {
        title: &'a str,
        body: String,
        labels: Vec<String>,
    }
    let agent = agent();
    if draft.maybe_sent {
        let found = find(&agent, api, token, repo, draft).map_err(SendError::unknown)?;
        if let Some(issue) = found {
            return Ok(issue);
        }
    }
    let known = fetch_labels(&agent, api, token, repo).map_err(SendError::not_sent)?;
    let (title, mut labels) = split_labels(&draft.text, &known);
    if !labels.iter().any(|label| label == INBOX_LABEL) {
        labels.push(INBOX_LABEL.into());
    }

    let request = agent.post(format!("{api}/repos/{repo}/issues"));
    let result = with_headers(request, token)
        .send_json(Body {
            title: &title,
            body: draft.marker(),
            labels,
        })
        .and_then(|mut response| response.body_mut().read_json::<Issue>());
    match result {
        Ok(issue) => Ok(issue),
        Err(error @ ureq::Error::StatusCode(400..500)) => {
            Err(SendError::not_sent(describe(&error, repo)))
        }
        // The issue may have been created without the response reaching us.
        Err(error) => match find(&agent, api, token, repo, draft) {
            Ok(Some(issue)) => Ok(issue),
            Ok(None) | Err(_) => Err(SendError::unknown(describe(&error, repo))),
        },
    }
}

/// Uses the issue list rather than search, which takes a while to include new issues.
fn find(
    agent: &Agent,
    api: &str,
    token: &str,
    repo: &str,
    draft: &Draft,
) -> Result<Option<Issue>, String> {
    let issues = fetch_page(agent, api, token, repo, "state=all&sort=created", 1)
        .map_err(|error| describe(&error, repo))?;
    Ok(issues.into_iter().find(|issue| issue.is_from(draft)))
}

fn fetch_labels(agent: &Agent, api: &str, token: &str, repo: &str) -> Result<Vec<Label>, String> {
    let mut labels = Vec::new();
    for page in 1.. {
        let url = format!("{api}/repos/{repo}/labels?per_page={PER_PAGE}&page={page}");
        let batch: Vec<Label> = get(agent, &url, token, repo)?;
        let last = batch.len() < PER_PAGE;
        labels.extend(batch);
        if last {
            break;
        }
    }
    Ok(labels)
}

/// Takes `#name` out of the text when the repository has that label.
fn split_labels(text: &str, known: &[Label]) -> (String, Vec<String>) {
    let mut labels = Vec::new();
    let mut words = Vec::new();
    for word in text.split_whitespace() {
        // Label names are case-insensitive on GitHub.
        let label = word.strip_prefix('#').and_then(|name| {
            known
                .iter()
                .find(|label| label.name.to_lowercase() == name.to_lowercase())
        });
        match label {
            Some(label) if labels.contains(&label.name) => {}
            Some(label) => labels.push(label.name.clone()),
            None => words.push(word),
        }
    }
    if labels.is_empty() || words.is_empty() {
        // Nothing to take out, or nothing would be left as the title.
        return (text.trim().into(), Vec::new());
    }
    (words.join(" "), labels)
}

pub fn agent() -> Agent {
    Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        // Renamed repositories redirect. Send the token only within the same host.
        .redirect_auth_headers(RedirectAuthHeaders::SameHost)
        .build()
        .into()
}

fn with_headers<B>(request: RequestBuilder<B>, token: &str) -> RequestBuilder<B> {
    request
        .header("Accept", "application/vnd.github+json")
        .header("Authorization", format!("Bearer {token}"))
        .header("User-Agent", "sumi")
        .header("X-GitHub-Api-Version", "2022-11-28")
}

/// Drops PRs, and issues repeated across pages because of changes made while fetching.
fn tidy(mut issues: Vec<Issue>) -> Vec<Issue> {
    let mut seen = HashSet::new();
    issues.retain(|issue| issue.pull_request.is_none() && seen.insert(issue.number));
    issues
}

fn fetch_page(
    agent: &Agent,
    api: &str,
    token: &str,
    repo: &str,
    query: &str,
    page: usize,
) -> Result<Vec<Issue>, ureq::Error> {
    let url = format!("{api}/repos/{repo}/issues?{query}&per_page={PER_PAGE}&page={page}");
    get_json(agent, &url, token)
}

fn get<T: serde::de::DeserializeOwned>(
    agent: &Agent,
    url: &str,
    token: &str,
    repo: &str,
) -> Result<T, String> {
    get_json(agent, url, token).map_err(|error| describe(&error, repo))
}

fn get_json<T: serde::de::DeserializeOwned>(
    agent: &Agent,
    url: &str,
    token: &str,
) -> Result<T, ureq::Error> {
    with_headers(agent.get(url), token)
        .call()
        .and_then(|mut response| response.body_mut().read_json())
}

fn describe(error: &ureq::Error, repo: &str) -> String {
    match error {
        ureq::Error::StatusCode(401) => {
            tr!("error.login_invalid")
        }
        ureq::Error::StatusCode(403 | 429) => {
            tr!("error.forbidden")
        }
        ureq::Error::StatusCode(404) => {
            tr!("error.not_found", repo = repo)
        }
        ureq::Error::StatusCode(422) => tr!("error.rejected"),
        ureq::Error::StatusCode(code) => tr!("error.status", code = code),
        ureq::Error::Json(_) => tr!("error.unreadable"),
        _ => tr!("error.offline"),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn parses_issues_and_drops_prs_and_duplicates() {
        let json = r#"[
            {"number": 3, "title": "a", "state": "open", "closed_at": null,
             "labels": [{"name": "inbox", "color": "fff"}]},
            {"number": 2, "title": "pr", "state": "open", "closed_at": null,
             "labels": [], "pull_request": {"url": "x"}},
            {"number": 3, "title": "a", "state": "open", "closed_at": null, "labels": []},
            {"number": 1, "title": "b", "state": "closed",
             "closed_at": "2026-01-01T00:00:00Z", "labels": []}
        ]"#;
        let issues = tidy(serde_json::from_str(json).unwrap());

        let numbers: Vec<_> = issues.iter().map(|issue| issue.number).collect();
        assert_eq!(numbers, [3, 1]);
        assert!(issues[0].has_label("inbox"));
        assert_eq!(issues[1].state, State::Closed);
    }

    #[test]
    fn repo_must_be_owner_and_name() {
        assert_eq!(parse_repo("a-b/c.d_e").unwrap(), "a-b/c.d_e");
        for invalid in ["", "a", "a/", "/b", "a/b/c", "a/..", "a/b?x=1"] {
            assert!(parse_repo(invalid).is_none(), "{invalid}");
        }
    }

    /// Serves the responses in order and returns the requests. An empty status drops the
    /// connection without answering.
    pub fn serve(responses: &[(&str, String)]) -> (String, std::thread::JoinHandle<Vec<String>>) {
        use std::io::{Read as _, Write as _};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        let responses: Vec<_> = responses
            .iter()
            .map(|(status, body)| (status.to_string(), body.clone()))
            .collect();
        let server = std::thread::spawn(move || {
            let serve_one = |(status, body): (String, String)| {
                let (mut stream, _) = listener.accept().unwrap();
                let mut received = String::new();
                let mut buffer = [0; 1024];
                let complete = |received: &str| {
                    received.ends_with("\r\n\r\n")
                        && (received.starts_with("GET") || received.starts_with("DELETE"))
                        || received.ends_with('}')
                        || form_is_complete(received)
                };
                while !complete(&received) {
                    let read = stream.read(&mut buffer).unwrap();
                    assert_ne!(read, 0, "incomplete request: {received}");
                    received.push_str(std::str::from_utf8(&buffer[..read]).unwrap());
                }
                if !status.is_empty() {
                    let length = body.len();
                    write!(
                        stream,
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
                         Content-Length: {length}\r\nConnection: close\r\n\r\n{body}"
                    )
                    .unwrap();
                }
                received
            };
            responses.into_iter().map(serve_one).collect()
        });
        (api, server)
    }

    fn form_is_complete(request: &str) -> bool {
        let Some((head, body)) = request.split_once("\r\n\r\n") else {
            return false;
        };
        let head = head.to_ascii_lowercase();
        head.contains("x-www-form-urlencoded")
            && head.contains(&format!("content-length: {}", body.len()))
    }

    fn sent_json(request: &str) -> serde_json::Value {
        let (_, body) = request.split_once("\r\n\r\n").unwrap();
        serde_json::from_str(body).unwrap()
    }

    #[test]
    fn set_state_sends_only_the_state() {
        let body = r#"{"number": 7, "title": "a", "state": "closed", "labels": []}"#;
        let (api, server) = serve(&[("200 OK", body.into())]);

        assert_eq!(patch_state(&api, "t", "o/r", 7, State::Closed), Ok(()));
        let request = &server.join().unwrap()[0];
        assert!(request.starts_with("PATCH /repos/o/r/issues/7 HTTP/1.1"));
        assert!(request.contains("Bearer t"));
        assert_eq!(sent_json(request), serde_json::json!({"state": "closed"}));
    }

    #[test]
    fn set_state_fails_unless_github_confirms_it() {
        let unchanged = r#"{"number": 7, "title": "a", "state": "open", "labels": []}"#;
        for (status, body) in [("200 OK", unchanged), ("403 Forbidden", "{}")] {
            let (api, server) = serve(&[(status, body.into())]);
            assert!(patch_state(&api, "t", "o/r", 7, State::Closed).is_err());
            server.join().unwrap();
        }
    }

    const LABELS: &str = r#"[{"name": "dev"}, {"name": "inbox"}]"#;

    fn created(draft: &Draft) -> String {
        serde_json::json!({
            "number": 9, "title": "a", "state": "open", "labels": [], "body": draft.marker()
        })
        .to_string()
    }

    #[test]
    fn create_sends_title_labels_and_marker() {
        let draft = Draft::new("直す #Dev #unknown".into());
        let (api, server) = serve(&[("200 OK", LABELS.into()), ("201 Created", created(&draft))]);

        let issue = create_with(&api, "t", "o/r", &draft).unwrap();
        assert!(issue.is_from(&draft));
        let requests = server.join().unwrap();
        assert!(requests[1].starts_with("POST /repos/o/r/issues HTTP/1.1"));
        assert_eq!(
            sent_json(&requests[1]),
            serde_json::json!({
                "title": "直す #unknown", "body": draft.marker(), "labels": ["dev", "inbox"]
            })
        );
    }

    #[test]
    fn lost_response_is_looked_up_instead_of_sent_again() {
        let draft = Draft::new("a".into());
        let (api, server) = serve(&[
            ("200 OK", LABELS.into()),
            ("", String::new()),
            ("200 OK", format!("[{}]", created(&draft))),
        ]);

        assert_eq!(create_with(&api, "t", "o/r", &draft).unwrap().number, 9);
        server.join().unwrap();
    }

    #[test]
    fn only_unclear_failures_count_as_maybe_sent() {
        let draft = Draft::new("a".into());
        let (api, server) = serve(&[
            ("200 OK", LABELS.into()),
            ("502 Bad Gateway", "{}".into()),
            ("200 OK", "[]".into()),
        ]);
        let error = create_with(&api, "t", "o/r", &draft).unwrap_err();
        assert!(error.maybe_sent);
        server.join().unwrap();

        let (api, server) = serve(&[
            ("200 OK", LABELS.into()),
            ("422 Unprocessable", "{}".into()),
        ]);
        let error = create_with(&api, "t", "o/r", &draft).unwrap_err();
        assert!(!error.maybe_sent);
        server.join().unwrap();
    }

    #[test]
    fn resending_first_checks_for_the_issue() {
        let mut draft = Draft::new("a".into());
        draft.maybe_sent = true;
        let (api, server) = serve(&[("200 OK", format!("[{}]", created(&draft)))]);
        assert_eq!(create_with(&api, "t", "o/r", &draft).unwrap().number, 9);
        server.join().unwrap();

        // Without an answer to that check, nothing is created.
        let (api, server) = serve(&[("503 Unavailable", "{}".into())]);
        assert!(
            create_with(&api, "t", "o/r", &draft)
                .unwrap_err()
                .maybe_sent
        );
        server.join().unwrap();
    }

    #[test]
    fn known_labels_are_taken_out_of_the_title() {
        let known: Vec<Label> = serde_json::from_str(LABELS).unwrap();
        let split = |text| split_labels(text, &known);
        assert_eq!(split("#dev a #dev b"), ("a b".into(), vec!["dev".into()]));
        assert_eq!(split("C# a  #1 #x"), ("C# a  #1 #x".into(), vec![]));
        assert_eq!(split("#dev"), ("#dev".into(), vec![]));
    }

    #[test]
    fn set_inbox_touches_only_that_label() {
        let both = r#"[{"name": "dev"}, {"name": "inbox"}]"#;
        let (api, server) = serve(&[("200 OK", both.into())]);
        assert_eq!(set_inbox(&api, "t", "o/r", 7, true), Ok(()));
        let request = &server.join().unwrap()[0];
        assert!(request.starts_with("POST /repos/o/r/issues/7/labels HTTP/1.1"));
        assert_eq!(sent_json(request), serde_json::json!({"labels": ["inbox"]}));

        let (api, server) = serve(&[("200 OK", r#"[{"name": "dev"}]"#.into())]);
        assert_eq!(set_inbox(&api, "t", "o/r", 7, false), Ok(()));
        let request = &server.join().unwrap()[0];
        assert!(request.starts_with("DELETE /repos/o/r/issues/7/labels/inbox HTTP/1.1"));
    }

    #[test]
    fn removing_a_label_that_is_already_gone_succeeds() {
        for (labels, expected) in [("[]", true), (r#"[{"name": "inbox"}]"#, false)] {
            let (api, server) = serve(&[("404 Not Found", "{}".into()), ("200 OK", labels.into())]);
            let result = set_inbox(&api, "t", "o/r", 7, false);
            assert_eq!(result.is_ok(), expected);
            server.join().unwrap();
        }
    }

    fn titled(title: &str) -> (&'static str, String) {
        let issue = serde_json::json!({"number": 7, "title": title, "state": "open", "labels": []});
        ("200 OK", issue.to_string())
    }

    #[test]
    fn title_is_sent_only_if_unchanged_on_github() {
        let (api, server) = serve(&[titled("old"), titled("new")]);
        assert_eq!(patch_title(&api, "t", "o/r", 7, "old", "new"), Ok(()));
        let requests = server.join().unwrap();
        assert!(requests[1].starts_with("PATCH /repos/o/r/issues/7 HTTP/1.1"));
        assert_eq!(sent_json(&requests[1]), serde_json::json!({"title": "new"}));

        // The server answers only the check, so a second request would fail.
        let (api, server) = serve(&[titled("other")]);
        assert_eq!(
            patch_title(&api, "t", "o/r", 7, "old", "new"),
            Err(EditError::TitleChanged("other".into()))
        );
        server.join().unwrap();

        let (api, server) = serve(&[titled("new")]);
        assert_eq!(patch_title(&api, "t", "o/r", 7, "old", "new"), Ok(()));
        server.join().unwrap();
    }

    #[test]
    fn repos_that_cannot_hold_todos_are_left_out() {
        let repo = |name: &str, extra: &str| {
            format!(r#"{{"full_name": "{name}", "private": true{extra}}}"#)
        };
        let list = [
            repo("o/a", ""),
            repo("o/old", r#", "archived": true"#),
            repo("o/off", r#", "has_issues": false"#),
            repo("o/read", r#", "permissions": {"push": false}"#),
            repo("o/my-Todos", r#", "permissions": {"push": true}"#),
        ]
        .join(",");
        let names =
            |repos: Vec<Repo>| -> Vec<_> { repos.into_iter().map(|repo| repo.full_name).collect() };

        let (api, server) = serve(&[("200 OK", format!("[{list}]"))]);
        let repos = fetch_repos_with(&api, "t", Source::GitHubCli).unwrap();
        assert_eq!(names(repos), ["o/my-Todos", "o/a"]);
        assert!(server.join().unwrap()[0].starts_with("GET /user/repos?"));

        // With the browser login, only what the app was given is listed.
        let (api, server) = serve(&[
            ("200 OK", r#"{"installations": [{"id": 5}]}"#.into()),
            ("200 OK", format!(r#"{{"repositories": [{list}]}}"#)),
        ]);
        let repos = fetch_repos_with(&api, "t", Source::Browser).unwrap();
        assert_eq!(names(repos), ["o/my-Todos", "o/a"]);
        assert!(server.join().unwrap()[1].starts_with("GET /user/installations/5/repositories?"));

        let (api, server) = serve(&[("200 OK", r#"{"installations": []}"#.into())]);
        assert_eq!(
            fetch_repos_with(&api, "t", Source::Browser),
            Err(LoadError::NoAccess(Source::Browser))
        );
        server.join().unwrap();
    }
}
