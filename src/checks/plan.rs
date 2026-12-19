use crate::project::{NumberPolicy, Project};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Serialize)]
pub struct BuildPlan {
    pub project: String,
    pub checkout: PathBuf,
    pub scheme: String,
    pub steps: Vec<(&'static str, String)>,
}

pub fn plan(manifest: &Path, checkout: &Path) -> Result<BuildPlan> {
    let p = Project::load(manifest)?;
    let build = p.build.as_ref().context("missing [build] in lift.toml")?;
    let release = p
        .release
        .as_ref()
        .context("missing [release] in lift.toml")?;
    let checkout = checkout.canonicalize()?;
    ensure!(checkout.is_dir(), "choose a checkout directory");
    let numbering = match build.number {
        NumberPolicy::GitCount => "the number of Git commits",
        NumberPolicy::RemoteNext => "the highest remote and reserved numbers",
    };
    let mut steps = vec![(
        "Preflight",
        format!("Check the working tree and build tools. Choose a build number using {numbering}."),
    )];
    if build.flutter {
        steps.push((
            "Flutter",
            "Clone the selected commit and resolve Flutter packages.".into(),
        ));
    }
    steps.push((
        "Gate",
        "Run this app’s required checks before building.".into(),
    ));
    if release.prepare.len() == 1 {
        steps.push(("Prepare", "Run the configured preparation command.".into()));
    } else if !release.prepare.is_empty() {
        steps.push((
            "Prepare",
            format!(
                "Run {} configured preparation commands.",
                release.prepare.len()
            ),
        ));
    }
    if build.flutter {
        steps.push((
            "Configure",
            "Prepare Flutter release settings for Xcode.".into(),
        ));
    }
    steps.push((
        "Archive",
        format!(
            "Build the {} scheme with Xcode and create an iOS archive.",
            build.scheme
        ),
    ));
    steps.push((
        "Inspect",
        if release.inspect.is_some() {
            "Check the app, its extensions and debug symbols, then run the app’s own archive checks."
        } else {
            "Inspect archive contents and debug symbols."
        }
        .into(),
    ));
    steps.push((
        "Seal",
        "Save the verified archive and record its checksum for a later upload.".into(),
    ));
    Ok(BuildPlan {
        project: p.name,
        checkout,
        scheme: build.scheme.clone(),
        steps,
    })
}
