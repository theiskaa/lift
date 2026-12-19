use std::{
    env,
    io::{self, IsTerminal, Write},
    path::PathBuf,
    process::ExitCode,
};

use anyhow::{Context, Result};
use clap::{CommandFactory, Parser, Subcommand};
use lift::{
    archive, checks, codemagic, history, library, onboarding,
    project::{Project, manifest_path},
    store,
};
use serde::Serialize;

#[derive(Parser)]
#[command(version, about = "Build and inspect iOS release archives on this Mac")]
struct Cli {
    /// Project directory, lift.toml, or saved project ID.
    #[arg(long, global = true, value_name = "PATH")]
    project: Option<PathBuf>,
    /// Emit JSON. Piped command output also defaults to JSON.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Option<Action>,
}

#[derive(Subcommand)]
enum Action {
    /// Show saved projects and discover manifests in their folders.
    Projects {
        #[command(subcommand)]
        action: Option<ProjectAction>,
    },
    /// Detect an iOS target and preview its manifest.
    Init {
        #[command(flatten)]
        options: onboarding::Options,
        #[arg(long)]
        apply: bool,
    },
    /// Check local prerequisites without running release hooks.
    Doctor {
        #[arg(long)]
        checkout: Option<PathBuf>,
    },
    /// Inspect the archived app, embedded iOS extensions and matching debug symbols.
    Inspect { archive: PathBuf },
    /// Build an iOS archive and stop after inspection.
    Testflight {
        #[arg(long, required = true)]
        check: bool,
        /// Follow this run later with lift status RUN --follow.
        #[arg(long)]
        detach: bool,
        /// Source checkout when using an external manifest.
        #[arg(long)]
        checkout: Option<PathBuf>,
        /// Repeating a request with this UUID returns its original run.
        #[arg(long)]
        request_id: Option<uuid::Uuid>,
    },
    /// Show the durable state and events for a check run.
    Status {
        run: uuid::Uuid,
        #[arg(long)]
        follow: bool,
    },
    /// Verify the saved archive against the seal from its check.
    Verify { run: uuid::Uuid },
    #[command(name = "__check-worker", hide = true)]
    Worker {
        id: uuid::Uuid,
        manifest: PathBuf,
        checkout: PathBuf,
    },
    /// List checks and historical uploads, newest first.
    Runs,
    /// Preview or apply an import.
    Import {
        #[command(subcommand)]
        source: Source,
    },
}

#[derive(Subcommand)]
enum Source {
    /// Translate one local or historical Codemagic workflow.
    Codemagic(Box<codemagic::ImportOptions>),
    /// Read legacy upload receipts by their TSV header.
    History {
        file: PathBuf,
        /// Save the entire import in one transaction.
        #[arg(long)]
        apply: bool,
    },
}

#[derive(Subcommand)]
enum ProjectAction {
    /// Save this directory and scan it for projects.
    Add { root: PathBuf },
    /// Refresh the saved roots, including nested checkouts.
    Scan,
    /// Reconnect a saved project to its manifest.
    Locate { id: uuid::Uuid, path: PathBuf },
    /// Preview a registry merge of two IDs for one Apple destination.
    Merge {
        old: uuid::Uuid,
        #[arg(long)]
        into: uuid::Uuid,
        #[arg(long)]
        apply: bool,
    },
}

