//! Logging in to GitHub. Tokens are kept in the OS keychain, never in files, logs or errors.

use std::{
    path::PathBuf,
    process::Command,
    sync::{LazyLock, Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::github;

/// The GitHub App used to log in with the browser. Neither value is secret.
/// While the client ID is empty, only the GitHub CLI is offered.
const CLIENT_ID: &str = "Iv23lislcYUaD64YXd8f";
const APP_SLUG: &str = "sumi-todo";
const WEB: &str = "https://github.com";

/// Refresh a little early, so a token does not expire on its way to GitHub.
const EXPIRY_MARGIN: u64 = 5 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Environment,
    Browser,
    GitHubCli,
}

#[derive(Debug, PartialEq, Eq)]
pub enum AuthError {
    SignedOut,
    /// There may be a saved login, but the OS did not let us read it.
    Locked,
    Failed(String),
}

impl From<AuthError> for String {
    fn from(error: AuthError) -> Self {
        match error {
            AuthError::SignedOut => tr!("error.signed_out"),
            AuthError::Locked => tr!("error.login_unreadable"),
            AuthError::Failed(message) => message,
        }
    }
}

/// Shown to the user, who types `user_code` on GitHub while we poll with `device_code`.
#[derive(Clone, Deserialize)]
pub struct DeviceCode {
    device_code: String,
    pub user_code: String,
    /// Seconds to wait between polls.
    pub interval: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Poll {
    Pending,
    /// Poll no more often than this many seconds from now on.
    SlowDown(u64),
    Done,
    Failed(String),
}

pub fn browser_login_available() -> bool {
    !CLIENT_ID.is_empty()
}

pub fn device_url() -> String {
    format!("{WEB}/login/device")
}

/// Where to let the app use a repository. Logging in alone does not give it access.
pub fn install_url() -> String {
    format!("{WEB}/apps/{APP_SLUG}/installations/new")
}

static LOGIN: LazyLock<BrowserLogin> =
    LazyLock::new(|| BrowserLogin::new(WEB.into(), Box::new(Keychain)));

pub fn begin_login() -> Result<DeviceCode, String> {
    LOGIN.begin()
}

pub fn poll_login(code: &DeviceCode) -> Poll {
    LOGIN.poll(code)
}

pub fn forget_login() {
    LOGIN.forget();
}

/// The login in use, without reading the keychain or waiting for GitHub. `None` if unknown.
pub fn source() -> Option<Source> {
    if std::env::var("GITHUB_TOKEN")
        .ok()
        .and_then(non_empty)
        .is_some()
    {
        return Some(Source::Environment);
    }
    if !browser_login_available() {
        return Some(Source::GitHubCli);
    }
    let current = LOGIN.login.try_lock().ok()?;
    Some(match current.as_ref()? {
        Some(_) => Source::Browser,
        None => Source::GitHubCli,
    })
}

/// Drops the browser login if GitHub refused this token.
pub fn reject(token: &str) {
    LOGIN.reject(token);
}

/// `GITHUB_TOKEN`, then the browser login, then `gh auth token`.
pub fn token() -> Result<(String, Source), AuthError> {
    if let Some(token) = std::env::var("GITHUB_TOKEN").ok().and_then(non_empty) {
        return Ok((token, Source::Environment));
    }
    if browser_login_available()
        && let Some(token) = LOGIN.token()?
    {
        return Ok((token, Source::Browser));
    }
    gh_token()
        .map(|token| (token, Source::GitHubCli))
        .ok_or(AuthError::SignedOut)
}

/// Where the login is kept between runs.
trait Store: Send + Sync {
    fn load(&self) -> Result<Option<String>, AuthError>;
    fn save(&self, value: &str) -> Result<(), String>;
    /// Works even if the login cannot be read.
    fn delete(&self);
}

struct Keychain;

impl Keychain {
    const SERVICE: &str = "sumi";
    const ACCOUNT: &str = "github.com";

    fn entry() -> keyring::Result<keyring::Entry> {
        keyring::Entry::new(Self::SERVICE, Self::ACCOUNT)
    }
}

impl Store for Keychain {
    fn load(&self) -> Result<Option<String>, AuthError> {
        match Self::entry().and_then(|entry| entry.get_password()) {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(AuthError::Locked),
        }
    }

    fn save(&self, value: &str) -> Result<(), String> {
        Self::entry()
            .and_then(|entry| entry.set_password(value))
            .map_err(|_| tr!("error.login_unsaved"))
    }

    /// `keyring` reads the login before deleting it, so macOS would ask for permission again, and
    /// a login that cannot be read could never be replaced. This command does not read it.
    #[cfg(target_os = "macos")]
    fn delete(&self) {
        Command::new("/usr/bin/security")
            .args(["delete-generic-password", "-s", Self::SERVICE])
            .args(["-a", Self::ACCOUNT])
            .output()
            .ok();
    }

    #[cfg(not(target_os = "macos"))]
    fn delete(&self) {
        Self::entry()
            .and_then(|entry| entry.delete_credential())
            .ok();
    }
}

/// Does not implement `Debug`, so tokens cannot be printed by accident.
#[derive(Clone, Serialize, Deserialize)]
struct Login {
    access_token: String,
    /// Seconds since the Unix epoch. `None` if the token does not expire.
    expires_at: Option<u64>,
    refresh_token: Option<String>,
}

impl Login {
    fn is_fresh(&self) -> bool {
        self.expires_at
            .is_none_or(|expires_at| now() + EXPIRY_MARGIN < expires_at)
    }
}

/// GitHub answers 200 even for errors.
#[derive(Deserialize)]
struct TokenResponse {
    access_token: Option<String>,
    expires_in: Option<u64>,
    refresh_token: Option<String>,
    error: Option<String>,
    interval: Option<u64>,
}

impl TokenResponse {
    fn login(self) -> Option<Login> {
        Some(Login {
            access_token: self.access_token?,
            expires_at: self.expires_in.map(|seconds| now() + seconds),
            refresh_token: self.refresh_token,
        })
    }
}

struct BrowserLogin {
    web: String,
    store: Box<dyn Store>,
    /// `None` until read from the store. The lock also keeps refreshes one at a time,
    /// because each refresh token works only once.
    login: Mutex<Option<Option<Login>>>,
}

impl BrowserLogin {
    fn new(web: String, store: Box<dyn Store>) -> Self {
        Self {
            web,
            store,
            login: Mutex::new(None),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<Option<Login>>> {
        self.login.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn load(&self) -> Result<Option<Login>, AuthError> {
        let saved = self.store.load()?;
        // A damaged login is as good as none: logging in again replaces it.
        Ok(saved.and_then(|json| serde_json::from_str(&json).ok()))
    }

    fn save(&self, login: &Login) -> Result<(), String> {
        let json = serde_json::to_string(login).map_err(|_| tr!("error.login_unsaved"))?;
        self.store.save(&json)
    }

    fn post<T: DeserializeOwned>(&self, path: &str, form: &[(&str, &str)]) -> Result<T, String> {
        github::agent()
            .post(format!("{}{path}", self.web))
            .header("Accept", "application/json")
            .header("User-Agent", "sumi")
            .send_form(form.iter().copied())
            .and_then(|mut response| response.body_mut().read_json())
            .map_err(|error| match error {
                ureq::Error::StatusCode(_) | ureq::Error::Json(_) => {
                    tr!("error.login_not_started")
                }
                _ => tr!("error.offline"),
            })
    }

    fn begin(&self) -> Result<DeviceCode, String> {
        self.post("/login/device/code", &[("client_id", CLIENT_ID)])
    }

    fn poll(&self, code: &DeviceCode) -> Poll {
        let response: Result<TokenResponse, _> = self.post(
            "/login/oauth/access_token",
            &[
                ("client_id", CLIENT_ID),
                ("device_code", &code.device_code),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ],
        );
        // The code stays valid for a while, so a lost connection is worth another try.
        let Ok(response) = response else {
            return Poll::Pending;
        };
        match response.error.as_deref() {
            Some("authorization_pending") => Poll::Pending,
            Some("slow_down") => Poll::SlowDown(response.interval.unwrap_or(code.interval + 5)),
            Some("expired_token") => Poll::Failed(tr!("error.code_expired")),
            Some("access_denied") => Poll::Failed(tr!("error.login_cancelled")),
            Some(_) => Poll::Failed(tr!("error.login_failed")),
            None => {
                let Some(login) = response.login() else {
                    return Poll::Failed(tr!("error.login_failed"));
                };
                let mut current = self.lock();
                if let Err(message) = self.save(&login) {
                    return Poll::Failed(message);
                }
                *current = Some(Some(login));
                Poll::Done
            }
        }
    }

    fn token(&self) -> Result<Option<String>, AuthError> {
        let mut current = self.lock();
        if current.is_none() {
            *current = Some(self.load()?);
        }
        let stale = |login: &Login| !login.is_fresh();
        if current.iter().flatten().any(stale) {
            // Another window of the app may have refreshed it already.
            let mut login = self.load()?;
            if let Some(old) = login.take_if(|login| !login.is_fresh()) {
                login = self.refresh(&old).map_err(AuthError::Failed)?;
            }
            *current = Some(login);
        }
        Ok(current
            .iter()
            .flatten()
            .next()
            .map(|l| l.access_token.clone()))
    }

    /// Returns `None` if the user has to log in again.
    fn refresh(&self, old: &Login) -> Result<Option<Login>, String> {
        let refreshed = match &old.refresh_token {
            Some(refresh_token) => self
                .post::<TokenResponse>(
                    "/login/oauth/access_token",
                    &[
                        ("client_id", CLIENT_ID),
                        ("grant_type", "refresh_token"),
                        ("refresh_token", refresh_token),
                    ],
                )?
                .login(),
            None => None,
        };
        match &refreshed {
            // If saving fails, this run still works, and the next one asks to log in again.
            Some(login) => self.save(login).unwrap_or_default(),
            None => self.store.delete(),
        }
        Ok(refreshed)
    }

    fn forget(&self) {
        let mut current = self.lock();
        self.store.delete();
        *current = Some(None);
    }

    fn reject(&self, token: &str) {
        let refused = |login: &Login| login.access_token == token;
        if self.lock().iter().flatten().any(refused) {
            self.forget();
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs()
}

fn gh_token() -> Option<String> {
    gh_candidates().into_iter().find_map(|gh| {
        let output = gh_command(gh).output().ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8(output.stdout).ok())
            .flatten()
            .and_then(non_empty)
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
        // Do not flash a console window (CREATE_NO_WINDOW).
        command.creation_flags(0x0800_0000);
    }
    command
}

/// Apps launched from Finder do not inherit the shell's PATH, so try the standard locations too.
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
    use std::sync::Arc;

    use super::*;
    use crate::github::tests::serve;

    #[derive(Clone, Default)]
    struct Memory(Arc<Mutex<Option<String>>>);

    impl Store for Memory {
        fn load(&self) -> Result<Option<String>, AuthError> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn save(&self, value: &str) -> Result<(), String> {
            *self.0.lock().unwrap() = Some(value.into());
            Ok(())
        }
        fn delete(&self) {
            *self.0.lock().unwrap() = None;
        }
    }

    fn saved(expires_at: u64) -> Memory {
        let login = Login {
            access_token: "old".into(),
            expires_at: Some(expires_at),
            refresh_token: Some("r1".into()),
        };
        Memory(Arc::new(Mutex::new(serde_json::to_string(&login).ok())))
    }

    fn ok(json: &str) -> (&'static str, String) {
        ("200 OK", json.into())
    }

    #[test]
    fn device_login_waits_for_approval_and_saves() {
        let (web, server) = serve(&[
            ok(r#"{"device_code": "d", "user_code": "AB-CD", "interval": 5, "expires_in": 900}"#),
            ok(r#"{"error": "authorization_pending"}"#),
            ok(r#"{"error": "slow_down", "interval": 10}"#),
            ok(r#"{"access_token": "new", "expires_in": 28800, "refresh_token": "r"}"#),
        ]);
        let store = Memory::default();
        let login = BrowserLogin::new(web, Box::new(store.clone()));
        assert_eq!(login.token(), Ok(None));

        let code = login.begin().unwrap();
        assert_eq!(code.user_code, "AB-CD");
        assert_eq!(login.poll(&code), Poll::Pending);
        assert_eq!(login.poll(&code), Poll::SlowDown(10));
        assert_eq!(login.poll(&code), Poll::Done);
        assert_eq!(login.token(), Ok(Some("new".into())));
        assert!(store.load().unwrap().unwrap().contains("new"));

        let requests = server.join().unwrap();
        assert!(requests[0].starts_with("POST /login/device/code"));
        assert!(requests[1].contains("device_code=d"));
    }

    #[test]
    fn login_that_cannot_be_read_can_be_replaced() {
        /// Like a login saved by an older version that macOS does not let this one read.
        struct Locked(Memory);

        impl Store for Locked {
            fn load(&self) -> Result<Option<String>, AuthError> {
                let saved = self.0.load()?;
                if saved.as_deref() == Some("locked") {
                    return Err(AuthError::Locked);
                }
                Ok(saved)
            }
            fn save(&self, value: &str) -> Result<(), String> {
                self.load().map_err(String::from)?;
                self.0.save(value)
            }
            fn delete(&self) {
                self.0.delete();
            }
        }

        let (web, server) = serve(&[
            ok(r#"{"device_code": "d", "user_code": "AB-CD", "interval": 5}"#),
            ok(r#"{"access_token": "new"}"#),
        ]);
        let store = Memory::default();
        store.save("locked").unwrap();
        let login = BrowserLogin::new(web, Box::new(Locked(store)));
        assert_eq!(login.token(), Err(AuthError::Locked));
        login.forget();
        assert_eq!(login.token(), Ok(None));
        let code = login.begin().unwrap();
        assert_eq!(login.poll(&code), Poll::Done);
        assert_eq!(login.token(), Ok(Some("new".into())));
        server.join().unwrap();
    }

    #[test]
    fn expired_token_is_refreshed_once() {
        let (web, server) = serve(&[ok(
            r#"{"access_token": "new", "expires_in": 28800, "refresh_token": "r2"}"#,
        )]);
        let store = saved(now());
        let login = BrowserLogin::new(web, Box::new(store.clone()));
        assert_eq!(login.token(), Ok(Some("new".into())));
        assert_eq!(login.token(), Ok(Some("new".into())));
        assert!(store.load().unwrap().unwrap().contains("r2"));
        assert!(server.join().unwrap()[0].contains("refresh_token=r1"));
    }

    #[test]
    fn login_is_dropped_only_when_github_refuses_it() {
        let (web, server) = serve(&[ok(r#"{"error": "bad_refresh_token"}"#)]);
        let store = saved(now());
        let login = BrowserLogin::new(web, Box::new(store.clone()));
        assert_eq!(login.token(), Ok(None));
        assert_eq!(store.load(), Ok(None));
        server.join().unwrap();

        // Being offline says nothing about the login.
        let store = saved(now());
        let login = BrowserLogin::new("http://127.0.0.1:1".into(), Box::new(store.clone()));
        assert!(login.token().is_err());
        assert!(store.load().unwrap().is_some());

        let store = saved(now() + 28800);
        let login = BrowserLogin::new(String::new(), Box::new(store.clone()));
        assert_eq!(login.token(), Ok(Some("old".into())));
        login.reject("another");
        assert!(store.load().unwrap().is_some());
        login.reject("old");
        assert_eq!(store.load(), Ok(None));
        assert_eq!(login.token(), Ok(None));
    }
}
