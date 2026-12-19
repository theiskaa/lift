use super::{Worker, folder, seal};
use crate::{
    project::{NumberPolicy, Project},
    store,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde::Serialize;
use std::{
    fs::{self, File, TryLockError},
    path::PathBuf,
};
use uuid::Uuid;

#[derive(Serialize)]
pub struct Event {
    pub seq: i64,
    pub at: String,
    pub stage: String,
    pub message: String,
}
#[derive(Serialize)]
pub struct Check {
    pub id: Uuid,
    pub kind: &'static str,
    pub project_id: String,
    pub project: String,
    pub team: String,
    pub bundle: String,
    pub checkout: PathBuf,
    pub started_local: String,
    pub status: String,
    pub stage: String,
    pub commit: Option<String>,
    pub version: Option<String>,
    pub build: Option<i64>,
    pub error: Option<String>,
    pub archive: Option<PathBuf>,
    pub sha256: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<Event>,
}

const FIELDS: &str = "id,project_id,project,team,bundle,checkout,started,status,stage,git_commit,version,build,error,digest";

fn read(row: &Row<'_>) -> rusqlite::Result<Check> {
    let raw: String = row.get(0)?;
    let id = raw.parse().map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })?;
    Ok(Check {
        id,
        kind: "check",
        project_id: row.get(1)?,
        project: row.get(2)?,
        team: row.get(3)?,
        bundle: row.get(4)?,
        checkout: PathBuf::from(row.get::<_, String>(5)?),
        started_local: row.get(6)?,
        status: row.get(7)?,
        stage: row.get(8)?,
        commit: row.get(9)?,
        version: row.get(10)?,
        build: row.get(11)?,
        error: row.get(12)?,
        sha256: row.get(13)?,
        archive: None,
        events: vec![],
    })
}

