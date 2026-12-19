use std::{
    env,
    io::{self, IsTerminal, Write},
    path::PathBuf,
    process::ExitCode,
};

use anyhow::{Context, Result};
use clap::{CommandFactory, Parser, Subcommand};
use lift::{
    archive, checks, history,
    project::{Project, manifest_path},
    store,
};
use serde::Serialize;

#[derive(Parser)]
#[command(version, about = "Build and inspect iOS release archives on this Mac")]
struct Cli {
    /// Project directory or lift.toml (defaults to the nearest ancestor manifest).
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
    /// Read legacy upload receipts by their TSV header.
    History {
        file: PathBuf,
        /// Save the entire import in one transaction.
        #[arg(long)]
        apply: bool,
    },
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
    let path = manifest_path(cli.project.as_deref(), &env::current_dir()?);
    let load_project = || path.as_deref().map(Project::load).transpose();
    match action {
        Action::Worker { .. } => unreachable!(),
        Action::Testflight {
            checkout,
            detach,
            request_id,
            ..
        } => {
            let manifest = path.context("testflight requires a lift.toml; pass --project PATH")?;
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
        Action::Runs => list_runs(json, load_project()?.as_ref()),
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
fn list_runs(json: bool, project: Option<&Project>) -> Result<()> {
    let mut runs: Vec<_> = store::runs(&store::db_path()?, project)?
        .into_iter()
        .map(ListedRun::History)
        .collect();
    runs.extend(checks::list(project)?.into_iter().map(ListedRun::Check));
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
