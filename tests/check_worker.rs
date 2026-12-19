#![cfg(unix)]

use serde_json::Value;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

fn json(out: Output) -> Value {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}
fn git(root: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(root)
        .args([
            "-c",
            "user.name=Lift Test",
            "-c",
            "user.email=lift@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
struct Fixture {
    temp: TempDir,
    repo: PathBuf,
    path: std::ffi::OsString,
}
impl Fixture {
    fn new(number: &str) -> Self {
        let temp = TempDir::new().unwrap();
        let repo = temp.path().join("sample app");
        fs::create_dir(&repo).unwrap();
        let bin = temp.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let xcode = bin.join("xcodebuild");
        fs::write(&xcode,r#"#!/bin/sh
case "$*" in
  *-showBuildSettings*) echo '[{"buildSettings":{"PRODUCT_BUNDLE_IDENTIFIER":"test.lift","DEVELOPMENT_TEAM":"TEAM","MARKETING_VERSION":"1.0"}}]' ;;
  -version) echo "Xcode fixture" ;;
  *) exit 75 ;;
esac
"#).unwrap();
        fs::set_permissions(&xcode, fs::Permissions::from_mode(0o700)).unwrap();
        git(&repo, &["init", "-q"]);
        fs::create_dir(repo.join(".signals")).unwrap();
        fs::write(repo.join(".gitignore"), "/.signals/\n").unwrap();
        fs::write(
            repo.join(".signals/input.env"),
            "TOKEN=private-fixture-secret\nKEY_DIR=keys\n",
        )
        .unwrap();
        fs::write(repo.join("Sample.xcodeproj"), "fixture").unwrap();
        fs::write(
            repo.join("gate.sh"),
            r#"#!/bin/sh
set -eu
test -z "${TOKEN:-}"
ps -o ppid= -p "$PPID" > .signals/worker
i=0
while [ ! -e .signals/release ] && [ "$i" -lt 200 ]; do sleep 0.05; i=$((i+1)); done
if [ -e .signals/drift ]; then echo change >> Sample.xcodeproj; exit 0; fi
if [ -e .signals/pass ]; then exit 0; fi
echo 'hidden-private-gate-output' >&2
exit 3
"#,
        )
        .unwrap();
        fs::write(
            repo.join("latest.sh"),
            "test -n \"$TOKEN\" && test \"$KEY_DIR\" = keys || exit 5\necho \"$TOKEN\" >&2\necho 41\n",
        )
        .unwrap();
        fs::write(
            repo.join("lift.toml"),
            format!(
                r#"
schema=1
name="Fixture"
id="77fa08b8-2260-4f48-8be0-43dd3350093c"
[apple]
team="TEAM"
bundle="test.lift"
[build]
project="Sample.xcodeproj"
scheme="Sample"
number="{number}"
[release]
gate=["sh","gate.sh"]
latest=["sh","latest.sh"]
latest_env=["TOKEN"]
latest_optional_env=["KEY_DIR","UNSET_FIXTURE_VALUE"]
env_file=".signals/input.env"
"#
            ),
        )
        .unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-qm", "fixture"]);
        let mut paths = vec![bin];
        paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
        Self {
            temp,
            repo,
            path: std::env::join_paths(paths).unwrap(),
        }
    }
    fn cli(&self, root: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_lift"))
            .current_dir(root)
            .env("PATH", &self.path)
            .env_remove("TOKEN")
            .env("LIFT_HOME", self.temp.path().join("library"))
            .args(args)
            .output()
            .unwrap()
    }
    fn launch(&self, root: &Path, extra: &[&str]) -> String {
        let mut args = vec!["testflight", "--check", "--detach"];
        args.extend_from_slice(extra);
        json(self.cli(root, &args))["id"].as_str().unwrap().into()
    }
    fn wait_gate(&self) {
        let start = Instant::now();
        while !self.repo.join(".signals/worker").is_file() {
            assert!(start.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(30));
        }
    }
    fn finish(&self, id: &str) -> Value {
        let out = self.cli(&self.repo, &["status", id, "--follow"]);
        assert!(!out.status.success());
        serde_json::from_slice(&out.stdout).unwrap()
    }
}

#[test]
fn detach_reconnect_and_repeated_request_share_one_worker() {
    let f = Fixture::new("remote-next");
    let key = "22f682c9-4b47-487c-97b5-2577187d8c4c";
    let id = f.launch(&f.repo, &["--request-id", key]);
    f.wait_gate();
    assert_eq!(f.launch(&f.repo, &["--request-id", key]), id);
    assert_eq!(json(f.cli(&f.repo, &["status", &id[..8]]))["stage"], "gate");
    let other = f.launch(&f.repo, &[]);
    assert!(
        f.finish(&other)["error"]
            .as_str()
            .unwrap()
            .contains("another Lift check")
    );
    fs::write(f.repo.join(".signals/release"), "").unwrap();
    let r = f.finish(&id);
    assert_eq!(r["status"], "failed");
    assert_eq!(r["build"], 42);
    assert!(r["error"].as_str().unwrap().contains("project gate"));
    let dir = f.temp.path().join("library/runs").join(id);
    assert!(!dir.join("scratch").exists());
    let database = fs::read(f.temp.path().join("library/history.sqlite3")).unwrap();
    for needle in [
        b"private-fixture-secret".as_slice(),
        b"hidden-private-gate-output".as_slice(),
    ] {
        assert!(!database.windows(needle.len()).any(|w| w == needle));
    }
}

#[test]
fn reservations_coordinate_independent_checkouts_and_reject_source_drift() {
    let f = Fixture::new("remote-next");
    let first = f.launch(&f.repo, &[]);
    f.wait_gate();
    let other = f.temp.path().join("other");
    git(&f.repo, &["clone", "-q", ".", other.to_str().unwrap()]);
    fs::create_dir(other.join(".signals")).unwrap();
    fs::copy(
        f.repo.join(".signals/input.env"),
        other.join(".signals/input.env"),
    )
    .unwrap();
    fs::write(other.join(".signals/drift"), "").unwrap();
    fs::write(other.join(".signals/release"), "").unwrap();
    let second = f.launch(&other, &[]);
    let r = f.finish(&second);
    assert_eq!(r["build"], 43);
    assert!(r["error"].as_str().unwrap().contains("uncommitted changes"));
    fs::write(f.repo.join(".signals/release"), "").unwrap();
    assert_eq!(f.finish(&first)["build"], 42);
}

#[test]
fn orphaned_step_holds_lease_until_it_exits_then_releases_private_scratch() {
    let f = Fixture::new("git-count");
    let id = f.launch(&f.repo, &[]);
    f.wait_gate();
    let pid = fs::read_to_string(f.repo.join(".signals/worker"))
        .unwrap()
        .trim()
        .to_owned();
    let proc = Command::new("ps")
        .args(["-o", "comm=", "-p", &pid])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&proc.stdout)
            .trim()
            .ends_with("/lift")
    );
    assert!(
        Command::new("kill")
            .args(["-KILL", &pid])
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(json(f.cli(&f.repo, &["status", &id]))["status"], "running");
    fs::write(f.repo.join(".signals/release"), "").unwrap();
    let run = f.finish(&id);
    assert_eq!(run["status"], "interrupted");
    assert_eq!(
        run["events"].as_array().unwrap().last().unwrap()["message"],
        run["error"]
    );
    assert!(
        !f.temp
            .path()
            .join("library/runs")
            .join(id)
            .join("scratch")
            .exists()
    );
}

