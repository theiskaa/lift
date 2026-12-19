//! Apply localized TestFlight notes and add a processed build to selected groups.
use super::{Api, Client, RemoteBuild, id, lookup, promotion::pages};
use crate::{checks, delivery, project::Project, store};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::json;
use std::{collections::BTreeSet, fs::File};
use uuid::Uuid;

#[derive(Debug, Serialize)]
pub struct BetaReport {
    pub run: Uuid,
    pub build_id: String,
    pub locale: String,
    pub notes_action: &'static str,
    pub what_to_test: Option<String>,
    pub add_groups: Vec<String>,
    pub existing_groups: Vec<String>,
    pub applied: bool,
}

/// An empty groups argument uses the groups from the checked manifest. A supplied
/// note replaces that locale's configured note; other languages are untouched.
pub fn configure(
    run: Uuid,
    groups: &[String],
    locale: &str,
    notes: Option<&str>,
    apply: bool,
) -> Result<BetaReport> {
    let (bundle, version, number) = delivery::delivered_identity(run)?;
    let check = checks::status(run)?;
    let folder = check
        .archive
        .as_deref()
        .and_then(|a| a.parent())
        .context("checked run directory unavailable")?;
    let config = Project::load(&folder.join("lift.toml"))?.testflight;
    let groups = if groups.is_empty() {
        &config.groups
    } else {
        groups
    };
    let notes = notes.or_else(|| config.what_to_test.get(locale).map(String::as_str));
    ensure!(
        !groups.is_empty() || notes.is_some(),
        "supply a tester group or What to Test notes, or configure [testflight] in lift.toml"
    );
    ensure!(
        !locale.is_empty()
            && locale
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-'),
        "invalid notes locale"
    );
    if let Some(notes) = notes {
        ensure!(
            !notes.trim().is_empty() && notes.chars().count() <= 4000,
            "What to Test must be between 1 and 4,000 characters"
        );
    }
    let _lease = if apply {
        let f = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(folder.join("beta.lock"))?;
        f.try_lock()
            .context("another TestFlight configuration operation is active for this run")?;
        Some(f)
    } else {
        None
    };
    let api = Client::connect()?;
    let build = lookup(&api, &bundle, &version, &number)?
        .context("Apple has not listed the delivered build yet")?;
    let report = configure_build(&api, run, &build, groups, locale, notes, apply)?;
    if apply {
        let db = store::writer(&store::db_path()?)?;
        db.execute(
            "INSERT INTO check_events(run,stage,message) VALUES(?1,'beta',?2)",
            rusqlite::params![
                run.to_string(),
                format!(
                    "Applied TestFlight settings for {locale} and added {} tester groups",
                    report.add_groups.len()
                )
            ],
        )?;
    }
    Ok(report)
}

