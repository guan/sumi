//! Reads and updates issues on GitHub. Requests block the calling thread, so call this in the background.

use std::{collections::HashSet, time::Duration};

use serde::{Deserialize, Serialize};
use ureq::{Agent, RequestBuilder, config::RedirectAuthHeaders};

use crate::{
    INBOX_LABEL,
    auth::{self, AuthError, Source},
    drafts::Draft,
    due,
};
use jiff::civil::Date;

const PER_PAGE: usize = 100;
const API: &str = "https://api.github.com";

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    pub state: State,
    /// Missing in caches of older versions.
    #[serde(default)]
    pub created_at: Option<String>,
    pub closed_at: Option<String>,
    /// Changes with comments too, so it tells whether the page is still current.
    #[serde(default)]
    pub updated_at: Option<String>,
    pub labels: Vec<Label>,
    /// Values of issue fields, such as the due date.
    #[serde(default)]
    pub issue_field_values: Vec<FieldValue>,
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

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct FieldValue {
    pub issue_field_name: String,
    #[serde(default)]
    pub data_type: String,
    pub value: serde_json::Value,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Label {
    pub name: String,
}

/// A change to an issue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    State(State),
    /// Whether the issue has the label with this name.
    Label(String, bool),
    /// The due date, or none to clear it.
    Due(Option<Date>),
    /// `from` is the title when editing started, to notice edits made elsewhere.
    Title {
        from: String,
        to: String,
    },
    /// Sent in this order, up to the first that fails.
    All(Vec<Edit>),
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
    pub fn set_label(&mut self, name: &str, on: bool) {
        self.labels.retain(|label| label.name != name);
        if on {
            self.labels.push(Label { name: name.into() });
        }
    }

    pub fn due(&self) -> Option<Date> {
        self.issue_field_values
            .iter()
            .find(|value| value.issue_field_name == due::FIELD && value.data_type == "date")
            .and_then(|value| value.value.as_str()?.parse().ok())
    }

    pub fn set_due(&mut self, due: Option<Date>) {
        self.issue_field_values
            .retain(|value| value.issue_field_name != due::FIELD);
        if let Some(due) = due {
            self.issue_field_values.push(FieldValue {
                issue_field_name: due::FIELD.into(),
                data_type: "date".into(),
                value: due.to_string().into(),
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

/// The name of the account that the login in use belongs to, or `None` if unknown.
pub fn account() -> Option<String> {
    #[derive(Deserialize)]
    struct User {
        login: String,
    }
    let (token, _) = auth::token().ok()?;
    get_json::<User>(&agent(), &format!("{API}/user"), &token)
        .ok()
        .map(|user| user.login)
}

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
    edit_with(API, &token, repo, number, edit)
}

fn edit_with(
    api: &str,
    token: &str,
    repo: &str,
    number: u64,
    edit: &Edit,
) -> Result<(), EditError> {
    match edit {
        Edit::State(state) => patch_state(api, token, repo, number, *state)?,
        Edit::Label(name, on) => set_label(api, token, repo, number, name, *on)?,
        Edit::Title { from, to } => patch_title(api, token, repo, number, from, to)?,
        Edit::Due(date) => set_due(&agent(), api, token, repo, number, *date)?,
        Edit::All(edits) => {
            for edit in edits {
                edit_with(api, token, repo, number, edit)?;
            }
        }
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

/// Adds or removes one label, without replacing the others. GitHub creates a missing label.
fn set_label(
    api: &str,
    token: &str,
    repo: &str,
    number: u64,
    name: &str,
    on: bool,
) -> Result<(), String> {
    #[derive(Serialize)]
    struct Body<'a> {
        labels: [&'a str; 1],
    }
    let agent = agent();
    let url = format!("{api}/repos/{repo}/issues/{number}/labels");
    let result = if on {
        with_headers(agent.post(&url), token).send_json(Body { labels: [name] })
    } else {
        with_headers(agent.delete(format!("{url}/{}", encode(name))), token).call()
    };
    let labels: Vec<Label> = match result {
        Ok(mut response) => response
            .body_mut()
            .read_json()
            .map_err(|error| describe(&error, repo))?,
        // Also returned when the label is already gone, so look at what is there now.
        Err(ureq::Error::StatusCode(404)) if !on => get(&agent, &url, token, repo)?,
        Err(error) => return Err(describe(&error, repo)),
    };
    if labels.iter().any(|label| label.name == name) == on {
        Ok(())
    } else {
        Err(tr!("error.unconfirmed"))
    }
}

/// For a label name in a path. Names may hold spaces, `/` and any other character.
fn encode(name: &str) -> String {
    name.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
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
        #[serde(skip_serializing_if = "Vec::is_empty")]
        issue_field_values: Vec<NewValue>,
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
    let mut issue_field_values = Vec::new();
    if let Some(due) = draft.due {
        let field_id = due_field(&agent, api, token, repo).map_err(SendError::not_sent)?;
        issue_field_values.push(NewValue::new(field_id, due));
    }

    let request = agent.post(format!("{api}/repos/{repo}/issues"));
    let result = with_fields_headers(request, token)
        .send_json(Body {
            title: &title,
            body: draft.marker(),
            labels,
            issue_field_values,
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

#[derive(Serialize)]
struct NewValue {
    field_id: u64,
    value: String,
}

impl NewValue {
    fn new(field_id: u64, due: Date) -> Self {
        Self {
            field_id,
            value: due.to_string(),
        }
    }
}

/// Sets or clears the due date of one issue, leaving its other fields alone.
fn set_due(
    agent: &Agent,
    api: &str,
    token: &str,
    repo: &str,
    number: u64,
    due: Option<Date>,
) -> Result<(), String> {
    #[derive(Serialize)]
    struct Body {
        issue_field_values: [NewValue; 1],
    }
    let field_id = due_field(agent, api, token, repo)?;
    let url = format!("{api}/repos/{repo}/issues/{number}/issue-field-values");
    let result = match due {
        Some(due) => with_fields_headers(agent.post(&url), token)
            .send_json(Body {
                issue_field_values: [NewValue::new(field_id, due)],
            })
            .map(drop),
        None => with_fields_headers(agent.delete(format!("{url}/{field_id}")), token)
            .call()
            .map(drop),
    };
    match result {
        // Returned when there is no date to clear.
        Ok(()) | Err(ureq::Error::StatusCode(404)) if due.is_none() => Ok(()),
        Ok(()) => Ok(()),
        Err(error) => Err(describe(&error, repo)),
    }
}

/// Field ids by repository owner, since they do not change.
static FIELD_IDS: std::sync::Mutex<Vec<(String, u64)>> = std::sync::Mutex::new(Vec::new());

/// The id of the due date field of the repository's owner. Creates the field on the user's own
/// account the first time. An organization's fields are left to its owners.
fn due_field(agent: &Agent, api: &str, token: &str, repo: &str) -> Result<u64, String> {
    // With the API too, so tests against different servers do not share ids.
    let owner = format!("{api} {}", repo.split('/').next().unwrap_or_default()).to_lowercase();
    let known = |ids: &Vec<(String, u64)>| ids.iter().find(|(o, _)| *o == owner).map(|(_, id)| *id);
    if let Some(id) = FIELD_IDS.lock().ok().as_ref().and_then(|ids| known(ids)) {
        return Ok(id);
    }
    let id = match find_due_field(agent, api, token, repo)? {
        (Some(id), _) => id,
        (None, true) => create_due_field(agent, api, token, repo)?,
        (None, false) => {
            let owner = repo.split('/').next().unwrap_or_default();
            return Err(tr!("error.no_due_field", owner = owner, field = due::FIELD));
        }
    };
    if let Ok(mut ids) = FIELD_IDS.lock() {
        ids.push((owner, id));
    }
    Ok(id)
}

/// The field's id if there is one, and whether the repository belongs to the user.
fn find_due_field(
    agent: &Agent,
    api: &str,
    token: &str,
    repo: &str,
) -> Result<(Option<u64>, bool), String> {
    #[derive(Deserialize)]
    struct Response {
        data: Option<Data>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Data {
        viewer: Viewer,
        repository: Option<Repository>,
    }
    #[derive(Deserialize)]
    struct Viewer {
        login: String,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Repository {
        owner: Viewer,
        issue_fields: Option<Fields>,
    }
    #[derive(Deserialize)]
    struct Fields {
        nodes: Vec<Option<Field>>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Field {
        #[serde(rename = "__typename")]
        kind: String,
        name: Option<String>,
        full_database_id: Option<String>,
    }
    const QUERY: &str = "query($owner: String!, $name: String!) { viewer { login } \
        repository(owner: $owner, name: $name) { owner { login } issueFields(first: 50) { \
        nodes { __typename ... on IssueFieldDate { name fullDatabaseId } } } } }";
    let (owner, name) = repo.split_once('/').unwrap_or_default();
    let body = serde_json::json!({"query": QUERY, "variables": {"owner": owner, "name": name}});
    let response: Response = with_headers(agent.post(format!("{api}/graphql")), token)
        .send_json(body)
        .and_then(|mut response| response.body_mut().read_json())
        .map_err(|error| describe(&error, repo))?;
    let Some(Data {
        viewer,
        repository: Some(repository),
    }) = response.data
    else {
        return Err(tr!("error.no_due_field_access", repo = repo));
    };
    let id = repository
        .issue_fields
        .into_iter()
        .flat_map(|fields| fields.nodes)
        .flatten()
        .find(|field| field.kind == "IssueFieldDate" && field.name.as_deref() == Some(due::FIELD))
        .and_then(|field| field.full_database_id?.parse().ok());
    Ok((
        id,
        repository.owner.login.eq_ignore_ascii_case(&viewer.login),
    ))
}

fn create_due_field(agent: &Agent, api: &str, token: &str, repo: &str) -> Result<u64, String> {
    #[derive(Deserialize)]
    struct Created {
        id: u64,
    }
    let body = serde_json::json!({
        "name": due::FIELD,
        "data_type": "date",
        "description": "When the issue should be done",
    });
    with_fields_headers(agent.post(format!("{api}/user/issue-fields")), token)
        .send_json(body)
        .and_then(|mut response| response.body_mut().read_json::<Created>())
        .map(|created| created.id)
        .map_err(|error| match error {
            ureq::Error::StatusCode(403) => tr!("error.due_field_refused"),
            error => describe(&error, repo),
        })
}

/// The names of the labels in the repository, to offer while typing.
pub fn label_names(repo: &str) -> Result<Vec<String>, String> {
    let (token, _) = auth::token().map_err(String::from)?;
    let labels = fetch_labels(&agent(), API, &token, repo)?;
    Ok(labels.into_iter().map(|label| label.name).collect())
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
pub fn split_labels(text: &str, known: &[Label]) -> (String, Vec<String>) {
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
    with_version(request, token, "2022-11-28")
}

/// Issue fields need a newer version of the API than the rest.
fn with_fields_headers<B>(request: RequestBuilder<B>, token: &str) -> RequestBuilder<B> {
    with_version(request, token, "2026-03-10")
}

fn with_version<B>(request: RequestBuilder<B>, token: &str, version: &str) -> RequestBuilder<B> {
    request
        .header("Accept", "application/vnd.github+json")
        .header("Authorization", format!("Bearer {token}"))
        .header("User-Agent", "sumi")
        .header("X-GitHub-Api-Version", version)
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

    fn fields(owner: &str, field: bool) -> String {
        let nodes = if field {
            r#"[{"__typename": "IssueFieldSingleSelect"},
                {"__typename": "IssueFieldDate", "name": "Start date", "fullDatabaseId": "11"},
                {"__typename": "IssueFieldDate", "name": "Target date", "fullDatabaseId": "12"}]"#
        } else {
            "[]"
        };
        format!(
            r#"{{"data": {{"viewer": {{"login": "me"}}, "repository": {{
                "owner": {{"login": "{owner}"}}, "issueFields": {{"nodes": {nodes}}}}}}}}}"#
        )
    }

    #[test]
    fn create_sends_the_due_date_with_the_issue() {
        let mut draft = Draft::new("本を返す".into(), Some(jiff::civil::date(2026, 12, 25)));
        draft.maybe_sent = false;
        let (api, server) = serve(&[
            ("200 OK", LABELS.into()),
            ("200 OK", fields("me", true)),
            ("201 Created", created(&draft)),
        ]);

        create_with(&api, "t", "me/r", &draft).unwrap();
        let requests = server.join().unwrap();
        assert!(requests[1].starts_with("POST /graphql HTTP/1.1"));
        assert!(requests[2].contains("2026-03-10"));
        assert_eq!(
            sent_json(&requests[2])["issue_field_values"],
            serde_json::json!([{"field_id": 12, "value": "2026-12-25"}])
        );
    }

    #[test]
    fn due_dates_are_set_and_cleared_alone() {
        let due = Some(jiff::civil::date(2027, 1, 5));
        let (api, server) = serve(&[
            ("200 OK", fields("me", true)),
            ("200 OK", "[]".into()),
            ("204 No Content", String::new()),
            ("404 Not Found", "{}".into()),
        ]);
        let agent = agent();
        assert_eq!(set_due(&agent, &api, "t", "me/r", 7, due), Ok(()));
        assert_eq!(set_due(&agent, &api, "t", "me/r", 7, None), Ok(()));
        // Already gone.
        assert_eq!(set_due(&agent, &api, "t", "me/r", 7, None), Ok(()));
        let requests = server.join().unwrap();
        assert!(requests[1].starts_with("POST /repos/me/r/issues/7/issue-field-values HTTP"));
        assert_eq!(
            sent_json(&requests[1]),
            serde_json::json!({"issue_field_values": [{"field_id": 12, "value": "2027-01-05"}]})
        );
        assert!(requests[2].starts_with("DELETE /repos/me/r/issues/7/issue-field-values/12 "));
    }

    #[test]
    fn the_field_is_made_on_the_users_account_only() {
        let (api, server) = serve(&[
            ("200 OK", fields("me", false)),
            ("200 OK", r#"{"id": 31, "name": "Target date"}"#.into()),
            ("200 OK", fields("team", false)),
        ]);
        let agent = agent();
        assert_eq!(due_field(&agent, &api, "t", "me/r"), Ok(31));
        // Known from then on, without asking again.
        assert_eq!(due_field(&agent, &api, "t", "Me/other"), Ok(31));
        let error = due_field(&agent, &api, "t", "team/r").unwrap_err();
        assert!(
            error.contains("team") && error.contains("Target date"),
            "{error}"
        );
        let requests = server.join().unwrap();
        assert!(requests[1].starts_with("POST /user/issue-fields HTTP/1.1"));
        assert_eq!(sent_json(&requests[1])["data_type"], "date");
    }

    #[test]
    fn due_dates_are_read_from_the_issue_fields() {
        let issue: Issue = serde_json::from_str(
            r#"{"number": 1, "title": "a", "state": "open", "labels": [],
                "issue_field_values": [
                    {"issue_field_name": "Priority", "data_type": "single_select", "value": "P1"},
                    {"issue_field_name": "Target date", "data_type": "date", "value": "2026-12-20",
                     "issue_field_id": 12, "node_id": "x"}]}"#,
        )
        .unwrap();
        assert_eq!(issue.due(), Some(jiff::civil::date(2026, 12, 20)));
        let mut issue = issue;
        issue.set_due(None);
        assert_eq!(issue.due(), None);
        assert_eq!(issue.issue_field_values.len(), 1);
    }

    #[test]
    fn create_sends_title_labels_and_marker() {
        let draft = Draft::new("直す #Dev #unknown".into(), None);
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
        let draft = Draft::new("a".into(), None);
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
        let draft = Draft::new("a".into(), None);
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
        let mut draft = Draft::new("a".into(), None);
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
    fn label_names_are_encoded_for_the_path() {
        assert_eq!(encode("good first/issue"), "good%20first%2Fissue");
        assert_eq!(encode("優先"), "%E5%84%AA%E5%85%88");
    }

    #[test]
    fn set_label_touches_only_that_label() {
        let both = r#"[{"name": "dev"}, {"name": "inbox"}]"#;
        let (api, server) = serve(&[("200 OK", both.into())]);
        assert_eq!(set_label(&api, "t", "o/r", 7, INBOX_LABEL, true), Ok(()));
        let request = &server.join().unwrap()[0];
        assert!(request.starts_with("POST /repos/o/r/issues/7/labels HTTP/1.1"));
        assert_eq!(sent_json(request), serde_json::json!({"labels": ["inbox"]}));

        let (api, server) = serve(&[("200 OK", r#"[{"name": "dev"}]"#.into())]);
        assert_eq!(set_label(&api, "t", "o/r", 7, INBOX_LABEL, false), Ok(()));
        let request = &server.join().unwrap()[0];
        assert!(request.starts_with("DELETE /repos/o/r/issues/7/labels/inbox HTTP/1.1"));
    }

    #[test]
    fn removing_a_label_that_is_already_gone_succeeds() {
        for (labels, expected) in [("[]", true), (r#"[{"name": "inbox"}]"#, false)] {
            let (api, server) = serve(&[("404 Not Found", "{}".into()), ("200 OK", labels.into())]);
            let result = set_label(&api, "t", "o/r", 7, INBOX_LABEL, false);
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
    fn a_title_changed_elsewhere_stops_the_edits_after_it() {
        let edit = Edit::All(vec![
            Edit::Title {
                from: "old".into(),
                to: "new".into(),
            },
            Edit::Label("dev".into(), true),
        ]);
        let labels = ("200 OK", r#"[{"name": "dev"}]"#.to_string());
        let (api, server) = serve(&[titled("old"), titled("new"), labels]);
        assert_eq!(edit_with(&api, "t", "o/r", 7, &edit), Ok(()));
        let requests = server.join().unwrap();
        assert!(requests[2].starts_with("POST /repos/o/r/issues/7/labels HTTP/1.1"));

        // The server answers only the check, so a second request would fail.
        let (api, server) = serve(&[titled("other")]);
        assert_eq!(
            edit_with(&api, "t", "o/r", 7, &edit),
            Err(EditError::TitleChanged("other".into()))
        );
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
