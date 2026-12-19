mod agent_skill;
mod terminal;
use std::{
    env,
    io::{self, IsTerminal, Write},
    path::PathBuf,
    process::ExitCode,
};
use terminal::{Screen, Tone};

use anyhow::{Context, Result};
use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand};
use lift::{
    apple, archive, checks, codemagic, dashboard, delivery, history,
    ids::{self, Kind},
    library, onboarding, postrelease,
    project::{Project, manifest_path},
    shipment, store,
};
use serde::Serialize;

#[derive(Parser)]
#[command(
    version,
    about = "Build, inspect and deliver iOS releases from this Mac"
)]
struct Cli {
    /// Project directory, lift.toml, or saved project ID.
    #[arg(
        long,
        global = true,
        help_heading = "Global options",
        value_name = "PATH_OR_ID"
    )]
    project: Option<PathBuf>,
    /// Emit JSON. Piped command output also defaults to JSON.
    #[arg(long, global = true, help_heading = "Global options")]
    json: bool,
    /// Show the terminal layout even when piping output.
    #[arg(
        long,
        global = true,
        help_heading = "Global options",
        conflicts_with = "json"
    )]
    human: bool,
    #[command(subcommand)]
    command: Option<Action>,
}

#[derive(Subcommand)]
enum Action {
    /// Teach coding agents to use the installed Lift CLI.
    Skill {
        #[command(subcommand)]
        action: Option<agent_skill::SkillAction>,
    },
    /// Open the local dashboard.
    Ui {
        /// Print the dashboard URL without opening the browser.
        #[arg(long, visible_alias = "headless")]
        no_open: bool,
    },
    /// Close the local dashboard.
    Close,
    #[command(name = "__dashboard", hide = true)]
    DashboardHost,
    #[command(name = "__deliver", hide = true)]
    DeliverWorker { id: uuid::Uuid },
    /// Read or follow a run’s recorded steps.
    Logs(LogArgs),
    /// Manage TestFlight delivery and Apple processing.
    Delivery {
        #[command(subcommand)]
        action: Option<DeliveryAction>,
    },
    /// Preview or submit a build for App Review.
    Appstore {
        #[arg(long,value_parser=id_arg)]
        from: String,
        #[arg(long)]
        version: String,
        #[arg(long,value_parser=["existing"])]
        metadata: String,
        #[arg(long,value_parser=["manual","automatic"])]
        release: String,
        #[arg(long)]
        submit: bool,
    },
    /// Tag a delivered build or draft a GitHub release.
    Tag {
        #[arg(long,value_parser=id_arg)]
        from: String,
        #[arg(long)]
        name: Option<String>,
        /// Reviewed release notes file. Defaults to this version in CHANGELOG.md.
        #[arg(long)]
        notes: Option<PathBuf>,
        /// GitHub repository with the matching tag already pushed.
        #[arg(long, value_name = "OWNER/REPO")]
        github_draft: Option<String>,
        #[arg(long)]
        apply: bool,
    },
    /// Stop a check after its current phase.
    Cancel {
        #[arg(value_parser=id_arg)]
        run: String,
    },
    /// List saved projects.
    #[command(visible_alias = "list")]
    Ls(ListOptions),
    /// Manage saved projects and their checkouts.
    Project {
        #[command(subcommand)]
        action: Option<ProjectAction>,
    },
    /// Inspect and control release runs.
    Run {
        #[command(subcommand)]
        action: Option<RunAction>,
    },
    /// Print version information.
    Version,
    /// List projects or manage their checkouts.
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
    /// Inspect an archive, its extensions and debug symbols.
    Inspect { archive: PathBuf },
    /// Build and verify a local iOS archive.
    Build(BuildOptions),
    /// Deliver a new or previously checked build to TestFlight.
    Testflight {
        /// Build locally and stop before delivery. Equivalent to lift build.
        #[arg(long, conflicts_with = "from")]
        check: bool,
        /// Upload the archive from an earlier successful local build.
        #[arg(long,value_parser=id_arg, conflicts_with_all=["request_id","checkout"])]
        from: Option<String>,
        #[command(flatten)]
        options: BuildOptions,
    },
    /// Inspect a check or a saved upload receipt.
    Status(StatusArgs),
    /// Verify the seal on a saved archive.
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
    /// List checks and upload receipts, newest first.
    Runs(ListOptions),
    /// Preview or apply an import.
    Import {
        #[command(subcommand)]
        source: Option<Source>,
    },
}

