mod terminal;
mod tui;
use std::{
    env,
    io::{self, IsTerminal, Write},
    path::PathBuf,
    process::ExitCode,
};
use terminal::{Screen, Tone};

use anyhow::{Context, Result};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use lift::{
    archive, checks, codemagic, history,
    ids::{self, Kind},
    library, onboarding,
    project::{Project, manifest_path},
    store,
};
use serde::Serialize;

#[derive(Parser)]
#[command(version, about = "Build and inspect iOS release archives on this Mac")]
struct Cli {
    /// Project directory, lift.toml, or saved project ID.
    #[arg(long, global = true, value_name = "PATH_OR_ID")]
    project: Option<PathBuf>,
    /// Emit JSON. Piped command output also defaults to JSON.
    #[arg(long, global = true)]
    json: bool,
    /// Show the terminal layout even when piping output.
    #[arg(long, global = true, conflicts_with = "json")]
    human: bool,
    #[command(subcommand)]
    command: Option<Action>,
}

#[derive(Subcommand)]
enum Action {
    /// Open the interactive project and release workspace.
    Tui,
    /// Ask a running check to stop after its current phase.
    Cancel {
        #[arg(value_parser=id_arg)]
        run: String,
    },
    /// Browse saved projects and discover checkouts.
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
    /// Build and inspect an iOS archive with --check.
    Testflight {
        /// Run project checks, build the archive and verify its contents.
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
    /// Inspect a check or a saved upload receipt.
    Status {
        #[arg(value_parser=status_arg)]
        run: String,
        #[arg(long)]
        follow: bool,
    },
    /// Verify the saved archive against the seal from its check.
    Verify {
        #[arg(value_parser=id_arg)]
        run: String,
    },
    #[command(name = "__check-worker", hide = true)]
    Worker {
        id: uuid::Uuid,
        manifest: PathBuf,
        checkout: PathBuf,
    },
    /// Browse checks and uploads, newest first.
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
    /// Show the full project ID, Apple destination and checkout paths.
    Show {
        #[arg(value_parser=id_arg)]
        id: String,
    },
    /// Save this directory and scan it for projects.
    Add { root: PathBuf },
    /// Refresh the saved roots, including nested checkouts.
    Scan,
    /// Reconnect a saved project to its manifest.
    Locate {
        #[arg(value_parser=id_arg)]
        id: String,
        path: PathBuf,
    },
    /// Preview a registry merge of two IDs for one Apple destination.
    Merge {
        #[arg(value_parser=id_arg)]
        old: String,
        #[arg(long,value_parser=id_arg)]
        into: String,
        #[arg(long)]
        apply: bool,
    },
}

fn id_arg(value: &str) -> std::result::Result<String, String> {
    if value.parse::<uuid::Uuid>().is_ok() || ids::is_prefix(value) {
        Ok(value.to_owned())
    } else {
        Err("use a full UUID or its unique prefix (at least 8 hex digits)".into())
    }
}
fn receipt_id(value: &str) -> Option<i64> {
    let n = value.strip_prefix('r')?;
    if !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    n.parse::<i64>().ok().filter(|id| *id > 0)
}
fn status_arg(value: &str) -> std::result::Result<String, String> {
    if receipt_id(value).is_some() {
        Ok(value.to_owned())
    } else {
        id_arg(value).map_err(|msg| format!("{msg}, or a receipt ID such as r2"))
    }
}

fn show_library(json: bool, root: Option<&std::path::Path>) -> Result<()> {
    let lib = library::scan(root)?;
    output(json, &lib, |view| view.projects(&lib))
}
fn output<T: Serialize>(
    json: bool,
    value: &T,
    human: impl FnOnce(&mut Screen) -> Result<()>,
) -> Result<()> {
    let mut out = io::stdout().lock();
    if json {
        serde_json::to_writer_pretty(&mut out, value)?;
        writeln!(out)?;
    } else {
        human(&mut Screen::new(&mut out, false))?;
    }
    Ok(())
}

fn execute(cli: Cli, json: bool) -> Result<()> {
    if cli.command.is_none() && !(io::stdin().is_terminal() && io::stdout().is_terminal()) {
        cli_command().print_help()?;
        return Ok(());
    }
    let action = cli.command.unwrap_or(Action::Tui);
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
        .and_then(|p| p.to_str())
        .filter(|s| s.parse::<uuid::Uuid>().is_ok() || ids::is_prefix(s))
        .map(|s| ids::resolve(s, Kind::Project))
        .transpose()?;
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
        Action::Tui => {
            anyhow::ensure!(
                !cli.json,
                "the TUI needs terminal output; use lift projects --json for a list"
            );
            tui::open(id, cli.project.as_deref(), &cwd)
        }
        Action::Cancel { run } => {
            let run = checks::cancel(ids::resolve(&run, Kind::Check)?)?;
            print_check(json, &run, true, false)
        }
        Action::Projects { action } => match action {
            None | Some(ProjectAction::Scan) => show_library(json, None),
            Some(ProjectAction::Add { root }) => show_library(json, Some(&root)),
            Some(ProjectAction::Show { id }) => {
                let p = ids::project(&id)?;
                output(json, &p, |view| view.project(&p))
            }
            Some(ProjectAction::Locate { id, path }) => {
                let id = ids::resolve(&id, Kind::Project)?;
                let p = library::locate(id, &path)?;
                output(json, &p, |view| view.located(&id.to_string(), &p))
            }
            Some(ProjectAction::Merge { old, into, apply }) => {
                let r = library::merge(
                    ids::resolve(&old, Kind::Project)?,
                    ids::resolve(&into, Kind::Project)?,
                    apply,
                )?;
                output(json, &r, |view| view.merged(&r))
            }
        },
        Action::Init { options, apply } => {
            let r = onboarding::init(&root()?, &options, apply)?;
            output(json, &r, |view| view.init(&r))
        }
        Action::Doctor { checkout } => {
            let manifest = selection()?
                .context("no lift.toml; use lift init or lift import codemagic")?
                .canonicalize()?;
            let checkout = checkout
                .unwrap_or_else(|| manifest.parent().unwrap().into())
                .canonicalize()?;
            let d = onboarding::doctor(&manifest, &checkout)?;
            output(json, &d, |view| view.doctor(&d))?;
            anyhow::ensure!(d.ready, "local setup needs attention");
            Ok(())
        }
        Action::Import {
            source: Source::Codemagic(options),
        } => {
            let r = codemagic::import(&root()?, &options)?;
            output(json, &r, |view| view.migration(&r))?;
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
                output(json, &serde_json::json!({"id":id}), |view| view.started(id))?;
            } else {
                if !json {
                    Screen::new(&mut io::stderr().lock(), true).started(id)?;
                }
                let run = follow_run(id, json)?;
                print_check(json, &run, false, false)?;
                anyhow::ensure!(
                    run.status == "checked",
                    "check {id}: {}",
                    run.error.as_deref().unwrap_or(&run.status)
                );
            }
            Ok(())
        }
        Action::Status { run, follow } => {
            if let Some(id) = receipt_id(&run) {
                anyhow::ensure!(
                    !follow,
                    "an upload receipt is complete; use lift status {run}"
                );
                let r = store::receipt(id)?;
                return output(json, &r, |view| view.receipt(&r));
            }
            let run = ids::resolve(&run, Kind::Check)?;
            let r = if follow {
                follow_run(run, json)?
            } else {
                checks::status(run)?
            };
            print_check(json, &r, !follow, false)?;
            anyhow::ensure!(
                !follow || r.status == "checked",
                "check {run}: {}",
                r.error.as_deref().unwrap_or(&r.status)
            );
            Ok(())
        }
        Action::Verify { run } => print_check(
            json,
            &checks::verify(ids::resolve(&run, Kind::Check)?)?,
            false,
            true,
        ),
        Action::Inspect { archive: path } => {
            let report = archive::inspect(&path, load_project()?.as_ref())?;
            output(json, &report, |view| view.inspect(&report))
        }
        Action::Import {
            source: Source::History { file, apply },
        } => {
            let p = load_project()?.context(
                "history import needs a project; pass --project PATH to a manifest or checkout",
            )?;
            let records = history::read_history(&file)?;
            let report = store::import(&store::db_path()?, &p, &records, apply)?;
            output(json, &report, |view| view.imported(&p.name, &report))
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
fn load_runs(project: Option<uuid::Uuid>) -> Result<Vec<ListedRun>> {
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
    Ok(runs)
}
fn list_runs(json: bool, project: Option<uuid::Uuid>) -> Result<()> {
    let runs = load_runs(project)?;
    output(json, &runs, |view| view.runs(&runs))
}

fn follow_run(id: uuid::Uuid, json: bool) -> Result<checks::Check> {
    let mut started = false;
    checks::follow_events(id, |event| {
        if !json {
            let mut stderr = io::stderr().lock();
            let mut screen = Screen::new(&mut stderr, true);
            if !started {
                screen.section("Timeline (UTC)")?;
                started = true;
            }
            screen.event(event)?;
        }
        Ok(())
    })
}

fn print_check(json: bool, r: &checks::Check, events: bool, verified: bool) -> Result<()> {
    output(json, r, |view| view.check(r, events, verified))
}

fn cli_command() -> clap::Command {
    use clap::builder::styling::{AnsiColor, Styles};
    let styles = Styles::styled()
        .header(clap::builder::styling::Style::new().bold())
        .literal(AnsiColor::Cyan.on_default())
        .usage(clap::builder::styling::Style::new().bold())
        .placeholder(clap::builder::styling::Style::new().dimmed());
    let command = Cli::command().styles(styles);
    let mut bytes = Vec::new();
    terminal::root_help(&mut Screen::new(&mut bytes, false), &command)
        .expect("write help to memory");
    command.override_help(String::from_utf8(bytes).expect("UTF-8 help text"))
}

fn main() -> ExitCode {
    let cli = Cli::from_arg_matches(&cli_command().get_matches()).unwrap_or_else(|e| e.exit());
    let json = cli.json || (!cli.human && !io::stdout().is_terminal());
    match execute(cli, json) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            if json {
                eprintln!("{}", serde_json::json!({"error":format!("{error:#}")}));
            } else {
                let mut stderr = io::stderr().lock();
                let mut view = Screen::new(&mut stderr, true);
                let _ = view.line(&format!("Error  {error:#}"), Tone::Bad);
            }
            ExitCode::FAILURE
        }
    }
}
