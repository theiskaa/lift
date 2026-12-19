use serde_json::Value;
use std::{
    fs,
    os::unix::fs::symlink,
    path::Path,
    process::{Command, Output},
};
use tempfile::TempDir;

const A: &str = "3e25d1ab-fa0c-4216-83be-ef791ff00101";
const B: &str = "3e25d1ab-fa0c-4216-83be-ef791ff00202";
const C: &str = "3e25d1ab-fa0c-4216-83be-ef791ff00303";
struct Sandbox(TempDir);
impl Sandbox {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }
    fn root(&self) -> &Path {
        self.0.path()
    }
    fn write(&self, p: &str, s: &str) {
        let path = self.root().join(p);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, s).unwrap();
    }
    fn manifest(&self, folder: &str, id: &str, bundle: &str) {
        self.write(
            &format!("{folder}/lift.toml"),
            &format!("schema=1\nid='{id}'\nname='Demo'\n[apple]\nteam='TEAM'\nbundle='{bundle}'\n"),
        );
    }
    fn cli(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_lift"))
            .current_dir(self.root())
            .env("LIFT_HOME", self.root().join("history"))
            .args(args)
            .output()
            .unwrap()
    }
    fn ok(&self, args: &[&str]) -> Value {
        let o = self.cli(args);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        serde_json::from_slice(&o.stdout).unwrap()
    }
}
fn projects(r: &Value) -> &Vec<Value> {
    r["projects"].as_array().unwrap()
}

