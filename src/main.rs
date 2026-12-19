use std::{
    env,
    io::{self, IsTerminal, Write},
    path::PathBuf,
    process::ExitCode,
};

use anyhow::{Context, Result};
use clap::{CommandFactory, Parser, Subcommand};
use lift::{
    archive, history,
    project::{Project, manifest_path},
    store,
};
use serde::Serialize;

#[derive(Parser)]
#[command(
    version,
    about = "Inspect an iOS archive and keep local release history"
)]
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
    /// List recorded releases, newest local upload time first.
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
    let path = manifest_path(cli.project.as_deref(), &env::current_dir()?);
    let p = path.as_deref().map(Project::load).transpose()?;
    match action {
        Action::Inspect { archive: path } => {
            let report = archive::inspect(&path, p.as_ref())?;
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
            let p = p.context(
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
        Action::Runs => {
            let runs = store::runs(&store::db_path()?, p.as_ref())?;
            output(json, &runs, |out| {
                if runs.is_empty() {
                    return writeln!(out, "No release history yet.");
                }
                writeln!(
                    out,
                    "{:<8} {:<19} {:<18} {:<9} {:<8} COMMIT     STATUS",
                    "ID", "UPLOADED (LOCAL)", "PROJECT", "VERSION", "BUILD"
                )?;
                for r in &runs {
                    let h = &r.receipt;
                    writeln!(
                        out,
                        "{:<8} {:<19} {:<18} {:<9} {:<8} {:<10} uploaded (legacy)",
                        r.id,
                        h.uploaded_local,
                        r.project,
                        h.version,
                        h.build,
                        &h.commit[..8]
                    )?;
                }
                Ok(())
            })
        }
    }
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
