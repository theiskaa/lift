mod watch;
use crate::{project::Project, store};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
use uuid::Uuid;
use walkdir::{DirEntry, WalkDir};
pub use watch::DiscoveryWatch;

pub(crate) const SCHEMA: &str = "
CREATE TABLE roots(path TEXT PRIMARY KEY NOT NULL);
CREATE TABLE checkouts(path TEXT PRIMARY KEY NOT NULL, project TEXT NOT NULL, name TEXT NOT NULL,
 team TEXT, bundle TEXT NOT NULL, available INTEGER NOT NULL);
CREATE INDEX checkout_projects ON checkouts(project);
CREATE TABLE aliases(old TEXT PRIMARY KEY NOT NULL, target TEXT NOT NULL);
PRAGMA user_version=3;";

#[derive(Clone, Serialize)]
pub struct Checkout {
    pub path: PathBuf,
    pub manifest_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<PathBuf>,
    pub available: bool,
}
impl Checkout {
    pub fn root(&self) -> &Path {
        self.source
            .as_deref()
            .unwrap_or_else(|| self.path.parent().unwrap_or(&self.path))
    }
}

fn has_links(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='checkout_links')",
        [],
        |r| r.get(0),
    )?)
}

#[derive(Clone, Serialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub team: Option<String>,
    pub bundle: String,
    pub checkouts: Vec<Checkout>,
}
#[derive(Serialize, Default)]
pub struct Library {
    pub roots: Vec<PathBuf>,
    pub projects: Vec<Entry>,
    pub codemagic: Vec<PathBuf>,
    pub issues: Vec<String>,
}

pub(crate) fn visible(e: &DirEntry) -> bool {
    let n = e.file_name().to_string_lossy();
    e.depth() == 0
        || !(n.starts_with('.')
            || matches!(
                n.as_ref(),
                "node_modules"
                    | "Pods"
                    | "Carthage"
                    | "DerivedData"
                    | "build"
                    | "dist"
                    | "target"
                    | "vendor"
                    | "coverage"
            )
            || n.ends_with(".xcarchive")
            || n.ends_with(".app")
            || n.ends_with(".framework"))
}
fn path_text(p: &Path) -> Result<&str> {
    p.to_str().context("Lift needs a UTF-8 path")
}
fn root_list(db: &Connection) -> Result<Vec<PathBuf>> {
    if store::version(db)? < 3 {
        return Ok(vec![]);
    }
    Ok(db
        .prepare("SELECT path FROM roots ORDER BY path")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .map(PathBuf::from)
        .collect())
}
pub(crate) fn canonical_id(db: &Connection, id: &str) -> Result<String> {
    if store::version(db)? < 3 {
        return Ok(id.to_owned());
    }
    Ok(db
        .query_row("SELECT target FROM aliases WHERE old=?1", [id], |r| {
            r.get(0)
        })
        .optional()?
        .unwrap_or_else(|| id.to_owned()))
}
pub(crate) fn filter_column(db: &Connection, column: &str) -> Result<String> {
    Ok(if store::version(db)? >= 3 {
        format!("COALESCE((SELECT target FROM aliases WHERE old={column}),{column})")
    } else {
        column.to_owned()
    })
}

