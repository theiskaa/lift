//! Tag a delivered commit and optionally draft its release on an explicitly named GitHub repository.
use crate::{checks, delivery, store};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::Value;
use std::{
    ffi::OsStr,
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
use uuid::Uuid;

#[derive(Debug, Serialize)]
pub struct PostRelease {
    pub run: Uuid,
    pub receipt: String,
    pub version: String,
    pub build: i64,
    pub commit: String,
    pub tag: String,
    pub notes: String,
    pub github_repo: Option<String>,
    pub draft_url: Option<String>,
    pub state: &'static str,
}

pub fn tag(
    run: Uuid,
    tag: Option<&str>,
    notes: Option<&Path>,
    github_draft: Option<&str>,
    apply: bool,
) -> Result<PostRelease> {
    let check = checks::status(run)?;
    let delivery = delivery::status(run)?.context("run has no acknowledged delivery")?;
    let receipt = delivery
        .receipt
        .context("run has no acknowledged delivery")?;
    let commit = check.commit.context("run has no recorded commit")?;
    ensure!(
        check.version.as_deref() == Some(&delivery.version)
            && check.build == Some(delivery.build)
            && check.bundle == delivery.bundle,
        "delivery identity differs from the checked build"
    );
    let name = tag
        .map(str::to_owned)
        .unwrap_or_else(|| format!("ios/{}", delivery.version));
    let notes = match notes {
        Some(path) => {
            fs::read_to_string(path).with_context(|| format!("read notes at {}", path.display()))?
        }
        None => changelog(&check.checkout, &commit, &delivery.version)?,
    };
    let mut report = PostRelease {
        run,
        receipt,
        version: delivery.version,
        build: delivery.build,
        commit,
        tag: name,
        notes,
        github_repo: github_draft.map(str::to_owned),
        draft_url: None,
        state: "preview",
    };
    execute(
        &check.checkout,
        &store::db_path()?,
        OsStr::new("gh"),
        &mut report,
        apply,
    )?;
    Ok(report)
}

fn git(root: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .current_dir(root)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .stdin(Stdio::null())
        .output()
        .context("run git")?;
    ensure!(
        out.status.success(),
        "git {} failed in {}: {}",
        args[0],
        root.display(),
        String::from_utf8_lossy(&out.stderr).trim()
    );
    String::from_utf8(out.stdout).context("Git returned non-UTF-8 text")
}

fn changelog(root: &Path, commit: &str, version: &str) -> Result<String> {
    if git(
        root,
        &["ls-tree", "--name-only", commit, "--", "CHANGELOG.md"],
    )?
    .trim()
    .is_empty()
    {
        return Ok(String::new());
    }
    let text = git(root, &["show", &format!("{commit}:CHANGELOG.md")])?;
    for heading in [
        format!("iPhone and iPad [{version}]"),
        format!("iOS [{version}]"),
        format!("[{version}]"),
        version.into(),
    ] {
        let mut lines = text.lines().skip_while(|line| {
            !line.strip_prefix("## ").is_some_and(|h| {
                h == heading
                    || h.strip_prefix(&heading)
                        .is_some_and(|tail| tail.starts_with(" - "))
            })
        });
        if lines.next().is_some() {
            let body = lines
                .take_while(|line| !line.starts_with("## "))
                .filter(|line| !line.starts_with(&format!("[{version}]:")))
                .collect::<Vec<_>>()
                .join("\n");
            return Ok(body.trim().to_owned());
        }
    }
    Ok(String::new())
}

fn local_selection(root: &Path, tag: &str) -> Result<Option<String>> {
    let reference = format!("refs/tags/{tag}");
    let result = git(root, &["for-each-ref", "--format=%(refname)", &reference])?;
    if !result.lines().any(|r| r == reference) {
        return Ok(None);
    }
    Ok(Some(
        git(
            root,
            &["rev-parse", "--verify", &format!("{reference}^{{commit}}")],
        )?
        .trim()
        .to_owned(),
    ))
}

fn gh_json(gh: &OsStr, root: &Path, args: &[&str]) -> Result<Value> {
    let out = Command::new(gh)
        .current_dir(root)
        .env("GH_PROMPT_DISABLED", "1")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .context("run GitHub CLI")?;
    ensure!(
        out.status.success(),
        "GitHub lookup failed; verify repository, pushed tag, authentication and connectivity"
    );
    serde_json::from_slice(&out.stdout).context("GitHub CLI returned unreadable JSON")
}

fn remote_tag(gh: &OsStr, root: &Path, repo: &str, tag: &str) -> Result<String> {
    let mut encoded = String::new();
    for byte in tag.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            encoded.push(byte as char);
        } else {
            use std::fmt::Write;
            write!(encoded, "%{byte:02X}").unwrap();
        }
    }
    let mut path = format!("repos/{repo}/git/ref/tags/{encoded}");
    let mut seen = std::collections::HashSet::new();
    loop {
        ensure!(
            seen.insert(path.clone()) && seen.len() <= 16,
            "GitHub tag reference is cyclic or nested too deeply"
        );
        let value = gh_json(gh, root, &["api", "--hostname", "github.com", &path])?;
        let target = &value["object"];
        let sha = target["sha"].as_str().context("GitHub tag has no SHA")?;
        ensure!(
            matches!(sha.len(), 40 | 64) && sha.bytes().all(|b| b.is_ascii_hexdigit()),
            "GitHub returned an invalid SHA"
        );
        match target["type"].as_str() {
            Some("commit") => return Ok(sha.into()),
            Some("tag") => path = format!("repos/{repo}/git/tags/{sha}"),
            _ => bail!("GitHub tag does not point to a commit"),
        }
    }
}

