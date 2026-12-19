mod icon;

use super::{DARK_STYLES, Endpoint, SCRIPT, STYLES, theme};
use crate::{checks, codemagic, library, project::Project, store};
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, Request, State as Shared},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{
        IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    convert::Infallible,
    net::TcpListener,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use tokio::sync::{mpsc, watch};
use tokio_stream::wrappers::ReceiverStream;
use uuid::Uuid;

pub(super) struct State {
    endpoint: Endpoint,
    pub closed: AtomicBool,
    stop_signal: watch::Sender<bool>,
}
impl State {
    pub(super) fn new(endpoint: Endpoint) -> Self {
        Self {
            endpoint,
            closed: AtomicBool::new(false),
            stop_signal: watch::channel(false).0,
        }
    }
    pub(super) fn stop(&self) {
        self.closed.store(true, Ordering::Release);
        self.stop_signal.send_replace(true);
    }
}
type App = Arc<State>;
type Reply = Result<Json<Value>, Problem>;
struct Problem(anyhow::Error);
impl From<anyhow::Error> for Problem {
    fn from(e: anyhow::Error) -> Self {
        Self(e)
    }
}
impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": format!("{:#}", self.0)})),
        )
            .into_response()
    }
}
async fn query(f: impl FnOnce() -> Result<Value> + Send + 'static) -> Reply {
    Ok(Json(
        tokio::task::spawn_blocking(f)
            .await
            .context("dashboard task stopped")??,
    ))
}

async fn save_theme(Json(choice): Json<theme::Theme>) -> Reply {
    query(move || {
        choice.save()?;
        Ok(json!(choice))
    })
    .await
}

