use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use tempfile::TempDir;

const ID: &str = "45ab5ad6-8a04-4ac6-b1cc-5cc6094dd98a";
const HASH: &str = "0123456789012345678901234567890123456789";
const TIME: &str = "2026-12-19 19:59:36";

struct Library(TempDir);
impl Library {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("lift.toml"),format!("schema=1\nid='{ID}'\nname='Demo'\n[apple]\nteam='EXAMPLE'\nbundle='com.example.demo'")).unwrap();
        Self(tmp)
    }
    fn path(&self) -> &Path {
        self.0.path()
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_lift"));
        c.current_dir(self.path())
            .env("LIFT_HOME", self.path().join("store"))
            .args(args);
        c
    }
    fn ok(&self, args: &[&str]) -> Value {
        parse(self.command(args).output().unwrap())
    }
    fn file(&self, name: &str, contents: &str) {
        fs::write(self.path().join(name), contents).unwrap();
    }
    fn echo(&self, id: &str) {
        self.file(
            "echo.tsv",
            &format!(
                "# build\tversion\tcommit\tuploaded\tdelivery\n42\t1.0\t{HASH}\t{TIME}\t{id}\n"
            ),
        );
    }
}

fn parse(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn preview_is_read_only_and_the_two_formats_enrich_one_receipt() {
    let l = Library::new();
    l.echo("unknown");
    assert_eq!(l.ok(&["import", "history", "echo.tsv"])["added"], 1);
    assert_eq!(l.ok(&["runs"]), serde_json::json!([]));
    assert!(!l.path().join("store").exists());
    l.ok(&["import", "history", "echo.tsv", "--apply"]);
    l.file("other.tsv",&format!("# uploaded\tversion\tbuild\tcommit\tipa\tdelivery\n{TIME}\t1.0\t42\t{HASH}\tApp.ipa\t{ID}\n"));
    assert_eq!(
        l.ok(&["import", "history", "other.tsv", "--apply"])["enriched"],
        1
    );
    assert_eq!(
        l.ok(&["import", "history", "other.tsv", "--apply"])["unchanged"],
        1
    );
    let runs = l.ok(&["runs"]);
    assert_eq!(runs.as_array().unwrap().len(), 1);
    assert_eq!(runs[0]["delivery"], ID);
    assert_eq!(runs[0]["kind"], "legacy_receipt");
    assert_eq!(runs[0]["sources"].as_array().unwrap().len(), 2);
    assert_eq!(runs[0]["ipa_present"], false);
    l.file("App.ipa", "fixture");
    assert_eq!(l.ok(&["runs"])[0]["ipa_present"], true);
}

#[test]
fn conflicting_receipt_rolls_back_the_entire_file() {
    let l = Library::new();
    l.echo(ID);
    l.ok(&["import", "history", "echo.tsv", "--apply"]);
    let file = format!(
        "# build\tversion\tcommit\tuploaded\tdelivery\n43\t1.0\t{HASH}\t{TIME}\tunknown\n44\t1.0\t{HASH}\t{TIME}\t{ID}\n"
    );
    l.file("bad.tsv", &file);
    let failed = l
        .command(&["import", "history", "bad.tsv", "--apply"])
        .output()
        .unwrap();
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("already belongs to"));
    assert_eq!(l.ok(&["runs"]).as_array().unwrap().len(), 1);
}

#[test]
fn concurrent_imports_store_the_upload_once() {
    use std::process::Stdio;
    let l = Library::new();
    l.echo(ID);
    let spawn = || {
        l.command(&["import", "history", "echo.tsv", "--apply"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let a = spawn();
    let b = spawn();
    let a = parse(a.wait_with_output().unwrap());
    let b = parse(b.wait_with_output().unwrap());
    assert_eq!(
        a["added"].as_i64().unwrap() + b["added"].as_i64().unwrap(),
        1
    );
    assert_eq!(l.ok(&["runs"]).as_array().unwrap().len(), 1);
}

#[test]
fn reads_v1_without_a_write_and_upgrades_it_on_the_next_import() {
    let l = Library::new();
    l.echo(ID);
    l.ok(&["import", "history", "echo.tsv", "--apply"]);
    let path = l.path().join("store/history.sqlite3");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("DROP TABLE roots; DROP TABLE checkouts; DROP TABLE aliases; DROP TABLE check_events; DROP TABLE checks; PRAGMA user_version=1;")
        .unwrap();
    let run = l.ok(&["runs"])[0].clone();
    let version = || {
        db.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
            .unwrap()
    };
    assert_eq!(version(), 1);
    assert_eq!(
        l.ok(&["import", "history", "echo.tsv", "--apply"])["unchanged"],
        1
    );
    assert_eq!(version(), 3);
    assert_eq!(l.ok(&["runs"])[0], run);
}