fn entries(db: &Connection) -> Result<Vec<Entry>> {
    let mut groups = BTreeMap::new();
    let mut add = |id: String,
                   name: String,
                   team: Option<String>,
                   bundle: String,
                   checkout: Option<Checkout>|
     -> Result<()> {
        let key = canonical_id(db, &id)?;
        let entry = groups.entry(key.clone()).or_insert_with(|| Entry {
            id: key.clone(),
            name: name.clone(),
            team: team.clone(),
            bundle: bundle.clone(),
            checkouts: vec![],
        });
        if key == id {
            entry.name = name;
            entry.team = team;
            entry.bundle = bundle;
        }
        if let Some(checkout) = checkout {
            entry.checkouts.push(checkout);
        }
        Ok(())
    };
    let mut q = db.prepare("SELECT id,name,team,bundle FROM projects ORDER BY id")?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        add(r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, None)?;
    }
    if store::version(db)? >= 3 {
        let sql = if has_links(db)? {
            "SELECT c.project,c.name,c.team,c.bundle,c.path,c.available,l.source FROM checkouts c LEFT JOIN checkout_links l ON l.manifest=c.path AND l.project=c.project ORDER BY c.path,l.source"
        } else {
            "SELECT project,name,team,bundle,path,available,NULL FROM checkouts ORDER BY path"
        };
        let mut q = db.prepare(sql)?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let id: String = r.get(0)?;
            let source = r.get::<_, Option<String>>(6)?.map(PathBuf::from);
            add(
                id.clone(),
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                Some(Checkout {
                    manifest_id: id,
                    path: PathBuf::from(r.get::<_, String>(4)?),
                    available: r.get::<_, bool>(5)? && source.as_ref().is_none_or(|p| p.is_dir()),
                    source,
                }),
            )?;
        }
    }
    let mut all: Vec<_> = groups.into_values().collect();
    all.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    Ok(all)
}

pub(crate) fn validate_identity(db: &Connection, p: &Project) -> Result<()> {
    if store::version(db)? < 3 {
        return Ok(());
    }
    let id = canonical_id(db, &p.id.to_string())?;
    for (table, column) in [("projects", "id"), ("checkouts", "project")] {
        let matched = filter_column(db, column)?;
        let sql = format!(
            "SELECT EXISTS(SELECT 1 FROM {table} WHERE {matched}=?1 AND
            (bundle<>?2 OR (team IS NOT NULL AND ?3 IS NOT NULL AND team<>?3)))"
        );
        let conflict: bool =
            db.query_row(&sql, params![id, p.apple.bundle, p.apple.team], |row| {
                row.get(0)
            })?;
        ensure!(
            !conflict,
            "project ID {id} has conflicting Apple destinations"
        );
    }
    Ok(())
}
fn save(db: &Connection, path: &Path, p: &Project) -> Result<()> {
    validate_identity(db, p)?;
    db.execute(
        "INSERT INTO checkouts(path,project,name,team,bundle,available) VALUES(?1,?2,?3,?4,?5,1)
         ON CONFLICT(path) DO UPDATE SET project=excluded.project,name=excluded.name,
             team=excluded.team,bundle=excluded.bundle,available=1",
        params![
            path_text(path)?,
            p.id.to_string(),
            p.name,
            p.apple.team,
            p.apple.bundle
        ],
    )?;
    Ok(())
}
pub(crate) fn install(root: &Path, old: Option<&str>, new: &str) -> Result<()> {
    let project = Project::parse(new)?;
    let mut db = store::writer(&store::db_path()?)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    save(&tx, &root.join("lift.toml"), &project)?;
    crate::onboarding::write_manifest(root, old, new)?;
    tx.commit()?;
    Ok(())
}

pub fn snapshot() -> Result<Library> {
    let db = store::reader(&store::db_path()?)?;
    let (codemagic, issues) = if db.table_exists(None, "discovery_report")? {
        let (files, issues): (String, String) = db.query_row(
            "SELECT files,issues FROM discovery_report WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        (
            serde_json::from_str(&files)?,
            serde_json::from_str(&issues)?,
        )
    } else {
        Default::default()
    };
    Ok(Library {
        projects: entries(&db)?,
        roots: root_list(&db)?,
        codemagic,
        issues,
    })
}

/// Persist the folder before discovery so closing a viewer during its scan is harmless.
pub fn add_root(folder: &Path) -> Result<()> {
    let root = folder
        .canonicalize()
        .with_context(|| format!("locate {}", folder.display()))?;
    ensure!(root.is_dir(), "choose a directory to scan");
    let db = store::writer(&store::db_path()?)?;
    db.execute(
        "INSERT OR IGNORE INTO roots VALUES(?1)",
        [path_text(&root)?],
    )?;
    Ok(())
}

