use std::{
    env,
    fs::{self, DirBuilder, OpenOptions},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, TransactionBehavior, params};
use serde::Serialize;

use crate::{
    history::{ImportSummary, Receipt, reconcile},
    project::Project,
};

const SCHEMA: &str = "
CREATE TABLE projects(id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL, team TEXT NOT NULL,
    bundle TEXT NOT NULL, UNIQUE(team,bundle));
CREATE TABLE uploads(id INTEGER PRIMARY KEY, project TEXT NOT NULL REFERENCES projects(id),
    version TEXT NOT NULL, build TEXT NOT NULL, git_commit TEXT NOT NULL, uploaded TEXT NOT NULL,
    delivery TEXT, ipa TEXT, source TEXT NOT NULL, line INTEGER NOT NULL,
    UNIQUE(project,version,build), UNIQUE(project,delivery));
CREATE TABLE sources(upload INTEGER NOT NULL REFERENCES uploads(id),
    path TEXT NOT NULL, line INTEGER NOT NULL, PRIMARY KEY(upload,path,line));
PRAGMA user_version=1;";
const RECEIPT_FIELDS: &str =
    "u.version,u.build,u.git_commit,u.uploaded,u.delivery,u.ipa,u.source,u.line";

pub fn db_path() -> Result<PathBuf> {
    let dir = match env::var_os("LIFT_HOME") {
        Some(value) => {
            ensure!(!value.is_empty(), "LIFT_HOME is empty");
            PathBuf::from(value)
        }
        None => PathBuf::from(env::var_os("HOME").context("set HOME or LIFT_HOME")?)
            .join("Library/Application Support/Lift"),
    };
    Ok(env::current_dir()?.join(dir).join("history.sqlite3"))
}

pub(crate) fn version(conn: &Connection) -> Result<u32> {
    Ok(conn.pragma_query_value(None, "user_version", |r| r.get(0))?)
}

pub(crate) fn reader(path: &Path) -> Result<Connection> {
    if !path.try_exists()? {
        let db = Connection::open_in_memory()?;
        db.execute_batch(SCHEMA)?;
        return Ok(db);
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_secs(5))?;
    ensure!(
        matches!(version(&db)?, 1..=3),
        "unsupported or incomplete history database: {}",
        path.display()
    );
    Ok(db)
}

pub(crate) fn writer(path: &Path) -> Result<Connection> {
    let parent = path
        .parent()
        .context("history database needs a parent directory")?;
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)?;
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?;
    let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.pragma_update(None, "foreign_keys", true)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current = version(&tx)?;
    match current {
        0 => {
            tx.execute_batch(SCHEMA)?;
            tx.execute_batch(crate::checks::SCHEMA)?;
        }
        1 => tx.execute_batch(crate::checks::SCHEMA)?,
        2 | 3 => {}
        other => anyhow::bail!("unsupported history schema {other}"),
    }
    if current < 3 {
        tx.execute_batch(crate::library::SCHEMA)?;
    }
    tx.commit()?;
    Ok(db)
}

fn read_receipt(row: &Row<'_>) -> rusqlite::Result<Receipt> {
    Ok(Receipt {
        version: row.get(0)?,
        build: row.get(1)?,
        commit: row.get(2)?,
        uploaded_local: row.get(3)?,
        delivery: row.get(4)?,
        ipa: row.get::<_, Option<String>>(5)?.map(PathBuf::from),
        source: PathBuf::from(row.get::<_, String>(6)?),
        line: row.get(7)?,
    })
}

fn storage_id(db: &Connection, p: &Project) -> Result<String> {
    let owner: Option<String> = db
        .query_row(
            "SELECT id FROM projects WHERE team=?1 AND bundle=?2",
            params![p.team()?, p.apple.bundle],
            |r| r.get(0),
        )
        .optional()?;
    Ok(owner.unwrap_or(crate::library::canonical_id(db, &p.id.to_string())?))
}

