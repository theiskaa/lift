use super::{App, Dialog, ListedRun, Pane};
use crate::terminal::{clean, path_label, wrap};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Margin, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph},
};

pub(super) struct Theme {
    ink: Style,
    muted: Style,
    accent: Style,
    good: Style,
    warn: Style,
    bad: Style,
    edge: Style,
    selected: Style,
    base: Style,
}
impl Theme {
    pub(super) fn new() -> Self {
        let mono = std::env::var_os("NO_COLOR").is_some();
        let color = |r, g, b| {
            if mono {
                Style::default()
            } else {
                Style::default().fg(Color::Rgb(r, g, b))
            }
        };
        let accent = color(209, 223, 164).add_modifier(Modifier::BOLD);
        let base = if mono {
            Style::default()
        } else {
            color(230, 228, 223).bg(Color::Rgb(18, 18, 18))
        };
        Self {
            ink: color(230, 228, 223),
            muted: color(165, 163, 155),
            accent,
            good: color(173, 194, 114),
            warn: color(227, 180, 93),
            bad: color(244, 130, 108),
            edge: color(76, 76, 70),
            selected: if mono {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default().bg(Color::Rgb(47, 51, 39))
            },
            base,
        }
    }
    fn state(&self, s: &str) -> Style {
        match s {
            "uploaded" | "checked" => self.good,
            "failed" => self.bad,
            "running" | "interrupted" | "cancelled" => self.warn,
            _ => self.muted,
        }
    }
}

fn span(s: impl AsRef<str>, style: Style) -> Span<'static> {
    Span::styled(clean(s.as_ref()), style)
}
fn line(s: impl AsRef<str>, style: Style) -> Line<'static> {
    Line::from(span(s, style))
}
fn inside(r: Rect, h: u16, v: u16) -> Rect {
    r.inner(Margin::new(h, v))
}
fn stack(r: Rect, sizes: impl IntoIterator<Item = Constraint>) -> Vec<Rect> {
    Layout::default()
        .direction(Direction::Vertical)
        .constraints(sizes)
        .split(r)
        .to_vec()
}

