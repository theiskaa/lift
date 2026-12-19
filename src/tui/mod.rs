mod view;

use super::{ListedRun, load_runs};
use anyhow::{Context, Result, ensure};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use lift::{
    checks, codemagic,
    ids::{Ids, Kind},
    library::{self, Entry, Library},
    project::{Project, manifest_path},
};
use std::{
    env,
    io::{self, IsTerminal},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pane {
    Projects,
    Runs,
    Detail,
}

enum Dialog {
    Keys {
        scroll: u16,
    },
    ImportSources {
        paths: Vec<PathBuf>,
        index: usize,
    },
    Workflows {
        root: PathBuf,
        names: Vec<String>,
        index: usize,
    },
    Loading(Uuid),
    Preview {
        report: Box<codemagic::Report>,
        scroll: u16,
    },
    Folder {
        project: Option<Uuid>,
        input: String,
    },
    Filter {
        original: String,
        project: Option<String>,
    },
    Start {
        name: String,
        paths: Vec<(PathBuf, String)>,
        index: usize,
    },
    Cancel(Uuid),
    Discovery {
        scroll: u16,
    },
}

enum Update {
    Scanned(Result<Library>),
    Preview(Uuid, Result<Box<codemagic::Report>>),
    Verified(Uuid, Result<()>),
}

struct App {
    library: Library,
    project_ids: Ids,
    project: Option<String>,
    filter: String,
    runs: Vec<ListedRun>,
    run_index: usize,
    detail: Option<checks::Check>,
    scroll: u16,
    pane: Pane,
    dialog: Option<Dialog>,
    preferred_path: Option<PathBuf>,
    scanning: bool,
    rescan: bool,
    verifying: Option<Uuid>,
    notice: String,
    tx: Sender<Update>,
}

impl ListedRun {
    fn key(&self) -> String {
        match self {
            Self::Check(c) => c.id.to_string(),
            Self::History(r) => format!("r{}", r.id),
        }
    }
    fn status_text(&self) -> &str {
        match self {
            Self::Check(c) => &c.status,
            Self::History(r) => r.status,
        }
    }
    fn title(&self) -> String {
        match self {
            Self::History(r) => format!("{} ({})", r.receipt.version, r.receipt.build),
            Self::Check(c) => match (&c.version, c.build) {
                (Some(v), Some(b)) => format!("{v} ({b})"),
                _ => "Release check".into(),
            },
        }
    }
}

impl App {
    fn new(
        selected: Option<String>,
        preferred_path: Option<PathBuf>,
        tx: Sender<Update>,
    ) -> Result<Self> {
        let mut app = Self {
            library: library::snapshot()?,
            project_ids: Ids::load(Kind::Project)?,
            project: selected,
            filter: String::new(),
            runs: vec![],
            run_index: 0,
            detail: None,
            scroll: 0,
            pane: Pane::Projects,
            dialog: None,
            preferred_path,
            scanning: false,
            rescan: false,
            verifying: None,
            notice: String::new(),
            tx,
        };
        app.select_visible()?;
        Ok(app)
    }
    fn visible(&self) -> Vec<&Entry> {
        let needle = self.filter.to_lowercase();
        self.library
            .projects
            .iter()
            .filter(|p| {
                [p.name.as_str(), &p.bundle, &p.id]
                    .into_iter()
                    .any(|field| field.to_lowercase().contains(&needle))
            })
            .collect()
    }
    fn entry(&self) -> Option<&Entry> {
        self.library
            .projects
            .iter()
            .find(|p| Some(&p.id) == self.project.as_ref())
    }
    fn selected_run(&self) -> Option<&ListedRun> {
        self.runs.get(self.run_index)
    }
    fn select_visible(&mut self) -> Result<()> {
        let visible = self.visible();
        if !visible.iter().any(|p| Some(&p.id) == self.project.as_ref()) {
            self.project = visible.first().map(|p| p.id.clone());
            self.runs.clear();
            self.scroll = 0;
        }
        self.refresh_runs()
    }
    fn refresh_runs(&mut self) -> Result<()> {
        let selected = self.selected_run().map(ListedRun::key);
        self.runs = match &self.project {
            Some(id) => load_runs(Some(id.parse()?))?,
            None => vec![],
        };
        self.run_index = self
            .runs
            .iter()
            .position(|r| Some(r.key()) == selected)
            .unwrap_or(0);
        self.refresh_detail()
    }
    fn refresh_detail(&mut self) -> Result<()> {
        self.detail = match self.selected_run() {
            Some(ListedRun::Check(c)) => Some(checks::status(c.id)?),
            _ => None,
        };
        Ok(())
    }
    fn move_by(&mut self, delta: isize) -> Result<()> {
        match self.pane {
            Pane::Projects => {
                let visible = self.visible();
                let index = visible
                    .iter()
                    .position(|p| Some(&p.id) == self.project.as_ref())
                    .unwrap_or(0);
                let next = index
                    .saturating_add_signed(delta)
                    .min(visible.len().saturating_sub(1));
                let project = visible.get(next).map(|p| p.id.clone());
                if self.project != project {
                    self.project = project;
                    self.runs.clear();
                    self.scroll = 0;
                    self.refresh_runs()?;
                }
            }
            Pane::Runs => {
                self.run_index = self
                    .run_index
                    .saturating_add_signed(delta)
                    .min(self.runs.len().saturating_sub(1));
                self.scroll = 0;
                self.refresh_detail()?;
            }
            Pane::Detail => self.scroll = self.scroll.saturating_add_signed(delta as i16),
        }
        Ok(())
    }
    fn scan(&mut self, root: Option<PathBuf>) -> Result<()> {
        if let Some(root) = root {
            library::add_root(&root)?;
        }
        if self.scanning {
            self.rescan = true;
            return Ok(());
        }
        self.scanning = true;
        let tx = self.tx.clone();
        thread::spawn(move || {
            let _ = tx.send(Update::Scanned(library::scan(None)));
        });
        Ok(())
    }
    fn accept(&mut self, update: Update) -> Result<()> {
        match update {
            Update::Scanned(result) => {
                self.scanning = false;
                if std::mem::take(&mut self.rescan) {
                    self.scan(None)?;
                }
                self.library = result?;
                self.project_ids = Ids::load(Kind::Project)?;
                self.select_visible()?;
                self.notice = match (self.library.issues.len(), self.library.codemagic.len()) {
                    (0, 0) => String::new(),
                    (0, 1) => "Codemagic file found · i to preview".into(),
                    (0, n) => format!("{n} Codemagic files found · i to preview"),
                    (1, _) => "1 discovery issue · d for details".into(),
                    (n, _) => format!("{n} discovery issues · d for details"),
                };
            }
            Update::Preview(id, result) => {
                if matches!(self.dialog,Some(Dialog::Loading(waiting)) if waiting==id) {
                    self.dialog = None;
                    self.dialog = Some(Dialog::Preview {
                        report: result?,
                        scroll: 0,
                    });
                }
            }
            Update::Verified(id, result) => {
                self.verifying = None;
                result.with_context(|| format!("Verify {id}"))?;
                self.notice = format!("Verified archive · {id}");
            }
        }
        Ok(())
    }
    fn start_dialog(&mut self) -> Result<()> {
        let p = self.entry().context("Add a project folder first [a].")?;
        let paths: Vec<_> = p
            .checkouts
            .iter()
            .filter(|c| c.available)
            .map(|c| (c.path.clone(), c.manifest_id.clone()))
            .collect();
        ensure!(
            !paths.is_empty(),
            "Locate a checkout with lift.toml [l] to run a check."
        );
        let index = paths
            .iter()
            .position(|(p, _)| Some(p) == self.preferred_path.as_ref())
            .unwrap_or(0);
        self.dialog = Some(Dialog::Start {
            name: p.name.clone(),
            paths,
            index,
        });
        Ok(())
    }
    fn key(&mut self, key: KeyEvent) -> Result<bool> {
        use KeyCode::*;
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == Char('c') {
            return Ok(true);
        }
        if self.dialog.is_some() {
            self.dialog_key(key)?;
            return Ok(false);
        }
        match key.code {
            Char('q') => return Ok(true),
            Char('?') | F(1) => self.dialog = Some(Dialog::Keys { scroll: 0 }),
            Char('i') => {
                let mut paths: Vec<_> = self
                    .library
                    .codemagic
                    .iter()
                    .filter_map(|p| p.parent().map(Path::to_path_buf))
                    .collect();
                paths.dedup();
                ensure!(
                    !paths.is_empty(),
                    "No Codemagic files discovered. Add the projects folder [a]."
                );
                self.dialog = Some(Dialog::ImportSources { paths, index: 0 });
            }
            Char('d') => self.dialog = Some(Dialog::Discovery { scroll: 0 }),
            Char('a') => {
                self.dialog = Some(Dialog::Folder {
                    project: None,
                    input: String::new(),
                })
            }
            Char('l') => {
                let id = self
                    .entry()
                    .context("Choose a saved project first.")?
                    .id
                    .parse()?;
                self.dialog = Some(Dialog::Folder {
                    project: Some(id),
                    input: String::new(),
                });
            }
            Char('/') => {
                self.pane = Pane::Projects;
                self.dialog = Some(Dialog::Filter {
                    original: self.filter.clone(),
                    project: self.project.clone(),
                });
            }
            Char('c') => self.start_dialog()?,
            Char('x') => {
                let c = self
                    .detail
                    .as_ref()
                    .filter(|c| c.status == "running")
                    .context("Select a running check to cancel.")?;
                self.dialog = Some(Dialog::Cancel(c.id));
            }
            Char('v') => {
                ensure!(
                    self.verifying.is_none(),
                    "An archive verification is already running."
                );
                let id = self
                    .detail
                    .as_ref()
                    .filter(|c| c.status == "checked")
                    .context("Select a checked archive to verify.")?
                    .id;
                self.verifying = Some(id);
                let tx = self.tx.clone();
                thread::spawn(move || {
                    let _ = tx.send(Update::Verified(id, checks::verify(id).map(|_| ())));
                });
            }
            Char('r') => self.scan(None)?,
            Down | Char('j') => self.move_by(1)?,
            Up | Char('k') => self.move_by(-1)?,
            PageDown => self.move_by(8)?,
            PageUp => self.move_by(-8)?,
            Enter | Right | Tab => {
                self.pane = match self.pane {
                    Pane::Projects if self.entry().is_some() => Pane::Runs,
                    Pane::Runs if self.selected_run().is_some() => Pane::Detail,
                    Pane::Detail if key.code == Tab => Pane::Projects,
                    pane => pane,
                }
            }
            Esc | Left | BackTab => match self.pane {
                Pane::Detail => self.pane = Pane::Runs,
                Pane::Runs => self.pane = Pane::Projects,
                Pane::Projects if !self.filter.is_empty() => {
                    self.filter.clear();
                    self.select_visible()?;
                }
                _ => {}
            },
            _ => {}
        }
        Ok(false)
    }
    fn dialog_key(&mut self, key: KeyEvent) -> Result<()> {
        use KeyCode::*;
        let dialog = self.dialog.take().unwrap();
        if key.code == Esc {
            if let Dialog::Filter { original, project } = dialog {
                self.project = project;
                self.filter = original;
                self.select_visible()?;
            }
            return Ok(());
        }
        match dialog {
            Dialog::Keys { mut scroll } => {
                if !matches!(key.code, Char('?') | Char('q') | Enter | F(1)) {
                    shift(&mut scroll, key.code);
                    self.dialog = Some(Dialog::Keys { scroll });
                }
            }
            Dialog::Discovery { mut scroll } => {
                if !matches!(key.code, Char('q') | Enter | Char('d')) {
                    shift(&mut scroll, key.code);
                    self.dialog = Some(Dialog::Discovery { scroll });
                }
            }
            Dialog::ImportSources { paths, mut index } => {
                if key.code == Enter {
                    let root = paths[index].clone();
                    let names = codemagic::workflow_names(&root)?;
                    ensure!(!names.is_empty(), "This file contains no workflows.");
                    self.dialog = Some(Dialog::Workflows {
                        root,
                        names,
                        index: 0,
                    });
                } else {
                    index = pick(index, paths.len(), key.code);
                    self.dialog = Some(Dialog::ImportSources { paths, index });
                }
            }
            Dialog::Workflows {
                root,
                names,
                mut index,
            } => {
                if key.code == Enter {
                    let opts = codemagic::ImportOptions {
                        workflow: Some(names[index].clone()),
                        ..Default::default()
                    };
                    let id = Uuid::new_v4();
                    self.dialog = Some(Dialog::Loading(id));
                    let tx = self.tx.clone();
                    thread::spawn(move || {
                        let _ = tx.send(Update::Preview(
                            id,
                            codemagic::import(&root, &opts).map(Box::new),
                        ));
                    });
                } else {
                    index = pick(index, names.len(), key.code);
                    self.dialog = Some(Dialog::Workflows { root, names, index });
                }
            }
            Dialog::Loading(id) => self.dialog = Some(Dialog::Loading(id)),
            Dialog::Preview { report, mut scroll } => {
                if !matches!(key.code, Char('q') | Enter) {
                    shift(&mut scroll, key.code);
                    self.dialog = Some(Dialog::Preview { report, scroll });
                }
            }
            Dialog::Filter { original, project } => {
                if key.code != Enter {
                    edit(&mut self.filter, key.code);
                    self.dialog = Some(Dialog::Filter { original, project });
                    self.select_visible()?;
                }
            }
            Dialog::Folder { project, mut input } => {
                if key.code == Enter {
                    let path = expand(&input)?;
                    if let Some(id) = project {
                        library::locate(id, &path)?;
                        self.library.projects = library::snapshot()?.projects;
                        self.select_visible()?;
                        self.notice = "Checkout connected".into();
                    } else {
                        self.scan(Some(path))?;
                    }
                } else {
                    edit(&mut input, key.code);
                    self.dialog = Some(Dialog::Folder { project, input });
                }
            }
            Dialog::Start {
                name,
                paths,
                mut index,
            } => {
                match key.code {
                    Enter => {
                        let (manifest, expected_id) = &paths[index];
                        ensure!(
                            Project::load(manifest)?.id.to_string() == *expected_id,
                            "Checkout changed identity. Rescan before checking."
                        );
                        let checkout = manifest
                            .parent()
                            .context("manifest needs a parent directory")?;
                        let id = checks::launch(Uuid::new_v4(), manifest, checkout)?;
                        self.refresh_runs()?;
                        self.run_index = self
                            .runs
                            .iter()
                            .position(|r| matches!(r,ListedRun::Check(c) if c.id==id))
                            .unwrap_or(0);
                        self.refresh_detail()?;
                        self.scroll = 0;
                        self.pane = Pane::Detail;
                        self.notice = "Check started · q detaches".into();
                        return Ok(());
                    }
                    Down | Char('j') => index = (index + 1).min(paths.len() - 1),
                    Up | Char('k') => index = index.saturating_sub(1),
                    _ => {}
                }
                self.dialog = Some(Dialog::Start { name, paths, index });
            }
            Dialog::Cancel(id) => match key.code {
                Enter | Char('y') => {
                    checks::cancel(id)?;
                    self.refresh_runs()?;
                    self.notice = "Cancellation requested · stops after this phase".into();
                }
                Char('n') | Char('q') => {}
                _ => self.dialog = Some(Dialog::Cancel(id)),
            },
        }
        Ok(())
    }
}
fn shift(offset: &mut u16, key: KeyCode) {
    *offset = offset.saturating_add_signed(match key {
        KeyCode::Down | KeyCode::Char('j') => 1,
        KeyCode::Up | KeyCode::Char('k') => -1,
        KeyCode::PageDown => 8,
        KeyCode::PageUp => -8,
        _ => 0,
    });
}
fn pick(index: usize, len: usize, key: KeyCode) -> usize {
    match key {
        KeyCode::Down | KeyCode::Char('j') => (index + 1).min(len.saturating_sub(1)),
        KeyCode::Up | KeyCode::Char('k') => index.saturating_sub(1),
        _ => index,
    }
}

fn edit(input: &mut String, key: KeyCode) {
    match key {
        KeyCode::Backspace => {
            input.pop();
        }
        KeyCode::Char(c) if !c.is_control() => input.push(c),
        _ => {}
    }
}
fn expand(input: &str) -> Result<PathBuf> {
    ensure!(!input.is_empty(), "Enter a folder path.");
    if input == "~" || input.starts_with("~/") {
        let home =
            env::var_os("HOME").context("Home directory unavailable. Use an absolute path.")?;
        Ok(PathBuf::from(home).join(input.strip_prefix("~/").unwrap_or("")))
    } else {
        Ok(input.into())
    }
}

pub(super) fn open(id: Option<Uuid>, path: Option<&Path>, cwd: &Path) -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "lift tui requires an interactive terminal. Use lift help to see commands."
    );
    let mut preferred = None;
    let selected = if let Some(id) = id {
        Some(library::saved(id)?.id)
    } else if let Some(manifest) = manifest_path(path, cwd) {
        let manifest = manifest
            .canonicalize()
            .context("locate lift.toml for the selected project")?;
        let id = library::remember(&manifest)?;
        preferred = Some(manifest);
        Some(id.to_string())
    } else {
        None
    };
    let (tx, rx) = mpsc::channel();
    let mut app = App::new(selected, preferred, tx)?;
    let mut terminal = ratatui::try_init().inspect_err(|_| {
        let _ = ratatui::try_restore();
    })?;
    let result = crossterm::execute!(io::stdout(), event::EnableBracketedPaste)
        .map_err(anyhow::Error::from)
        .and_then(|()| run(&mut app, &rx, &mut terminal));
    let paste_restored = crossterm::execute!(io::stdout(), event::DisableBracketedPaste);
    let restored = ratatui::try_restore();
    result?;
    paste_restored?;
    Ok(restored?)
}

