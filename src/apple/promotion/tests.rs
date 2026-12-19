use super::*;
use std::cell::RefCell;
use tempfile::TempDir;

#[derive(Default)]
struct Remote {
    selected: Option<String>,
    release: String,
    review: bool,
    items: Vec<String>,
    submitted: bool,
    lost_at: Option<&'static str>,
    writes: Vec<&'static str>,
}
struct Fake(RefCell<Remote>);
impl Api for Fake {
    fn request(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        let mut state = self.0.borrow_mut();
        let version = json!({"type":"appStoreVersions","id":"version1","attributes":{"versionString":"1.2","platform":"IOS","releaseType":state.release},
                "relationships":{"build":{"data":state.selected.as_ref().map(|id|resource("builds",id))}}});
        let review_state = if state.submitted {
            "WAITING_FOR_REVIEW"
        } else {
            "READY_FOR_REVIEW"
        };
        let review = json!({"type":"reviewSubmissions","id":"review1","attributes":{"state":review_state},"relationships":{
                "appStoreVersionForReview":{"data":state.items.first().map(|id|resource("appStoreVersions",id))}}});
        if method == "GET" {
            if path.starts_with("/v1/apps/55/appStoreVersions?") {
                return Ok(json!({"data":[version]}));
            }
            if path == "/v1/appStoreVersions/version1?include=build" {
                return Ok(json!({"data":version}));
            }
            if path.starts_with("/v1/apps/55/reviewSubmissions?") {
                return Ok(json!({"data":if state.review {vec![review]} else {vec![]}}));
            }
            if path == "/v1/reviewSubmissions/review1/items?include=appStoreVersion" {
                return Ok(
                    json!({"data":state.items.iter().map(|item|json!({"type":"reviewSubmissionItems","relationships":{"appStoreVersion":{"data":resource("appStoreVersions",item)}}})).collect::<Vec<_>>()}),
                );
            }
            assert_eq!(path, "/v1/reviewSubmissions/review1");
            return Ok(json!({"data":review}));
        }
        let body = &body.unwrap()["data"];
        let (step, reply) = match (method, path) {
            ("PATCH", "/v1/appStoreVersions/version1") => {
                state.release = body["attributes"]["releaseType"].as_str().unwrap().into();
                state.selected = Some(
                    body["relationships"]["build"]["data"]["id"]
                        .as_str()
                        .unwrap()
                        .into(),
                );
                ("select", json!({"data":version}))
            }
            ("POST", "/v1/reviewSubmissions") => {
                assert!(!state.review);
                state.review = true;
                ("create", json!({"data":review}))
            }
            ("POST", "/v1/reviewSubmissionItems") => {
                assert!(state.items.is_empty());
                state.items.push("version1".into());
                (
                    "add",
                    json!({"data":resource("reviewSubmissionItems","item1")}),
                )
            }
            ("PATCH", "/v1/reviewSubmissions/review1") => {
                assert!(!state.submitted);
                assert_eq!(body["attributes"]["submitted"], true);
                state.submitted = true;
                (
                    "submit",
                    json!({"data":{"type":"reviewSubmissions","id":"review1","attributes":{"state":"WAITING_FOR_REVIEW"}}}),
                )
            }
            _ => panic!("unexpected {method} {path}"),
        };
        state.writes.push(step);
        if state.lost_at == Some(step) {
            state.lost_at = None;
            bail!("lost response");
        }
        Ok(reply)
    }
}

fn remote() -> RemoteBuild {
    RemoteBuild {
        app_id: "55".into(),
        id: "build3".into(),
        processing_state: "VALID".into(),
        upload_id: None,
        internal_build_state: None,
        external_build_state: None,
        audience: Some("APP_STORE_ELIGIBLE".into()),
    }
}
fn input(run: Uuid, apply: bool) -> Request<'static> {
    Request {
        run,
        version: "1.2",
        release: "manual",
        apple_release: "MANUAL",
        apply,
    }
}
#[test]
fn preview_is_read_only_and_submission_is_durable() {
    let d = TempDir::new().unwrap();
    let path = d.path().join("history");
    let api = Fake(RefCell::default());
    let run = Uuid::new_v4();
    assert_eq!(
        execute(&api, &path, &remote(), &input(run, false))
            .unwrap()
            .state,
        "preview"
    );
    assert!(!path.exists());
    for _ in 0..2 {
        assert_eq!(
            execute(&api, &path, &remote(), &input(run, true))
                .unwrap()
                .state,
            "submitted"
        );
    }
    assert_eq!(api.0.borrow().writes, ["select", "create", "add", "submit"]);
}
#[test]
fn reconcile_lost_item_and_submit_acknowledgements_without_repeating_them() {
    for lost in ["select", "add", "submit"] {
        let d = TempDir::new().unwrap();
        let path = d.path().join("history");
        let run = Uuid::new_v4();
        let api = Fake(RefCell::new(Remote {
            lost_at: Some(lost),
            ..Remote::default()
        }));
        assert!(execute(&api, &path, &remote(), &input(run, true)).is_err());
        assert_eq!(
            execute(&api, &path, &remote(), &input(run, true))
                .unwrap()
                .state,
            "submitted"
        );
        assert_eq!(api.0.borrow().writes, ["select", "create", "add", "submit"]);
    }
}
#[test]
fn lost_draft_creation_waits_for_explicit_remote_resolution() {
    let d = TempDir::new().unwrap();
    let path = d.path().join("history");
    let run = Uuid::new_v4();
    let api = Fake(RefCell::new(Remote {
        lost_at: Some("create"),
        ..Remote::default()
    }));
    assert!(execute(&api, &path, &remote(), &input(run, true)).is_err());
    assert!(
        execute(&api, &path, &remote(), &input(run, true))
            .unwrap_err()
            .to_string()
            .contains("may have created")
    );
    assert_eq!(api.0.borrow().writes, ["select", "create"]);
    api.0.borrow_mut().items.push("version1".into());
    assert_eq!(
        execute(&api, &path, &remote(), &input(run, true))
            .unwrap()
            .state,
        "submitted"
    );
}
#[test]
fn existing_build_selection_and_shared_drafts_are_untouched() {
    for state in [
        Remote {
            selected: Some("other".into()),
            ..Remote::default()
        },
        Remote {
            review: true,
            items: vec!["version1".into(), "somethingelse".into()],
            ..Remote::default()
        },
    ] {
        let d = TempDir::new().unwrap();
        let path = d.path().join("history");
        let run = Uuid::new_v4();
        let api = Fake(RefCell::new(state));
        assert!(execute(&api, &path, &remote(), &input(run, true)).is_err());
        assert!(api.0.borrow().writes.is_empty());
    }
}
