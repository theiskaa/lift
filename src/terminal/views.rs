use super::{
    Cell, Screen,
    Tone::{self, *},
    path_label,
};
use crate::{ListOptions, ListedRun};
use anyhow::Result;
use lift::{
    archive, checks, codemagic, history,
    ids::{Ids, Kind},
    library, onboarding, store,
};
use std::path::Path;
use uuid::Uuid;

fn count(n: usize, singular: &str, plural: &str) -> String {
    format!("{n} {}", if n == 1 { singular } else { plural })
}
fn state(s: &str) -> (&str, Tone) {
    match s {
        "checked" => ("Checked", Good),
        "uploaded" => ("Uploaded", Good),
        "running" => ("Running", Accent),
        "failed" => ("Failed", Bad),
        "interrupted" => ("Interrupted", Warn),
        "cancelled" => ("Cancelled", Warn),
        _ => (s, Plain),
    }
}
fn checkout(p: &library::Entry) -> (String, Tone) {
    let all = p.checkouts.len();
    let local = p.checkouts.iter().filter(|c| c.available).count();
    match (local, all) {
        (0, 0) => ("History only".into(), Muted),
        (0, _) => ("Offline".into(), Warn),
        (1, 1) => ("Local".into(), Good),
        (n, m) if n == m => (format!("{n} local"), Good),
        _ => (format!("{local}/{all} local"), Warn),
    }
}
fn build(version: Option<&str>, number: Option<&str>) -> String {
    match (version, number) {
        (Some(v), Some(n)) => format!("{v} ({n})"),
        (Some(v), None) => v.into(),
        (None, Some(n)) => n.into(),
        _ => "—".into(),
    }
}

