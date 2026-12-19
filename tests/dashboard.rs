#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Output},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

const PROJECT: &str = "ea601c68-8ca2-4b55-9775-558609b14cb8";
struct Fixture {
    dir: TempDir,
    repo: PathBuf,
    path: OsString,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("project");
        let bin = dir.path().join("tools");
        fs::create_dir(&repo).unwrap();
        fs::create_dir(&bin).unwrap();
        fs::write(repo.join("lift.toml"),format!("schema=1\nid='{PROJECT}'\nname='Dashboard test'\n[apple]\nteam='TEAM'\nbundle='test.lift'\n[build]\nscheme='Sample'\nproject='Sample.xcodeproj'\nnumber='git-count'\n[release]\ngate=['sh','gate.sh']\n")).unwrap();
        fs::write(repo.join("Sample.xcodeproj"), "fixture").unwrap();
        fs::write(repo.join(".gitignore"), "release-gate\n").unwrap();
        fs::write(repo.join("gate.sh"),"i=0; while test ! -f release-gate && test $i -lt 200; do i=$((i+1)); sleep .05; done\n").unwrap();
        let tool = bin.join("xcodebuild");
        fs::write(&tool,r#"#!/bin/sh
case "$*" in
*-showBuildSettings*) echo '[{"buildSettings":{"PRODUCT_BUNDLE_IDENTIFIER":"test.lift","DEVELOPMENT_TEAM":"TEAM","MARKETING_VERSION":"1.0"}}]' ;;
-version) echo "Dashboard fixture" ;;
*) exit 1 ;;
esac
"#).unwrap();
        fs::set_permissions(tool, fs::Permissions::from_mode(0o700)).unwrap();
        for args in [
            vec!["init", "-q"],
            vec!["add", "."],
            vec![
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "fixture",
            ],
        ] {
            assert!(
                Command::new("git")
                    .current_dir(&repo)
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let mut paths = vec![bin];
        paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
        Self {
            dir,
            repo,
            path: std::env::join_paths(paths).unwrap(),
        }
    }
    fn cli(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_lift"))
            .current_dir(&self.repo)
            .env("LIFT_HOME", self.dir.path().join("home"))
            .env("PATH", &self.path)
            .args(args)
            .output()
            .unwrap()
    }
    fn result(&self, args: &[&str]) -> Value {
        let result = self.cli(args);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice(&result.stdout).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::write(self.repo.join("release-gate"), "");
        let _ = self.cli(&["close"]);
    }
}
struct Client {
    base: String,
    token: String,
}
impl Client {
    fn open(f: &Fixture) -> Self {
        let r = f.result(&["ui", "--headless"]);
        let (base, token) = r["url"].as_str().unwrap().split_once("/#").unwrap();
        Self {
            base: base.into(),
            token: token.into(),
        }
    }
    fn request(&self, path: &str, body: Option<Value>, headers: &[&str]) -> (String, u16) {
        let mut cmd = Command::new("curl");
        cmd.args([
            "--noproxy",
            "*",
            "--silent",
            "--show-error",
            "--max-time",
            "10",
            "--write-out",
            "\n%{http_code}",
        ]);
        if !headers.iter().any(|h| h.starts_with("Authorization:")) {
            cmd.args(["-H", &format!("Authorization: Bearer {}", self.token)]);
        }
        for header in headers {
            cmd.args(["-H", header]);
        }
        if let Some(body) = body {
            cmd.args([
                "-H",
                &format!("Origin: {}", self.base),
                "-H",
                "Content-Type: application/json",
                "--data",
                &body.to_string(),
            ]);
        }
        let out = cmd.arg(format!("{}/{}", self.base, path)).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let response = String::from_utf8(out.stdout).unwrap();
        let (body, code) = response.rsplit_once('\n').unwrap();
        (body.into(), code.parse().unwrap())
    }
    fn json(&self, path: &str, body: Option<Value>) -> Value {
        let (response, status) = self.request(path, body, &[]);
        assert_eq!(status, 200, "{response}");
        serde_json::from_str(&response).unwrap()
    }
}
#[test]
fn ui_opens_the_same_web_session_in_the_browser() {
    let f = Fixture::new();
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let stub = f.dir.path().join("tools").join(opener);
    fs::write(
        &stub,
        "#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"$LIFT_HOME/browser-urls\"\n",
    )
    .unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o700)).unwrap();
    let session = f.result(&["ui"]);
    let again = f.result(&["ui"]);
    assert_eq!(again, session);
    assert_eq!(f.result(&["ui", "--no-open"]), session);
    let urls = fs::read_to_string(f.dir.path().join("home/browser-urls")).unwrap();
    assert_eq!(
        urls.lines().collect::<Vec<_>>(),
        vec![session["url"].as_str().unwrap(); 2]
    );
    assert_eq!(f.result(&["close"])["closed"], true);
}
#[test]
fn dashboard_uses_the_saved_appearance_on_first_paint_after_restart() {
    let f = Fixture::new();
    let client = Client::open(&f);
    let page = |c: &Client| c.request("", None, &[]).0;
    assert!(page(&client).contains(r#"data-theme="system""#));
    assert_eq!(client.json("api/theme", Some(json!("dark"))), "dark");
    assert_eq!(
        client.request("api/theme", Some(json!("unknown")), &[]).1,
        422
    );
    assert_eq!(f.result(&["close"])["closed"], true);
    let next = Client::open(&f);
    let html = page(&next);
    assert!(html.contains(r#"data-theme="dark""#));
    assert!(html.contains(r#"href="/dark.css" media="all""#));
    for (choice, media) in [
        ("light", "not all"),
        ("system", "(prefers-color-scheme: dark)"),
    ] {
        assert_eq!(next.json("api/theme", Some(json!(choice))), choice);
        assert!(page(&next).contains(&format!(r#"href="/dark.css" media="{media}""#)));
    }
    assert_eq!(f.result(&["close"])["closed"], true);
}

#[test]
fn dashboard_reconnects_and_controls_the_workers_visible_to_the_cli() {
    let f = Fixture::new();
    let a = Client::open(&f);
    assert_eq!(
        f.result(&["ui", "--headless"])["url"],
        format!("{}/#{}", a.base, a.token)
    );
    assert_eq!(a.request("api/library", None, &["Authorization:"]).1, 401);
    assert_eq!(
        a.request("api/library", None, &["Host: unrelated.invalid"])
            .1,
        403
    );
    assert_eq!(
        a.request("api/choose-folder", Some(json!({})), &["Authorization:"])
            .1,
        401
    );
    let lib = a.json("api/scan", Some(json!({"root":f.repo})));
    assert_eq!(lib["scanned_root"], json!(f.repo.canonicalize().unwrap()));
    assert_eq!(lib["projects"][0]["name"], "Dashboard test");
    assert_eq!(
        a.json("api/library", None)["home"],
        std::env::var("HOME").unwrap()
    );
    let manifest = &lib["projects"][0]["checkouts"][0]["path"];
    let plan = a.json(
        "api/plan",
        Some(json!({"project": PROJECT,"manifest":manifest})),
    );
    assert_eq!(plan["scheme"], "Sample");
    assert_eq!(plan["steps"].as_array().unwrap().last().unwrap()[0], "Seal");
    assert!(f.result(&["runs"]).as_array().unwrap().is_empty());
    let request = uuid::Uuid::new_v4();
    let start = a.json(
        "api/checks",
        Some(json!({"project":PROJECT,"manifest":manifest,"request_id":request})),
    );
    let run = start["id"].as_str().unwrap();
    let path = format!("api/checks/{run}");
    let end = Instant::now() + Duration::from_secs(8);
    let cursor = loop {
        let run = a.json(&path, None);
        if run["stage"] == "gate" {
            assert_eq!(
                run["plan"]["steps"].as_array().unwrap().last().unwrap()[0],
                "Seal"
            );
            break run["events"].as_array().unwrap().last().unwrap()["seq"]
                .as_i64()
                .unwrap();
        }
        assert_eq!(run["status"], "running", "{run}");
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(75));
    };
    assert_eq!(f.result(&["close"])["closed"], true);
    assert_eq!(f.result(&["status", run])["status"], "running");
    let b = Client::open(&f);
    assert_ne!(a.token, b.token);
    let status = b.json(&path, None);
    assert_eq!(status["stage"], "gate");
    b.json(&format!("{path}/cancel"), Some(json!({})));
    fs::write(f.repo.join("release-gate"), "").unwrap();
    let _ = f.cli(&["status", run, "--follow"]);
    assert_eq!(b.json(&path, None)["status"], "cancelled");
    let (events, code) = b.request(
        &format!("{path}/events"),
        None,
        &[&format!("Last-Event-ID: {cursor}")],
    );
    assert_eq!(code, 200);
    assert!(
        events.contains("cancel_requested") && events.contains("event: complete"),
        "{events}"
    );
    assert!(!events.contains("Running project checks"), "{events}");
    assert_eq!(f.result(&["close"])["closed"], true);
    assert_eq!(f.result(&["close"])["closed"], false);
}

#[test]
fn imported_receipts_are_browsable_and_roots_are_watched() {
    let f = Fixture::new();
    let tsv = f.dir.path().join("receipts.tsv");
    fs::write(&tsv,"# build\tversion\tcommit\tuploaded\tdelivery\n42\t1.0\t0123456789012345678901234567890123456789\t2026-12-19 21:10:10\tunknown\n").unwrap();
    f.result(&["import", "history", tsv.to_str().unwrap(), "--apply"]);
    let a = Client::open(&f);
    a.json("api/scan", Some(json!({"root":f.dir.path().join("tools")})));
    let history = a.json(&format!("api/projects/{PROJECT}/runs"), None);
    let receipt = &history["receipts"][0];
    assert_eq!(receipt["build"], "42");
    let id = receipt["id"].as_i64().unwrap();
    assert_eq!(
        a.json(&format!("api/receipts/{id}"), None)["sources"][0]["line"],
        2
    );
    // Wait until the active host watches the new root before creating a project inside it.
    thread::sleep(Duration::from_millis(1300));
    let added = f.dir.path().join("tools/second");
    fs::create_dir(&added).unwrap();
    fs::write(added.join("lift.toml"),"schema=1\nid='da649a3e-73be-4500-982a-691306137656'\nname='Discovered'\n[apple]\nbundle='test.other'\n").unwrap();
    let end = Instant::now() + Duration::from_secs(9);
    loop {
        if a.json("api/library", None)["projects"]
            .as_array()
            .unwrap()
            .len()
            == 2
        {
            break;
        }
        assert!(Instant::now() < end, "new project did not appear");
        thread::sleep(Duration::from_millis(160));
    }
}

#[test]
fn dashboard_respects_the_reviewed_source_for_a_shared_manifest() {
    let f = Fixture::new();
    let manifest = f.repo.join("lift.toml");
    let other = f.dir.path().join("other");
    fs::create_dir(&other).unwrap();
    for root in [&f.repo, &other] {
        f.result(&[
            "projects",
            "link",
            PROJECT,
            "--manifest",
            manifest.to_str().unwrap(),
            "--checkout",
            root.to_str().unwrap(),
        ]);
    }
    let client = Client::open(&f);
    let path = manifest.canonicalize().unwrap();
    let source = other.canonicalize().unwrap();
    let no_source = json!({"project":PROJECT,"manifest":path});
    assert_ne!(client.request("api/plan", Some(no_source), &[]).1, 200);
    let selected = json!({"project":PROJECT,"manifest":path,"source":source});
    assert_eq!(
        client.json("api/plan", Some(selected))["checkout"],
        source.to_str().unwrap()
    );
}

#[test]
fn dashboard_previews_and_imports_a_project_before_it_has_a_manifest() {
    let f = Fixture::new();
    let root = f.dir.path().join("new-app");
    let pbx = root.join("Demo.xcodeproj");
    fs::create_dir_all(&pbx).unwrap();
    fs::write(pbx.join("project.pbxproj"),r#"{ rootObject = P; objects = {
        P = { targets = (A); buildConfigurationList = CL; };
        A = { name = Demo; productType = "com.apple.product-type.application"; buildConfigurationList = CL; };
        CL = { buildConfigurations = (R); };
        R = { name = Release; buildSettings = { PRODUCT_BUNDLE_IDENTIFIER = "com.demo"; DEVELOPMENT_TEAM = TEAM; SDKROOT = iphoneos; }; };
    }; }"#).unwrap();
    let root = root.canonicalize().unwrap();
    let src = root.join("codemagic.yaml");
    fs::write(
        &src,
        "workflows:\n  release:\n    scripts: [./tool/checks.sh]\n",
    )
    .unwrap();
    let c = Client::open(&f);
    c.json("api/scan", Some(json!({"root":root})));
    let lib = c.json("api/library", None);
    assert!(lib["projects"].as_array().unwrap().is_empty());
    assert_eq!(lib["codemagic"][0], src.to_str().unwrap());
    assert_eq!(
        c.json("api/import", Some(json!({"root":root})))["workflows"][0],
        "release"
    );
    let request = json!({"root":root,"workflow":"release"});
    let preview = c.json("api/import", Some(request));
    let manifest = root.join("lift.toml");
    assert!(!manifest.exists());
    let apply = json!({"root":root,"workflow":"release","apply":true,"expect_source":preview["source_sha256"],"expect_target":preview["target_sha256"]});
    let yaml = fs::read_to_string(&src).unwrap();
    fs::write(&src, format!("{yaml}\n")).unwrap();
    assert_ne!(c.request("api/import", Some(apply.clone()), &[]).1, 200);
    assert!(!manifest.exists());
    fs::write(&src, yaml).unwrap();
    assert_eq!(c.json("api/import", Some(apply))["applied"], true);
    assert!(manifest.is_file());
    assert_eq!(
        c.json("api/library", None)["projects"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn project_icons_use_the_default_ios_artwork_in_the_linked_source() {
    let f = Fixture::new();
    let c = Client::open(&f);
    let route = format!("api/projects/{PROJECT}/icon");
    let manifest = f.repo.join("lift.toml");
    fs::write(
        &manifest,
        fs::read_to_string(&manifest)
            .unwrap()
            .replace("Sample.xcodeproj", "ios/Sample.xcodeproj"),
    )
    .unwrap();
    let source = f.dir.path().join("linked-source");
    let relative = "Assets.xcassets/AppIcon.appiconset";
    let preferred = source.join("ios/Sample").join(relative);
    let other = source.join("ios/Other").join(relative);
    for set in [&preferred, &other] {
        fs::create_dir_all(set).unwrap();
    }
    let artwork = include_bytes!("fixtures/app-icon.png");
    let mut variant = artwork.to_vec();
    // Insert an empty IDAT before IEND so both locator choices are valid, distinct PNGs.
    variant.splice(
        variant.len() - 12..variant.len() - 12,
        *b"\0\0\0\0IDAT\x35\xaf\x06\x1e",
    );
    let index = json!({"images":[
        {"filename":"Phone.png","idiom":"universal","size":"20x20"},
        {"filename":"Dark.png","idiom":"universal","size":"1024x1024","platform":"ios","appearances":[{"appearance":"luminosity","value":"dark"}]},
        {"filename":"Desktop.png","idiom":"universal","size":"1024x1024","platform":"macos"},
        {"filename":"Default.png","idiom":"universal","size":"1024x1024","platform":"ios"}
    ]});
    for set in [&preferred, &other] {
        fs::write(set.join("Contents.json"), index.to_string()).unwrap();
        for name in ["Phone.png", "Dark.png", "Desktop.png", "Default.png"] {
            fs::write(set.join(name), &variant).unwrap();
        }
    }
    fs::write(preferred.join("Default.png"), artwork).unwrap();
    f.result(&[
        "projects",
        "link",
        PROJECT,
        "--manifest",
        manifest.to_str().unwrap(),
        "--checkout",
        source.to_str().unwrap(),
    ]);
    assert_eq!(c.request(&route, None, &["Authorization:"]).1, 401);
    let headers = f.dir.path().join("headers");
    let image = f.dir.path().join("download.png");
    let fetch = || {
        let out = Command::new("curl")
            .args([
                "--noproxy",
                "*",
                "--silent",
                "--show-error",
                "--max-time",
                "5",
                "--dump-header",
            ])
            .arg(&headers)
            .arg("--output")
            .arg(&image)
            .args([
                "--write-out",
                "%{http_code}",
                "--header",
                &format!("Authorization: Bearer {}", c.token),
            ])
            .arg(format!("{}/{}", c.base, route))
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    assert_eq!(fetch(), "200");
    assert_eq!(fs::read(&image).unwrap(), artwork);
    let response = fs::read_to_string(&headers).unwrap().to_lowercase();
    assert!(response.contains("content-type: image/png"));
    assert!(response.contains("cache-control: private, max-age="));
    assert!(response.contains("img-src 'self' blob:;"));
    fs::remove_dir_all(other).unwrap();
    let outside = f.dir.path().join("elsewhere.png");
    fs::write(&outside, artwork).unwrap();
    fs::remove_file(preferred.join("Default.png")).unwrap();
    std::os::unix::fs::symlink(&outside, preferred.join("Default.png")).unwrap();
    for folder in [
        ".build",
        "build",
        "Pods",
        "DerivedData",
        "node_modules",
        ".hidden",
    ] {
        let decoy = source.join(folder).join(relative);
        fs::create_dir_all(&decoy).unwrap();
        fs::write(decoy.join("Contents.json"), index.to_string()).unwrap();
        fs::write(decoy.join("Default.png"), artwork).unwrap();
    }
    assert_eq!(fetch(), "404");
}