fn demo_xcode(s: &Sandbox) {
    s.write("app/Demo.xcodeproj/project.pbxproj",r#"{ rootObject = P; objects = {
 P = { targets = (A); buildConfigurationList = CL; }; A = { name = Demo; productType = "com.apple.product-type.application"; buildConfigurationList = CL; };
 CL = { buildConfigurations = (R); }; R = { name = Release; buildSettings = { PRODUCT_BUNDLE_IDENTIFIER = "com.demo"; DEVELOPMENT_TEAM = TEAM; SDKROOT = iphoneos; }; }; }; }"#);
}
#[test]
fn discovery_handles_overlaps_moves_and_an_unplugged_root() {
    let s = Sandbox::new();
    s.manifest("volume/app", A, "one");
    s.manifest("volume/app/nested", A, "one");
    s.manifest("volume/cache", B, "two");
    s.write("volume/cache/.liftignore", "");
    s.manifest("volume/app/node_modules/ignored", B, "two");
    s.manifest("outside", C, "three");
    symlink(s.root().join("outside"), s.root().join("volume/link")).unwrap();
    s.write("volume/app/codemagic.yaml", "workflows: {}");
    let r = s.ok(&["projects", "add", "volume"]);
    assert_eq!(projects(&r).len(), 1);
    assert_eq!(r["codemagic"].as_array().unwrap().len(), 1);
    let r = s.ok(&["projects", "add", "volume/app"]);
    assert_eq!(projects(&r)[0]["checkouts"].as_array().unwrap().len(), 2);
    assert!(!s.cli(&["doctor", "--project", A]).status.success());
    fs::rename(s.root().join("volume"), s.root().join("unmounted")).unwrap();
    let r = s.ok(&["projects"]);
    assert!(!r["issues"].as_array().unwrap().is_empty());
    assert!(
        projects(&r)[0]["checkouts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["available"] == false)
    );
    assert!(
        !s.cli(&["projects", "locate", A, "outside"])
            .status
            .success()
    );
    s.ok(&["projects", "locate", A, "unmounted/app"]);
    let r = s.ok(&["projects"]);
    assert_eq!(
        projects(&r)[0]["checkouts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["available"] == true)
            .count(),
        1
    );
}

#[test]
fn merge_preserves_original_receipts_and_accepts_subsequent_imports_via_either_id() {
    let s = Sandbox::new();
    s.manifest("apps/first", A, "one");
    s.manifest("apps/second", B, "one");
    s.manifest("apps/other", C, "different");
    let tsv = "# build\tversion\tcommit\tuploaded\tdelivery\n3\t1.0\t0123456789012345678901234567890123456789\t2026-12-19 19:59:36\tunknown\n";
    s.write("history.tsv", tsv);
    s.ok(&[
        "import",
        "history",
        "history.tsv",
        "--project",
        "apps/first",
        "--apply",
    ]);
    s.ok(&["projects", "add", "apps"]);
    let original = s.ok(&["runs", "--project", A]);
    let preview = s.ok(&["projects", "merge", A, "--into", B]);
    assert_eq!(preview["uploads"], 1);
    assert_eq!(preview["applied"], false);
    assert_eq!(projects(&s.ok(&["projects"])).len(), 3);
    assert!(
        !s.cli(&["projects", "merge", C, "--into", A, "--apply"])
            .status
            .success()
    );
    s.ok(&["projects", "merge", A, "--into", B, "--apply"]);
    assert_eq!(projects(&s.ok(&["projects"])).len(), 2);
    for key in [A, B] {
        assert_eq!(s.ok(&["runs", "--project", key]), original);
    }
    let second = s.ok(&[
        "import",
        "history",
        "history.tsv",
        "--project",
        "apps/second",
        "--apply",
    ]);
    assert_eq!(second["unchanged"], 1);
    assert_eq!(s.ok(&["runs", "--project", B])[0]["project_id"], A);
}

fn yaml(pin: &str, extra: &str) -> String {
    format!(
        "definitions:\n  environment: &env\n    flutter: {pin}\nworkflows:\n  release:\n    environment:\n      <<: *env\n    scripts:\n      - flutter pub get\n      - ./tool/checks.sh\n{extra}  pr:\n    triggering:\n      events: [pull_request, push]\n    scripts: [./tool/checks.sh]\n"
    )
}

#[test]
fn imports_are_static_atomic_and_merge_local_edits() {
    let s = Sandbox::new();
    s.manifest("app", A, "com.demo");
    demo_xcode(&s);
    let yaml_path = "app/codemagic.yaml";
    let manifest = s.root().join("app/lift.toml");
    let secret = "SENSITIVE_FIXTURE_VALUE";
    let extra = format!("      - 'touch RAN; echo {secret}'\n");
    s.write(yaml_path, &yaml("3.50.0", &extra));
    let args = [
        "import",
        "codemagic",
        "--project",
        "app",
        "--workflow",
        "release",
    ];
    let original = fs::read(&manifest).unwrap();
    let preview = s.ok(&args);
    assert_eq!(fs::read(&manifest).unwrap(), original);
    assert!(!s.root().join("history").exists());
    assert!(!preview.to_string().contains(secret));
    let call = |extra: &[&str]| {
        let mut a = args.to_vec();
        a.extend(extra);
        s.cli(&a)
    };
    let applied = call(&[
        "--apply",
        "--expect-target",
        preview["target_sha256"].as_str().unwrap(),
        "--expect-source",
        preview["source_sha256"].as_str().unwrap(),
    ]);
    assert!(
        applied.status.success(),
        "{}",
        String::from_utf8_lossy(&applied.stderr)
    );
    assert!(!s.root().join("app/RAN").exists());
    let saved = fs::read_to_string(&manifest).unwrap();
    assert!(!saved.contains(secret));
    let doc: toml::Value = toml::from_str(&saved).unwrap();
    assert_eq!(doc["build"]["flutter_version"].as_str(), Some("3.50.0"));
    assert!(doc["migration"]["review"].as_array().unwrap().len() == 1);
    // A user can finish onboarding in multiple commits. Replaying identical source preserves every byte.
    let local = format!(
        "# a local comment\n{}",
        saved.replacen(
            "flutter_version = \"3.50.0\"",
            "flutter_version = \"3.50.7\"",
            1
        )
    );
    fs::write(&manifest, &local).unwrap();
    let unchanged = call(&["--apply"]);
    assert!(unchanged.status.success());
    assert_eq!(fs::read_to_string(&manifest).unwrap(), local);
    s.write(yaml_path, &yaml("3.55.0", &extra));
    let conflict = s.ok(&args);
    assert_eq!(conflict["conflicts"][0]["field"], "build.flutter_version");
    assert_eq!(conflict["conflicts"][0]["local"], "3.50.7");
    assert!(!call(&["--apply"]).status.success());
    assert_eq!(fs::read_to_string(&manifest).unwrap(), local);
    assert!(
        !call(&[
            "--apply",
            "--expect-source",
            preview["source_sha256"].as_str().unwrap()
        ])
        .status
        .success()
    );
    assert!(
        call(&["--apply", "--keep-local", "build.flutter_version"])
            .status
            .success()
    );
    let saved = fs::read_to_string(&manifest).unwrap();
    assert!(saved.starts_with("# a local comment"));
    let doc: toml::Value = toml::from_str(&saved).unwrap();
    assert_eq!(doc["build"]["flutter_version"].as_str(), Some("3.50.7"));
}

#[test]
fn fresh_init_then_doctor_and_registry_survive_restart() {
    let s = Sandbox::new();
    demo_xcode(&s);
    let preview = s.ok(&["init", "--project", "app"]);
    assert!(!s.root().join("app/lift.toml").exists());
    assert!(preview["manifest"].as_str().unwrap().contains("com.demo"));
    let applied = s.ok(&["init", "--project", "app", "--apply"]);
    assert!(applied["applied"].as_bool().unwrap());
    assert!(
        !s.cli(&["init", "--project", "app", "--apply"])
            .status
            .success()
    );
    let r = s.ok(&["projects"]);
    let id = projects(&r)[0]["id"].as_str().unwrap();
    let d = s.cli(&["doctor", "--project", id]);
    assert!(!d.status.success());
    let d: Value = serde_json::from_slice(&d.stdout).unwrap();
    assert!(
        d["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["phase"] == "gate" && f["ok"] == false)
    );
    fs::rename(s.root().join("app"), s.root().join("moved")).unwrap();
    let r = s.ok(&["projects"]);
    assert_eq!(projects(&r)[0]["checkouts"][0]["available"], false);
}

#[test]
fn printed_ids_select_the_right_project_and_receipt() {
    let s = Sandbox::new();
    s.manifest("apps/a", A, "one");
    s.manifest("apps/b", B, "two");
    s.write("uploads.tsv","# build\tversion\tcommit\tuploaded\tdelivery\n13\t1.4\t0123456789012345678901234567890123456789\t2026-12-19 19:59:36\tunknown\n");
    s.ok(&[
        "import",
        "history",
        "uploads.tsv",
        "--apply",
        "--project",
        "apps/a",
    ]);
    let json = s.ok(&["projects", "add", "apps"]);
    assert_eq!(projects(&json)[0]["id"], A);
    let o = s.cli(&["projects", "--human"]);
    assert!(o.status.success());
    let text = String::from_utf8(o.stdout).unwrap();
    assert!(text.contains("LAST UPLOAD") && text.contains("1.4 (13)"));
    assert!(!text.contains('\x1b'));
    let id = text
        .lines()
        .find_map(|l| {
            let mut f = l.split_whitespace();
            (f.next() == Some("Demo")).then(|| f.next().unwrap())
        })
        .unwrap();
    assert!(id.len() > 8);
    for args in [
        &["ls"][..],
        &["list"],
        &["project", "ls"],
        &["project", "list"],
    ] {
        assert_eq!(s.ok(args), json, "{args:?}");
    }
    let quiet = s.cli(&["ls", "-q"]);
    assert!(quiet.status.success());
    let quiet = String::from_utf8(quiet.stdout).unwrap();
    assert_eq!(quiet.lines().count(), 2);
    assert_eq!(quiet.lines().next(), Some(id));
    let full = s.cli(&["project", "ls", "--short=false", "--quiet"]);
    assert!(full.status.success());
    assert_eq!(
        String::from_utf8(full.stdout).unwrap(),
        format!("{A}\n{B}\n")
    );
    assert!(!s.cli(&["ls", "--quiet", "--json"]).status.success());
    assert_eq!(s.ok(&["project", "inspect", id])["id"], A);
    let inspected = s.cli(&["project", "inspect", id, "--human"]);
    assert!(inspected.status.success());
    assert!(
        String::from_utf8(inspected.stdout)
            .unwrap()
            .starts_with(&format!("Project: {A}\nName: Demo\n"))
    );
    let runs = s.ok(&["runs", "--project", id]);
    assert_eq!(s.ok(&["--project", id, "run", "list"]), runs);
    let quiet = s.cli(&["run", "ls", "-q", "--project", id]);
    assert!(quiet.status.success());
    assert_eq!(quiet.stdout, b"r1\n");
    assert_eq!(s.ok(&["run", "inspect", "r1"]), s.ok(&["status", "r1"]));
    assert!(text.starts_with("PROJECT ") && !text.contains('─'));
    assert_eq!(s.ok(&["projects", "show", id])["id"], A);
    assert!(!s.cli(&["projects", "show", &id[..8]]).status.success());
    assert_eq!(s.ok(&["runs", "--project", id])[0]["build"], "13");
    assert_eq!(s.ok(&["status", "r1"])["kind"], "legacy_receipt");
    assert!(!s.cli(&["status", "r1", "--follow"]).status.success());
    assert!(!s.cli(&["runs", "--json", "--human"]).status.success());
}

#[test]
fn bare_piped_and_explicit_help_keep_the_command_reference() {
    let s = Sandbox::new();
    let help = s.cli(&["help"]);
    assert!(help.status.success());
    assert_eq!(s.cli(&["--help"]).stdout, help.stdout);
    assert_eq!(s.cli(&[]).stdout, help.stdout);
    let text = String::from_utf8(help.stdout).unwrap();
    assert!(text.contains("lift ui") && text.contains("lift build --dry-run"));
    assert!(!text.contains("tui") && !text.contains('\x1b'));
    assert!(text.starts_with("Build, inspect and deliver iOS releases"));
    for section in [
        "Usage:",
        "Common commands:",
        "Resources:",
        "Other:",
        "Options:",
    ] {
        assert!(text.lines().any(|line| line == section), "{section}");
    }
    for resource in ["project", "run"] {
        let bare = s.cli(&[resource]);
        assert!(bare.status.success());
        assert_eq!(bare.stdout, s.cli(&[resource, "--help"]).stdout);
        assert_eq!(bare.stdout, s.cli(&["help", resource]).stdout);
        let text = String::from_utf8(bare.stdout).unwrap();
        assert!(text.contains("Commands:") && text.contains("Global options:"));
        assert!(text.contains("ls") && text.contains("inspect"));
    }
    assert_eq!(s.ok(&["version"])["version"], env!("CARGO_PKG_VERSION"));
    let removed = s.cli(&["tui"]);
    assert!(!removed.status.success());
    assert!(String::from_utf8_lossy(&removed.stderr).contains("unrecognized subcommand"));
    assert!(!s.root().join("history").exists());
}
