mod plan;
pub use plan::{BuildPlan, plan};
mod pipeline;
mod seal;
pub use seal::digest as archive_digest;
mod state;

pub use state::{Check, Event, cancel, list, list_by_id, status, verify};

use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, Write},
    os::{
        fd::AsRawFd,
        unix::{fs::DirBuilderExt, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::Duration,
};

use crate::{project::Project, store};
use anyhow::{Context, Result, ensure};
use rusqlite::params;
use uuid::Uuid;

pub(crate) const SCHEMA: &str = "
CREATE TABLE checks(
 id TEXT PRIMARY KEY, project_id TEXT NOT NULL, project TEXT NOT NULL, team TEXT NOT NULL, bundle TEXT NOT NULL,
 checkout TEXT NOT NULL, started TEXT NOT NULL DEFAULT (datetime('now','localtime')), status TEXT NOT NULL,
 stage TEXT NOT NULL, git_commit TEXT, version TEXT, build INTEGER, error TEXT, digest TEXT
);
CREATE INDEX checks_numbers ON checks(team,bundle,build);
CREATE TABLE check_events(seq INTEGER PRIMARY KEY, run TEXT NOT NULL REFERENCES checks(id),
 at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')), stage TEXT NOT NULL, message TEXT NOT NULL);
PRAGMA user_version=2;";

fn folder(db: &Path, id: Uuid) -> PathBuf {
    db.parent().unwrap().join("runs").join(id.to_string())
}

struct Worker {
    id: Uuid,
    db: PathBuf,
    dir: PathBuf,
    checkout: PathBuf,
    manifest: PathBuf,
    worker_lock: File,
    checkout_lock: Option<File>,
}

impl Worker {
    fn event(&self, stage: &str, message: &str) -> Result<()> {
        let mut db = store::writer(&self.db)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        ensure!(
            !state::cancellation_requested(&tx, self.id)?,
            "check cancelled"
        );
        tx.execute(
            "UPDATE checks SET stage=?2 WHERE id=?1",
            params![self.id.to_string(), stage],
        )?;
        tx.execute(
            "INSERT INTO check_events(run,stage,message) VALUES(?1,?2,?3)",
            params![self.id.to_string(), stage, message],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn command(&self, root: &Path, program: &str) -> Command {
        // The shell holds the leases if the worker dies while waiting. Close the descriptors
        // for the tool itself so a persistent compiler service cannot keep a checkout locked.
        let mut wrapper = format!("\"$@\" {}>&-", self.worker_lock.as_raw_fd());
        if let Some(lock) = &self.checkout_lock {
            wrapper.push_str(&format!(" {}>&-", lock.as_raw_fd()));
        }
        wrapper.push_str("; result=$?; exit \"$result\"");
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", &wrapper, "lift-step", program])
            .current_dir(root)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for key in [
            "PATH",
            "HOME",
            "USER",
            "LOGNAME",
            "TMPDIR",
            "LANG",
            "LC_ALL",
            "DEVELOPER_DIR",
            "TOOLCHAINS",
            "PUB_CACHE",
            "FLUTTER_ROOT",
            "SSH_AUTH_SOCK",
        ] {
            if let Some(val) = env::var_os(key) {
                cmd.env(key, val);
            }
        }
        cmd
    }

    fn lock_checkout(&mut self) -> Result<()> {
        use sha2::{Digest, Sha256};
        let key = format!(
            "{:x}",
            Sha256::digest(self.checkout.as_os_str().as_encoded_bytes())
        );
        self.checkout_lock = Some(
            lease(
                &self
                    .db
                    .parent()
                    .unwrap()
                    .join(format!("checkout-{key}.lock")),
            )
            .context("another Lift check is using this checkout")?,
        );
        Ok(())
    }
}

fn lease(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.try_lock()
        .with_context(|| format!("lock {}", path.display()))?;
    // SAFETY: the worker owns this open descriptor. Only the supervising shell inherits it.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFD, 0) } == -1 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(file)
}

pub fn launch(id: Uuid, manifest: &Path, checkout: &Path) -> Result<Uuid> {
    let mut cmd = Command::new(env::current_exe()?);
    cmd.arg("__check-worker")
        .arg(id.to_string())
        .arg(manifest.canonicalize()?)
        .arg(checkout.canonicalize()?)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe and only changes the new worker's session.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
    let mut child = cmd.spawn().context("start detached check worker")?;
    let mut reply = String::new();
    io::BufReader::new(child.stdout.take().unwrap()).read_line(&mut reply)?;
    if let Ok(id) = reply.trim().parse() {
        thread::spawn(move || {
            let _ = child.wait();
        });
        return Ok(id);
    }
    let result = child.wait()?;
    anyhow::bail!("could not start check ({result}): {}", reply.trim());
}

pub fn worker(id: Uuid, manifest: &Path, checkout: &Path) -> Result<()> {
    // Load the exact bytes captured for the run before telling the caller its ID.
    let config = fs::read_to_string(manifest).context("read lift.toml")?;
    let project = Project::parse(&config)?;
    let team = project.team()?;
    let db = store::db_path()?;
    let mut conn = store::writer(&db)?;
    let dir = folder(&db, id);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let start = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("start.lock"))?;
    start.lock()?;
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM checks WHERE id=?1)",
        [id.to_string()],
        |r| r.get(0),
    )?;
    let request = serde_json::to_vec(&(manifest, checkout))?;
    if exists {
        ensure!(
            fs::read(dir.join("request.json"))? == request
                && fs::read_to_string(dir.join("lift.toml"))? == config,
            "request ID already belongs to another checkout or configuration"
        );
        let _ = writeln!(io::stdout().lock(), "{id}");
        return Ok(());
    }
    fs::write(dir.join("request.json"), request)?;
    let worker_lock = lease(&dir.join("worker.lock"))?;
    fs::write(dir.join("lift.toml"), &config)?;
    let mut w = Worker {
        id,
        db,
        dir,
        manifest: manifest.into(),
        checkout: checkout.into(),
        worker_lock,
        checkout_lock: None,
    };
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    store::validate_project(&tx, &project)?;
    store::save_project(&tx, &project)?;
    tx.execute(
        "INSERT INTO checks(id,project_id,project,team,bundle,checkout,status,stage)
        VALUES(?1,?2,?3,?4,?5,?6,'running','preflight')",
        params![
            id.to_string(),
            project.id.to_string(),
            project.name,
            team,
            project.apple.bundle,
            checkout.to_string_lossy()
        ],
    )?;
    tx.commit()?;
    let _ = writeln!(io::stdout().lock(), "{id}");
    drop(start);
    let result = (|| {
        w.lock_checkout()?;
        state::recover_checkout(&w)?;
        w.event("preflight", "Checking source and build configuration")?;
        pipeline::run(&w, &project, &config)
    })();
    let scratch = w.dir.join("scratch");
    let cleanup = |path: &Path| -> Result<()> {
        if path.try_exists()? {
            fs::remove_dir_all(path).with_context(|| format!("clean {}", path.display()))?;
        }
        Ok(())
    };
    let result = match cleanup(&scratch) {
        Ok(()) => result,
        Err(cleanup_error) => Err(match result {
            Ok(_) => cleanup_error,
            Err(error) => error.context(cleanup_error),
        }),
    };
    // Order the terminal state against concurrent cancel requests. Once a request
    // exists it cannot be withdrawn, so archive cleanup can release the write lock.
    let mut tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let cancelled = state::cancellation_requested(&tx, id)?;
    let (status, digest, error) = if cancelled {
        tx.rollback()?;
        cleanup(&scratch)?;
        cleanup(&w.dir.join("Release.xcarchive"))?;
        tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        ("cancelled", None, None)
    } else {
        match result {
            Ok(digest) => ("checked", Some(digest), None),
            Err(error) => ("failed", None, Some(format!("{error:#}"))),
        }
    };
    tx.execute(
        "UPDATE checks SET status=?2,digest=?3,error=?4 WHERE id=?1",
        params![id.to_string(), status, digest, error],
    )?;
    tx.execute(
        "INSERT INTO check_events(run,stage,message)
                SELECT id,stage,?2 FROM checks WHERE id=?1",
        params![
            id.to_string(),
            error.as_deref().unwrap_or(if cancelled {
                "Check cancelled"
            } else {
                "Checked archive ready"
            })
        ],
    )?;
    tx.commit()?;
    Ok(())
}

pub fn follow(id: Uuid, progress: bool) -> Result<Check> {
    follow_events(id, |e| {
        if progress {
            eprintln!("  {}   {}", e.stage, e.message);
        }
        Ok(())
    })
}

pub fn follow_events(id: Uuid, mut on_event: impl FnMut(&Event) -> Result<()>) -> Result<Check> {
    let mut seen = 0;
    loop {
        let run = status(id)?;
        for e in run.events.iter().filter(|e| e.seq > seen) {
            on_event(e)?;
        }
        if let Some(e) = run.events.last() {
            seen = e.seq;
        }
        if run.status != "running" {
            return Ok(run);
        }
        thread::sleep(Duration::from_millis(500));
    }
}

impl Worker {
    // Only fixed operation labels, exit statuses and timings enter the replayable log.
    // Hook arguments and tool stdout/stderr may contain project credentials.
    fn tool_event(
        &self,
        label: &str,
        status: std::process::ExitStatus,
        started: std::time::Instant,
    ) -> Result<()> {
        let elapsed = started.elapsed().as_secs_f64();
        let msg = format!("{label} · {status} · {elapsed:.2}s");
        store::writer(&self.db)?.execute("INSERT INTO check_events(run,stage,message) SELECT id,stage,?2 FROM checks WHERE id=?1",
            params![self.id.to_string(),msg])?;
        Ok(())
    }
    fn success(&self, command: &mut Command, label: &str) -> Result<()> {
        let started = std::time::Instant::now();
        let status = command.status().with_context(|| format!("start {label}"))?;
        self.tool_event(label, status, started)?;
        ensure!(status.success(), "{label} failed ({status})");
        Ok(())
    }
    fn capture(&self, command: &mut Command, label: &str) -> Result<String> {
        let started = std::time::Instant::now();
        let out = command
            .stdout(Stdio::piped())
            .output()
            .with_context(|| format!("start {label}"))?;
        if label != "git" {
            self.tool_event(label, out.status, started)?;
        }
        ensure!(out.status.success(), "{label} failed ({})", out.status);
        Ok(String::from_utf8(out.stdout)?.trim().to_owned())
    }
}