fn refresh(run: &mut Check, db: &Connection) -> Result<()> {
    let dir = folder(&store::db_path()?, run.id);
    if run.status == "running" {
        let lease = File::open(dir.join("worker.lock"))?;
        match lease.try_lock() {
            Ok(()) => {
                // Recheck under the lease: the worker may have finished after our SELECT.
                let current = db.query_row(
                    &format!("SELECT {FIELDS} FROM checks WHERE id=?1"),
                    [run.id.to_string()],
                    read,
                )?;
                *run = current;
                if run.status == "running" {
                    let scratch = dir.join("scratch");
                    if scratch.try_exists()? {
                        fs::remove_dir_all(scratch).context("clean interrupted build scratch")?;
                    }
                    let staged = dir.join("Release.xcarchive");
                    if staged.try_exists()? {
                        fs::remove_dir_all(staged)
                            .context("clean unpublished archive after interruption")?;
                    }
                    let message = "Worker exited before completing the check";
                    let mut writer = store::writer(&store::db_path()?)?;
                    let tx = writer.transaction()?;
                    tx.execute(
                        "UPDATE checks SET status='interrupted',error=?2 WHERE id=?1 AND status='running'",
                        params![run.id.to_string(), message],
                    )?;
                    tx.execute(
                        "INSERT INTO check_events(run,stage,message) VALUES(?1,?2,?3)",
                        params![run.id.to_string(), run.stage, message],
                    )?;
                    tx.commit()?;
                    run.status = "interrupted".into();
                    run.error = Some(message.into());
                }
            }
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
    }
    if run.status == "checked" {
        run.archive = Some(dir.join("Release.xcarchive"));
    }
    Ok(())
}

pub(super) fn recover_checkout(w: &Worker) -> Result<()> {
    let db = store::writer(&w.db)?;
    let mut query = db.prepare(&format!(
        "SELECT {FIELDS} FROM checks WHERE id<>?1 AND checkout=?2 AND status='running'"
    ))?;
    let abandoned = query
        .query_map(
            params![w.id.to_string(), w.checkout.to_string_lossy()],
            read,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(query);
    for mut run in abandoned {
        refresh(&mut run, &db)?;
    }
    Ok(())
}

pub fn status(id: Uuid) -> Result<Check> {
    let db = store::reader(&store::db_path()?)?;
    ensure!(store::version(&db)? >= 2, "unknown check run");
    let mut run = db
        .query_row(
            &format!("SELECT {FIELDS} FROM checks WHERE id=?1"),
            [id.to_string()],
            read,
        )
        .optional()?
        .context("unknown check run")?;
    refresh(&mut run, &db)?;
    let mut query =
        db.prepare("SELECT seq,at,stage,message FROM check_events WHERE run=?1 ORDER BY seq")?;
    run.events = query
        .query_map([id.to_string()], |r| {
            Ok(Event {
                seq: r.get(0)?,
                at: r.get(1)?,
                stage: r.get(2)?,
                message: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(run)
}
pub fn list(project: Option<&Project>) -> Result<Vec<Check>> {
    list_by_id(project.map(|p| p.id))
}

pub fn list_by_id(project: Option<uuid::Uuid>) -> Result<Vec<Check>> {
    let path = store::db_path()?;
    if !path.try_exists()? {
        return Ok(vec![]);
    }
    let db = store::reader(&path)?;
    if store::version(&db)? < 2 {
        return Ok(vec![]);
    }
    let group = crate::library::filter_column(&db, "project_id")?;
    let selected = project
        .map(|id| crate::library::canonical_id(&db, &id.to_string()))
        .transpose()?;
    let mut query = db.prepare(&format!(
        "SELECT {FIELDS} FROM checks WHERE ?1 IS NULL OR {group}=?1
         ORDER BY started DESC,rowid DESC"
    ))?;
    let mut runs: Vec<Check> = query
        .query_map([selected], read)?
        .collect::<rusqlite::Result<_>>()?;
    drop(query);
    for run in &mut runs {
        refresh(run, &db)?;
    }
    Ok(runs)
}

pub(super) fn cancellation_requested(db: &Connection, id: Uuid) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM check_events WHERE run=?1 AND stage='cancel_requested')",
        [id.to_string()],
        |r| r.get(0),
    )?)
}

pub fn cancel(id: Uuid) -> Result<Check> {
    let current = status(id)?;
    if current.status == "cancelled" {
        return Ok(current);
    }
    let mut db = store::writer(&store::db_path()?)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let status_now: String = tx.query_row(
        "SELECT status FROM checks WHERE id=?1",
        [id.to_string()],
        |r| r.get(0),
    )?;
    if status_now != "cancelled" {
        ensure!(
            status_now == "running",
            "only a running check can be cancelled (currently {status_now})"
        );
        if !cancellation_requested(&tx, id)? {
            tx.execute("INSERT INTO check_events(run,stage,message) VALUES(?1,'cancel_requested','Cancellation requested. Waiting for the current phase to finish.')", [id.to_string()])?;
        }
    }
    tx.commit()?;
    status(id)
}

pub fn verify(id: Uuid) -> Result<Check> {
    let run = status(id)?;
    let path = run
        .archive
        .as_ref()
        .context("only a completed check has a sealed archive")?;
    ensure!(
        Some(seal::digest(path)?) == run.sha256,
        "archive content differs from its recorded seal"
    );
    Ok(run)
}

pub(super) fn reserve(
    w: &Worker,
    p: &Project,
    commit: &str,
    version: &str,
    candidate: i64,
    policy: &NumberPolicy,
) -> Result<i64> {
    let mut db = store::writer(&w.db)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let team = p.team()?;
    let mut latest = 0i64;
    {
        let mut q = tx.prepare(
            "SELECT u.build FROM uploads u JOIN projects p ON u.project=p.id
             WHERE p.team=?1 AND p.bundle=?2",
        )?;
        for build in q.query_map(params![team, p.apple.bundle], |r| r.get::<_, String>(0))? {
            latest = latest.max(
                build?
                    .parse::<i64>()
                    .context("historical build is not an integer")?,
            );
        }
    }
    let number = match policy {
        NumberPolicy::GitCount => {
            ensure!(
                candidate > latest,
                "commit count {candidate} is already covered by an uploaded build ({latest})"
            );
            let conflict: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM checks WHERE team=?1 AND bundle=?2 AND build=?3 AND
                (git_commit<>?4 OR status='running'))",
                params![team, p.apple.bundle, candidate, commit],
                |r| r.get(0),
            )?;
            ensure!(
                !conflict,
                "build {candidate} is reserved by another run or commit"
            );
            candidate
        }
        NumberPolicy::RemoteNext => {
            let reserved: i64 = tx.query_row(
                "SELECT COALESCE(MAX(build),0) FROM checks WHERE team=?1 AND bundle=?2",
                params![team, p.apple.bundle],
                |r| r.get(0),
            )?;
            latest
                .max(reserved)
                .max(candidate)
                .checked_add(1)
                .context("build number overflow")?
        }
    };
    tx.execute(
        "UPDATE checks SET version=?1,build=?2,git_commit=?3 WHERE id=?4",
        params![version, number, commit, w.id.to_string()],
    )?;
    tx.commit()?;
    Ok(number)
}
