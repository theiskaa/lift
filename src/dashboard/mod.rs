//! One local dashboard per Lift home. Closing the viewer leaves check workers independent.
mod routes;
mod theme;

use crate::store;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, DirBuilder, File, OpenOptions, TryLockError},
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream},
    os::unix::{
        fs::{DirBuilderExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::PathBuf,
    process::{Command, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

const HTML: &str = include_str!("assets/index.html");
const STYLES: &str = concat!(
    include_str!("assets/workspace.css"),
    include_str!("assets/browser.css")
);
const DARK_STYLES: &str = include_str!("assets/dark.css");
const SCRIPT: &str = include_str!("assets/workspace.js");

fn asset_digest() -> String {
    let mut digest = Sha256::new();
    for asset in [HTML, STYLES, DARK_STYLES, SCRIPT] {
        digest.update(asset.as_bytes());
    }
    format!("{:x}", digest.finalize())
}

#[derive(Serialize)]
pub struct Session {
    pub url: String,
    pub pid: u32,
}

#[derive(Clone, Serialize, Deserialize)]
struct Endpoint {
    #[serde(default)]
    assets: String,
    port: u16,
    token: Uuid,
    pid: u32,
}

impl Endpoint {
    fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
    fn session(&self) -> Session {
        Session {
            url: format!("{}/#{}", self.origin(), self.token),
            pid: self.pid,
        }
    }
    fn control(&self, action: &str) -> Result<()> {
        let wait = Duration::from_secs(3);
        let mut socket = TcpStream::connect_timeout(
            &SocketAddrV4::new(Ipv4Addr::LOCALHOST, self.port).into(),
            wait,
        )?;
        socket.set_read_timeout(Some(wait))?;
        socket.set_write_timeout(Some(wait))?;
        write!(
            socket,
            "POST /api/{action} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: {}\r\nAuthorization: Bearer {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            self.port,
            self.origin(),
            self.token
        )?;
        let mut answer = String::new();
        socket.take(4096).read_to_string(&mut answer)?;
        ensure!(
            answer.starts_with("HTTP/1.1 200 "),
            "dashboard did not acknowledge {action}"
        );
        Ok(())
    }
}

struct Files {
    dir: PathBuf,
}
impl Files {
    fn open() -> Result<Self> {
        let dir = store::db_path()?
            .parent()
            .context("missing Lift data directory")?
            .join("dashboard");
        DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
        Ok(Self { dir })
    }
    fn lock(&self, name: &str) -> Result<File> {
        Ok(OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(self.dir.join(name))?)
    }
    fn endpoint(&self) -> Result<Endpoint> {
        Ok(serde_json::from_slice(&fs::read(
            self.dir.join("session.json"),
        )?)?)
    }
    fn live(&self) -> Result<bool> {
        match self.lock("server.lock")?.try_lock() {
            Ok(()) => Ok(false),
            Err(TryLockError::WouldBlock) => Ok(true),
            Err(TryLockError::Error(e)) => Err(e.into()),
        }
    }
}
struct Cleanup(PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub fn open(no_open: bool) -> Result<Session> {
    let session = start_server()?;
    if !no_open {
        let opener = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        let result = Command::new(opener)
            .arg(&session.url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .status()
            .context(
                "could not start the browser; use lift ui --no-open to get the dashboard URL",
            )?;
        ensure!(
            result.success(),
            "browser did not open; use lift ui --no-open to get the dashboard URL"
        );
    }
    Ok(session)
}

fn start_server() -> Result<Session> {
    let files = Files::open()?;
    let lock = files.lock("control.lock")?;
    lock.lock()?;
    if files.live()? {
        let endpoint = files.endpoint()?;
        if endpoint.assets == asset_digest() {
            endpoint.control("ping")?;
            return Ok(endpoint.session());
        }
        // Stop a viewer from an older installation before serving the new web assets.
        stop_listener(&files)?;
    }
    let mut worker = Command::new(std::env::current_exe()?);
    worker.arg("__dashboard");
    worker
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // The listener survives the terminal that requested it.
    unsafe {
        worker.pre_exec(|| {
            if libc::setsid() < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
    let mut child = worker.spawn()?;
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some(status) = child.try_wait()? {
            bail!("dashboard exited during startup ({status})");
        }
        if let Ok(endpoint) = files.endpoint()
            && endpoint.pid == child.id()
            && endpoint.control("ping").is_ok()
        {
            thread::spawn(move || {
                let _ = child.wait();
            });
            return Ok(endpoint.session());
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("dashboard listener did not start in time");
        }
        thread::sleep(Duration::from_millis(35));
    }
}

pub fn close() -> Result<bool> {
    let files = Files::open()?;
    let lock = files.lock("control.lock")?;
    lock.lock()?;
    if !files.live()? {
        return Ok(false);
    }
    stop_listener(&files)?;
    Ok(true)
}

fn stop_listener(files: &Files) -> Result<()> {
    files.endpoint()?.control("close")?;
    let deadline = Instant::now() + Duration::from_secs(6);
    while files.live()? {
        ensure!(
            Instant::now() < deadline,
            "dashboard is taking longer than expected to close"
        );
        thread::sleep(Duration::from_millis(40));
    }
    Ok(())
}

pub fn serve() -> Result<()> {
    let files = Files::open()?;
    let lease = files.lock("server.lock")?;
    lease.try_lock().context("a dashboard is already running")?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let endpoint = Endpoint {
        assets: asset_digest(),
        port: listener.local_addr()?.port(),
        token: Uuid::new_v4(),
        pid: std::process::id(),
    };
    let dest = files.dir.join("session.json");
    let mut tmp = tempfile::NamedTempFile::new_in(&files.dir)?;
    serde_json::to_writer(&mut tmp, &endpoint)?;
    tmp.persist(&dest)?;
    let _cleanup = Cleanup(dest);
    let state = Arc::new(routes::State::new(endpoint));
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?
        .block_on(routes::serve(listener, state))
}
