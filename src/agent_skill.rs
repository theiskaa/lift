use anyhow::{Context, Result, bail, ensure};
use std::{
    env, fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

pub const GUIDE: &str = include_str!("../agent-plugin/skills/lift/SKILL.md");
// A stable entry point keeps installed agents in sync when the binary is replaced.
const ENTRY: &str = "---\nname: lift\ndescription: Use the Lift CLI on macOS for local iOS release builds, project setup, build previews and TestFlight delivery.\n---\n\n# Lift\n\nRun `lift skill show` and follow the guide from the installed CLI.\n";

#[derive(clap::Subcommand)]
pub enum SkillAction {
    /// Print the agent guide bundled with this executable.
    Show,
    /// Register the bundled guide with Codex and Claude Code for this user.
    Install,
    /// Remove Lift's installed skill entries.
    Remove,
}

fn existing(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
        Ok(meta) if meta.is_file() && fs::read(path)? == ENTRY.as_bytes() => Ok(true),
        Ok(_) => bail!("a different skill already exists at {}", path.display()),
    }
}

pub fn configure(install: bool) -> Result<Vec<PathBuf>> {
    let home = PathBuf::from(env::var_os("HOME").context("HOME is unset")?);
    ensure!(home.is_absolute(), "HOME must be an absolute path");
    let claude = env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".claude"));
    ensure!(
        claude.is_absolute(),
        "CLAUDE_CONFIG_DIR must be an absolute path"
    );
    let mut entries = Vec::new();
    for base in [home.join(".agents"), claude] {
        let dir = base.join("skills/lift");
        ensure!(
            !dir.is_symlink(),
            "skill directory is a symbolic link: {}",
            dir.display()
        );
        let path = dir.join("SKILL.md");
        if entries.iter().any(|(p, _)| p == &path) {
            continue;
        }
        let present = existing(&path)?;
        entries.push((path, present));
    }
    for (path, present) in &entries {
        let dir = path.parent().unwrap();
        if install && !present {
            fs::create_dir_all(dir)?;
            let mut file = tempfile::NamedTempFile::new_in(dir)?;
            file.write_all(ENTRY.as_bytes())?;
            match file.persist_noclobber(path) {
                Ok(_) => (),
                Err(e) if e.error.kind() == ErrorKind::AlreadyExists && existing(path)? => (),
                Err(e) => return Err(e.into()),
            }
        } else if !install && *present {
            fs::remove_file(path)?;
            // The user may keep additional files alongside the entry.
            match fs::remove_dir(dir) {
                Err(e) if e.kind() == ErrorKind::DirectoryNotEmpty => (),
                other => other?,
            }
        }
    }
    Ok(entries.into_iter().map(|(path, _)| path).collect())
}