fn show_library(json: bool, root: Option<&std::path::Path>) -> Result<()> {
    let lib = library::scan(root)?;
    output(json, &lib, |out| {
        if lib.projects.is_empty() {
            writeln!(
                out,
                "No saved projects. Add a folder with lift projects add PATH."
            )?;
        }
        for p in &lib.projects {
            writeln!(out, "{}  {}  {}", p.id, p.name, p.bundle)?;
            for c in &p.checkouts {
                writeln!(
                    out,
                    "  {}{}",
                    c.path.display(),
                    if c.available { "" } else { " (unavailable)" }
                )?;
            }
        }
        for path in &lib.codemagic {
            writeln!(out, "Codemagic  {}", path.display())?;
        }
        for msg in &lib.issues {
            writeln!(out, "{msg}")?;
        }
        Ok(())
    })
}
fn output<T: Serialize>(
    json: bool,
    value: &T,
    human: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> Result<()> {
    let mut out = io::stdout().lock();
    if json {
        serde_json::to_writer_pretty(&mut out, value)?;
        writeln!(out)?;
    } else {
        human(&mut out)?;
    }
    Ok(())
}

fn execute(cli: Cli, json: bool) -> Result<()> {
    let Some(action) = cli.command else {
        Cli::command().print_help()?;
        return Ok(());
    };
    if let Action::Worker {
        id,
        manifest,
        checkout,
    } = &action
    {
        if let Err(err) = checks::worker(*id, manifest, checkout) {
            let _ = writeln!(io::stdout().lock(), "{err:#}");
            return Err(err);
        }
        return Ok(());
    }
    let cwd = env::current_dir()?;
    let id = cli
        .project
        .as_deref()
        .filter(|p| !p.exists())
        .and_then(|p| p.to_str()?.parse::<uuid::Uuid>().ok());
    let selection = || -> Result<Option<PathBuf>> {
        if let Some(id) = id {
            return Ok(Some(library::resolve(id, &cwd)?));
        }
        Ok(manifest_path(cli.project.as_deref(), &cwd))
    };
    let root = || -> Result<PathBuf> {
        if let Some(id) = id {
            return Ok(library::resolve(id, &cwd)?
                .parent()
                .context("manifest has no directory")?
                .into());
        }
        let p = cli.project.as_deref().unwrap_or(&cwd);
        let p = if p.file_name().is_some_and(|n| n == "lift.toml") {
            p.parent().unwrap_or(&cwd)
        } else {
            p
        };
        let p = p.canonicalize()?;
        anyhow::ensure!(p.is_dir(), "choose a project directory");
        Ok(p)
    };
    let load_project = || selection()?.as_deref().map(Project::load).transpose();
    match action {
        Action::Worker { .. } => unreachable!(),
        Action::Projects { action } => match action {
            None | Some(ProjectAction::Scan) => show_library(json, None),
            Some(ProjectAction::Add { root }) => show_library(json, Some(&root)),
            Some(ProjectAction::Locate { id, path }) => {
                let p = library::locate(id, &path)?;
                output(json, &p, |out| {
                    writeln!(out, "Located {id} at {}", p.display())
                })
            }
            Some(ProjectAction::Merge { old, into, apply }) => {
                let r = library::merge(old, into, apply)?;
                output(json, &r, |out| {
                    writeln!(
                        out,
                        "{} {} into {} · {}",
                        if apply { "Merged" } else { "Preview" },
                        r.from,
                        r.into,
                        r.destination
                    )?;
                    writeln!(out, "{} checks, {} uploads", r.checks, r.uploads)?;
                    for p in &r.checkouts {
                        writeln!(out, "  {}", p.display())?;
                    }
                    Ok(())
                })
            }
        },
        Action::Init { options, apply } => {
            let r = onboarding::init(&root()?, &options, apply)?;
            output(json, &r, |out| {
                writeln!(
                    out,
                    "{} {}\n{}",
                    if apply { "Created" } else { "Preview" },
                    r.path.display(),
                    r.manifest
                )
            })
        }
        Action::Doctor { checkout } => {
            let manifest = selection()?
                .context("no lift.toml; use lift init or lift import codemagic")?
                .canonicalize()?;
            let checkout = checkout
                .unwrap_or_else(|| manifest.parent().unwrap().into())
                .canonicalize()?;
            let d = onboarding::doctor(&manifest, &checkout)?;
            output(json, &d, |out| {
                writeln!(out, "{}", d.project)?;
                for f in &d.findings {
                    writeln!(
                        out,
                        "  {:<5} {:<10} {}",
                        if f.ok { "ok" } else { "needs" },
                        f.phase,
                        f.detail
                    )?;
                }
                Ok(())
            })?;
            anyhow::ensure!(d.ready, "local setup needs attention");
            Ok(())
        }
        Action::Import {
            source: Source::Codemagic(options),
        } => {
            let r = codemagic::import(&root()?, &options)?;
            output(json, &r, |out| {
                writeln!(
                    out,
                    "{} {} from {}",
                    if r.unchanged {
                        "Unchanged"
                    } else if r.applied {
                        "Applied"
                    } else {
                        "Preview"
                    },
                    r.workflow,
                    r.source
                )?;
                for i in &r.items {
                    writeln!(out, "  {}  {}  {}", i.location, i.disposition, i.detail)?;
                }
                for k in &r.changes {
                    writeln!(out, "  Set {k}")?;
                }
                for c in &r.conflicts {
                    writeln!(
                        out,
                        "  Conflict {}  local {:?}  proposed {:?}",
                        c.field, c.local, c.proposed
                    )?;
                }
                Ok(())
            })?;
            anyhow::ensure!(
                !options.apply || r.conflicts.is_empty(),
                "resolve import conflicts before applying"
            );
            Ok(())
        }
        Action::Testflight {
            checkout,
            detach,
            request_id,
            ..
        } => {
            let manifest =
                selection()?.context("testflight requires a lift.toml; pass --project PATH")?;
            let manifest = manifest.canonicalize()?;
            let root = checkout.unwrap_or_else(|| manifest.parent().unwrap().into());
            let id = checks::launch(
                request_id.unwrap_or_else(uuid::Uuid::new_v4),
                &manifest,
                &root,
            )?;
            if detach {
                output(json, &serde_json::json!({"id":id}), |out| {
                    writeln!(out, "{id}")
                })?;
            } else {
                if !json {
                    eprintln!("Check {id}. Reattach with lift status {id} --follow");
                }
                let run = checks::follow(id, !json)?;
                print_check(json, &run, false)?;
                anyhow::ensure!(
                    run.status == "checked",
                    "check {id}: {}",
                    run.error.as_deref().unwrap_or(&run.status)
                );
            }
            Ok(())
        }
        Action::Status { run, follow } => {
            let r = if follow {
                checks::follow(run, !json)?
            } else {
                checks::status(run)?
            };
            print_check(json, &r, !follow)?;
            anyhow::ensure!(
                !follow || r.status == "checked",
                "check {run}: {}",
                r.error.as_deref().unwrap_or(&r.status)
            );
            Ok(())
        }
        Action::Verify { run } => print_check(json, &checks::verify(run)?, false),
        Action::Inspect { archive: path } => {
            let report = archive::inspect(&path, load_project()?.as_ref())?;
            output(json, &report, |out| {
                writeln!(
                    out,
                    "{} {} ({})   team {}",
                    report.app.id, report.app.version, report.app.build, report.team
                )?;
                let extensions = report.extensions.iter().map(|bundle| ("Extension", bundle));
                for (kind, bundle) in std::iter::once(("App", &report.app)).chain(extensions) {
                    writeln!(out, "{kind}   {}", bundle.id)?;
                    for (arch, uuid) in &bundle.symbol_uuids {
                        writeln!(out, "  dSYM matched   {arch}   {uuid}")?;
                    }
                }
                Ok(())
            })
        }
        Action::Import {
            source: Source::History { file, apply },
        } => {
            let p = load_project()?.context(
                "history import needs a project; pass --project PATH to a manifest or checkout",
            )?;
            let records = history::read_history(&file)?;
            let report = store::import(&store::db_path()?, &p, &records, apply)?;
            output(json, &report, |out| {
                writeln!(
                    out,
                    "{} · {}   {} new, {} enriched, {} unchanged",
                    if apply {
                        "Applied"
                    } else {
                        "Preview (use --apply to save)"
                    },
                    p.name,
                    report.added,
                    report.enriched,
                    report.unchanged
                )
            })
        }
        Action::Runs => list_runs(
            json,
            match id {
                Some(id) => Some(id),
                None => load_project()?.map(|p| p.id),
            },
        ),
    }
}

#[derive(Serialize)]
#[serde(untagged)]
enum ListedRun {
    History(store::Run),
    Check(checks::Check),
}
impl ListedRun {
    fn date(&self) -> &str {
        match self {
            Self::History(r) => &r.receipt.uploaded_local,
            Self::Check(r) => &r.started_local,
        }
    }
}
fn list_runs(json: bool, project: Option<uuid::Uuid>) -> Result<()> {
    let mut runs: Vec<_> = store::runs_by_id(&store::db_path()?, project)?
        .into_iter()
        .map(ListedRun::History)
        .collect();
    runs.extend(
        checks::list_by_id(project)?
            .into_iter()
            .map(ListedRun::Check),
    );
    runs.sort_by(|a, b| b.date().cmp(a.date()));
    output(json, &runs, |out| {
        if runs.is_empty() {
            return writeln!(out, "No release history yet.");
        }
        writeln!(
            out,
            "{:<36}  {:<19}  {:<18} {:<9} {:<8} {:<9} STATUS",
            "ID", "TIME (LOCAL)", "PROJECT", "VERSION", "BUILD", "COMMIT"
        )?;
        for run in &runs {
            let (id, name, version, build, commit, status) = match run {
                ListedRun::History(r) => (
                    r.id.to_string(),
                    r.project.as_str(),
                    r.receipt.version.as_str(),
                    r.receipt.build.clone(),
                    r.receipt.commit.as_str(),
                    "uploaded (legacy)",
                ),
                ListedRun::Check(r) => (
                    r.id.to_string(),
                    r.project.as_str(),
                    r.version.as_deref().unwrap_or("—"),
                    r.build.map(|v| v.to_string()).unwrap_or_else(|| "—".into()),
                    r.commit.as_deref().unwrap_or(""),
                    r.status.as_str(),
                ),
            };
            writeln!(
                out,
                "{id:<36}  {:<19}  {name:<18} {version:<9} {build:<8} {:<9} {status}",
                run.date(),
                commit.get(..8).unwrap_or("—")
            )?;
        }
        Ok(())
    })
}

fn print_check(json: bool, r: &checks::Check, show_events: bool) -> Result<()> {
    output(json, r, |out| {
        writeln!(out, "{}   {}   {} · {}", r.id, r.project, r.status, r.stage)?;
        if show_events {
            for event in &r.events {
                writeln!(out, "  {}   {}   {}", event.at, event.stage, event.message)?;
            }
        }
        if let Some(path) = &r.archive {
            writeln!(out, "Archive   {}", path.display())?;
        }
        if let Some(digest) = &r.sha256 {
            writeln!(out, "SHA-256   {digest}")?;
        }
        if let Some(error) = &r.error {
            writeln!(out, "{error}")?;
        }
        Ok(())
    })
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let json = cli.json || !io::stdout().is_terminal();
    match execute(cli, json) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            if json {
                eprintln!("{}", serde_json::json!({"error":format!("{error:#}")}));
            } else {
                eprintln!("lift: {error:#}");
            }
            ExitCode::FAILURE
        }
    }
}