pub fn scan(add: Option<&Path>) -> Result<Library> {
    if let Some(root) = add {
        add_root(root)?;
    }
    let path = store::db_path()?;
    let db = store::reader(&path)?;
    let roots = root_list(&db)?;
    if roots.is_empty()
        && (store::version(&db)? < 3
            || !db.query_row("SELECT EXISTS(SELECT 1 FROM checkouts)", [], |r| {
                r.get::<_, bool>(0)
            })?)
    {
        return Ok(Library {
            projects: entries(&db)?,
            ..Default::default()
        });
    }
    let mut manifests = BTreeSet::new();
    let mut sources = BTreeSet::new();
    let mut issues = vec![];
    let mut visited = BTreeSet::new();
    let data_dir = path
        .parent()
        .context("invalid history path")?
        .canonicalize()
        .unwrap_or_else(|_| path.parent().unwrap().to_owned());
    for root in &roots {
        if !root.is_dir() {
            issues.push(format!("Root unavailable: {}", root.display()));
            continue;
        }
        for item in WalkDir::new(root)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| {
                visible(e)
                    && e.path() != data_dir
                    && (!e.file_type().is_dir()
                        || (!e.path().join(".liftignore").is_file()
                            && visited.insert(e.path().to_owned())))
            })
        {
            match item {
                Ok(e) if e.file_type().is_file() => match e.file_name().to_str() {
                    Some("lift.toml") => {
                        manifests.insert(e.into_path());
                    }
                    Some("codemagic.yaml" | "codemagic.yml") => {
                        sources.insert(e.into_path());
                    }
                    _ => {}
                },
                Err(e) => issues.push(e.to_string()),
                _ => {}
            }
        }
    }
    drop(db);
    let mut db = store::writer(&path)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let saved = tx
        .prepare("SELECT path FROM checkouts")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    // Explicitly located and initialized checkouts may be outside the saved scan roots.
    for saved_path in saved {
        let p = PathBuf::from(saved_path);
        if !roots.iter().any(|r| p.starts_with(r)) {
            manifests.insert(p);
        }
    }
    if has_links(&tx)? {
        let mut q = tx.prepare("SELECT DISTINCT manifest FROM checkout_links")?;
        for path in q.query_map([], |r| r.get::<_, String>(0))? {
            manifests.insert(path?.into());
        }
    }
    tx.execute("UPDATE checkouts SET available=0", [])?;
    for path in manifests {
        if !path.is_file() {
            continue;
        }
        match Project::load(&path).and_then(|p| save(&tx, &path, &p)) {
            Ok(()) => {}
            Err(_) => issues.push(format!(
                "Invalid manifest or conflicting project destination: {}",
                path.display()
            )),
        }
    }
    let projects = entries(&tx)?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS discovery_report(id INTEGER PRIMARY KEY,files TEXT NOT NULL,issues TEXT NOT NULL)")?;
    tx.execute("INSERT INTO discovery_report VALUES(1,?1,?2) ON CONFLICT(id) DO UPDATE SET files=excluded.files, issues=excluded.issues",
        params![serde_json::to_string(&sources)?, serde_json::to_string(&issues)?])?;
    tx.commit()?;
    Ok(Library {
        roots,
        projects,
        codemagic: sources.into_iter().collect(),
        issues,
    })
}

pub fn locate(id: Uuid, folder: &Path) -> Result<PathBuf> {
    let path = (if folder.is_dir() {
        folder.join("lift.toml")
    } else {
        folder.to_owned()
    })
    .canonicalize()?;
    let p = Project::load(&path)?;
    let mut db = store::writer(&store::db_path()?)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let wanted = canonical_id(&tx, &id.to_string())?;
    ensure!(
        entries(&tx)?.iter().any(|p| p.id == wanted),
        "unknown saved project {id}"
    );
    ensure!(
        canonical_id(&tx, &p.id.to_string())? == wanted,
        "manifest belongs to a different project"
    );
    save(&tx, &path, &p)?;
    for c in entries(&tx)?
        .into_iter()
        .filter(|e| e.id == wanted)
        .flat_map(|e| e.checkouts)
    {
        if !c.path.is_file() {
            tx.execute(
                "UPDATE checkouts SET available=0 WHERE path=?1",
                [path_text(&c.path)?],
            )?;
        }
    }
    tx.commit()?;
    Ok(path)
}