pub(super) fn draw(f: &mut Frame, app: &mut App, t: &Theme) {
    let area = f.area();
    f.render_widget(Block::default().style(t.base), area);
    let area = inside(area, if area.width >= 70 { 2 } else { 1 }, 0);
    if area.height < 8 || area.width < 24 {
        f.render_widget(
            Paragraph::new("lift · enlarge terminal\nq  Quit").style(t.ink),
            area,
        );
        return;
    }
    let rows = stack(
        area,
        [
            Constraint::Length(3),
            Constraint::Min(1),
            Constraint::Length(3),
        ],
    );
    let head = inside(rows[0], 0, 1);
    let mut title = vec![
        span("lift", t.accent),
        span("   /   ", t.edge),
        span(
            if app.pane == Pane::Projects {
                "Release workspace"
            } else {
                app.entry()
                    .map(|p| p.name.as_str())
                    .unwrap_or("Release workspace")
            },
            t.ink.add_modifier(Modifier::BOLD),
        ),
    ];
    if area.width >= 70 {
        let activity = if app.verifying.is_some() {
            "Verifying archive".into()
        } else if app.scanning {
            "Scanning folders".into()
        } else {
            let n = app.library.roots.len();
            format!("{n} saved {}", if n == 1 { "folder" } else { "folders" })
        };
        let right = Rect::new(head.right().saturating_sub(23), head.y, 23, head.height);
        f.render_widget(
            Paragraph::new(line(activity, t.muted)).right_aligned(),
            right,
        );
    } else if app.pane != Pane::Projects {
        title.push(span(
            if app.pane == Pane::Runs {
                "  ›  Runs"
            } else {
                "  ›  Detail"
            },
            t.muted,
        ));
    }
    f.render_widget(
        Paragraph::new(Line::from(title)),
        Rect {
            width: if area.width >= 70 {
                head.width.saturating_sub(24)
            } else {
                head.width
            },
            ..head
        },
    );
    let body = rows[1];
    if body.width >= 110 {
        let [a, b, c] = Layout::horizontal([
            Constraint::Length(29),
            Constraint::Length(30),
            Constraint::Min(10),
        ])
        .areas(body);
        projects(f, a, app, t);
        runs(f, b, app, t);
        details(f, c, app, t);
    } else if body.width >= 70 {
        if app.pane == Pane::Projects {
            let [a, b] =
                Layout::horizontal([Constraint::Percentage(43), Constraint::Percentage(57)])
                    .areas(body);
            projects(f, a, app, t);
            runs(f, b, app, t);
        } else {
            let [a, b] =
                Layout::horizontal([Constraint::Length(27), Constraint::Min(16)]).areas(body);
            runs(f, a, app, t);
            details(f, b, app, t);
        }
    } else {
        match app.pane {
            Pane::Projects => projects(f, body, app, t),
            Pane::Runs => runs(f, body, app, t),
            Pane::Detail => details(f, body, app, t),
        }
    }
    let rows = stack(
        rows[2],
        [
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ],
    );
    let status = if !app.notice.is_empty() {
        app.notice.as_str()
    } else if app.scanning {
        "Scanning saved folders…"
    } else if app.verifying.is_some() {
        "Verifying archive…"
    } else {
        ""
    };
    f.render_widget(Paragraph::new(line(status, t.muted)), rows[0]);
    let mut keys = vec![];
    match app.pane {
        Pane::Projects => {
            keys.push(("/", "Filter"));
            keys.push(("a", "Add folder"));
            if app.entry().is_some() {
                keys.push(("↵", "Runs"));
            }
        }
        Pane::Runs => {
            keys.push(("↵", "Inspect"));
            if app
                .entry()
                .is_some_and(|p| p.checkouts.iter().any(|c| c.available))
            {
                keys.push(("c", "Check"));
            } else {
                keys.push(("l", "Locate"));
            }
            keys.push(("esc", "Back"));
        }
        Pane::Detail => {
            if let Some(c) = &app.detail {
                if c.status == "checked" {
                    keys.push(("v", "Verify"));
                } else if c.status == "running" {
                    keys.push(("x", "Cancel"));
                }
            }
            keys.push(("↑↓", "Scroll"));
            keys.push(("esc", "Back"));
        }
    }
    keys.extend([("?", "Keys"), ("q", "Quit")]);
    let keys = keys
        .into_iter()
        .flat_map(|(k, s)| [span(k, t.accent), span(format!(" {s}   "), t.muted)])
        .collect::<Vec<_>>();
    f.render_widget(Paragraph::new(Line::from(keys)), rows[1]);
    if app.dialog.is_some() {
        dialog(f, app, t);
    }
}

fn panel(f: &mut Frame, r: Rect, title: &str, active: bool, t: &Theme) -> Rect {
    let block = Block::default()
        .borders(Borders::TOP)
        .border_style(if active { t.good } else { t.edge })
        .title(Line::from(span(
            format!(" {title} "),
            if active { t.accent } else { t.muted },
        )));
    let body = inside(block.inner(r), 1, 0);
    f.render_widget(block, r);
    body
}
fn list(f: &mut Frame, r: Rect, items: Vec<ListItem<'static>>, selected: Option<usize>, t: &Theme) {
    let widget = List::new(items)
        .highlight_style(t.selected)
        .highlight_symbol("▸ ")
        .repeat_highlight_symbol(false);
    f.render_stateful_widget(widget, r, &mut ListState::default().with_selected(selected));
}
fn projects(f: &mut Frame, r: Rect, a: &App, t: &Theme) {
    let rows = a.visible();
    let title = if a.filter.is_empty() {
        format!("Projects · {}", rows.len())
    } else {
        format!("Projects / {} · {}", clean(&a.filter), rows.len())
    };
    let r = panel(f, r, &title, a.pane == Pane::Projects, t);
    if rows.is_empty() {
        let msg = if a.filter.is_empty() {
            "No saved projects\n\na  Add a projects folder"
        } else {
            "No matches\n\nesc  Clear filter"
        };
        f.render_widget(Paragraph::new(msg).style(t.muted), inside(r, 1, 1));
        return;
    }
    let selected = rows.iter().position(|p| Some(&p.id) == a.project.as_ref());
    let items = rows
        .into_iter()
        .map(|p| {
            let local = p.checkouts.iter().filter(|c| c.available).count();
            let state = match local {
                0 if p.checkouts.is_empty() => "History only".into(),
                0 => "Offline".into(),
                1 => "Local".into(),
                n => format!("{n} local"),
            };
            let id =
                p.id.parse()
                    .map(|id| a.project_ids.short(id))
                    .unwrap_or_else(|_| p.id.clone());
            ListItem::new(vec![
                line(&p.name, t.ink.add_modifier(Modifier::BOLD)),
                Line::from(vec![
                    span(id, t.muted),
                    span(" · ", t.edge),
                    span(state, if local > 0 { t.good } else { t.muted }),
                ]),
                Line::default(),
            ])
        })
        .collect();
    list(f, r, items, selected, t);
}
fn runs(f: &mut Frame, r: Rect, a: &App, t: &Theme) {
    let r = panel(
        f,
        r,
        &format!("Runs · {}", a.runs.len()),
        a.pane == Pane::Runs,
        t,
    );
    if a.entry().is_none() {
        f.render_widget(
            Paragraph::new(line("Select a project", t.muted)),
            inside(r, 1, 1),
        );
        return;
    }
    let room = r.height >= 6;
    let [context, r] = Layout::vertical([
        Constraint::Length(if room { 2 } else { 0 }),
        Constraint::Min(0),
    ])
    .areas(r);
    if let Some(p) = a.entry() {
        f.render_widget(Paragraph::new(line(&p.bundle, t.muted)), context);
    }
    if a.runs.is_empty() {
        f.render_widget(Paragraph::new(line("No recorded runs", t.muted)), r);
        return;
    }
    let items = a
        .runs
        .iter()
        .map(|run| {
            let state = run.status_text();
            let date = run.date().get(..16).unwrap_or(run.date());
            let origin = match run {
                ListedRun::History(h) => format!("r{}", h.id),
                ListedRun::Check(_) => "Check".into(),
            };
            ListItem::new(vec![
                Line::from(vec![
                    span(run.title(), t.ink.add_modifier(Modifier::BOLD)),
                    span("  ", t.muted),
                    span(state, t.state(state)),
                ]),
                Line::from(vec![
                    span(date, t.muted),
                    span(" · ", t.edge),
                    span(origin, t.muted),
                ]),
                Line::default(),
            ])
        })
        .collect();
    list(f, r, items, Some(a.run_index), t);
}

