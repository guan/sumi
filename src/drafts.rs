//! Todos that have not reached GitHub yet, kept on disk until they do.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::storage::write_json;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    /// Written into the issue body, to find out whether the issue was created.
    pub id: Uuid,
    pub text: String,
    /// Taken out of the text when the todo was written, so `@tomorrow` keeps its meaning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<jiff::civil::Date>,
    /// An earlier request may have created the issue, so look for it before sending again.
    pub maybe_sent: bool,
    #[serde(skip)]
    pub sending: bool,
}

impl Draft {
    pub fn new(text: String, due: Option<jiff::civil::Date>) -> Self {
        Self {
            id: Uuid::new_v4(),
            text,
            due,
            maybe_sent: false,
            sending: false,
        }
    }

    pub fn marker(&self) -> String {
        format!("<!-- sumi:{} -->", self.id)
    }
}

fn path(dir: &Path) -> PathBuf {
    dir.join("drafts.json")
}

pub fn load(dir: &Path) -> Result<Vec<Draft>, String> {
    let path = path(dir);
    let json = match fs::read(&path) {
        Ok(json) => json,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(tr!("error.drafts_unreadable")),
    };
    serde_json::from_slice(&json).map_err(|_| {
        // Move it aside, so that the next save does not overwrite what was written.
        let broken = path.with_extension("broken.json");
        fs::rename(&path, &broken).ok();
        tr!("error.drafts_broken", path = broken.display())
    })
}

pub fn save(dir: &Path, drafts: &[Draft]) -> io::Result<()> {
    write_json(&path(dir), &drafts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drafts_survive_a_restart_and_broken_files_are_kept() {
        let dir = std::env::temp_dir().join(format!("sumi-test-{}", Uuid::new_v4()));
        assert_eq!(load(&dir), Ok(Vec::new()));

        let drafts = [
            Draft::new("牛乳を買う".into(), None),
            Draft::new("b".into(), None),
        ];
        save(&dir, &drafts).unwrap();
        save(&dir, &drafts[..1]).unwrap();
        assert_eq!(load(&dir).unwrap(), drafts[..1]);

        fs::write(path(&dir), "broken").unwrap();
        assert!(load(&dir).is_err());
        let kept = fs::read_to_string(path(&dir).with_extension("broken.json")).unwrap();
        assert_eq!(kept, "broken");
        fs::remove_dir_all(dir).unwrap();
    }
}