fn run(
    app: &mut App,
    rx: &Receiver<Update>,
    terminal: &mut ratatui::DefaultTerminal,
) -> Result<()> {
    let theme = view::Theme::new();
    app.scan(None)?;
    let mut last = Instant::now();
    let mut redraw = true;
    loop {
        while let Ok(update) = rx.try_recv() {
            if let Err(e) = app.accept(update) {
                app.notice = format!("{e:#}");
            }
            redraw = true;
        }
        if last.elapsed() >= Duration::from_secs(1) {
            if let Err(e) = app.refresh_runs() {
                app.notice = format!("{e:#}");
            }
            last = Instant::now();
            redraw = true;
        }
        if redraw {
            terminal.draw(|f| view::draw(f, app, &theme))?;
            redraw = false;
        }
        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(k) if k.kind == KeyEventKind::Press => {
                    match app.key(k) {
                        Ok(true) => break,
                        Err(e) => app.notice = format!("{e:#}"),
                        _ => {}
                    }
                    redraw = true;
                }
                Event::Paste(value) => {
                    let text = value
                        .trim_end_matches(['\r', '\n'])
                        .chars()
                        .filter(|c| !c.is_control());
                    match &mut app.dialog {
                        Some(Dialog::Folder { input, .. }) => input.extend(text),
                        Some(Dialog::Filter { .. }) => {
                            app.filter.extend(text);
                            if let Err(e) = app.select_visible() {
                                app.notice = format!("{e:#}");
                            }
                        }
                        _ => {}
                    }
                    redraw = true;
                }
                Event::Resize(_, _) => redraw = true,
                _ => {}
            }
        }
    }
    Ok(())
}