fn configure_build(
    api: &impl Api,
    run: Uuid,
    build: &RemoteBuild,
    groups: &[String],
    locale: &str,
    notes: Option<&str>,
    apply: bool,
) -> Result<BetaReport> {
    ensure!(
        build.processing_state == "VALID",
        "Apple build processing state is {}",
        build.processing_state
    );
    let requested: BTreeSet<_> = groups.iter().map(String::as_str).collect();
    let mut existing = vec![];
    let mut add = vec![];
    let mut ids = vec![];
    if !requested.is_empty() {
        let app_groups = pages(
            api,
            format!("/v1/apps/{}/betaGroups?limit=200", build.app_id),
        )?;
        for name in requested {
            let mut matches = app_groups
                .iter()
                .filter(|g| g["attributes"]["name"].as_str() == Some(name));
            let group = matches
                .next()
                .with_context(|| format!("this app has no tester group named {name}"))?;
            ensure!(
                matches.next().is_none(),
                "multiple tester groups are named {name}"
            );
            ensure!(
                build.audience.as_deref() != Some("INTERNAL_ONLY")
                    || group["attributes"]["isInternalGroup"] == true,
                "an internal-only build cannot be distributed to {name}"
            );
            let group_id = id(group, "betaGroups")?;
            let mut member = group["attributes"]["hasAccessToAllBuilds"] == true;
            if !member {
                let members = pages(
                    api,
                    format!("/v1/betaGroups/{group_id}/relationships/builds?limit=200"),
                )?;
                for b in members {
                    member |= id(&b, "builds")? == build.id;
                }
            }
            if member {
                existing.push(name.to_owned())
            } else {
                add.push(name.to_owned());
                ids.push(json!({"type":"betaGroups","id":group_id}));
            }
        }
    }

    let mut edit_id = None;
    let mut action = "unchanged";
    if let Some(text) = notes {
        let locales = pages(
            api,
            format!("/v1/builds/{}/betaBuildLocalizations?limit=200", build.id),
        )?;
        let mut matching = locales
            .iter()
            .filter(|l| l["attributes"]["locale"].as_str() == Some(locale));
        match matching.next() {
            None => action = "create",
            Some(l) => {
                let local_id = id(l, "betaBuildLocalizations")?;
                ensure!(
                    matching.next().is_none(),
                    "Apple returned more than one {locale} localization"
                );
                if l["attributes"]["whatsNew"].as_str() != Some(text) {
                    action = "update";
                    edit_id = Some(local_id);
                }
            }
        }
        if apply && action != "unchanged" {
            match edit_id {
                Some(id) => {
                    api.request(
                        "PATCH",
                        &format!("/v1/betaBuildLocalizations/{id}"),
                        Some(&json!({"data":{
                            "type":"betaBuildLocalizations","id":id,"attributes":{"whatsNew":text}
                        }})),
                    )?;
                }
                None => {
                    api.request("POST","/v1/betaBuildLocalizations",Some(&json!({"data":{
                    "type":"betaBuildLocalizations","attributes":{"locale":locale,"whatsNew":text},
                    "relationships":{"build":{"data":{"type":"builds","id":build.id}}}
                }})))?;
                }
            }
        }
    }
    if apply && !ids.is_empty() {
        api.request(
            "POST",
            &format!("/v1/builds/{}/relationships/betaGroups", build.id),
            Some(&json!({"data":ids})),
        )?;
    }
    Ok(BetaReport {
        run,
        build_id: build.id.clone(),
        locale: locale.into(),
        notes_action: action,
        what_to_test: notes.map(str::to_owned),
        add_groups: add,
        existing_groups: existing,
        applied: apply,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Fake {
        notes: RefCell<Option<String>>,
        group: RefCell<bool>,
        writes: RefCell<Vec<String>>,
    }
    impl Api for Fake {
        fn request(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
            match (method, path) {
                ("GET", "/v1/apps/app/betaGroups?limit=200") => Ok(
                    json!({"data":[{"type":"betaGroups","id":"group","attributes":{"name":"Team","isInternalGroup":true}}]}),
                ),
                ("GET", "/v1/betaGroups/group/relationships/builds?limit=200") => Ok(
                    json!({"data":if *self.group.borrow(){vec![json!({"type":"builds","id":"build"})]}else{vec![]}}),
                ),
                ("GET", "/v1/builds/build/betaBuildLocalizations?limit=200") => Ok(
                    json!({"data":self.notes.borrow().iter().map(|n|json!({"type":"betaBuildLocalizations","id":"en","attributes":{"locale":"en-US","whatsNew":n}})).collect::<Vec<_>>()}),
                ),
                ("POST", "/v1/betaBuildLocalizations")
                | ("PATCH", "/v1/betaBuildLocalizations/en") => {
                    self.writes.borrow_mut().push(method.into());
                    *self.notes.borrow_mut() = Some(
                        body.unwrap()["data"]["attributes"]["whatsNew"]
                            .as_str()
                            .unwrap()
                            .into(),
                    );
                    Ok(json!({}))
                }
                ("POST", "/v1/builds/build/relationships/betaGroups") => {
                    assert_eq!(
                        body.unwrap()["data"],
                        json!([{"type":"betaGroups","id":"group"}])
                    );
                    self.writes.borrow_mut().push("groups".into());
                    *self.group.borrow_mut() = true;
                    Ok(Value::Null)
                }
                _ => anyhow::bail!("unexpected request {method} {path}"),
            }
        }
    }
    #[test]
    fn previews_then_applies_only_missing_memberships_and_changed_notes() {
        let api = Fake::default();
        let run = Uuid::new_v4();
        let groups = vec!["Team".into(), "Team".into()];
        let b = RemoteBuild {
            app_id: "app".into(),
            id: "build".into(),
            processing_state: "VALID".into(),
            upload_id: None,
            internal_build_state: None,
            external_build_state: None,
            audience: None,
        };
        let call = |text, apply| {
            configure_build(&api, run, &b, &groups, "en-US", Some(text), apply).unwrap()
        };
        assert_eq!(call("Test recording", false).add_groups, ["Team"]);
        assert!(api.writes.borrow().is_empty());
        assert_eq!(call("Test recording", true).notes_action, "create");
        assert_eq!(call("Test recording", true).notes_action, "unchanged");
        assert_eq!(call("Test editing", true).existing_groups, ["Team"]);
        assert_eq!(*api.writes.borrow(), ["POST", "groups", "PATCH"]);
        assert!(
            configure_build(&api, run, &b, &["Wrong".into()], "en-US", Some("new"), true).is_err()
        );
        assert_eq!(*api.notes.borrow(), Some("Test editing".into()));
    }
}