impl Screen<'_> {
    pub fn projects(&mut self, lib: &library::Library, options: &ListOptions) -> Result<()> {
        if options.quiet {
            if !lib.projects.is_empty() {
                let ids = Ids::load(Kind::Project)?;
                for project in &lib.projects {
                    self.id(&options.id(&ids, project.id.parse()?))?;
                }
            }
            return Ok(());
        }
        if lib.projects.is_empty() {
            self.line("No saved projects yet.", Muted)?;
            if lib.roots.is_empty() {
                self.line("lift project add <folder>", Accent)?;
            } else {
                self.line("Run lift init --apply in an app to register it.", Plain)?;
            }
        } else {
            let ids = Ids::load(Kind::Project)?;
            let uploads = store::latest_uploads()?;
            let mut rows = vec![];
            for p in &lib.projects {
                let (status, tone) = checkout(p);
                rows.push([
                    Cell::new(&p.name, Strong),
                    Cell::new(options.id(&ids, p.id.parse()?), Accent),
                    Cell::new(
                        uploads
                            .get(&p.id)
                            .map(|(v, n)| build(Some(v), Some(n)))
                            .unwrap_or_else(|| "—".into()),
                        Plain,
                    ),
                    Cell::new(&p.bundle, Plain),
                    Cell::new(status, tone),
                ]);
            }
            self.table(
                [
                    ("Project", 12),
                    ("ID", usize::MAX),
                    ("Last upload", 11),
                    ("Bundle ID", 16),
                    ("Checkout", 12),
                ],
                &rows,
            )?;
        }
        if !lib.codemagic.is_empty() {
            self.section("Codemagic files")?;
            for path in &lib.codemagic {
                self.line(&path_label(path), Plain)?;
            }
        }
        if !lib.issues.is_empty() {
            self.section("Scan issues")?;
            for issue in &lib.issues {
                self.line(issue, Warn)?;
            }
        }
        Ok(())
    }
    pub fn project(&mut self, p: &library::Entry) -> Result<()> {
        let (status, tone) = checkout(p);
        self.field("Project", &p.id, Accent)?;
        self.field("Name", &p.name, Strong)?;
        self.field("Bundle ID", &p.bundle, Plain)?;
        if let Some((version, number)) = store::latest_uploads()?.get(&p.id) {
            self.field("Last upload", &build(Some(version), Some(number)), Plain)?;
        }
        if let Some(team) = &p.team {
            self.field("Team", team, Plain)?;
        }
        self.field("Checkout", &status, tone)?;
        for c in &p.checkouts {
            if let Some(source) = &c.source {
                self.field("Source", &path_label(source), Strong)?;
            }
            self.field(
                if c.available { "Local" } else { "Offline" },
                &path_label(&c.path),
                if c.available { Plain } else { Warn },
            )?;
        }
        Ok(())
    }
    pub fn located(&mut self, id: &str, path: &Path) -> Result<()> {
        self.heading("Checkout located", "")?;
        self.field("Project", id, Accent)?;
        self.field("Manifest", &path_label(path), Plain)?;
        Ok(())
    }
    pub fn merged(&mut self, r: &library::Merge) -> Result<()> {
        self.heading(
            "Project merge",
            if r.applied { "Applied" } else { "Preview" },
        )?;
        self.field("From", &r.from, Accent)?;
        self.field("Into", &r.into, Accent)?;
        self.field("Destination", &r.destination, Plain)?;
        self.field(
            "History",
            &format!(
                "{} · {}",
                count(r.checks, "check", "checks"),
                count(r.uploads, "upload", "uploads")
            ),
            Plain,
        )?;
        for p in &r.checkouts {
            self.field("Checkout", &path_label(p), Plain)?;
        }
        Ok(())
    }
    pub fn init(&mut self, r: &onboarding::Init) -> Result<()> {
        self.heading(
            "Project manifest",
            if r.applied { "Created" } else { "Preview" },
        )?;
        self.field("File", &path_label(&r.path), Plain)?;
        self.gap()?;
        for line in r.manifest.lines() {
            self.line(line, if line.starts_with('[') { Accent } else { Plain })?;
        }
        Ok(())
    }
    pub fn doctor(&mut self, d: &onboarding::Diagnosis) -> Result<()> {
        self.heading("Doctor", &d.project)?;
        for (ok, title, tone) in [(false, "Needs attention", Warn), (true, "Passed", Good)] {
            let findings: Vec<_> = d.findings.iter().filter(|f| f.ok == ok).collect();
            if findings.is_empty() {
                continue;
            }
            self.line(&format!("{title}  {}", findings.len()), tone)?;
            for f in findings {
                self.field(f.phase, &f.detail, Plain)?;
            }
            if !ok && d.findings.iter().any(|f| f.ok) {
                self.gap()?;
            }
        }
        Ok(())
    }
    pub fn migration(&mut self, r: &codemagic::Report) -> Result<()> {
        self.heading(
            "Codemagic import",
            if r.unchanged {
                "Up to date"
            } else if r.applied {
                "Applied"
            } else {
                "Preview"
            },
        )?;
        self.field("Workflow", &r.workflow, Strong)?;
        self.field("Source", &r.source, Plain)?;
        if let Some(commit) = &r.commit {
            self.field("Revision", commit, Muted)?;
        }
        self.field("Manifest", &path_label(&r.path), Plain)?;
        self.gap()?;
        let rows: Vec<_> = r
            .items
            .iter()
            .map(|i| {
                let (label, tone) = match i.disposition {
                    "translated" => ("Translated", Good),
                    "repo_command" => ("Repo command", Plain),
                    "local_setup" => ("Local setup", Warn),
                    "review" => ("Review", Warn),
                    "reviewed" => ("Reviewed", Muted),
                    other => (other, Plain),
                };
                [
                    Cell::new(&i.location, Strong),
                    Cell::new(label, tone),
                    Cell::new(&i.detail, Plain),
                ]
            })
            .collect();
        self.table(
            [("Source field", 14), ("Action", 11), ("Details", 25)],
            &rows,
        )?;
        if !r.changes.is_empty() {
            self.section("Manifest changes")?;
            for k in &r.changes {
                self.line(k, Plain)?;
            }
        }
        if !r.conflicts.is_empty() {
            self.section("Conflicts")?;
            for c in &r.conflicts {
                self.line(&c.field, Warn)?;
                for (label, val) in [("Local", &c.local), ("Proposed", &c.proposed)] {
                    self.field(
                        label,
                        &val.as_ref()
                            .map(ToString::to_string)
                            .unwrap_or_else(|| "Absent".into()),
                        Plain,
                    )?;
                }
            }
        }
        Ok(())
    }
    pub fn imported(&mut self, p: &str, r: &history::ImportSummary) -> Result<()> {
        self.heading(
            "Upload history",
            if r.applied { "Applied" } else { "Preview" },
        )?;
        self.field("Project", p, Strong)?;
        self.field("New", &r.added.to_string(), Plain)?;
        self.field("Enriched", &r.enriched.to_string(), Plain)?;
        self.field("Unchanged", &r.unchanged.to_string(), Muted)?;
        Ok(())
    }
    pub fn runs(&mut self, runs: &[ListedRun], options: &ListOptions) -> Result<()> {
        if runs.is_empty() {
            if !options.quiet {
                self.line("No release history yet.", Muted)?;
            }
            return Ok(());
        }
        let ids = Ids::load(Kind::Check)?;
        let run_id = |run: &ListedRun| match run {
            ListedRun::History(r) => format!("r{}", r.id),
            ListedRun::Check(r) => options.id(&ids, r.id),
        };
        if options.quiet {
            for run in runs {
                self.id(&run_id(run))?;
            }
            return Ok(());
        }
        let mut rows = vec![];
        for run in runs {
            let (name, version, status, commit) = match run {
                ListedRun::History(r) => (
                    r.project.as_str(),
                    build(Some(&r.receipt.version), Some(&r.receipt.build)),
                    "uploaded",
                    Some(r.receipt.commit.as_str()),
                ),
                ListedRun::Check(r) => (
                    r.project.as_str(),
                    build(
                        r.version.as_deref(),
                        r.build.map(|b| b.to_string()).as_deref(),
                    ),
                    r.status.as_str(),
                    r.commit.as_deref(),
                ),
            };
            let (status, tone) = state(status);
            rows.push([
                Cell::new(name, Strong),
                Cell::new(version, Plain),
                Cell::new(status, tone),
                Cell::new(run_id(run), Accent),
                Cell::new(run.date().get(..16).unwrap_or(run.date()), Plain),
                Cell::new(commit.and_then(|s| s.get(..8)).unwrap_or("—"), Muted),
            ]);
        }
        self.table(
            [
                ("Project", 10),
                ("Build", 10),
                ("Status", 8),
                ("ID", usize::MAX),
                ("Time (local)", 16),
                ("Commit", 8),
            ],
            &rows,
        )?;
        Ok(())
    }
    pub fn receipt(&mut self, r: &store::Run) -> Result<()> {
        self.field("Receipt", &format!("r{}", r.id), Accent)?;
        self.field("Project", &r.project, Strong)?;
        self.field("Status", "Uploaded", Good)?;
        self.field(
            "Build",
            &build(Some(&r.receipt.version), Some(&r.receipt.build)),
            Strong,
        )?;
        self.field(
            "Uploaded",
            &format!("{} (local)", r.receipt.uploaded_local),
            Plain,
        )?;
        self.field("Commit", &r.receipt.commit, Plain)?;
        self.field("Bundle ID", &r.bundle, Plain)?;
        if let Some(s) = &r.receipt.delivery {
            self.field("Delivery", s, Plain)?;
        }
        if let Some(p) = &r.receipt.ipa {
            self.field("IPA", &path_label(p), Plain)?;
        }
        for s in &r.sources {
            if s.line == 0
                && let Some(run) = s.path.strip_prefix("lift:")
            {
                self.field("Lift run", run, Accent)?;
                continue;
            }
            self.field(
                "Source",
                &format!("{}:{}", path_label(Path::new(&s.path)), s.line),
                Muted,
            )?;
        }
        Ok(())
    }
    pub fn started(&mut self, id: Uuid) -> Result<()> {
        self.heading("Release check", "Started")?;
        self.field("Run", &id.to_string(), Accent)?;
        self.field("Follow", &format!("lift status {id} --follow"), Plain)?;
        Ok(())
    }
    pub fn event(&mut self, e: &checks::Event) -> Result<()> {
        self.field(
            &format!("{}  {}", e.at.get(11..19).unwrap_or(&e.at), e.stage),
            &e.message,
            Plain,
        )?;
        Ok(())
    }
    pub fn check(&mut self, r: &checks::Check, events: bool, verified: bool) -> Result<()> {
        self.field("Run", &r.id.to_string(), Accent)?;
        self.field("Project", &r.project, Strong)?;
        if verified {
            self.field("Archive seal", "Verified", Good)?;
        }
        let (label, tone) = state(&r.status);
        self.field("Status", label, tone)?;
        self.field("Stage", &r.stage, Plain)?;
        self.field(
            "Build",
            &build(
                r.version.as_deref(),
                r.build.map(|b| b.to_string()).as_deref(),
            ),
            Strong,
        )?;
        self.field("Started", &format!("{} (local)", r.started_local), Plain)?;
        if let Some(c) = &r.commit {
            self.field("Commit", c, Plain)?;
        }
        if events && !r.events.is_empty() {
            self.section("Timeline (UTC)")?;
            for e in &r.events {
                self.event(e)?;
            }
        }
        if let Some(p) = &r.archive {
            self.section("Archive")?;
            self.line(&path_label(p), Plain)?;
        }
        if let Some(d) = &r.sha256 {
            self.field("SHA-256", d, Muted)?;
        }
        if let Some(err) = &r.error {
            self.section("Failure")?;
            self.line(err, Bad)?;
        }
        Ok(())
    }
    pub fn inspect(&mut self, r: &archive::Inspection) -> Result<()> {
        self.heading("Archive inspection", &r.app.id)?;
        self.field(
            "Build",
            &build(Some(&r.app.version), Some(&r.app.build)),
            Strong,
        )?;
        self.field("Team", &r.team, Plain)?;
        self.field("Archive", &path_label(&r.archive), Plain)?;
        for (kind, b) in
            std::iter::once(("App", &r.app)).chain(r.extensions.iter().map(|b| ("Extension", b)))
        {
            self.section(kind)?;
            self.line(&b.id, Strong)?;
            for (arch, id) in &b.symbol_uuids {
                self.field(arch, &format!("Matched dSYM  {id}"), Good)?;
            }
        }
        Ok(())
    }
}