#[test]
fn git_count_rejects_shallow_history() {
    let f = Fixture::new("git-count");
    let clone = f.temp.path().join("shallow");
    git(
        &f.repo,
        &[
            "clone",
            "--quiet",
            "--depth",
            "1",
            &format!("file://{}", f.repo.display()),
            clone.to_str().unwrap(),
        ],
    );
    let id = f.launch(&clone, &[]);
    assert!(
        f.finish(&id)["error"]
            .as_str()
            .unwrap()
            .contains("full history")
    );
}

#[test]
fn missing_project_gate_names_the_required_file() {
    let f = Fixture::new("git-count");
    git(&f.repo, &["rm", "gate.sh"]);
    git(&f.repo, &["commit", "-qm", "remove local gate"]);
    let id = f.launch(&f.repo, &[]);
    let run = f.finish(&id);
    assert!(
        run["error"]
            .as_str()
            .unwrap()
            .contains("missing release gate gate.sh")
    );
    assert!(run["build"].is_null());
    fs::write(f.repo.join("lift.toml"), "invalid project config!").unwrap();
    assert_eq!(json(f.cli(&f.repo, &["status", &id]))["id"], id);
}

#[test]
fn migration_review_and_flutter_pin_stop_before_any_reservation() {
    let fixture = Fixture::new("remote-next");
    let manifest = fixture.repo.join("lift.toml");
    let original = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        format!("{original}\n[migration]\nreview=['Configure signing']\n"),
    )
    .unwrap();
    git(&fixture.repo, &["commit", "-qam", "pending import review"]);
    let id = fixture.launch(&fixture.repo, &[]);
    let r = fixture.finish(&id);
    assert!(r["error"].as_str().unwrap().contains("migration.review"));
    assert!(r["build"].is_null());

    fs::write(
        &manifest,
        original.replace("[build]", "[build]\nflutter=true\nflutter_version='3.50.0'"),
    )
    .unwrap();
    git(
        &fixture.repo,
        &["commit", "-qam", "reviewed pinned workflow"],
    );
    let flutter = fixture.temp.path().join("bin/flutter");
    fs::write(
        &flutter,
        "#!/bin/sh\necho '{\"frameworkVersion\":\"3.51.0\"}'\n",
    )
    .unwrap();
    fs::set_permissions(&flutter, fs::Permissions::from_mode(0o700)).unwrap();
    let id = fixture.launch(&fixture.repo, &[]);
    let r = fixture.finish(&id);
    assert!(
        r["error"]
            .as_str()
            .unwrap()
            .contains("Flutter 3.50.0 required")
    );
    assert!(r["build"].is_null());
    assert!(!fixture.repo.join(".signals/worker").exists());
}

