#![cfg(target_os = "macos")]

use lift::{checks, delivery, project::Project, store};
use plist::{Dictionary, Value};
use rusqlite::{Connection, params};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};
use uuid::Uuid;

const ID: &str = "271cee3e-8be1-45e3-a725-4e2a97c0b039";
const RECEIPT: &str = "d9933070-363e-4dbb-a610-7d91b11366d2";
const MANIFEST: &str = r#"schema=1
id="d02de238-744f-4313-9cd9-12e4bb75bf6c"
name="Demo"
[apple]
bundle="test.demo"
team="TEAM"
[inspect]
extensions=["test.demo.clock"]
[build]
project="Demo.xcodeproj"
scheme="Demo"
number="git-count"
[build.provisioning]
key_id_env="DEMO_KEY"
issuer_env="DEMO_ISSUER"
key_dir_env="DEMO_KEY_DIR"
[release]
gate=["true"]
"#;

fn executable(dir: &Path, name: &str, body: &str) {
    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}
fn dict(pairs: &[(&str, &str)]) -> Dictionary {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), Value::String(v.to_string())))
        .collect()
}
fn bundle(root: &Path, path: &Path, id: &str, tag: u8) {
    fs::create_dir_all(path).unwrap();
    let exe = path.file_stem().unwrap().to_str().unwrap();
    let mut info = dict(&[
        ("CFBundleIdentifier", id),
        ("CFBundleShortVersionString", "1.0"),
        ("CFBundleVersion", "42"),
        ("CFBundleExecutable", exe),
    ]);
    info.insert(
        "CFBundleSupportedPlatforms".into(),
        Value::Array(vec![Value::String("iPhoneOS".into())]),
    );
    Value::Dictionary(info)
        .to_file_xml(path.join("Info.plist"))
        .unwrap();
    let mut bytes: Vec<_> = [0xfeed_facfu32, 0x0100_000c, 0, 2, 1, 24, 0, 0, 0x1b, 24]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    bytes.extend([tag; 16]);
    fs::write(path.join(exe), &bytes).unwrap();
    let symbols = root.join("dSYMs").join(format!(
        "{}.dSYM/Contents/Resources/DWARF",
        path.file_name().unwrap().to_str().unwrap()
    ));
    fs::create_dir_all(&symbols).unwrap();
    fs::write(symbols.join(exe), bytes).unwrap();
}
fn fake_tools(bin: &Path) {
    executable(
        bin,
        "xcodebuild",
        r#"
echo export >> "$HOME/exports"
while [ "$#" -gt 0 ]; do
 case "$1" in -archivePath) archive="$2";shift;; -exportPath) out="$2";shift;; esac
 shift
done
mkdir -p "$out/Payload"
cp -R "$archive/Products/Applications/Demo.app" "$out/Payload/"
if [ -f "$HOME/omit-widget" ]; then rm -r "$out/Payload/Demo.app/PlugIns"; fi
(cd "$out" && /usr/bin/zip -qr Demo.ipa Payload)
"#,
    );
    executable(
        bin,
        "codesign",
        r#"
case "$1" in --verify) exit 0;; -dvv) echo 'Authority=Apple Distribution: Demo (TEAM)' >&2; echo TeamIdentifier=TEAM >&2;;
-d) for last; do :; done; bundle=test.demo; case "$last" in *.appex) bundle=test.demo.clock;; esac
printf '<plist version="1.0"><dict><key>application-identifier</key><string>TEAM.%s</string><key>com.apple.developer.team-identifier</key><string>TEAM</string><key>beta-reports-active</key><true/></dict></plist>' "$bundle";;
*) exit 1;; esac"#,
    );
    executable(
        bin,
        "security",
        r#"echo '<plist version="1.0"><dict><key>TeamIdentifier</key><array><string>TEAM</string></array></dict></plist>'"#,
    );
    executable(
        bin,
        "xcrun",
        r#"case "$2" in --validate-app) echo validate >> "$HOME/validations"; test ! -f "$HOME/refuse-validation"; exit;;
--upload-app) echo upload >> "$HOME/calls"
while [ -f "$HOME/hold-upload" ]; do sleep .05; done
if [ -f "$HOME/interrupt" ]; then exit 9; fi
echo 'Delivery UUID: d9933070-363e-4dbb-a610-7d91b11366d2' ;;
*) exit 6;; esac"#,
    );
}