async fn protect(Shared(state): Shared<App>, req: Request, next: Next) -> Response {
    let host = format!("127.0.0.1:{}", state.endpoint.port);
    let headers = req.headers();
    if headers.get(header::HOST).and_then(|v| v.to_str().ok()) != Some(&host) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if req.uri().path().starts_with("/api/") {
        let auth = format!("Bearer {}", state.endpoint.token);
        if headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            != Some(&auth)
        {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        if (req.method() != Method::GET || headers.contains_key(header::ORIGIN))
            && headers.get(header::ORIGIN).and_then(|v| v.to_str().ok())
                != Some(&state.endpoint.origin())
        {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    let mut res = next.run(req).await;
    let headers = res.headers_mut();
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    headers.insert("content-security-policy",HeaderValue::from_static("default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' blob:; frame-ancestors 'none'; form-action 'none'; base-uri 'none'"));
    res
}

pub(super) async fn serve(listener: TcpListener, state: App) -> Result<()> {
    let api = Router::new()
        .route("/", get(theme::index))
        .route("/api/theme", post(save_theme))
        .route(
            "/dark.css",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    DARK_STYLES,
                )
            }),
        )
        .route(
            "/lift.css",
            get(async || ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], STYLES)),
        )
        .route(
            "/lift.js",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    SCRIPT,
                )
            }),
        )
        .route(
            "/api/library",
            get(async || query(|| Ok(library_response(library::snapshot()?))).await),
        )
        .route("/api/scan", post(scan))
        .route("/api/choose-folder", post(choose_folder))
        .route("/api/import", post(import_workflow))
        .route("/api/projects/{id}/runs", get(runs))
        .route("/api/projects/{id}/icon", get(icon::get))
        .route("/api/plan", post(plan))
        .route("/api/checks", post(start))
        .route("/api/checks/{id}", get(check))
        .route("/api/checks/{id}/events", get(events))
        .route("/api/checks/{id}/cancel", post(cancel))
        .route("/api/checks/{id}/ship", post(ship))
        .route("/api/receipts/{id}", get(receipt))
        .route("/api/ping", post(async || Json(json!({"open":true}))))
        .route(
            "/api/close",
            post(async |Shared(s): Shared<App>| {
                s.stop();
                Json(json!({"closed":true}))
            }),
        )
        .layer(DefaultBodyLimit::max(8192))
        .layer(middleware::from_fn_with_state(state.clone(), protect))
        .with_state(state.clone());
    let discovery = state.clone();
    thread::spawn(move || {
        let Ok(mut watcher) = library::DiscoveryWatch::new() else {
            return;
        };
        if let Ok(library) = library::scan(None) {
            watcher.sync(&library);
        }
        while !discovery.closed.load(Ordering::Acquire) {
            if let Ok(snapshot) = library::snapshot() {
                watcher.sync(&snapshot);
            }
            if watcher.changed() {
                let _ = library::scan(None);
            }
            thread::sleep(Duration::from_secs(1));
        }
    });
    listener.set_nonblocking(true)?;
    let net = tokio::net::TcpListener::from_std(listener)?;
    use futures_util::future::{Either, select};
    let mut stopped = state.stop_signal.subscribe();
    let mut exit = stopped.clone();
    let server = axum::serve(net, api)
        .with_graceful_shutdown(async move {
            let _ = stopped.wait_for(|x| *x).await;
        })
        .into_future();
    match select(Box::pin(server), Box::pin(exit.wait_for(|x| *x))).await {
        Either::Left((result, _)) => result?,
        Either::Right((_, server)) => {
            // Flush the Close response; stalled browser connections cannot hold the host open.
            if let Ok(result) = tokio::time::timeout(Duration::from_secs(1), server).await {
                result?;
            }
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct Scan {
    root: Option<PathBuf>,
}
fn library_response(library: library::Library) -> Value {
    let mut response = json!(library);
    response["can_choose_folder"] = json!(cfg!(target_os = "macos"));
    if let Some(home) = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        response["home"] = json!(home);
    }
    response
}
async fn scan(Json(input): Json<Scan>) -> Reply {
    query(move || {
        let root = input.root.map(|p| {
            if let Ok(rest) = p.strip_prefix("~")
                && let Some(home) = std::env::var_os("HOME")
            {
                return PathBuf::from(home).join(rest);
            }
            p
        });
        let mut response = library_response(library::scan(root.as_deref())?);
        if let Some(root) = root {
            response["scanned_root"] = json!(root.canonicalize()?);
        }
        Ok(response)
    })
    .await
}

async fn choose_folder(Shared(state): Shared<App>) -> Reply {
    const PICK_FOLDER: &str = r#"try
    return POSIX path of (choose folder with prompt "Choose the folder containing your iOS projects")
on error number -128
    return ""
end try"#;
    const UNAVAILABLE: &str = "Could not open the folder chooser. Enter the folder path instead.";
    query(move || {
        ensure!(
            cfg!(target_os = "macos"),
            "Enter the folder path on this computer."
        );
        let mut child = std::process::Command::new("/usr/bin/osascript")
            .args(["-e", PICK_FOLDER])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .context(UNAVAILABLE)?;
        while child.try_wait()?.is_none() {
            if state.closed.load(Ordering::Acquire) {
                let _ = child.kill();
                child.wait()?;
                return Ok(json!({"path": null}));
            }
            thread::sleep(Duration::from_millis(100));
        }
        let output = child.wait_with_output()?;
        ensure!(output.status.success(), UNAVAILABLE);
        let path = String::from_utf8(output.stdout)?;
        let path = path.strip_suffix('\n').unwrap_or(&path);
        Ok(json!({"path": (!path.is_empty()).then_some(path)}))
    })
    .await
}

#[derive(Deserialize)]
struct ImportRequest {
    root: PathBuf,
    workflow: Option<String>,
    #[serde(default)]
    apply: bool,
    expect_source: Option<String>,
    expect_target: Option<String>,
}
async fn import_workflow(Json(input): Json<ImportRequest>) -> Reply {
    query(move || {
        let root = input.root.canonicalize()?;
        ensure!(
            library::snapshot()?
                .codemagic
                .iter()
                .any(|p| p.parent() == Some(root.as_path())),
            "choose a discovered Codemagic project"
        );
        if input.apply {
            ensure!(
                input.workflow.is_some()
                    && input.expect_source.is_some()
                    && input.expect_target.is_some(),
                "preview the workflow before applying its settings"
            );
        }
        let Some(workflow) = input.workflow else {
            return Ok(json!({"workflows":codemagic::workflow_names(&root)?}));
        };
        let opts = codemagic::ImportOptions {
            workflow: Some(workflow),
            apply: input.apply,
            expect_source: input.expect_source,
            expect_target: input.expect_target,
            ..Default::default()
        };
        Ok(json!(codemagic::import(&root, &opts)?))
    })
    .await
}
async fn runs(Path(id): Path<Uuid>) -> Reply {
    query(move|| Ok(json!({"checks":checks::list_by_id(Some(id))?,"receipts":store::runs_by_id(&store::db_path()?,Some(id))?}))).await
}
async fn receipt(Path(id): Path<i64>) -> Reply {
    query(move || Ok(json!(store::receipt(id)?))).await
}
#[derive(Deserialize)]
struct Selection {
    project: Uuid,
    manifest: PathBuf,
    source: Option<PathBuf>,
}
impl Selection {
    fn checkout(self) -> Result<library::Checkout> {
        let entry = library::saved(self.project)?;
        let mut candidates = entry.checkouts.into_iter().filter(|c| {
            c.available
                && c.path == self.manifest
                && self.source.as_ref().is_none_or(|s| s == c.root())
        });
        let c = candidates
            .next()
            .context("choose an available checkout of this project")?;
        ensure!(
            candidates.next().is_none(),
            "select the source checkout for this manifest"
        );
        let p = Project::load(&c.path)?;
        ensure!(
            p.id.to_string() == c.manifest_id
                && p.apple.bundle == entry.bundle
                && p.apple.team == entry.team,
            "checkout identity changed; rescan the project library"
        );
        Ok(c)
    }
}
async fn plan(Json(s): Json<Selection>) -> Reply {
    query(move || {
        let c = s.checkout()?;
        Ok(json!(checks::plan(&c.path, c.root())?))
    })
    .await
}
#[derive(Deserialize)]
struct Start {
    #[serde(flatten)]
    selection: Selection,
    request_id: Uuid,
}
async fn start(Json(s): Json<Start>) -> Reply {
    query(move || {
        let c = s.selection.checkout()?;
        Ok(json!({"id":checks::launch(s.request_id,&c.path,c.root())?}))
    })
    .await
}
async fn check(Path(id): Path<Uuid>) -> Reply {
    query(move || {
        let check = checks::status(id)?;
        let mut value = json!(&check);
        if let Some(run_dir) = store::db_path()?.parent() {
            let manifest = run_dir.join("runs").join(id.to_string()).join("lift.toml");
            if let Ok(plan) = checks::plan(&manifest, &check.checkout) {
                value["plan"] = json!(plan);
            }
        }
        let delivery = crate::delivery::status(id)?;
        value["can_ship"] = json!(delivery.as_ref().is_none_or(retryable));
        value["delivery"] = json!(delivery);
        let job = crate::shipment::status(id)?;
        value["ship_requested"] = json!(job.as_ref().is_some_and(|j| j.status == "active"));
        value["shipment"] = json!(job);
        Ok(value)
    })
    .await
}
fn retryable(delivery: &crate::delivery::Delivery) -> bool {
    !delivery.attempted() && matches!(delivery.status.as_str(), "interrupted" | "failed")
}
async fn cancel(Path(id): Path<Uuid>) -> Reply {
    query(move || Ok(json!(checks::cancel(id)?))).await
}
#[derive(Deserialize)]
struct Confirmation {
    build: i64,
    commit: String,
}
async fn ship(Path(id): Path<Uuid>, Json(confirm): Json<Confirmation>) -> Reply {
    query(move || {
        let run = checks::status(id)?;
        ensure!(
            run.status == "checked"
                && run.commit.as_ref() == Some(&confirm.commit)
                && run.build == Some(confirm.build),
            "this checked build differs from the one reviewed"
        );
        if let Some(delivery) = crate::delivery::status(id)? {
            ensure!(
                retryable(&delivery),
                "this run already has a delivery in state {}",
                delivery.status
            );
        }
        crate::shipment::detach(id)?;
        Ok(json!({"id":id,"started":true}))
    })
    .await
}

#[derive(Deserialize, Default)]
struct Cursor {
    #[serde(default)]
    after: i64,
}
async fn events(
    Shared(state): Shared<App>,
    Path(id): Path<Uuid>,
    Query(cursor): Query<Cursor>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, Problem> {
    let cursor = headers
        .get("last-event-id")
        .map(|v| v.to_str()?.parse::<i64>().context("invalid event cursor"))
        .transpose()?
        .unwrap_or(cursor.after);
    let mut run = tokio::task::spawn_blocking(move || checks::status(id))
        .await
        .context("dashboard event reader stopped")??;
    let (tx, rx) = mpsc::channel::<Result<Event, Infallible>>(32);
    tokio::spawn(async move {
        let mut cursor = cursor;
        loop {
            for event in &run.events {
                if event.seq <= cursor {
                    continue;
                }
                let frame = Event::default()
                    .event("phase")
                    .id(event.seq.to_string())
                    .data(json!(event).to_string());
                if tx.send(Ok(frame)).await.is_err() {
                    return;
                }
                cursor = event.seq;
            }
            if run.status != "running" {
                let _ = tx
                    .send(Ok(Event::default().event("complete").data(run.status)))
                    .await;
                break;
            }
            if state.closed.load(Ordering::Acquire) || tx.is_closed() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
            match tokio::task::spawn_blocking(move || checks::status(id)).await {
                Ok(Ok(next)) => run = next,
                _ => break,
            }
        }
    });
    Ok(Sse::new(ReceiverStream::new(rx)).keep_alive(KeepAlive::default()))
}