pub fn saved(id: Uuid) -> Result<Entry> {
    let db = store::reader(&store::db_path()?)?;
    let id = canonical_id(&db, &id.to_string())?;
    entries(&db)?
        .into_iter()
        .find(|p| p.id == id)
        .context("unknown project ID; run lift projects scan")
}
pub fn link(id: Uuid, manifest: &Path, source: &Path) -> Result<Entry> {
    let manifest = if manifest.is_dir() {
        manifest.join("lift.toml")
    } else {
        manifest.into()
    }
    .canonicalize()?;
    let source = source.canonicalize()?;
    ensure!(source.is_dir(), "choose the source checkout directory");
    let project = Project::load(&manifest)?;
    let mut db = store::writer(&store::db_path()?)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(
        canonical_id(&tx, &id.to_string())? == canonical_id(&tx, &project.id.to_string())?,
        "manifest belongs to another project"
    );
    save(&tx, &manifest, &project)?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS checkout_links(manifest TEXT NOT NULL,project TEXT NOT NULL,source TEXT NOT NULL,PRIMARY KEY(manifest,source));")?;
    tx.execute("INSERT INTO checkout_links(manifest,project,source) VALUES(?1,?2,?3) ON CONFLICT(manifest,source) DO UPDATE SET project=excluded.project",
        params![path_text(&manifest)?,project.id.to_string(),path_text(&source)?])?;
    tx.commit()?;
    saved(id)
}
/// Select a linked checkout when a repository intentionally keeps lift.toml elsewhere.
pub fn linked_source(path: &Path) -> Result<Option<Checkout>> {
    let path = path.canonicalize()?;
    let db = store::reader(&store::db_path()?)?;
    if !has_links(&db)? {
        return Ok(None);
    }
    let mut candidates: Vec<_> = entries(&db)?
        .into_iter()
        .flat_map(|p| p.checkouts)
        .filter(|c| c.available && c.source.is_some() && path.starts_with(c.root()))
        .collect();
    candidates.sort_by_key(|c| std::cmp::Reverse(c.root().components().count()));
    ensure!(
        candidates.len() < 2 || candidates[0].root() != candidates[1].root(),
        "several manifests are linked here; pass the manifest with --project"
    );
    Ok(candidates.into_iter().next())
}

/// An explicitly selected external manifest may have a saved source checkout.
pub fn source_for_manifest(manifest: &Path, cwd: &Path) -> Result<Option<PathBuf>> {
    let db = store::reader(&store::db_path()?)?;
    if !has_links(&db)? {
        return Ok(None);
    }
    let mut q = db.prepare(
        "SELECT source FROM checkout_links WHERE manifest=?1 AND project=?2 ORDER BY source",
    )?;
    let id = Project::load(manifest)?.id.to_string();
    let sources: Vec<PathBuf> = q
        .query_map(params![path_text(manifest)?, id], |r| r.get::<_, String>(0))?
        .map(|path| path.map(PathBuf::from))
        .collect::<rusqlite::Result<_>>()?;
    if sources.is_empty() {
        return Ok(None);
    }
    let online: Vec<_> = sources.into_iter().filter(|p| p.is_dir()).collect();
    if let Some(p) = online
        .iter()
        .filter(|p| cwd.starts_with(p))
        .max_by_key(|p| p.components().count())
    {
        return Ok(Some(p.to_path_buf()));
    }
    ensure!(
        !online.is_empty(),
        "linked checkout is unavailable; use --checkout PATH"
    );
    ensure!(
        online.len() == 1,
        "multiple checkouts use this manifest; choose one with --checkout PATH"
    );
    Ok(online.into_iter().next())
}
pub fn resolve_checkout(id: Uuid, cwd: &Path) -> Result<Checkout> {
    let paths: Vec<_> = saved(id)?
        .checkouts
        .into_iter()
        .filter(|c| {
            c.available && Project::load(&c.path).is_ok_and(|p| p.id.to_string() == c.manifest_id)
        })
        .collect();
    let mut matches: Vec<_> = paths.iter().filter(|p| cwd.starts_with(p.root())).collect();
    matches.sort_by_key(|p| std::cmp::Reverse(p.root().components().count()));
    if let Some(best) = matches.first()
        && matches.get(1).is_none_or(|next| next.root() != best.root())
    {
        return Ok((*best).clone());
    }
    ensure!(
        paths.len() <= 1,
        "multiple checkouts for {id}; select the manifest with --project PATH and the checkout with --checkout PATH"
    );
    paths
        .into_iter()
        .next()
        .context("checkout unavailable; use lift projects locate or lift projects link")
}
pub fn resolve(id: Uuid, cwd: &Path) -> Result<PathBuf> {
    Ok(resolve_checkout(id, cwd)?.path)
}