pub(crate) fn validate_project(tx: &Connection, p: &Project) -> Result<()> {
    crate::library::validate_identity(tx, p)?;
    let id = crate::library::canonical_id(tx, &p.id.to_string())?;
    let team = p.team()?;
    if let Some((stored_team, stored_bundle)) = tx
        .query_row("SELECT team,bundle FROM projects WHERE id=?1", [&id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .optional()?
    {
        ensure!(
            stored_team == team && stored_bundle == p.apple.bundle,
            "project ID already belongs to {stored_team}/{stored_bundle}"
        );
    }
    if let Some(owner) = tx
        .query_row(
            "SELECT id FROM projects WHERE team=?1 AND bundle=?2",
            params![team, p.apple.bundle],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        ensure!(
            crate::library::canonical_id(tx, &owner)? == id,
            "{team}/{} already belongs to project {owner}",
            p.apple.bundle
        );
    }
    Ok(())
}

pub(crate) fn save_project(tx: &Connection, p: &Project) -> Result<()> {
    let id = storage_id(tx, p)?;
    let team = p.team()?;
    tx.execute(
        "INSERT INTO projects(id,name,team,bundle) VALUES (?1,?2,?3,?4)
             ON CONFLICT(id) DO UPDATE SET name=excluded.name",
        params![id, p.name, team, p.apple.bundle],
    )?;
    Ok(())
}

pub fn import(path: &Path, p: &Project, records: &[Receipt], apply: bool) -> Result<ImportSummary> {
    let mut db = if apply { writer(path)? } else { reader(path)? };
    let tx = db.transaction_with_behavior(if apply {
        TransactionBehavior::Immediate
    } else {
        TransactionBehavior::Deferred
    })?;
    validate_project(&tx, p)?;
    let id = storage_id(&tx, p)?;
    let existing = tx
        .prepare(&format!(
            "SELECT {RECEIPT_FIELDS} FROM uploads u WHERE project=?1"
        ))?
        .query_map([&id], read_receipt)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let (mut report, changes) = reconcile(existing, records)?;
    if apply {
        save_project(&tx, p)?;
        for r in changes {
            tx.execute(
                "INSERT INTO uploads(project,version,build,git_commit,uploaded,delivery,ipa,source,line)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
                 ON CONFLICT(project,version,build) DO UPDATE SET
                    delivery=excluded.delivery, ipa=excluded.ipa",
                params![
                    id, r.version, r.build, r.commit, r.uploaded_local, r.delivery,
                    r.ipa.as_ref().map(|path| path.to_string_lossy()),
                    r.source.to_string_lossy(), r.line,
                ],
            )?;
        }
        let mut source = tx.prepare(
            "INSERT INTO sources(upload,path,line)
             SELECT id,?4,?5 FROM uploads WHERE project=?1 AND version=?2 AND build=?3
             ON CONFLICT(upload,path,line) DO NOTHING",
        )?;
        for r in records {
            source.execute(params![
                id,
                r.version,
                r.build,
                r.source.to_string_lossy(),
                r.line
            ])?;
        }
        report.applied = true;
    }
    tx.commit()?;
    Ok(report)
}

#[derive(Serialize)]
pub struct ImportLocation {
    pub path: String,
    pub line: usize,
}

#[derive(Serialize)]
pub struct Run {
    pub id: i64,
    pub project_id: String,
    pub project: String,
    pub team: String,
    pub bundle: String,
    pub kind: &'static str,
    pub status: &'static str,
    #[serde(flatten)]
    pub receipt: Receipt,
    pub ipa_present: Option<bool>,
    pub sources: Vec<ImportLocation>,
}

pub fn runs(path: &Path, project: Option<&Project>) -> Result<Vec<Run>> {
    runs_by_id(path, project.map(|p| p.id))
}

pub fn runs_by_id(path: &Path, project: Option<uuid::Uuid>) -> Result<Vec<Run>> {
    query_runs(path, project, None)
}

/// Most recently recorded upload for each canonical project, including merged aliases.
pub fn latest_uploads() -> Result<std::collections::BTreeMap<String, (String, String)>> {
    let db = reader(&db_path()?)?;
    let group = crate::library::filter_column(&db, "u.project")?;
    let mut q=db.prepare(&format!(
        "SELECT project_id,version,build FROM (
            SELECT {group} AS project_id,u.version,u.build,
                   ROW_NUMBER() OVER (PARTITION BY {group} ORDER BY u.uploaded DESC,u.id DESC) AS position
            FROM uploads u
        ) WHERE position=1"
    ))?;
    Ok(
        q.query_map([], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))))?
            .collect::<rusqlite::Result<_>>()?,
    )
}

pub fn receipt(id: i64) -> Result<Run> {
    query_runs(&db_path()?, None, Some(id))?
        .pop()
        .context("unknown upload receipt")
}

fn query_runs(path: &Path, project: Option<uuid::Uuid>, receipt: Option<i64>) -> Result<Vec<Run>> {
    let db = reader(path).with_context(|| format!("open history {}", path.display()))?;
    let group = crate::library::filter_column(&db, "p.id")?;
    let selected = project
        .map(|id| crate::library::canonical_id(&db, &id.to_string()))
        .transpose()?;
    let sql = format!(
        "SELECT {RECEIPT_FIELDS},u.id,p.id,p.name,p.team,p.bundle
         FROM uploads u JOIN projects p ON u.project=p.id
         WHERE (?1 IS NULL OR {group}=?1) AND (?2 IS NULL OR u.id=?2) ORDER BY u.uploaded DESC,u.id DESC"
    );
    let mut query = db.prepare(&sql)?;
    let mut sources =
        db.prepare("SELECT path,line FROM sources WHERE upload=?1 ORDER BY path,line")?;
    let rows = query.query_map(params![selected, receipt], |row| {
        let receipt = read_receipt(row)?;
        let ipa_present = receipt
            .ipa
            .as_ref()
            .map(|path| fs::metadata(path).is_ok_and(|m| m.is_file()));
        Ok(Run {
            id: row.get(8)?,
            sources: sources
                .query_map([row.get::<_, i64>(8)?], |source| {
                    Ok(ImportLocation {
                        path: source.get(0)?,
                        line: source.get(1)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?,
            project_id: row.get(9)?,
            project: row.get(10)?,
            team: row.get(11)?,
            bundle: row.get(12)?,
            kind: if receipt.line == 0
                && receipt
                    .source
                    .to_str()
                    .and_then(|s| s.strip_prefix("lift:"))
                    .is_some_and(|s| s.parse::<uuid::Uuid>().is_ok())
            {
                "delivery_receipt"
            } else {
                "legacy_receipt"
            },
            status: "uploaded",
            receipt,
            ipa_present,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}
