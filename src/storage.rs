//! Files kept on this computer, in one directory per repository.

use std::{fs, io, path::Path, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::github::Issue;

/// Each repository has its own directory, so a draft is never sent to another one.
pub fn dir(repo: &str) -> Option<PathBuf> {
    Some(dirs::data_dir()?.join("sumi").join(repo))
}

#[derive(Default, Deserialize, Serialize)]
struct Settings {
    repo: Option<String>,
}

fn settings_path() -> Option<PathBuf> {
    Some(dirs::data_dir()?.join("sumi").join("settings.json"))
}

/// The repository chosen in the app. Unreadable settings only mean choosing again.
pub fn load_repo() -> Option<String> {
    let json = fs::read(settings_path()?).ok()?;
    serde_json::from_slice::<Settings>(&json).ok()?.repo
}

pub fn save_repo(repo: &str) -> Result<(), String> {
    let settings = Settings {
        repo: Some(repo.into()),
    };
    settings_path()
        .and_then(|path| write_json(&path, &settings).ok())
        .ok_or_else(|| {
            "選んだリポジトリを保存できませんでした。次の起動で選び直してください".into()
        })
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
    dir.join("issues.json")
}

/// The list from the last run. A missing or unreadable cache only means waiting for GitHub.
pub fn load_cache(dir: &Path) -> Option<Vec<Issue>> {
    serde_json::from_slice(&fs::read(cache_path(dir)).ok()?).ok()
}

/// Failures are ignored: GitHub has the data, so only the next start is slower.
pub fn save_cache(dir: &Path, issues: &[Issue]) {
    write_json(&cache_path(dir), &issues).ok();
}