#[derive(Serialize)]
pub struct Merge {
    pub from: String,
    pub into: String,
    pub applied: bool,
    pub checkouts: Vec<PathBuf>,
    pub destination: String,
    pub checks: usize,
    pub uploads: usize,
}
pub fn merge(old: Uuid, into: Uuid, apply: bool) -> Result<Merge> {
    let path = store::db_path()?;
    let mut db = if apply {
        store::writer(&path)?
    } else {
        store::reader(&path)?
    };
    let tx = db.transaction_with_behavior(if apply {
        TransactionBehavior::Immediate
    } else {
        TransactionBehavior::Deferred
    })?;
    let from = canonical_id(&tx, &old.to_string())?;
    let into = canonical_id(&tx, &into.to_string())?;
    let all = entries(&tx)?;
    let get = |id: &str| {
        all.iter()
            .find(|p| p.id == id)
            .context("unknown project in merge")
    };
    let a = get(&from)?;
    let b = get(&into)?;
    ensure!(
        a.team.is_some() && a.team == b.team && a.bundle == b.bundle,
        "merging requires the same known Apple team and bundle"
    );
    let count = |table: &str, col: &str| -> Result<usize> {
        if table == "checks" && store::version(&tx)? < 2 {
            return Ok(0);
        }
        let col = filter_column(&tx, col)?;
        Ok(tx.query_row(
            &format!("SELECT count(*) FROM {table} WHERE {col} IN (?1,?2)"),
            params![from, into],
            |r| r.get(0),
        )?)
    };
    let report = Merge {
        from: from.clone(),
        into: into.clone(),
        destination: format!("{}/{}", a.team.as_deref().unwrap(), a.bundle),
        applied: apply,
        checkouts: all
            .iter()
            .filter(|e| e.id == from || e.id == into)
            .flat_map(|e| e.checkouts.iter().map(|c| c.path.clone()))
            .collect(),
        checks: count("checks", "project_id")?,
        uploads: count("uploads", "project")?,
    };
    if from != into && apply {
        tx.execute(
            "UPDATE aliases SET target=?1 WHERE target=?2",
            params![into, from],
        )?;
        tx.execute("INSERT INTO aliases VALUES(?1,?2)", params![from, into])?;
    }
    tx.commit()?;
    Ok(report)
}

pub fn destination_id(team: &str, bundle: &str) -> Result<Option<String>> {
    let db = store::reader(&store::db_path()?)?;
    let matches = entries(&db)?
        .into_iter()
        .filter(|p| p.team.as_deref() == Some(team) && p.bundle == bundle)
        .map(|p| p.id)
        .collect::<Vec<_>>();
    ensure!(
        matches.len() <= 1,
        "multiple projects own this destination; review lift projects merge first"
    );
    Ok(matches.into_iter().next())
}
