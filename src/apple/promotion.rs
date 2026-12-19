use super::{
    Api, Client, RemoteBuild, id, lookup, parameter, related, single,
    transport::{ORIGIN, Rejected},
};
use crate::store;
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::{Value, json};
use std::{fs::OpenOptions, os::unix::fs::OpenOptionsExt, path::Path};
use uuid::Uuid;

#[derive(Debug, Serialize)]
pub struct Promotion {
    pub run: Uuid,
    pub app_id: String,
    pub build_id: String,
    pub version: String,
    pub version_id: String,
    pub metadata: String,
    pub release_policy: String,
    pub state: String,
    pub review_submission: Option<String>,
}

struct Request<'a> {
    run: Uuid,
    version: &'a str,
    release: &'a str,
    apple_release: &'a str,
    apply: bool,
}

pub fn promote(
    run: Uuid,
    version: &str,
    metadata: &str,
    release: &str,
    submit: bool,
) -> Result<Promotion> {
    ensure!(
        metadata == "existing",
        "metadata must be 'existing': prepare and review this version's metadata in App Store Connect first"
    );
    let apple_release = match release {
        "manual" => "MANUAL",
        "automatic" => "AFTER_APPROVAL",
        _ => bail!("release policy must be manual or automatic"),
    };
    let (bundle, delivered_version, number) = crate::delivery::delivered_identity(run)?;
    ensure!(
        version == delivered_version,
        "version differs from the delivered build ({delivered_version})"
    );
    let api = Client::connect()?;
    let build = lookup(&api, &bundle, version, &number)?
        .context("Apple has not listed the delivered build yet")?;
    execute(
        &api,
        &store::db_path()?,
        &build,
        &Request {
            run,
            version,
            release,
            apple_release,
            apply: submit,
        },
    )
}

fn resource(kind: &str, id: &str) -> Value {
    json!({"type":kind,"id":id})
}

pub(super) fn pages(api: &impl Api, first: String) -> Result<Vec<Value>> {
    let mut path = Some(first);
    let mut seen = std::collections::HashSet::new();
    let mut values = vec![];
    while let Some(current) = path {
        ensure!(
            seen.insert(current.clone()),
            "Apple returned a pagination loop"
        );
        let doc = api.request("GET", &current, None)?;
        values.extend(
            doc["data"]
                .as_array()
                .context("expected Apple collection")?
                .iter()
                .cloned(),
        );
        path = match doc["links"]["next"].as_str() {
            Some(url) => Some(
                url.strip_prefix(ORIGIN)
                    .filter(|s| s.starts_with("/v1/"))
                    .context("unexpected Apple pagination host")?
                    .into(),
            ),
            None => None,
        };
    }
    Ok(values)
}

fn linked_review(api: &impl Api, app: &str, version_id: &str) -> Result<Option<String>> {
    let reviews = pages(
        api,
        format!(
            "/v1/apps/{app}/reviewSubmissions?filter[state]=READY_FOR_REVIEW,WAITING_FOR_REVIEW,IN_REVIEW&include=appStoreVersionForReview"
        ),
    )?;
    let mut found = reviews
        .iter()
        .filter(|r| related(r, "appStoreVersionForReview") == Some(version_id));
    let selected = found
        .next()
        .map(|r| id(r, "reviewSubmissions"))
        .transpose()?;
    ensure!(
        found.next().is_none(),
        "multiple Apple reviews claim the chosen version"
    );
    Ok(selected)
}

const JOURNAL: &str =
    "CREATE TABLE IF NOT EXISTS apple_promotions(
        run TEXT PRIMARY KEY, version_id TEXT NOT NULL, build_id TEXT NOT NULL, policy TEXT NOT NULL,
        stage TEXT NOT NULL, submission TEXT)";

struct Journal<'db> {
    db: &'db Connection,
    run: String,
    stage: String,
    submission: Option<String>,
}
impl Journal<'_> {
    fn save(&mut self, stage: &str, submission: Option<String>) -> Result<()> {
        self.db.execute(
            "UPDATE apple_promotions SET stage=?2,submission=?3 WHERE run=?1",
            params![self.run, stage, submission],
        )?;
        self.stage = stage.into();
        self.submission = submission;
        Ok(())
    }

    fn write(
        &mut self,
        api: &impl Api,
        stage: &str,
        method: &str,
        path: &str,
        body: Value,
    ) -> Result<Value> {
        let prior = self.stage.clone();
        self.save(stage, self.submission.clone())?;
        match api.request(method, path, Some(&body)) {
            Err(e) if e.is::<Rejected>() => {
                self.save(&prior, self.submission.clone())?;
                Err(e)
            }
            other => other,
        }
    }
}