#[derive(Args)]
struct ListOptions {
    /// Print IDs only, one per line.
    #[arg(short, long, conflicts_with = "json")]
    quiet: bool,
    /// Show short IDs. Use --short=false for full IDs.
    #[arg(long, value_name = "BOOL", hide_possible_values = true, default_value_t = true, num_args = 0..=1, require_equals = true, default_missing_value = "true", action = clap::ArgAction::Set)]
    short: bool,
}

impl Default for ListOptions {
    fn default() -> Self {
        Self {
            quiet: false,
            short: true,
        }
    }
}
impl ListOptions {
    fn id(&self, ids: &ids::Ids, id: uuid::Uuid) -> String {
        if self.short {
            ids.short(id)
        } else {
            id.to_string()
        }
    }
}

#[derive(Args)]
struct LogArgs {
    /// Check ID or its unique prefix.
    #[arg(value_parser=id_arg)]
    run: String,
    /// Only include events for this step.
    #[arg(long)]
    step: Option<String>,
    /// Stream new events until the run finishes.
    #[arg(long)]
    follow: bool,
    /// Resume after this event sequence.
    #[arg(long, default_value_t = 0)]
    after: u64,
}

#[derive(Args)]
struct StatusArgs {
    /// Check ID, unique prefix or receipt ID (such as r1).
    #[arg(value_parser=status_arg)]
    run: String,
    /// Follow this check through completion.
    #[arg(long)]
    follow: bool,
}

#[derive(Subcommand)]
enum RunAction {
    /// List checks and upload receipts, newest first.
    #[command(visible_alias = "list")]
    Ls(ListOptions),
    /// Show a check or an upload receipt.
    #[command(visible_alias = "status")]
    Inspect(StatusArgs),
    /// Read or follow a run's recorded step log.
    Logs(LogArgs),
    /// Stop a check after its current phase.
    Cancel {
        #[arg(value_parser=id_arg)]
        run: String,
    },
    /// Verify the saved archive against its check.
    Verify {
        #[arg(value_parser=id_arg)]
        run: String,
    },
}

#[derive(clap::Args)]
struct BuildOptions {
    /// Show the steps without starting a build or reserving a build number.
    #[arg(long, conflicts_with_all=["detach","request_id"])]
    dry_run: bool,
    /// Return the run ID immediately and keep working in the background.
    #[arg(long)]
    detach: bool,
    /// Source checkout when using an external manifest.
    #[arg(long)]
    checkout: Option<PathBuf>,
    /// Repeating a request with this UUID returns its original run.
    #[arg(long)]
    request_id: Option<uuid::Uuid>,
}