#[test]
fn detached_local_build_can_be_cancelled_by_another_cli_session() {
    let f = Fixture::new("remote-next");
    let response = json(f.cli(&f.repo, &["build", "--detach"]));
    let id = response["id"].as_str().unwrap();
    f.wait_gate();
    assert_eq!(json(f.cli(&f.repo, &["runs"]))[0]["id"], id);
    json(f.cli(&f.repo, &["cancel", id]));
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let state = json(f.cli(&f.repo, &["status", id]));
        if state["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["stage"] == "cancel_requested")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "cancellation did not reach the worker"
        );
        thread::sleep(Duration::from_millis(30));
    }
    let pending = json(f.cli(&f.repo, &["run", "cancel", &id[..8]]));
    assert_eq!(pending["status"], "running");
    assert_eq!(
        pending["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["stage"] == "cancel_requested")
            .count(),
        1
    );
    fs::write(f.repo.join(".signals/pass"), "").unwrap();
    fs::write(f.repo.join(".signals/release"), "").unwrap();
    let done = f.finish(id);
    assert_eq!(done["status"], "cancelled");
    assert_eq!(done["stage"], "gate");
    assert!(done["archive"].is_null());
    let quiet = f.cli(&f.repo, &["run", "ls", "--quiet", "--short=false"]);
    assert!(quiet.status.success());
    assert_eq!(String::from_utf8(quiet.stdout).unwrap().trim(), id);
    assert_eq!(
        json(f.cli(&f.repo, &["run", "inspect", id]))["status"],
        "cancelled"
    );
    let logs = json(f.cli(&f.repo, &["run", "logs", id, "--step", "cancel_requested"]));
    assert_eq!(logs.as_array().unwrap().len(), 1);
    assert_eq!(logs[0]["stage"], "cancel_requested");
    assert_eq!(json(f.cli(&f.repo, &["cancel", id]))["status"], "cancelled");
}

