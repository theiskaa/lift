//! A delivery request follows its check in a separate session. A viewer may detach at any time.
use crate::{checks, delivery, store};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    env,
    fs::{File, OpenOptions, TryLockError},
    io::{self, BufRead, Write},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
};
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
pub struct Job {
    pub run: Uuid,
    pub status: String,
    pub message: String,
}
fn dir(id: Uuid) -> Result<PathBuf> {
    Ok(store::db_path()?
        .parent()
        .context("missing library directory")?
        .join("runs")
        .join(id.to_string()))
}
fn record(dir: &Path, id: Uuid, status: &str, message: &str) -> Result<()> {
    let mut staged = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(
        &mut staged,
        &Job {
            run: id,
            status: status.into(),
            message: message.into(),
        },
    )?;
    staged.as_file().sync_all()?;
    staged.persist(dir.join("shipment.json"))?;
    Ok(())
}
pub fn status(id: Uuid) -> Result<Option<Job>> {
    let folder = dir(id)?;
    let path = folder.join("shipment.json");
    if !path.try_exists()? {
        return Ok(None);
    }
    let read = || -> Result<Job> { Ok(serde_json::from_reader(File::open(&path)?)?) };
    let mut job = read()?;
    if job.status == "active" {
        let lease = File::open(folder.join("shipment.lock"))?;
        match lease.try_lock() {
            Ok(()) => {
                job = read()?;
                if job.status == "active" {
                    job.status = "interrupted".into();
                    job.message =
                        "Delivery worker exited. Inspect the delivery receipt before continuing."
                            .into();
                }
            }
            Err(TryLockError::WouldBlock) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(Some(job))
}
pub fn detach(id: Uuid) -> Result<()> {
    let run = checks::status(id)?;
    ensure!(
        matches!(run.status.as_str(), "checked" | "running"),
        "run {} cannot be delivered ({})",
        id,
        run.status
    );
    let mut command = Command::new(env::current_exe()?);
    command
        .arg("__deliver")
        .arg(id.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe and affects only the newly forked child.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
    let mut child = command.spawn().context("launch the delivery worker")?;
    let mut reply = String::new();
    io::BufReader::new(child.stdout.take().unwrap()).read_line(&mut reply)?;
    if reply.trim() != "ready" {
        let _ = child.wait();
        bail!("delivery worker could not start: {}", reply.trim())
    }
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

pub fn worker(id: Uuid) -> Result<()> {
    let folder = dir(id)?;
    let lease = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .read(true)
        .open(folder.join("shipment.lock"))?;
    match lease.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            writeln!(io::stdout().lock(), "ready")?;
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    }
    record(
        &folder,
        id,
        "active",
        "Following the checked build through delivery",
    )?;
    writeln!(io::stdout().lock(), "ready")?;
    let result = (|| {
        let check = checks::follow(id, false)?;
        ensure!(
            check.status == "checked",
            "check {}: {}",
            id,
            check.error.as_deref().unwrap_or(&check.status)
        );
        delivery::ship(id)
    })();
    match result {
        Ok(d) => record(&folder, id, "finished", &d.message),
        Err(e) => {
            record(&folder, id, "failed", &format!("{e:#}"))?;
            Err(e)
        }
    }
}