fn find_draft(gh: &OsStr, root: &Path, repo: &str, plan: &PostRelease) -> Result<Option<String>> {
    let path = format!("repos/{repo}/releases?per_page=100");
    let pages = gh_json(
        gh,
        root,
        &[
            "api",
            "--hostname",
            "github.com",
            "--paginate",
            "--slurp",
            &path,
        ],
    )?;
    let mut found = None;
    for page in pages
        .as_array()
        .context("GitHub returned an invalid release list")?
    {
        for entry in page
            .as_array()
            .context("GitHub returned an invalid release page")?
        {
            if entry["tag_name"] != plan.tag {
                continue;
            }
            ensure!(
                found.is_none() && entry["draft"] == true,
                "an existing published or duplicate release already uses {}",
                plan.tag
            );
            ensure!(
                entry["body"].as_str().unwrap_or("").trim_end() == plan.notes.trim_end(),
                "existing GitHub draft has different notes"
            );
            found = Some(
                entry["html_url"]
                    .as_str()
                    .context("GitHub draft has no URL")?
                    .to_owned(),
            );
        }
    }
    Ok(found)
}

fn execute(
    root: &Path,
    path: &Path,
    gh: &OsStr,
    plan: &mut PostRelease,
    apply: bool,
) -> Result<()> {
    let tag = &plan.tag;
    ensure!(!tag.starts_with('-') && !tag.is_empty(), "invalid tag name");
    git(root, &["check-ref-format", &format!("refs/tags/{tag}")])?;
    ensure!(
        matches!(plan.commit.len(), 40 | 64)
            && plan.commit.bytes().all(|b| b.is_ascii_hexdigit())
            && git(
                root,
                &[
                    "rev-parse",
                    "--verify",
                    &format!("{}^{{commit}}", plan.commit)
                ]
            )?
            .trim()
                == plan.commit,
        "delivered commit is absent from checkout"
    );
    let local = local_selection(root, tag)?;
    ensure!(
        local.as_ref().is_none_or(|sha| sha == &plan.commit),
        "local tag {tag} points at a different commit"
    );
    if let Some(repo) = &plan.github_repo {
        let names = repo.split('/').collect::<Vec<_>>();
        ensure!(
            names.len() == 2
                && names.iter().all(|n| !n.is_empty()
                    && *n != "."
                    && *n != ".."
                    && n.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))),
            "GitHub repository must be OWNER/REPO"
        );
        ensure!(
            !plan.notes.trim().is_empty(),
            "supply a reviewed notes file or add a matching changelog section before requesting a draft"
        );
        ensure!(
            remote_tag(gh, root, repo, tag)? == plan.commit,
            "GitHub tag {tag} points at a different commit"
        );
        plan.draft_url = find_draft(gh, root, repo, plan)?;
    }
    if !apply {
        return Ok(());
    }
    let db = store::writer(path)?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS postrelease_tags(run TEXT NOT NULL, tag TEXT NOT NULL, receipt TEXT NOT NULL, git_commit TEXT NOT NULL,
        notes TEXT NOT NULL, repo TEXT, stage TEXT NOT NULL, url TEXT, PRIMARY KEY(run,tag));
        CREATE UNIQUE INDEX IF NOT EXISTS postrelease_remote ON postrelease_tags(repo,tag) WHERE repo IS NOT NULL;")?;
    db.execute("INSERT OR IGNORE INTO postrelease_tags(run,tag,receipt,git_commit,notes,stage) VALUES(?1,?2,?3,?4,?5,'intent')",params![plan.run.to_string(),tag,plan.receipt,plan.commit,plan.notes])?;
    let (stored_notes,stored_repo,stage):(String,Option<String>,String)=db.query_row("SELECT notes,repo,stage FROM postrelease_tags WHERE run=?1 AND tag=?2 AND receipt=?3 AND git_commit=?4",
        params![plan.run.to_string(),tag,plan.receipt,plan.commit],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?.context("post-release record conflicts with this delivery")?;
    ensure!(
        stored_repo.is_none() || plan.github_repo.is_none() || stored_repo == plan.github_repo,
        "a GitHub draft for this tag was already requested in another repository"
    );
    ensure!(
        stored_repo.is_none() || stored_notes == plan.notes,
        "notes differ from the earlier GitHub draft request"
    );
    if local.is_none() {
        // A concurrent writer can install the identical ref, but an existing tag is never moved.
        if let Err(error) = git(root, &["tag", "--no-sign", tag, &plan.commit])
            && local_selection(root, tag)?.as_ref() != Some(&plan.commit)
        {
            return Err(error);
        }
    }
    if let Some(repo) = &plan.github_repo {
        if plan.draft_url.is_none() {
            ensure!(
                stage != "draft_pending" && stage != "drafted",
                "a previous draft request is awaiting reconciliation; inspect the repository before retrying"
            );
            let changed=db.execute("UPDATE postrelease_tags SET repo=?3,notes=?4,stage='draft_pending' WHERE run=?1 AND tag=?2 AND stage IN ('intent','tagged')",params![plan.run.to_string(),tag,repo,plan.notes])?;
            ensure!(
                changed == 1,
                "a draft request for this tag is already active"
            );
            let cmd = Command::new(gh)
                .current_dir(root)
                .env("GH_PROMPT_DISABLED", "1")
                .args([
                    "release",
                    "create",
                    tag,
                    "--repo",
                    &format!("github.com/{repo}"),
                    "--draft",
                    "--verify-tag",
                    "--target",
                    &plan.commit,
                    "--latest=false",
                    "--title",
                    tag,
                    "--notes-file",
                    "-",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            if cmd.is_err() {
                db.execute(
                    "UPDATE postrelease_tags SET stage='tagged' WHERE run=?1 AND tag=?2",
                    params![plan.run.to_string(), tag],
                )?;
            }
            let mut cmd = cmd.context("start GitHub CLI to create the draft")?;
            let written = cmd
                .stdin
                .take()
                .context("open release notes input")?
                .write_all(plan.notes.as_bytes());
            let status = cmd.wait()?;
            written?;
            ensure!(
                status.success(),
                "GitHub draft creation returned no acknowledgement; check and retry to reconcile"
            );
            plan.draft_url = find_draft(gh, root, repo, plan)?;
            ensure!(
                plan.draft_url.is_some(),
                "GitHub has not yet confirmed the draft"
            );
        }
        ensure!(
            remote_tag(gh, root, repo, tag)? == plan.commit,
            "GitHub tag moved during draft creation; review the draft"
        );
        db.execute("UPDATE postrelease_tags SET repo=?3,notes=?4,stage='drafted',url=?5 WHERE run=?1 AND tag=?2",params![plan.run.to_string(),tag,repo,plan.notes,plan.draft_url])?;
        plan.state = "drafted";
    } else {
        db.execute(
            "UPDATE postrelease_tags SET stage='tagged' WHERE run=?1 AND tag=?2 AND stage='intent'",
            params![plan.run.to_string(), tag],
        )?;
        plan.state = "tagged";
    }
    Ok(())
}

#[cfg(test)]
mod tests;