#[derive(Subcommand)]
enum DeliveryAction {
    /// Show the current delivery stage, artifact and receipt.
    Status {
        #[arg(value_parser=id_arg)]
        run: String,
    },
    /// Recover local evidence and check an uncertain upload.
    Reconcile {
        #[arg(value_parser=id_arg)]
        run: String,
    },
    /// Preview or apply tester groups and localized What to Test notes.
    Beta {
        #[arg(value_parser=id_arg)]
        run: String,
        #[arg(long = "group", value_name = "NAME")]
        groups: Vec<String>,
        #[arg(long, default_value = "en-US")]
        locale: String,
        #[arg(long)]
        notes_file: Option<PathBuf>,
        #[arg(long)]
        apply: bool,
    },
    /// Look up the acknowledged build in App Store Connect.
    Processing {
        #[arg(value_parser=id_arg)]
        run: String,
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
    /// List saved projects.
    #[command(visible_alias = "list")]
    Ls(ListOptions),
    /// Show a project’s full ID, destination and checkouts.
    #[command(name = "inspect", visible_alias = "show")]
    Show {
        #[arg(value_parser=id_arg)]
        id: String,
    },
    /// Save this directory and scan it for projects.
    Add { root: PathBuf },
    /// Refresh the saved roots, including nested checkouts.
    Scan,
    /// Reconnect a moved checkout.
    Locate {
        #[arg(value_parser=id_arg)]
        id: String,
        path: PathBuf,
    },
    /// Link an external manifest to its source checkout.
    Link {
        #[arg(value_parser=id_arg)]
        id: String,
        #[arg(long)]
        manifest: PathBuf,
        #[arg(long)]
        checkout: PathBuf,
    },
    /// Merge two project IDs for one Apple destination.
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

fn show_library(json: bool, root: Option<&std::path::Path>, options: ListOptions) -> Result<()> {
    let lib = library::scan(root)?;
    output(json && !options.quiet, &lib, |view| {
        view.projects(&lib, &options)
    })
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
    let Some(action) = cli.command else {
        cli_command().print_help()?;
        return Ok(());
    };
    let action = match action {
        Action::Skill { action } => {
            use agent_skill::SkillAction;
            let Some(action) = action else {
                return resource_help("skill");
            };
            if matches!(action, SkillAction::Show) {
                io::stdout()
                    .lock()
                    .write_all(agent_skill::GUIDE.as_bytes())?;
                return Ok(());
            }
            let install = matches!(action, SkillAction::Install);
            let paths = agent_skill::configure(install)?;
            return output(json, &paths, |screen| {
                screen.section(if install {
                    "Installed agent skills"
                } else {
                    "Removed agent skills"
                })?;
                for path in &paths {
                    screen.line(&terminal::path_label(path), Tone::Plain)?;
                }
                Ok(())
            });
        }
        Action::Version => {
            let version = env!("CARGO_PKG_VERSION");
            return output(json, &serde_json::json!({"version": version}), |v| {
                v.margin(&format!("lift {version}"), Tone::Plain)?;
                Ok(())
            });
        }
        Action::Project { action: None } => return resource_help("project"),
        Action::Run { action: None } => return resource_help("run"),
        Action::Project { action } => Action::Projects { action },
        Action::Run {
            action: Some(action),
        } => match action {
            RunAction::Ls(options) => Action::Runs(options),
            RunAction::Inspect(args) => Action::Status(args),
            RunAction::Logs(args) => Action::Logs(args),
            RunAction::Cancel { run } => Action::Cancel { run },
            RunAction::Verify { run } => Action::Verify { run },
        },
        action => action,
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
        .and_then(|p| p.to_str())
        .filter(|s| s.parse::<uuid::Uuid>().is_ok() || ids::is_prefix(s))
        .map(|s| ids::resolve(s, Kind::Project))
        .transpose()?;
    let linked = || -> Result<Option<library::Checkout>> {
        let base = cli.project.as_deref().unwrap_or(&cwd);
        if base.is_dir()
            && !manifest_path(cli.project.as_deref(), &cwd).is_some_and(|p| p.is_file())
        {
            return library::linked_source(base);
        }
        Ok(None)
    };
    let selection = || -> Result<Option<PathBuf>> {
        if let Some(id) = id {
            return Ok(Some(library::resolve(id, &cwd)?));
        }
        if let Some(c) = linked()? {
            return Ok(Some(c.path));
        };
        Ok(manifest_path(cli.project.as_deref(), &cwd))
    };
    let root = || -> Result<PathBuf> {
        if let Some(id) = id {
            return Ok(library::resolve_checkout(id, &cwd)?.root().into());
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
    let build_paths = |override_root: Option<PathBuf>| -> Result<(PathBuf, PathBuf)> {
        if let Some(id) = id {
            let selected_root = override_root
                .as_deref()
                .map(std::path::Path::canonicalize)
                .transpose()?;
            let c = library::resolve_checkout(id, selected_root.as_deref().unwrap_or(&cwd))?;
            let root = override_root.unwrap_or_else(|| c.root().into());
            return Ok((c.path, root.canonicalize()?));
        }
        if let Some(c) = linked()? {
            let root = override_root
                .unwrap_or_else(|| c.root().into())
                .canonicalize()?;
            return Ok((c.path, root));
        }
        let manifest = selection()?
            .context("this project needs a lift.toml; pass --project PATH")?
            .canonicalize()?;
        let root = match override_root {
            Some(path) => path,
            None => library::source_for_manifest(&manifest, &cwd)?
                .unwrap_or_else(|| manifest.parent().unwrap().into()),
        }
        .canonicalize()?;
        Ok((manifest, root))
    };
    let load_project = || selection()?.as_deref().map(Project::load).transpose();
    match action {
        Action::Worker { .. }
        | Action::Project { .. }
        | Action::Run { .. }
        | Action::Skill { .. }
        | Action::Version => {
            unreachable!()
        }
        Action::DashboardHost => dashboard::serve(),
        Action::Ui { no_open } => {
            let session = dashboard::open(no_open)?;
            output(json, &session, |v| {
                v.heading("Dashboard", "Open")?;
                v.field("Local URL", &session.url, Tone::Accent)?;
                Ok(())
            })
        }
        Action::Close => {
            let closed = dashboard::close()?;
            output(json, &serde_json::json!({"closed":closed}), |v| {
                v.line(
                    if closed {
                        "Dashboard closed"
                    } else {
                        "Dashboard already closed"
                    },
                    Tone::Plain,
                )?;
                Ok(())
            })
        }
        Action::Logs(LogArgs {
            run,
            step,
            follow,
            after,
        }) => logs(
            json,
            ids::resolve(&run, Kind::Check)?,
            step.as_deref(),
            follow,
            after,
        ),
        Action::DeliverWorker { id } => {
            if let Err(error) = shipment::worker(id) {
                let _ = writeln!(io::stdout().lock(), "{error:#}");
                return Err(error);
            }
            Ok(())
        }
        Action::Delivery { action: None } => resource_help("delivery"),
        Action::Delivery {
            action: Some(action),
        } => match action {
            DeliveryAction::Status { run } => show_delivery(json, ids::resolve(&run, Kind::Check)?),
            DeliveryAction::Reconcile { run } => {
                let d = delivery::reconcile(ids::resolve(&run, Kind::Check)?)?;
                delivery_output(json, &d)
            }
            DeliveryAction::Beta {
                run,
                groups,
                locale,
                notes_file,
                apply,
            } => {
                let notes = notes_file
                    .as_deref()
                    .map(|path| {
                        std::fs::read_to_string(path)
                            .with_context(|| format!("read {}", path.display()))
                    })
                    .transpose()?;
                let report = apple::beta::configure(
                    ids::resolve(&run, Kind::Check)?,
                    &groups,
                    &locale,
                    notes.as_deref(),
                    apply,
                )?;
                structured(json, "TestFlight testers", &report)
            }
            DeliveryAction::Processing { run } => {
                let b = apple::processing(ids::resolve(&run, Kind::Check)?)?;
                structured(json, "Apple processing", &b)
            }
        },
        Action::Tag {
            from,
            name,
            notes,
            github_draft,
            apply,
        } => {
            let report = postrelease::tag(
                ids::resolve(&from, Kind::Check)?,
                name.as_deref(),
                notes.as_deref(),
                github_draft.as_deref(),
                apply,
            )?;
            structured(json, "Release tag", &report)
        }
        Action::Appstore {
            from,
            version,
            metadata,
            release,
            submit,
        } => {
            let p = apple::promote(
                ids::resolve(&from, Kind::Check)?,
                &version,
                &metadata,
                &release,
                submit,
            )?;
            structured(
                json,
                if submit {
                    "App Review"
                } else {
                    "App Review preview"
                },
                &p,
            )
        }
        Action::Cancel { run } => {
            let run = checks::cancel(ids::resolve(&run, Kind::Check)?)?;
            print_check(json, &run, true, false)
        }
        Action::Ls(options) => show_library(json, None, options),
        Action::Projects { action } => match action {
            Some(ProjectAction::Ls(options)) => show_library(json, None, options),
            None | Some(ProjectAction::Scan) => show_library(json, None, ListOptions::default()),
            Some(ProjectAction::Add { root }) => {
                show_library(json, Some(&root), ListOptions::default())
            }
            Some(ProjectAction::Link {
                id,
                manifest,
                checkout,
            }) => {
                let p = library::link(ids::resolve(&id, Kind::Project)?, &manifest, &checkout)?;
                output(json, &p, |view| view.project(&p))
            }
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
            let (manifest, checkout) = build_paths(checkout)?;
            let d = onboarding::doctor(&manifest, &checkout)?;
            output(json, &d, |view| view.doctor(&d))?;
            anyhow::ensure!(d.ready, "local setup needs attention");
            Ok(())
        }
        Action::Import {
            source: Some(Source::Codemagic(options)),
        } => {
            let r = codemagic::import(&root()?, &options)?;
            output(json, &r, |view| view.migration(&r))?;
            anyhow::ensure!(
                !options.apply || r.conflicts.is_empty(),
                "resolve import conflicts before applying"
            );
            Ok(())
        }
        Action::Build(_) | Action::Testflight { .. } => {
            let (check, from, options) = match action {
                Action::Build(options) => (true, None, options),
                Action::Testflight {
                    check,
                    from,
                    options,
                } => (check, from, options),
                _ => unreachable!(),
            };
            let BuildOptions {
                dry_run,
                detach,
                checkout,
                request_id,
            } = options;
            if let Some(from) = from {
                anyhow::ensure!(
                    cli.project.is_none(),
                    "--from selects the checked project and checkout; omit --project"
                );
                let run_id = ids::resolve(&from, Kind::Check)?;
                if dry_run {
                    let run = checks::status(run_id)?;
                    anyhow::ensure!(run.status == "checked", "only a checked archive can ship");
                    let state = delivery::status(run_id)?;
                    let steps = if state.as_ref().is_some_and(|s| s.receipt.is_some()) {
                        vec![("Receipt", "Return the existing upload receipt.".into())]
                    } else if state.as_ref().is_some_and(delivery::Delivery::attempted) {
                        vec![(
                            "Reconcile",
                            "Resolve the previous upload before continuing.".into(),
                        )]
                    } else {
                        delivery::planned_steps()
                    };
                    let plan = serde_json::json!({"project":run.project,"run":run_id,"archive":run.archive,"steps":steps});
                    return output(json, &plan, |v| {
                        v.heading(&run.project, "Delivery preview")?;
                        v.field("Run", &from, Tone::Accent)?;
                        for (stage, detail) in &steps {
                            v.field(stage, detail, Tone::Plain)?;
                        }
                        Ok(())
                    });
                }
                return ship(json, run_id, detach);
            }
            let (manifest, root) = build_paths(checkout)?;
            if dry_run {
                let mut plan = checks::plan(&manifest, &root)?;
                if !check {
                    plan.steps.extend(delivery::planned_steps());
                }
                return output(json, &plan, |view| {
                    view.heading(
                        &plan.project,
                        if check {
                            "Local build preview"
                        } else {
                            "TestFlight upload preview"
                        },
                    )?;
                    view.field(
                        "Result",
                        if check {
                            "An iOS archive saved on this Mac"
                        } else {
                            "An iOS build uploaded to Apple"
                        },
                        Tone::Strong,
                    )?;
                    view.field(
                        "Checkout",
                        &terminal::path_label(&plan.checkout),
                        Tone::Plain,
                    )?;
                    view.field("Scheme", &plan.scheme, Tone::Strong)?;
                    view.section("Planned steps")?;
                    for (stage, detail) in &plan.steps {
                        view.field(stage, detail, Tone::Plain)?;
                    }
                    Ok(())
                });
            }
            let id = checks::launch(
                request_id.unwrap_or_else(uuid::Uuid::new_v4),
                &manifest,
                &root,
            )?;
            if !check {
                return ship(json, id, detach);
            }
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
        Action::Status(StatusArgs { run, follow }) => {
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
            let mut job = shipment::status(run)?;
            if follow && job.as_ref().is_some_and(|j| j.status == "active") {
                job = Some(wait_for_shipment(
                    run,
                    json,
                    r.events.last().map_or(0, |e| e.seq),
                )?);
            }
            let d = delivery::status(run)?;
            let r = if follow && job.is_some() {
                checks::status(run)?
            } else {
                r
            };
            if job.is_some() || d.is_some() {
                let mut result = serde_json::to_value(&r)?;
                result["shipment"] = serde_json::to_value(&job)?;
                result["delivery"] = serde_json::to_value(&d)?;
                output(json, &result, |v| {
                    v.check(&r, !follow, false)?;
                    if let Some(d) = &d {
                        v.field("Delivery", &d.status, Tone::Strong)?;
                        v.line(&d.message, Tone::Plain)?;
                        if let Some(receipt) = &d.receipt {
                            v.field("Receipt", receipt, Tone::Accent)?;
                        }
                    } else if let Some(j) = &job {
                        v.field("Delivery", &j.message, Tone::Plain)?;
                    }
                    Ok(())
                })?;
                if follow && let Some(j) = job {
                    anyhow::ensure!(j.status == "finished", "{}", j.message);
                }
            } else {
                print_check(json, &r, !follow, false)?;
            }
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
        Action::Import { source: None } => resource_help("import"),
        Action::Inspect { archive: path } => {
            let report = archive::inspect(&path, load_project()?.as_ref())?;
            output(json, &report, |view| view.inspect(&report))
        }
        Action::Import {
            source: Some(Source::History { file, apply }),
        } => {
            let p = load_project()?.context(
                "history import needs a project; pass --project PATH to a manifest or checkout",
            )?;
            let records = history::read_history(&file)?;
            let report = store::import(&store::db_path()?, &p, &records, apply)?;
            output(json, &report, |view| view.imported(&p.name, &report))
        }
        Action::Runs(options) => list_runs(
            json,
            options,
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
fn structured<T: Serialize>(json: bool, title: &str, value: &T) -> Result<()> {
    output(json, value, |v| {
        v.heading(title, "")?;
        if let Some(map) = serde_json::to_value(value)?.as_object() {
            for (key, value) in map.iter().filter(|(_, v)| !v.is_null()) {
                let text = value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string());
                v.field(&key.replace('_', " "), &text, Tone::Plain)?;
            }
        }
        Ok(())
    })
}
fn delivery_output(json: bool, d: &delivery::Delivery) -> Result<()> {
    structured(json, "TestFlight delivery", d)
}
fn show_delivery(json: bool, id: uuid::Uuid) -> Result<()> {
    if let Some(d) = delivery::status(id)? {
        return delivery_output(json, &d);
    }
    let job = shipment::status(id)?.context("no delivery requested for this run")?;
    structured(json, "Delivery request", &job)
}
fn ship(json: bool, id: uuid::Uuid, detach: bool) -> Result<()> {
    shipment::detach(id)?;
    if detach {
        return structured(
            json,
            "Delivery requested",
            &serde_json::json!({"id":id,"status_command":format!("lift delivery status {id}")}),
        );
    }
    let job = wait_for_shipment(id, json, 0)?;
    anyhow::ensure!(job.status == "finished", "{}", job.message);
    show_delivery(json, id)
}
fn wait_for_shipment(id: uuid::Uuid, json: bool, mut seen: i64) -> Result<shipment::Job> {
    loop {
        let job = shipment::status(id)?.context("missing delivery request")?;
        if !json {
            let check = checks::status(id)?;
            let mut stderr = io::stderr().lock();
            let mut screen = Screen::new(&mut stderr, true);
            for event in check.events.iter().filter(|e| e.seq > seen) {
                screen.event(event)?;
            }
            if let Some(event) = check.events.last() {
                seen = event.seq;
            }
        }
        if job.status != "active" {
            return Ok(job);
        }
        std::thread::sleep(std::time::Duration::from_millis(350));
    }
}
fn logs(json: bool, id: uuid::Uuid, step: Option<&str>, follow: bool, after: u64) -> Result<()> {
    let mut after = after;
    let mut stdout = io::stdout().lock();
    loop {
        let check = checks::status(id)?;
        let entries: Vec<_> = check
            .events
            .iter()
            .filter(|e| e.seq as u64 > after && step.is_none_or(|s| s == e.stage))
            .collect();
        if json && !follow {
            serde_json::to_writer_pretty(&mut stdout, &entries)?;
            writeln!(stdout)?;
        } else {
            for e in entries {
                if json {
                    serde_json::to_writer(&mut stdout, e)?;
                    writeln!(stdout)?;
                } else {
                    Screen::new(&mut stdout, false).event(e)?;
                }
            }
        }
        stdout.flush()?;
        if let Some(e) = check.events.last() {
            after = e.seq as u64;
        }
        if !follow {
            break;
        }
        if check.status != "running"
            && shipment::status(id)?.is_none_or(|j| j.status != "active")
            && !delivery::status(id)?.is_some_and(|d| {
                matches!(
                    d.status.as_str(),
                    "exporting" | "verifying" | "validating" | "uploading"
                )
            })
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(450));
    }
    Ok(())
}
fn list_runs(json: bool, options: ListOptions, project: Option<uuid::Uuid>) -> Result<()> {
    let runs = load_runs(project)?;
    output(json && !options.quiet, &runs, |view| {
        view.runs(&runs, &options)
    })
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
    fn nested_help(command: clap::Command) -> clap::Command {
        command
            .help_template("{about}\n\nUsage:\n  {usage}\n\n{all-args}{after-help}")
            .mut_subcommands(nested_help)
    }
    let command = Cli::command().styles(styles).mut_subcommands(nested_help);
    let mut bytes = Vec::new();
    terminal::root_help(&mut Screen::new(&mut bytes, false), &command)
        .expect("write help to memory");
    command.override_help(String::from_utf8(bytes).expect("UTF-8 help text"))
}

fn resource_help(name: &str) -> Result<()> {
    let mut cli = cli_command();
    cli.build();
    cli.find_subcommand_mut(name)
        .expect("registered resource")
        .print_help()?;
    Ok(())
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
