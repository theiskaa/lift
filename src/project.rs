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
    pub build: Option<Build>,
    pub release: Option<Release>,
    pub migration: Option<Migration>,
    #[serde(default)]
    pub testflight: TestFlight,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestFlight {
    #[serde(default)]
    pub groups: Vec<String>,
    #[serde(default)]
    pub what_to_test: std::collections::BTreeMap<String, String>,
}

#[derive(Deserialize)]
pub struct Migration {
    #[serde(default)]
    pub review: Vec<String>,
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
        Self::parse(&text).with_context(|| format!("parse {}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Self> {
        let project: Self = toml::from_str(text)?;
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
        self.apple
            .team
            .as_deref()
            .context("set apple.team in lift.toml to identify the Apple developer team")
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Build {
    pub project: Option<PathBuf>,
    pub workspace: Option<PathBuf>,
    pub scheme: String,
    pub number: NumberPolicy,
    #[serde(default)]
    pub flutter: bool,
    pub flutter_version: Option<String>,
    #[serde(default)]
    pub dart_defines: Vec<String>,
    pub provisioning: Option<Provisioning>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NumberPolicy {
    GitCount,
    RemoteNext,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provisioning {
    pub key_id_env: String,
    pub issuer_env: String,
    pub key_dir_env: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub gate: Vec<String>,
    #[serde(default)]
    pub branches: Vec<String>,
    #[serde(default)]
    pub prepare: Vec<Vec<String>>,
    pub inspect: Option<Vec<String>>,
    pub env_file: Option<PathBuf>,
    pub latest: Option<Vec<String>>,
    #[serde(default)]
    pub latest_env: Vec<String>,
    #[serde(default)]
    pub latest_optional_env: Vec<String>,
    #[serde(default)]
    pub inspect_env: Vec<String>,
    #[serde(default)]
    pub inputs: Vec<String>,
    #[serde(default)]
    pub inspect_warnings: std::collections::BTreeMap<String, String>,
}
