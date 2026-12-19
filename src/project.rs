use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use uuid::Uuid;

#[derive(Deserialize)]
pub struct Project {
    pub schema: u32,
    pub id: Uuid,
    pub name: String,
    pub apple: Apple,
    #[serde(default)]
    pub inspect: InspectRules,
}

#[derive(Deserialize)]
pub struct Apple {
    pub bundle: String,
    pub team: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InspectRules {
    /// When supplied, the archive must contain exactly these extension IDs.
    pub extensions: Option<BTreeSet<String>>,
    pub version: Option<String>,
    pub build: Option<String>,
}

impl Project {
    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        let project: Self =
            toml::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
        ensure!(
            project.schema == 1,
            "unsupported manifest schema {}",
            project.schema
        );
        ensure!(
            !project.name.trim().is_empty() && !project.apple.bundle.trim().is_empty(),
            "manifest requires a project name and Apple bundle ID"
        );
        if let Some(team) = &project.apple.team {
            ensure!(!team.trim().is_empty(), "apple.team is empty");
        }
        Ok(project)
    }

    pub fn team(&self) -> Result<&str> {
        self.apple.team.as_deref().context(
            "set apple.team in lift.toml to identify the owner of these historical uploads",
        )
    }
}

pub fn manifest_path(explicit: Option<&Path>, cwd: &Path) -> Option<PathBuf> {
    if let Some(path) = explicit {
        return Some(if path.is_dir() {
            path.join("lift.toml")
        } else {
            path.to_owned()
        });
    }
    cwd.ancestors()
        .map(|dir| dir.join("lift.toml"))
        .find(|p| p.is_file())
}
