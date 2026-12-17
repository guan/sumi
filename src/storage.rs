//! Files kept on this computer, in one directory per repository.

use std::{fs, io, path::Path, path::PathBuf};

use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};

use crate::{
    github::Issue,
    settings::{Appearance, Preferences, TextSize},
};

const CACHE: &str = "issues.json";
/// Which pages the web view has on disk.
pub const PAGES: &str = "pages.json";

/// Each repository has its own directory, so a draft is never sent to another one.
pub fn dir(repo: &str) -> Option<PathBuf> {
    Some(dirs::data_dir()?.join("sumi").join(repo))
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Settings {
    #[serde(deserialize_with = "lenient")]
    repo: Option<String>,
    #[serde(deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    appearance: Option<Appearance>,
    #[serde(deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    language: Option<String>,
    #[serde(deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    text_size: Option<TextSize>,
    #[serde(deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    no_prefetch: Option<bool>,
    #[serde(deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    logged_out: Option<bool>,
}

/// One value that cannot be read must not lose the others.
fn lenient<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).ok())
}

fn settings_path() -> Option<PathBuf> {
    Some(dirs::data_dir()?.join("sumi").join("settings.json"))
}

/// Unreadable settings only mean choosing again.
fn load_settings(path: &Path) -> Settings {
    fs::read(path)
        .ok()
        .and_then(|json| serde_json::from_slice(&json).ok())
        .unwrap_or_default()
}

fn change_settings(change: impl FnOnce(&mut Settings)) -> Option<()> {
    let path = settings_path()?;
    let mut settings = load_settings(&path);
    change(&mut settings);
    write_json(&path, &settings).ok()
}

/// The repository chosen in the app.
pub fn load_repo() -> Option<String> {
    load_settings(&settings_path()?).repo
}

pub fn save_repo(repo: &str) -> Result<(), String> {
    change_settings(|settings| settings.repo = Some(repo.into()))
        .ok_or_else(|| tr!("error.repo_unsaved"))
}

pub fn load_preferences() -> Preferences {
    let Settings {
        appearance,
        language,
        text_size,
        no_prefetch,
        logged_out,
        ..
    } = settings_path()
        .map(|path| load_settings(&path))
        .unwrap_or_default();
    Preferences {
        appearance,
        language,
        text_size,
        no_prefetch: no_prefetch == Some(true),
        logged_out: logged_out == Some(true),
    }
}

pub fn save_preferences(preferences: &Preferences) -> Result<(), String> {
    change_settings(|settings| {
        settings.appearance = preferences.appearance;
        settings.language = preferences.language.clone();
        settings.text_size = preferences.text_size;
        settings.no_prefetch = preferences.no_prefetch.then_some(true);
        settings.logged_out = preferences.logged_out.then_some(true);
    })
    .ok_or_else(|| tr!("error.settings_unsaved"))
}

/// Replaces the file in one step, so that a crash leaves either the old or the new one.
pub fn write_json(path: &Path, value: &impl Serialize) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, serde_json::to_vec(value)?)?;
    fs::rename(temporary, path)
}

fn cache_path(dir: &Path) -> PathBuf {
    dir.join(CACHE)
}

/// The list from the last run. A missing or unreadable cache only means waiting for GitHub.
pub fn load_cache(dir: &Path) -> Option<Vec<Issue>> {
    serde_json::from_slice(&fs::read(cache_path(dir)).ok()?).ok()
}

/// Failures are ignored: GitHub has the data, so only the next start is slower.
pub fn save_cache(dir: &Path, issues: &[Issue]) {
    write_json(&cache_path(dir), &issues).ok();
}

/// Removes what was read from GitHub for every repository. Todos that were not sent yet stay.
pub fn forget_caches() {
    if let Some(dir) = dirs::data_dir() {
        forget_caches_in(&dir.join("sumi"));
    }
}

fn forget_caches_in(dir: &Path) {
    let inside = |dir: &Path| fs::read_dir(dir).into_iter().flatten().flatten();
    for repo in inside(dir).flat_map(|owner| inside(&owner.path())) {
        for name in [CACHE, PAGES] {
            fs::remove_file(repo.path().join(name)).ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forgetting_keeps_drafts_and_settings() {
        let dir = std::env::temp_dir().join(format!("sumi-{}", uuid::Uuid::new_v4()));
        let repo = dir.join("o").join("r");
        fs::create_dir_all(&repo).unwrap();
        fs::write(dir.join("settings.json"), "{}").unwrap();
        for name in [CACHE, PAGES, "drafts.json"] {
            fs::write(repo.join(name), "[]").unwrap();
        }
        forget_caches_in(&dir);
        assert!(!repo.join(CACHE).exists() && !repo.join(PAGES).exists());
        assert!(repo.join("drafts.json").exists() && dir.join("settings.json").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn one_unreadable_setting_does_not_lose_the_others() {
        let read = |json| serde_json::from_str::<Settings>(json).unwrap();
        // From before there were other settings.
        let old = read(r#"{"repo": "o/r"}"#);
        assert_eq!(old.repo.as_deref(), Some("o/r"));
        assert_eq!(old.appearance, None);

        let odd = read(r#"{"repo": "o/r", "appearance": "sepia", "language": "ja", "new": 1}"#);
        assert_eq!(odd.repo.as_deref(), Some("o/r"));
        assert_eq!(odd.appearance, None);
        assert_eq!(odd.language.as_deref(), Some("ja"));
    }
}
