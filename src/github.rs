//! GitHubからissueを読み取る。通信は呼び出した側のスレッドを止めるため、裏側で呼ぶ。

use std::{collections::HashSet, path::PathBuf, process::Command, time::Duration};

use serde::Deserialize;
use ureq::{Agent, config::RedirectAuthHeaders};

const DEFAULT_REPO: &str = "guan/todos";
const PER_PAGE: usize = 100;

#[derive(Clone, Debug, Deserialize)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    pub state: State,
    pub closed_at: Option<String>,
    pub labels: Vec<Label>,
    /// PRのときだけ入る。issueの一覧APIはPRも返す。
    pull_request: Option<serde::de::IgnoredAny>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Open,
    Closed,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Label {
    pub name: String,
}

impl Issue {
    pub fn has_label(&self, name: &str) -> bool {
        self.labels.iter().any(|label| label.name == name)
    }
}

/// 対象のリポジトリ。`SUMI_REPO`（`owner/name`）で変えられる。
pub fn repo_from_env() -> Result<String, String> {
    match std::env::var("SUMI_REPO") {
        Ok(repo) if !repo.trim().is_empty() => parse_repo(repo.trim()),
        _ => Ok(DEFAULT_REPO.into()),
    }
}

fn parse_repo(repo: &str) -> Result<String, String> {
    let valid = |part: &str| {
        !matches!(part, "" | "." | "..")
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    match repo.split_once('/') {
        Some((owner, name)) if valid(owner) && valid(name) => Ok(repo.into()),
        _ => Err("SUMI_REPO は owner/name の形で指定してください".into()),
    }
}

/// 未完了はすべて、完了は最近更新された100件までを取得する。
pub fn fetch_issues(repo: &str) -> Result<Vec<Issue>, String> {
    let token = token()?;
    let agent: Agent = Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        // リポジトリ名が変わると転送される。同じホストの間だけトークンを送る。
        .redirect_auth_headers(RedirectAuthHeaders::SameHost)
        .build()
        .into();

    let mut issues = Vec::new();
    for page in 1.. {
        let batch = fetch_page(&agent, &token, repo, "state=open", page)?;
        let last = batch.len() < PER_PAGE;
        issues.extend(batch);
        if last {
            break;
        }
    }
    let mut closed = fetch_page(&agent, &token, repo, "state=closed&sort=updated", 1)?;
    // 日時はISO 8601なので、文字列のまま比べられる。
    closed.sort_by(|a, b| b.closed_at.cmp(&a.closed_at));
    issues.extend(closed);

    Ok(tidy(issues))
}

/// PRと、取得中の変更でページをまたいで重複したissueを除く。
fn tidy(mut issues: Vec<Issue>) -> Vec<Issue> {
    let mut seen = HashSet::new();
    issues.retain(|issue| issue.pull_request.is_none() && seen.insert(issue.number));
    issues
}

fn fetch_page(
    agent: &Agent,
    token: &str,
    repo: &str,
    query: &str,
    page: usize,
) -> Result<Vec<Issue>, String> {
    let url = format!(
        "https://api.github.com/repos/{repo}/issues?{query}&per_page={PER_PAGE}&page={page}"
    );
    agent
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("Authorization", format!("Bearer {token}"))
        .header("User-Agent", "sumi")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call()
        .and_then(|mut response| response.body_mut().read_json())
        .map_err(|error| describe(&error, repo))
}

fn describe(error: &ureq::Error, repo: &str) -> String {
    match error {
        ureq::Error::StatusCode(401) => {
            "GitHubの認証に失敗しました。`gh auth login` でログインし直してください".into()
        }
        ureq::Error::StatusCode(403 | 429) => {
            "GitHubに拒否されました。権限か利用回数の上限を確認してください".into()
        }
        ureq::Error::StatusCode(404) => {
            format!("{repo} が見つからないか、読み取る権限がありません")
        }
        ureq::Error::StatusCode(code) => format!("GitHubがエラーを返しました（{code}）"),
        ureq::Error::Json(_) => "GitHubの応答を読み取れませんでした".into(),
        _ => "GitHubに接続できませんでした".into(),
    }
}

/// `GITHUB_TOKEN`、なければ `gh auth token`。エラーにもトークンを含めない。
fn token() -> Result<String, String> {
    if let Some(token) = std::env::var("GITHUB_TOKEN").ok().and_then(non_empty) {
        return Ok(token);
    }
    gh_candidates()
        .into_iter()
        .find_map(|gh| {
            let output = gh_command(gh).output().ok()?;
            output
                .status
                .success()
                .then(|| String::from_utf8(output.stdout).ok())
                .flatten()
                .and_then(non_empty)
        })
        .ok_or_else(|| {
            "GitHubのトークンがありません。`gh auth login` でログインしてください".into()
        })
}

fn non_empty(value: String) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.into())
}

fn gh_command(gh: PathBuf) -> Command {
    let mut command = Command::new(gh);
    command.args(["auth", "token", "--hostname", "github.com"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // 黒いコンソール画面を出さない（CREATE_NO_WINDOW）。
        command.creation_flags(0x0800_0000);
    }
    command
}

/// Finderから起動するとPATHが通らないため、標準の設置場所も探す。
fn gh_candidates() -> Vec<PathBuf> {
    let mut candidates = vec![PathBuf::from("gh")];
    #[cfg(not(windows))]
    {
        candidates.push("/opt/homebrew/bin/gh".into());
        candidates.push("/usr/local/bin/gh".into());
        if let Some(home) = std::env::var_os("HOME") {
            candidates.push(PathBuf::from(home).join(".local/bin/gh"));
        }
    }
    #[cfg(windows)]
    if let Some(dir) = std::env::var_os("ProgramFiles") {
        candidates.push(PathBuf::from(dir).join("GitHub CLI").join("gh.exe"));
    }
    candidates
}

#[cfg(test)]
mod tests {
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
            assert!(parse_repo(invalid).is_err(), "{invalid}");
        }
    }
}