#[test]
fn build_preview_reads_configuration_without_launching_a_worker() {
    let f = Fixture::new("remote-next");
    let plan = json(f.cli(&f.repo, &["testflight", "--dry-run"]));
    assert_eq!(
        plan["checkout"],
        f.repo.canonicalize().unwrap().to_str().unwrap()
    );
    assert!(
        plan["steps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s[0] == "Archive")
    );
    assert!(
        plan["steps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s[0] == "Upload")
    );
    let local = json(f.cli(&f.repo, &["testflight", "--dry-run", "--check"]));
    assert_eq!(local, json(f.cli(&f.repo, &["build", "--dry-run"])));
    assert!(
        !f.cli(&f.repo, &["build", "--from", "12345678"])
            .status
            .success()
    );
    assert_eq!(
        local["steps"].as_array().unwrap().last().unwrap()[0],
        "Seal"
    );
    assert!(!f.temp.path().join("library").exists());
    assert!(
        !f.cli(&f.repo, &["testflight", "--dry-run", "--detach"])
            .status
            .success()
    );
    assert!(
        !f.cli(&f.repo, &["testflight", "--check", "--from", "11223344"])
            .status
            .success()
    );
}

#[test]
fn local_build_uses_the_external_manifest_and_selected_source_folder() {
    let f = Fixture::new("remote-next");
    let manifest = f.temp.path().join("separate.toml");
    fs::copy(f.repo.join("lift.toml"), &manifest).unwrap();
    let run = |mode| {
        json(f.cli(
            f.temp.path(),
            &[
                "build",
                mode,
                "--project",
                manifest.to_str().unwrap(),
                "--checkout",
                f.repo.to_str().unwrap(),
            ],
        ))
    };
    let plan = run("--dry-run");
    assert_eq!(
        plan["checkout"],
        f.repo.canonicalize().unwrap().to_str().unwrap()
    );
    assert!(!f.temp.path().join("library").exists());
    run("--detach");
    f.wait_gate();
    let runs = json(f.cli(&f.repo, &["runs"]));
    assert_eq!(
        runs[0]["checkout"],
        f.repo.canonicalize().unwrap().to_str().unwrap()
    );
    fs::write(f.repo.join(".signals/release"), "").unwrap();
    f.finish(runs[0]["id"].as_str().unwrap());
}

#[test]
fn linked_checkout_resolves_from_inside_the_app_and_survives_discovery() {
    let f = Fixture::new("remote-next");
    let manifest = f.temp.path().join("external.toml");
    fs::rename(f.repo.join("lift.toml"), &manifest).unwrap();
    let args = [
        "projects",
        "link",
        "77fa08b8-2260-4f48-8be0-43dd3350093c",
        "--manifest",
        manifest.to_str().unwrap(),
        "--checkout",
        f.repo.to_str().unwrap(),
    ];
    json(f.cli(&f.repo, &args));
    json(f.cli(&f.repo, &["projects", "scan"]));
    fs::create_dir(f.repo.join("nested")).unwrap();
    for args in [
        vec!["testflight", "--dry-run"],
        vec!["testflight", "--dry-run", "--project", "77fa08b8"],
        vec![
            "testflight",
            "--dry-run",
            "--project",
            manifest.to_str().unwrap(),
        ],
    ] {
        let plan = json(f.cli(&f.repo.join("nested"), &args));
        assert_eq!(
            plan["checkout"],
            f.repo.canonicalize().unwrap().to_str().unwrap()
        );
    }
}
