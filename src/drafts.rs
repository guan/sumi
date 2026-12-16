//! Todos that have not reached GitHub yet, kept on disk until they do.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    /// Written into the issue body, to find out whether the issue was created.
    pub id: Uuid,
    pub text: String,
    /// An earlier request may have created the issue, so look for it before sending again.
    pub maybe_sent: bool,
    #[serde(skip)]
    pub sending: bool,
}

impl Draft {
    pub fn new(text: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            text,
            maybe_sent: false,
            sending: false,
        }
    }

    pub fn marker(&self) -> String {
        format!("<!-- sumi:{} -->", self.id)
    }
}

/// Each repository has its own file, so a draft is never sent to another one.
pub fn path(repo: &str) -> Option<PathBuf> {
    Some(
        dirs::data_dir()?
            .join("sumi")
            .join(repo)
            .join("drafts.json"),
    )
}

pub fn load(path: &Path) -> Result<Vec<Draft>, String> {
    let json = match fs::read(path) {
        Ok(json) => json,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err("未送信のtodoを読み込めませんでした".into()),
    };
    serde_json::from_slice(&json).map_err(|_| {
        // Move it aside, so that the next save does not overwrite what was written.
        let broken = path.with_extension("broken.json");
        fs::rename(path, &broken).ok();
        format!("未送信のtodoが壊れていて読めません（{}）", broken.display())
    })
}

/// Replaces the file in one step, so that a crash leaves either the old or the new one.
pub fn save(path: &Path, drafts: &[Draft]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, serde_json::to_vec_pretty(drafts)?)?;
    fs::rename(temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drafts_survive_a_restart_and_broken_files_are_kept() {
        let dir = std::env::temp_dir().join(format!("sumi-test-{}", Uuid::new_v4()));
        let path = dir.join("o/r/drafts.json");
        assert_eq!(load(&path), Ok(Vec::new()));

        let drafts = [Draft::new("牛乳を買う".into()), Draft::new("b".into())];
        save(&path, &drafts).unwrap();
        save(&path, &drafts[..1]).unwrap();
        assert_eq!(load(&path).unwrap(), drafts[..1]);

        fs::write(&path, "broken").unwrap();
        assert!(load(&path).is_err());
        let kept = fs::read_to_string(path.with_extension("broken.json")).unwrap();
        assert_eq!(kept, "broken");
        fs::remove_dir_all(dir).unwrap();
    }
}
