use super::Delivery;
use crate::{checks::Check, store};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::{
    fs::File,
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub(super) fn open() -> Result<Connection> {
    let db = store::writer(&store::db_path()?)?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS deliveries(
        run TEXT PRIMARY KEY REFERENCES checks(id),team TEXT NOT NULL,bundle TEXT NOT NULL,
        version TEXT NOT NULL,build INTEGER NOT NULL,status TEXT NOT NULL,message TEXT NOT NULL,
        ipa TEXT,sha256 TEXT,receipt TEXT,intent INTEGER NOT NULL DEFAULT 0);
        CREATE UNIQUE INDEX IF NOT EXISTS delivery_intents ON deliveries(team,bundle,version,build) WHERE intent=1;")?;
    Ok(db)
}

pub(super) fn get(db: &Connection, id: Uuid) -> Result<Option<Delivery>> {
    Ok(db
        .query_row(
            "SELECT bundle,version,build,status,message,ipa,sha256,receipt,intent
        FROM deliveries WHERE run=?1",
            [id.to_string()],
            |r| {
                Ok(Delivery {
                    run: id,
                    bundle: r.get(0)?,
                    version: r.get(1)?,
                    build: r.get(2)?,
                    status: r.get(3)?,
                    message: r.get(4)?,
                    ipa: r.get::<_, Option<String>>(5)?.map(PathBuf::from),
                    sha256: r.get(6)?,
                    receipt: r.get(7)?,
                    intent: r.get(8)?,
                })
            },
        )
        .optional()?)
}

pub(super) fn begin(db: &Connection, run: &Check) -> Result<()> {
    db.execute("INSERT INTO deliveries(run,team,bundle,version,build,status,message) VALUES(?1,?2,?3,?4,?5,'exporting','Preparing checked archive')
        ON CONFLICT(run) DO NOTHING", params![run.id.to_string(),run.team,run.bundle,run.version,run.build])?;
    Ok(())
}
pub(super) fn event(db: &Connection, id: Uuid, stage: &str, message: &str) -> Result<()> {
    db.execute(
        "INSERT INTO check_events(run,stage,message) VALUES(?1,?2,?3)",
        params![id.to_string(), stage, message],
    )?;
    Ok(())
}
pub(super) fn phase(db: &mut Connection, id: Uuid, status: &str, message: &str) -> Result<()> {
    let tx = db.transaction()?;
    tx.execute(
        "UPDATE deliveries SET status=?2,message=?3 WHERE run=?1",
        params![id.to_string(), status, message],
    )?;
    event(&tx, id, status, message)?;
    tx.commit()?;
    Ok(())
}
pub(super) fn verified(db: &mut Connection, id: Uuid, ipa: &Path, digest: &str) -> Result<()> {
    let tx = db.transaction()?;
    ensure!(
        tx.execute(
            "UPDATE deliveries SET ipa=?2,sha256=?3 WHERE run=?1 AND intent=0 AND sha256 IS NULL",
            params![
                id.to_string(),
                ipa.to_str().context("invalid IPA path")?,
                digest
            ]
        )? == 1,
        "verified IPA already recorded"
    );
    event(&tx, id, "verifying", "Saved the verified distribution IPA")?;
    tx.commit()?;
    Ok(())
}
pub(super) fn intent(db: &mut Connection, run: &Check, ipa: &Path, sha: &str) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let newer: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM uploads u JOIN projects p ON p.id=u.project
        WHERE p.team=?1 AND p.bundle=?2 AND CAST(u.build AS INTEGER)>=?3)",
        params![run.team, run.bundle, run.build],
        |r| r.get(0),
    )?;
    ensure!(
        !newer,
        "an equal or newer build is already recorded for this app"
    );
    let message = "Sending the validated IPA to Apple";
    tx.execute("UPDATE deliveries SET intent=1,status='uploading',message=?2,ipa=?3,sha256=?4 WHERE run=?1",
        params![run.id.to_string(),message,ipa.to_str().context("invalid IPA path")?,sha])
        .context("another run has already claimed this version and build for upload")?;
    event(&tx, run.id, "uploading", message)?;
    tx.commit()?;
    Ok(())
}
pub(super) fn record(db: &mut Connection, run: &Check, receipt: Uuid) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let d = get(&tx, run.id)?.context("missing upload attempt")?;
    ensure!(d.intent, "no durable upload intent for this run");
    let receipt = receipt.to_string();
    let owner: String = tx.query_row(
        "SELECT id FROM projects WHERE team=?1 AND bundle=?2",
        params![run.team, run.bundle],
        |r| r.get(0),
    )?;
    let existing: Option<(String, Option<String>)> = tx
        .query_row(
            "SELECT git_commit,delivery FROM uploads WHERE project=?1 AND version=?2 AND build=?3",
            params![owner, d.version, d.build.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((commit, old)) = existing {
        ensure!(
            Some(&commit) == run.commit.as_ref() && old.as_ref().is_none_or(|v| v == &receipt),
            "a different receipt owns this release"
        );
    }
    let source = format!("lift:{}", run.id);
    tx.execute("INSERT INTO uploads(project,version,build,git_commit,uploaded,delivery,ipa,source,line)
        VALUES(?1,?2,?3,?4,datetime('now','localtime'),?5,?6,?7,0)
        ON CONFLICT(project,version,build) DO UPDATE SET delivery=excluded.delivery,ipa=excluded.ipa",
        params![owner,d.version,d.build.to_string(),run.commit,receipt,d.ipa.as_ref().and_then(|p|p.to_str()),source])?;
    let message = "Apple acknowledged the upload";
    tx.execute(
        "UPDATE deliveries SET receipt=?2,status='uploaded',message=?3 WHERE run=?1",
        params![run.id.to_string(), receipt, message],
    )?;
    event(&tx, run.id, "uploaded", message)?;
    tx.commit()?;
    Ok(())
}

pub(super) fn lock(dir: &Path, name: &str) -> Result<File> {
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(name))?;
    file.try_lock()
        .context("another delivery operation is in progress")?;
    Ok(file)
}