// Wrap before scrolling so long checkout paths, identifiers and event messages remain readable.
struct Document {
    lines: Vec<Line<'static>>,
    width: u16,
}
impl Document {
    fn new(width: u16) -> Self {
        Self {
            lines: vec![],
            width,
        }
    }
    fn write(&mut self, s: impl AsRef<str>, style: Style) {
        for part in wrap(&clean(s.as_ref()), self.width as usize) {
            self.lines.push(line(part, style));
        }
    }
    fn gap(&mut self) {
        self.lines.push(Line::default());
    }
    fn field(&mut self, k: &str, v: impl AsRef<str>, t: &Theme) {
        let v = clean(v.as_ref());
        let label = format!("{k:<10}");
        if self.width > 20 && console::measure_text_width(&v) + label.len() <= self.width as usize {
            self.lines
                .push(Line::from(vec![span(label, t.muted), span(v, t.ink)]));
        } else {
            self.write(k, t.muted);
            self.write(v, t.ink);
        }
    }
    fn render(self, f: &mut Frame, r: Rect, offset: &mut u16) {
        *offset = (*offset).min(
            self.lines
                .len()
                .saturating_sub(r.height as usize)
                .min(u16::MAX as usize) as u16,
        );
        f.render_widget(Paragraph::new(self.lines).scroll((*offset, 0)), r);
    }
}
fn details(f: &mut Frame, r: Rect, a: &mut App, t: &Theme) {
    let title = match a.selected_run() {
        Some(ListedRun::History(_)) => "Upload receipt",
        Some(ListedRun::Check(_)) => "Release check",
        None => "Detail",
    };
    let r = panel(f, r, title, a.pane == Pane::Detail, t);
    let mut d = Document::new(r.width);
    match a.selected_run() {
        None => d.write("Select a run", t.muted),
        Some(run) => {
            d.write(
                format!("{}  ·  {}", run.title(), run.status_text()),
                t.state(run.status_text()).add_modifier(Modifier::BOLD),
            );
            d.gap();
            match run {
                ListedRun::History(h) => {
                    d.field("Receipt", run.key(), t);
                    d.field("Uploaded", format!("{} local", h.receipt.uploaded_local), t);
                    d.field("Commit", &h.receipt.commit, t);
                    d.field("Bundle", &h.bundle, t);
                    if let Some(id) = &h.receipt.delivery {
                        d.field("Delivery", id, t);
                    }
                    if let Some(ipa) = &h.receipt.ipa {
                        d.field("IPA", path_label(ipa), t);
                    }
                    if let Some(present) = h.ipa_present {
                        d.field("On disk", if present { "Yes" } else { "Missing" }, t);
                    }
                    if !h.sources.is_empty() {
                        d.gap();
                        d.write("Imported from", t.muted);
                        for source in &h.sources {
                            d.write(
                                format!(
                                    "{} · line {}",
                                    path_label(source.path.as_ref()),
                                    source.line
                                ),
                                t.ink,
                            );
                        }
                    }
                }
                ListedRun::Check(c) => {
                    let c = a.detail.as_ref().unwrap_or(c);
                    d.field("Stage", &c.stage, t);
                    if let Some(e) = &c.error {
                        d.write(e, t.bad);
                    }
                    d.gap();
                    d.write("Timeline · UTC · newest first", t.accent);
                    for e in c.events.iter().rev() {
                        let at = e.at.get(11..19).unwrap_or(&e.at);
                        d.write(format!("{at}  {}", e.stage), t.muted);
                        d.write(&e.message, t.ink);
                    }
                    d.gap();
                    d.field("Run", c.id.to_string(), t);
                    d.field("Checkout", path_label(&c.checkout), t);
                    d.field("Started", format!("{} local", c.started_local), t);
                    if let Some(v) = &c.commit {
                        d.field("Commit", v, t);
                    }
                    if let Some(v) = &c.archive {
                        d.field("Archive", path_label(v), t);
                    }
                    if let Some(v) = &c.sha256 {
                        d.field("SHA-256", v, t);
                    }
                }
            }
        }
    }
    d.render(f, r, &mut a.scroll);
}

