use super::*;
use std::os::unix::fs::PermissionsExt;
use tempfile::TempDir;

fn repo() -> (TempDir, PostRelease) {
    let dir = TempDir::new().unwrap();
    let checkout = dir.path();
    git(checkout, &["init", "--quiet"]).unwrap();
    fs::write(checkout.join("CHANGELOG.md"),"## Mac [1.2]\nMac text\n## iPhone and iPad [1.2] - 2026-12-19\n\nShipped notes.\n\n[1.2]: https://example.test\n## Other\nWrong notes\n").unwrap();
    git(checkout, &["add", "CHANGELOG.md"]).unwrap();
    git(
        checkout,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=test@example.test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "one",
        ],
    )
    .unwrap();
    let commit = git(checkout, &["rev-parse", "HEAD"])
        .unwrap()
        .trim()
        .to_string();
    fs::write(
        checkout.join("CHANGELOG.md"),
        "## iPhone and iPad [1.2]\nDifferent working tree\n",
    )
    .unwrap();
    let notes = changelog(checkout, &commit, "1.2").unwrap();
    assert_eq!(notes, "Shipped notes.");
    let report = PostRelease {
        run: Uuid::new_v4(),
        receipt: Uuid::new_v4().to_string(),
        version: "1.2".into(),
        build: 11,
        commit,
        tag: "ios/1.2".into(),
        notes,
        github_repo: None,
        draft_url: None,
        state: "preview",
    };
    (dir, report)
}

fn fake(root: &Path) -> std::path::PathBuf {
    let gh = root.join("gh-fixture");
    fs::write(&gh,r#"#!/usr/bin/env python3
import json,sys,pathlib
args=sys.argv[1:]
draft=pathlib.Path('draft.json')
if args[0]=='api':
    assert args[1:3]==['--hostname','github.com']
    if '/git/ref/' in args[-1]:
        print(json.dumps({'object':{'type':'commit','sha':pathlib.Path('remote-head').read_text()}}))
    else:
        assert '--slurp' in args and '--paginate' in args and '/releases?' in args[-1]
        print(json.dumps([[json.loads(draft.read_text())] if draft.exists() else []]))
else:
    assert args[:3]==['release','create','ios/1.2']
    assert '--draft' in args and '--verify-tag' in args and '--latest=false' in args
    assert args[args.index('--repo')+1]=='github.com/test/repo'
    assert args[args.index('--target')+1]==pathlib.Path('remote-head').read_text()
    assert not draft.exists()
    draft.write_text(json.dumps({'tag_name':args[2],'body':sys.stdin.read(),'draft':True,'html_url':'https://example.test/draft'}))
    if pathlib.Path('lost').exists(): sys.exit(1)
"#).unwrap();
    fs::set_permissions(&gh, fs::Permissions::from_mode(0o700)).unwrap();
    gh
}
#[test]
fn local_tag_uses_recorded_commit_without_touching_working_tree_or_network() {
    let (dir, mut plan) = repo();
    let root = dir.path();
    let db = root.join("state");
    let gh = OsStr::new("unused");
    git(
        root,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=test@example.test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "--quiet",
            "-m",
            "newer head",
        ],
    )
    .unwrap();
    execute(root, &db, gh, &mut plan, false).unwrap();
    assert!(local_selection(root, &plan.tag).unwrap().is_none() && !db.exists());
    for _ in 0..2 {
        execute(root, &db, gh, &mut plan, true).unwrap();
    }
    assert_eq!(
        local_selection(root, &plan.tag).unwrap().unwrap(),
        plan.commit
    );
    let record = store::reader(&db)
        .unwrap()
        .query_row("SELECT receipt FROM postrelease_tags", [], |r| {
            r.get::<_, String>(0)
        })
        .unwrap();
    assert_eq!(record, plan.receipt);
    git(root, &["tag", "-f", &plan.tag, "HEAD"]).unwrap();
    assert!(execute(root, &db, gh, &mut plan, true).is_err());
}

#[test]
fn draft_after_lost_reply_reconciles_a_matching_remote_without_recreation() {
    let (dir, mut plan) = repo();
    let root = dir.path();
    let db = root.join("state");
    let gh = fake(root);
    plan.github_repo = Some("test/repo".into());
    fs::write(root.join("remote-head"), "0".repeat(40)).unwrap();
    assert!(execute(root, &db, gh.as_os_str(), &mut plan, true).is_err());
    assert!(local_selection(root, &plan.tag).unwrap().is_none());
    fs::write(root.join("remote-head"), &plan.commit).unwrap();
    fs::write(root.join("lost"), "").unwrap();
    assert!(
        execute(root, &db, gh.as_os_str(), &mut plan, true)
            .unwrap_err()
            .to_string()
            .contains("acknowledgement")
    );
    execute(root, &db, gh.as_os_str(), &mut plan, true).unwrap();
    assert_eq!(plan.state, "drafted");
    let draft = json!({"tag_name":plan.tag,"body":"other notes","draft":true,"html_url":"https://example.test/draft"});
    fs::write(root.join("draft.json"), draft.to_string()).unwrap();
    assert!(execute(root, &db, gh.as_os_str(), &mut plan, true).is_err());
}
use serde_json::json;