fn setup() -> (Uuid, std::path::PathBuf) {
    let run = Uuid::parse_str(ID).unwrap();
    let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    let dbpath = store::db_path().unwrap();
    let project = Project::parse(MANIFEST).unwrap();
    store::import(&dbpath, &project, &[], true).unwrap();
    let folder = dbpath.parent().unwrap().join("runs").join(ID);
    let archive = folder.join("Release.xcarchive");
    let app = archive.join("Products/Applications/Demo.app");
    bundle(&archive, &app, "test.demo", 1);
    bundle(
        &archive,
        &app.join("PlugIns/Clock.appex"),
        "test.demo.clock",
        2,
    );
    let mut info = Dictionary::new();
    info.insert(
        "ApplicationProperties".into(),
        Value::Dictionary(dict(&[
            ("ApplicationPath", "Applications/Demo.app"),
            ("CFBundleIdentifier", "test.demo"),
            ("CFBundleShortVersionString", "1.0"),
            ("CFBundleVersion", "42"),
            ("Team", "TEAM"),
        ])),
    );
    Value::Dictionary(info)
        .to_file_xml(archive.join("Info.plist"))
        .unwrap();
    fs::write(folder.join("lift.toml"), MANIFEST).unwrap();
    let conn = Connection::open(&dbpath).unwrap();
    conn.execute("INSERT INTO checks(id,project_id,project,team,bundle,checkout,status,stage,git_commit,version,build,digest) VALUES(?1,?2,'Demo','TEAM','test.demo',?3,'checked','seal',?4,'1.0',42,?5)",
        params![ID,project.id.to_string(),home.to_str(),"a".repeat(40),checks::archive_digest(&archive).unwrap()]).unwrap();
    (run, folder)
}