fn dialog(f: &mut Frame, a: &mut App, t: &Theme) {
    let full = f.area();
    let width = full.width.saturating_sub(4).clamp(1, 68);
    let height = match &a.dialog {
        Some(
            Dialog::Keys { .. }
            | Dialog::Discovery { .. }
            | Dialog::ImportSources { .. }
            | Dialog::Workflows { .. }
            | Dialog::Preview { .. },
        ) => 21,
        Some(Dialog::Start { paths, .. }) => 8 + paths.len().min(6) as u16,
        _ => 8,
    }
    .min(full.height.saturating_sub(2).max(1));
    let area = Rect::new(
        full.x + (full.width - width) / 2,
        full.y + (full.height - height) / 2,
        width,
        height,
    );
    let modal = a.dialog.as_mut().unwrap();
    let title = match modal {
        Dialog::Keys { .. } => "Keyboard",
        Dialog::ImportSources { .. } => "Choose Codemagic project",
        Dialog::Workflows { .. } => "Choose workflow",
        Dialog::Loading(_) | Dialog::Preview { .. } => "Codemagic import preview",
        Dialog::Folder {
            project: Some(_), ..
        } => "Locate checkout",
        Dialog::Folder { .. } => "Add projects folder",
        Dialog::Start { .. } => "Start release check",
        Dialog::Cancel(_) => "Cancel check?",
        Dialog::Filter { .. } => "Filter projects",
        Dialog::Discovery { .. } => "Discovery",
    };
    let block = Block::bordered()
        .style(t.base)
        .border_style(t.good)
        .title(span(format!(" {title} "), t.accent));
    f.render_widget(Clear, area);
    f.render_widget(block, area);
    let inner = inside(area, 2, 1);
    let rows = stack(inner, [Constraint::Min(1), Constraint::Length(1)]);
    let mut d = Document::new(rows[0].width);
    let mut offset = 0;
    let mut hint = "esc  Close";
    match modal {
        Dialog::ImportSources { paths, index } => {
            let items = paths
                .iter()
                .map(|p| ListItem::new(line(path_label(p), t.ink)))
                .collect();
            list(f, rows[0], items, Some(*index), t);
            f.render_widget(
                Paragraph::new(line("↑↓  Select    enter  Workflows    esc  Back", t.muted)),
                rows[1],
            );
            return;
        }
        Dialog::Workflows { names, index, .. } => {
            let items = names
                .iter()
                .map(|p| ListItem::new(line(p, t.ink)))
                .collect();
            list(f, rows[0], items, Some(*index), t);
            f.render_widget(
                Paragraph::new(line("↑↓  Select    enter  Preview    esc  Back", t.muted)),
                rows[1],
            );
            return;
        }
        Dialog::Loading(_) => d.write("Reading workflow and project settings…", t.muted),
        Dialog::Preview { report, scroll } => {
            d.field("Workflow", &report.workflow, t);
            d.field("Target", path_label(&report.path), t);
            for item in &report.items {
                d.gap();
                d.write(
                    format!("{} · {}", item.location, item.disposition),
                    t.accent,
                );
                d.write(&item.detail, t.ink);
            }
            for change in &report.changes {
                d.write(change, t.ink);
            }
            for conflict in &report.conflicts {
                d.write(
                    format!("Resolve {} before applying", conflict.field),
                    t.warn,
                );
            }
            d.gap();
            d.write(
                "Apply from the project folder with lift import codemagic --workflow NAME --apply.",
                t.muted,
            );
            offset = *scroll;
            hint = "↑↓  Scroll    esc  Close";
        }
        Dialog::Keys { scroll } => {
            offset = *scroll;
            hint = "↑↓  Scroll    esc  Close";
            for (key, action) in [
                ("↑ ↓ / j k", "Move selection or scroll"),
                ("↵ / →", "Open project or run"),
                ("esc / ←", "Go back"),
                ("/", "Filter projects by name, bundle or ID"),
                ("a / l", "Add folder / locate checkout"),
                ("r / d", "Rescan folders / discovery results"),
                ("i", "Preview a discovered Codemagic workflow"),
                ("c", "Start a check from a checkout"),
                ("x / v", "Cancel running check / verify checked archive"),
                ("PgUp/Dn", "Move eight rows"),
                ("q", "Quit and detach from workers"),
            ] {
                d.field(key, action, t);
            }
        }
        Dialog::Filter { .. } => {
            d.write("Name, bundle or ID", t.muted);
            d.write(format!("› {}▏", a.filter), t.ink);
            hint = "enter  Keep filter    esc  Undo";
        }
        Dialog::Folder { project, input } => {
            d.write(
                if project.is_some() {
                    "Folder containing this project’s lift.toml"
                } else {
                    "Folder to scan for Lift projects"
                },
                t.muted,
            );
            d.write(format!("› {input}▏"), t.ink);
            hint = "enter  Save    esc  Back";
        }
        Dialog::Start { name, paths, index } => {
            d.write(
                format!("Run project checks and build {name} locally."),
                t.ink,
            );
            d.gap();
            for (i, (path, _)) in paths.iter().enumerate() {
                let selected = i == *index;
                if selected {
                    offset = d
                        .lines
                        .len()
                        .saturating_sub(rows[0].height.saturating_sub(2) as usize)
                        as u16;
                }
                d.write(
                    format!(
                        "{} {}",
                        if selected { "▸" } else { " " },
                        path_label(path.parent().unwrap_or(path))
                    ),
                    if selected { t.accent } else { t.muted },
                );
            }
            hint = if paths.len() > 1 {
                "↑↓  Checkout    enter  Start    esc  Back"
            } else {
                "enter  Start    esc  Back"
            };
        }
        Dialog::Cancel(id) => {
            d.write(id.to_string(), t.ink);
            d.write("Lift will stop after the current phase finishes.", t.warn);
            hint = "y / enter  Request cancellation    esc  Back";
        }
        Dialog::Discovery { scroll } => {
            d.write("Saved folders", t.accent);
            if a.library.roots.is_empty() {
                d.write("No folders saved", t.muted);
            }
            for root in &a.library.roots {
                d.write(path_label(root), t.ink);
            }
            if !a.library.codemagic.is_empty() {
                d.gap();
                d.write("Codemagic workflows", t.accent);
                for p in &a.library.codemagic {
                    d.write(path_label(p), t.ink);
                }
                d.write("Press esc, then i to preview a workflow.", t.muted);
            }
            if !a.library.issues.is_empty() {
                d.gap();
                d.write("Scan issues", t.warn);
                for issue in &a.library.issues {
                    d.write(issue, t.ink);
                }
            }
            offset = *scroll;
            hint = "↑↓  Scroll    esc  Close";
        }
    }
    d.render(f, rows[0], &mut offset);
    if let Dialog::Discovery { scroll } | Dialog::Keys { scroll } | Dialog::Preview { scroll, .. } =
        modal
    {
        *scroll = offset;
    }
    f.render_widget(Paragraph::new(line(hint, t.muted)), rows[1]);
}