fn version_record(api: &impl Api, version_id: &str) -> Result<Value> {
    let doc = api.request(
        "GET",
        &format!("/v1/appStoreVersions/{version_id}?include=build"),
        None,
    )?;
    let item = &doc["data"];
    ensure!(
        id(item, "appStoreVersions")? == version_id,
        "Apple returned the wrong version ID"
    );
    Ok(item.clone())
}

fn required_selection(record: &Value) -> Result<Option<&str>> {
    let data = &record["relationships"]["build"];
    let link = data
        .get("data")
        .context("Apple omitted the selected build relationship")?;
    if link.is_null() {
        return Ok(None);
    }
    ensure!(link["type"] == "builds", "unexpected selected build type");
    Ok(Some(
        link["id"].as_str().context("selected build has no ID")?,
    ))
}

fn check_selection(record: &Value, build: &RemoteBuild) -> Result<()> {
    if let Some(selected) = required_selection(record)? {
        ensure!(
            selected == build.id,
            "Apple version already selects a different build; review that selection in App Store Connect"
        );
    }
    Ok(())
}

fn review_items(api: &impl Api, review: &str, version_id: &str) -> Result<Vec<Value>> {
    let items = pages(
        api,
        format!("/v1/reviewSubmissions/{review}/items?include=appStoreVersion"),
    )?;
    ensure!(
        items.is_empty()
            || (items.len() == 1 && related(&items[0], "appStoreVersion") == Some(version_id)),
        "review must contain only the chosen App Store version"
    );
    Ok(items)
}