// Run each case in its own process so its credentials, tool search path and database
// cannot reach the developer's account or race any other Rust test.
#[test]
fn delivery_cases() {
    if let Ok(case) = std::env::var("LIFT_DELIVERY_FIXTURE") {
        let (id, folder) = setup();
        let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
        match case.as_str() {
            "success" => {
                let cli = Command::new(env!("CARGO_BIN_EXE_lift"))
                    .args(["--json", "testflight", "--from", ID])
                    .output()
                    .unwrap();
                assert!(
                    cli.status.success(),
                    "{}",
                    String::from_utf8_lossy(&cli.stderr)
                );
                let wire: serde_json::Value = serde_json::from_slice(&cli.stdout).unwrap();
                assert_eq!(wire["receipt"], RECEIPT);
                let read_cli = |args: &[&str]| {
                    let out = Command::new(env!("CARGO_BIN_EXE_lift"))
                        .args(args)
                        .output()
                        .unwrap();
                    assert!(
                        out.status.success(),
                        "{}",
                        String::from_utf8_lossy(&out.stderr)
                    );
                    serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
                };
                let status = read_cli(&["status", ID, "--follow"]);
                assert_eq!(status["delivery"]["receipt"], RECEIPT);
                assert_eq!(status["shipment"]["status"], "finished");
                let preview = read_cli(&["testflight", "--from", ID, "--dry-run"]);
                assert_eq!(preview["steps"][0][0], "Receipt");
                let events = read_cli(&["logs", ID]);
                let last = events.as_array().unwrap().last().unwrap();
                let seq = last["seq"].as_i64().unwrap();
                let stage = last["stage"].as_str().unwrap();
                let filtered = read_cli(&[
                    "logs",
                    ID,
                    "--after",
                    &(seq - 1).to_string(),
                    "--step",
                    stage,
                ]);
                assert_eq!(filtered.as_array().unwrap(), &vec![last.clone()]);
                let d = delivery::status(id).unwrap().unwrap();
                assert_eq!(d.status, "uploaded");
                assert_eq!(d.receipt.as_deref(), Some(RECEIPT));
                assert_eq!(delivery::ship(id).unwrap().receipt, d.receipt);
                assert_eq!(
                    fs::read_to_string(home.join("calls"))
                        .unwrap()
                        .lines()
                        .count(),
                    1
                );
                assert_eq!(
                    store::runs(&store::db_path().unwrap(), None).unwrap().len(),
                    1
                );
                // Simulate interruption between fsync of the receipt and its SQL transaction.
                let db = Connection::open(store::db_path().unwrap()).unwrap();
                db.execute("DELETE FROM uploads", []).unwrap();
                db.execute("UPDATE deliveries SET receipt=NULL,status='uploading'", [])
                    .unwrap();
                assert_eq!(delivery::ship(id).unwrap().receipt, d.receipt);
                assert_eq!(
                    fs::read_to_string(home.join("calls"))
                        .unwrap()
                        .lines()
                        .count(),
                    1
                );
            }
            "uncertain" => {
                fs::write(home.join("interrupt"), "").unwrap();
                assert!(delivery::ship(id).is_err());
                assert_eq!(delivery::status(id).unwrap().unwrap().status, "unknown");
                fs::remove_file(home.join("interrupt")).unwrap();
                assert!(delivery::ship(id).is_err());
                assert!(delivery::delivered_identity(id).is_err());
                assert_eq!(
                    fs::read_to_string(home.join("calls"))
                        .unwrap()
                        .lines()
                        .count(),
                    1
                );
            }
            "missing-extension" => {
                fs::write(home.join("omit-widget"), "").unwrap();
                assert!(delivery::ship(id).is_err());
                assert!(!home.join("calls").exists());
                fs::remove_file(home.join("omit-widget")).unwrap();
                assert!(delivery::ship(id).is_ok());
            }
            "concurrent" => {
                let hold = home.join("hold-upload");
                fs::write(&hold, "").unwrap();
                let first = std::thread::spawn(move || delivery::ship(id));
                let started = std::time::Instant::now();
                while !home.join("calls").exists() {
                    assert!(started.elapsed() < std::time::Duration::from_secs(15));
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                assert_eq!(delivery::status(id).unwrap().unwrap().status, "uploading");
                assert!(
                    delivery::ship(id)
                        .unwrap_err()
                        .to_string()
                        .contains("in progress")
                );
                fs::remove_file(&hold).unwrap();
                assert_eq!(first.join().unwrap().unwrap().status, "uploaded");
                assert_eq!(
                    fs::read_to_string(home.join("calls"))
                        .unwrap()
                        .lines()
                        .count(),
                    1
                );
            }
            "stale-branch" => {
                let checkout = home.join("checkout");
                let remote = home.join("remote.git");
                fs::create_dir(&checkout).unwrap();
                let git = |args: &[&str]| {
                    let out = Command::new("/usr/bin/git")
                        .current_dir(&checkout)
                        .args([
                            "-c",
                            "user.name=Fixture",
                            "-c",
                            "user.email=fixture@localhost",
                        ])
                        .args(args)
                        .output()
                        .unwrap();
                    assert!(
                        out.status.success(),
                        "{}",
                        String::from_utf8_lossy(&out.stderr)
                    );
                    String::from_utf8(out.stdout).unwrap().trim().to_string()
                };
                git(&["init", "-b", "main"]);
                git(&["commit", "--allow-empty", "-m", "published"]);
                let published = git(&["rev-parse", "HEAD"]);
                git(&["clone", "--bare", ".", remote.to_str().unwrap()]);
                git(&["remote", "add", "origin", remote.to_str().unwrap()]);
                git(&["commit", "--allow-empty", "-m", "only on this Mac"]);
                let local = git(&["rev-parse", "HEAD"]);
                fs::write(
                    folder.join("lift.toml"),
                    format!("{MANIFEST}\nbranches=[\"main\"]\n"),
                )
                .unwrap();
                let db = Connection::open(store::db_path().unwrap()).unwrap();
                db.execute(
                    "UPDATE checks SET checkout=?1,git_commit=?2",
                    params![checkout.to_str(), local],
                )
                .unwrap();
                assert!(
                    delivery::ship(id)
                        .unwrap_err()
                        .to_string()
                        .contains("release branch")
                );
                assert!(!home.join("calls").exists());
                db.execute("UPDATE checks SET git_commit=?1", [&published])
                    .unwrap();
                let tag = |apply: bool| {
                    let mut cmd = Command::new(env!("CARGO_BIN_EXE_lift"));
                    cmd.args(["tag", "--from", &id.to_string(), "--json"]);
                    if apply {
                        cmd.arg("--apply");
                    }
                    cmd.output().unwrap()
                };
                assert!(!tag(true).status.success());
                assert_eq!(delivery::ship(id).unwrap().status, "uploaded");
                assert!(tag(false).status.success());
                assert!(git(&["tag", "--list"]).is_empty());
                let output = tag(true);
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
                let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
                assert_eq!(report["receipt"], RECEIPT);
                assert_eq!(git(&["rev-parse", "refs/tags/ios/1.0^{commit}"]), published);
            }
            "validation-retry" | "validation-tamper" => {
                let flag = home.join("refuse-validation");
                fs::write(&flag, "").unwrap();
                assert!(delivery::ship(id).is_err());
                let failed = delivery::status(id).unwrap().unwrap();
                let sha = failed.sha256.unwrap();
                assert!(!home.join("calls").exists());
                fs::remove_file(flag).unwrap();
                if case == "validation-tamper" {
                    fs::write(failed.ipa.unwrap(), b"changed").unwrap();
                    assert!(
                        delivery::ship(id)
                            .unwrap_err()
                            .to_string()
                            .contains("differs from")
                    );
                    assert!(!home.join("calls").exists());
                    assert_eq!(
                        fs::read_to_string(home.join("validations"))
                            .unwrap()
                            .lines()
                            .count(),
                        1
                    );
                } else {
                    let shipped = delivery::ship(id).unwrap();
                    assert_eq!(shipped.sha256.unwrap(), sha);
                    assert_eq!(
                        fs::read_to_string(home.join("validations"))
                            .unwrap()
                            .lines()
                            .count(),
                        2
                    );
                }
                assert_eq!(
                    fs::read_to_string(home.join("exports"))
                        .unwrap()
                        .lines()
                        .count(),
                    1
                );
            }
            "tampered" => {
                fs::write(folder.join("Release.xcarchive/added"), "changed").unwrap();
                assert!(delivery::ship(id).is_err());
                assert!(!home.join("calls").exists());
            }
            _ => unreachable!(),
        }
        return;
    }
    for case in [
        "success",
        "uncertain",
        "missing-extension",
        "tampered",
        "concurrent",
        "stale-branch",
        "validation-retry",
        "validation-tamper",
    ] {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let bin = home.join("bin");
        fs::create_dir(&bin).unwrap();
        fake_tools(&bin);
        let key = home.join("AuthKey_FAKE.p8");
        fs::write(&key, "fixture").unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "delivery_cases", "--nocapture"])
            .env_clear()
            .env("HOME", home)
            .env("TMPDIR", home)
            .env("LIFT_HOME", home.join("Lift"))
            .env("LIFT_DELIVERY_FIXTURE", case)
            .env(
                "PATH",
                std::env::join_paths([bin.as_path(), Path::new("/usr/bin"), Path::new("/bin")])
                    .unwrap(),
            )
            .env("DEMO_KEY", "FAKE")
            .env("DEMO_ISSUER", Uuid::nil().to_string())
            .env("DEMO_KEY_DIR", home)
            .status()
            .unwrap();
        assert!(status.success(), "failed {case}");
    }
}