fn execute(
    api: &impl Api,
    path: &Path,
    build: &RemoteBuild,
    req: &Request<'_>,
) -> Result<Promotion> {
    ensure!(
        build.processing_state == "VALID",
        "build processing state is {}",
        build.processing_state
    );
    ensure!(
        build.audience.as_deref() != Some("INTERNAL_ONLY"),
        "Apple marks this build for internal testing only"
    );
    let doc = api.request("GET", &format!("/v1/apps/{}/appStoreVersions?filter[platform]=IOS&filter[versionString]={}&include=build&limit=2",build.app_id,parameter(req.version)),None)?;
    let version = single(&doc)?.context(
        "create the iOS version and complete its App Store metadata in App Store Connect first",
    )?;
    ensure!(
        version["attributes"]["versionString"] == req.version
            && version["attributes"]["platform"] == "IOS",
        "Apple version identity differs"
    );
    let version_id = id(version, "appStoreVersions")?;
    check_selection(version, build)?;

    let mut report = Promotion {
        run: req.run,
        app_id: build.app_id.clone(),
        build_id: build.id.clone(),
        version: req.version.into(),
        version_id: version_id.clone(),
        metadata: "existing".into(),
        release_policy: req.release.into(),
        state: "preview".into(),
        review_submission: None,
    };
    if !req.apply {
        report.review_submission = linked_review(api, &build.app_id, &version_id)?;
        if let Some(review) = &report.review_submission {
            review_items(api, review, &version_id)?;
        }
        return Ok(report);
    }

    let db = store::writer(path)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(
            path.parent()
                .context("missing history folder")?
                .join(format!("review-{version_id}.lock")),
        )?;
    lock.try_lock()
        .context("another Lift process is promoting this Apple version")?;
    db.execute_batch(JOURNAL)?;
    let run = req.run.to_string();
    db.execute("INSERT OR IGNORE INTO apple_promotions(run,version_id,build_id,policy,stage) VALUES(?1,?2,?3,?4,'ready')",params![run,version_id,build.id,req.release])?;
    let (stage,submission) = db.query_row("SELECT stage,submission FROM apple_promotions WHERE run=?1 AND version_id=?2 AND build_id=?3 AND policy=?4",params![run,version_id,build.id,req.release],|r| Ok((r.get(0)?,r.get(1)?))).optional()?.context("a promotion already exists with different settings for this run")?;
    let mut journal = Journal {
        db: &db,
        run,
        stage,
        submission,
    };
    let version = version_record(api, &version_id)?;
    check_selection(&version, build)?;
    let selected = required_selection(&version)? == Some(&build.id);
    let policy_matches = version["attributes"]["releaseType"] == req.apple_release;
    if journal.stage == "submitted" {
        ensure!(
            selected && policy_matches,
            "Apple build or release policy changed after submission"
        );
        report.review_submission = journal.submission;
        report.state = "submitted".into();
        return Ok(report);
    }

    if journal.submission.is_none() {
        let existing = linked_review(api, &build.app_id, &version_id)?;
        if let Some(existing) = existing {
            journal.save("draft", Some(existing))?;
        } else if journal.stage == "creating" {
            bail!(
                "Apple may have created a draft; open App Store Connect and attach only this version to its draft, then retry"
            );
        }
    }
    if let Some(review) = &journal.submission {
        review_items(api, review, &version_id)?;
    }
    if !selected || !policy_matches {
        // This PATCH sets exact values and can be repeated if its reply is lost.
        ensure!(
            journal.stage != "submitting",
            "await Apple confirmation of the previous submit request"
        );
        let body = json!({"data":{"type":"appStoreVersions","id":version_id,"attributes":{"releaseType":req.apple_release},
            "relationships":{"build":{"data":resource("builds",&build.id)}}}});
        api.request(
            "PATCH",
            &format!("/v1/appStoreVersions/{version_id}"),
            Some(&body),
        )?;
    }
    if journal.submission.is_none() {
        let response = journal.write(
            api,
            "creating",
            "POST",
            "/v1/reviewSubmissions",
            json!({"data":{"type":"reviewSubmissions","attributes":{"platform":"IOS"},
            "relationships":{"app":{"data":resource("apps",&build.app_id)}}}}),
        )?;
        journal.save("draft", Some(id(&response["data"], "reviewSubmissions")?))?;
    }
    let review = journal
        .submission
        .clone()
        .context("Apple submission missing")?;
    let review_path = format!("/v1/reviewSubmissions/{review}");
    let mut items = review_items(api, &review, &version_id)?;
    if items.is_empty() {
        ensure!(
            !matches!(journal.stage.as_str(), "adding" | "added" | "submitting"),
            "an earlier review request has an unknown outcome; check the draft in App Store Connect and retry"
        );
        let body = json!({"data":{"type":"reviewSubmissionItems","relationships":{
            "reviewSubmission":{"data":resource("reviewSubmissions",&review)},"appStoreVersion":{"data":resource("appStoreVersions",&version_id)}}}});
        journal.write(api, "adding", "POST", "/v1/reviewSubmissionItems", body)?;
        journal.save("added", Some(review.clone()))?;
        items = review_items(api, &review, &version_id)?;
    }
    ensure!(
        items.len() == 1 && related(&items[0], "appStoreVersion") == Some(&version_id),
        "review must contain only the chosen App Store version"
    );
    let details = api.request("GET", &review_path, None)?;
    ensure!(
        id(&details["data"], "reviewSubmissions")? == review,
        "Apple returned a different review"
    );
    let state = details["data"]["attributes"]["state"]
        .as_str()
        .context("missing Apple review state")?;
    let version = version_record(api, &version_id)?;
    ensure!(
        required_selection(&version)? == Some(&build.id)
            && version["attributes"]["releaseType"] == req.apple_release,
        "Apple version has an unexpected build or release policy; check it before submitting"
    );
    match state {
        "READY_FOR_REVIEW" if journal.stage == "submitting" => bail!(
            "Apple has not confirmed the previous submit request; inspect the review in App Store Connect before continuing"
        ),
        "READY_FOR_REVIEW" => {
            let reply=journal.write(api,"submitting","PATCH",&review_path,json!({"data":{"type":"reviewSubmissions","id":review,"attributes":{"submitted":true}}}))?;
            ensure!(
                id(&reply["data"], "reviewSubmissions")? == review
                    && matches!(
                        reply["data"]["attributes"]["state"].as_str(),
                        Some("WAITING_FOR_REVIEW" | "IN_REVIEW" | "COMPLETING" | "COMPLETE")
                    ),
                "Apple accepted the request without a confirmed submission state; check again"
            );
        }
        "WAITING_FOR_REVIEW" | "IN_REVIEW" | "COMPLETING" | "COMPLETE" => (),
        other => bail!("Apple review is {other}; resolve it in App Store Connect"),
    }
    journal.save("submitted", Some(review.clone()))?;
    report.review_submission = Some(review);
    report.state = "submitted".into();
    Ok(report)
}

#[cfg(test)]
mod tests;
