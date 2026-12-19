//! Promote an inspected archive without rebuilding the project. The durable intent
//! distinguishes a retryable local failure from an upload with an unknown outcome.
mod local;
mod state;

use crate::{
    apple, archive,
    checks::{self, Check},
    project::Project,
    store,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, TryLockError},
    io::Write,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Debug, Serialize)]
pub struct Delivery {
    pub run: Uuid,
    pub bundle: String,
    pub version: String,
    pub build: i64,
    pub status: String,
    pub message: String,
    pub ipa: Option<PathBuf>,
    pub sha256: Option<String>,
    pub receipt: Option<String>,
    #[serde(skip)]
    intent: bool,
}

impl Delivery {
    /// True once sending this IPA may have had a remote effect.
    pub fn attempted(&self) -> bool {
        self.intent
    }
}

fn dir(id: Uuid) -> Result<PathBuf> {
    Ok(store::db_path()?
        .parent()
        .context("missing history directory")?
        .join("runs")
        .join(id.to_string()))
}
pub fn status(id: Uuid) -> Result<Option<Delivery>> {
    let db = store::reader(&store::db_path()?)?;
    if !db.table_exists(None, "deliveries")? {
        return Ok(None);
    }
    let Some(mut d) = state::get(&db, id)? else {
        return Ok(None);
    };
    if matches!(
        d.status.as_str(),
        "exporting" | "verifying" | "validating" | "uploading"
    ) {
        let file = File::open(dir(id)?.join("delivery.lock"))?;
        match file.try_lock() {
            Ok(()) => {
                // The worker may have committed its final result before dropping the lease.
                d = state::get(&db, id)?.context("missing delivery record")?;
                if d.status == "uploading" {
                    d.status = "unknown".into();
                    d.message =
                        "Upload interrupted. Reconcile its receipt before continuing.".into();
                } else if matches!(d.status.as_str(), "exporting" | "verifying" | "validating") {
                    d.status = "interrupted".into();
                    d.message =
                        "Delivery stopped before upload. Ship this checked run again.".into();
                }
            }
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
    }
    Ok(Some(d))
}

#[derive(Serialize, Deserialize)]
struct Acknowledgment {
    run: Uuid,
    sha256: String,
    receipt: Uuid,
}

fn save_ack(folder: &Path, ack: &Acknowledgment) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(folder)?;
    tmp.write_all(&serde_json::to_vec(ack)?)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(folder.join("accepted.json"))?;
    File::open(folder)?.sync_all()?;
    Ok(())
}

fn recover_ack(db: &mut rusqlite::Connection, run: &Check, folder: &Path) -> Result<Delivery> {
    let mut d = state::get(db, run.id)?.context("no delivery attempt for this run")?;
    if d.receipt.is_none() && folder.join("accepted.json").try_exists()? {
        let ack: Acknowledgment = serde_json::from_slice(&fs::read(folder.join("accepted.json"))?)?;
        ensure!(
            d.intent && ack.run == run.id && d.sha256.as_ref() == Some(&ack.sha256),
            "receipt does not match the recorded upload intent"
        );
        state::record(db, run, ack.receipt)?;
        d = state::get(db, run.id)?.unwrap();
    }
    Ok(d)
}

/// Phases that may run for a checked build with no acknowledged upload.
pub fn planned_steps() -> Vec<(&'static str, String)> {
    [
        (
            "Verify",
            "Recheck the archive seal, release branch and destination.",
        ),
        (
            "Export",
            "Export the signed IPA or reuse the verified IPA from a prior attempt.",
        ),
        (
            "Inspect IPA",
            "Verify the bundle, extensions, signing and executable UUIDs.",
        ),
        ("Validate", "Validate the IPA with Apple."),
        (
            "Upload",
            "Record the upload intent, send the IPA to TestFlight and save the receipt.",
        ),
    ]
    .into_iter()
    .map(|(stage, detail)| (stage, detail.to_string()))
    .collect()
}

pub fn ship(id: Uuid) -> Result<Delivery> {
    let run = checks::status(id)?;
    ensure!(run.status == "checked", "only a checked run can ship");
    let folder = dir(id)?;
    let _lease = state::lock(&folder, "delivery.lock")?;
    let mut db = state::open()?;
    if state::get(&db, id)?.is_some() {
        let d = recover_ack(&mut db, &run, &folder)?;
        if d.receipt.is_some() {
            return Ok(d);
        }
        ensure!(
            !d.intent,
            "an upload was already attempted. Reconcile this run before continuing"
        );
    }
    let app_lock = format!(
        "delivery-{:x}.lock",
        Sha256::digest(format!("{}:{}", run.team, run.bundle))
    );
    let _app_lease = state::lock(store::db_path()?.parent().unwrap(), &app_lock)?;
    state::begin(&db, &run)?;
    let result = (|| {
        let checked = checks::verify(id)?;
        let archive = checked
            .archive
            .as_deref()
            .context("checked archive is unavailable")?;
        let project = Project::load(&folder.join("lift.toml"))?;
        ensure!(
            project.id.to_string() == run.project_id
                && project.team()? == run.team
                && project.apple.bundle == run.bundle,
            "checked manifest has a different project or destination"
        );
        local::branches(&run, &project)?;
        let credentials = local::Credentials::load(&run, &project)?;
        let inspected = archive::inspect(archive, Some(&project))?;
        ensure!(
            Some(&inspected.app.version) == run.version.as_ref()
                && Some(inspected.app.build.parse::<i64>()?) == run.build,
            "checked run and archive versions differ"
        );
        let ipa = folder.join("Release.ipa");
        let saved = state::get(&db, id)?.context("delivery attempt missing")?;
        let sha256 = if let Some(digest) = saved.sha256 {
            ensure!(
                saved.ipa.as_deref() == Some(ipa.as_path()),
                "saved IPA has an unexpected path"
            );
            ensure!(
                local::sha(&ipa)? == digest,
                "saved IPA differs from the verified artifact. Start a new check"
            );
            digest
        } else {
            state::phase(
                &mut db,
                id,
                "exporting",
                "Exporting checked archive for distribution",
            )?;
            let scratch = tempfile::Builder::new()
                .prefix("export-")
                .tempdir_in(&folder)?;
            let staged = credentials.export(&run, archive, scratch.path())?;
            ensure!(
                Some(checks::archive_digest(archive)?) == checked.sha256,
                "checked archive changed during export"
            );
            state::phase(
                &mut db,
                id,
                "verifying",
                "Checking the exported app, extensions, signatures and profiles",
            )?;
            let sha256 = local::sha(&staged)?;
            local::verify_ipa(&staged, &inspected, scratch.path())?;
            fs::rename(staged, &ipa)?;
            File::open(&ipa)?.sync_all()?;
            File::open(&folder)?.sync_all()?;
            ensure!(
                local::sha(&ipa)? == sha256,
                "IPA changed while its signed contents were checked"
            );
            state::verified(&mut db, id, &ipa, &sha256)?;
            sha256
        };
        state::phase(
            &mut db,
            id,
            "validating",
            "Validating the exported IPA with Apple",
        )?;
        credentials.validate(&ipa)?;
        ensure!(local::sha(&ipa)? == sha256, "IPA changed after export");
        local::branches(&run, &project)?;
        // Apple's lookup is available when the account has an API credential configured.
        // A transport or permission error must not be interpreted as number availability.
        if std::env::var_os("LIFT_ASC_TOKEN").is_some()
            || ["LIFT_ASC_KEY_ID", "LIFT_ASC_ISSUER_ID", "LIFT_ASC_KEY_PATH"]
                .iter()
                .all(|k| std::env::var_os(k).is_some())
        {
            ensure!(
                apple::build(&run.bundle, &inspected.app.version, &inspected.app.build)?.is_none(),
                "Apple already lists this version and build. Check a new build number before shipping"
            );
        }
        state::intent(&mut db, &run, &ipa, &sha256)?;
        let receipt = credentials.upload(&ipa)?;
        save_ack(
            &folder,
            &Acknowledgment {
                run: id,
                sha256,
                receipt,
            },
        )?;
        state::record(&mut db, &run, receipt)?;
        Ok(())
    })();
    if let Err(err) = result {
        let d = state::get(&db, id)?.context("delivery attempt missing")?;
        if d.intent {
            state::phase(
                &mut db,
                id,
                "unknown",
                "Upload outcome is uncertain. Reconcile this run before continuing.",
            )?;
        } else {
            state::phase(&mut db, id, "failed", &format!("{err:#}"))?;
        }
        return Err(err);
    }
    state::get(&db, id)?.context("delivery attempt missing")
}

pub fn delivered_identity(id: Uuid) -> Result<(String, String, String)> {
    let d = status(id)?.context("run has no delivery")?;
    ensure!(
        d.receipt.is_some(),
        "run has no acknowledged Apple delivery"
    );
    Ok((d.bundle, d.version, d.build.to_string()))
}

pub fn reconcile(id: Uuid) -> Result<Delivery> {
    let run = checks::status(id)?;
    let folder = dir(id)?;
    let _lease = state::lock(&folder, "delivery.lock")?;
    let mut db = state::open()?;
    let d = recover_ack(&mut db, &run, &folder)?;
    ensure!(d.intent, "no upload has been attempted");
    let remote = apple::build(&d.bundle, &d.version, &d.build.to_string())?;
    let (status, message) =
        observed_state(&d, remote.as_ref().map(|r| r.processing_state.as_str()));
    if d.status == status && d.message == message {
        return Ok(d);
    }
    state::phase(&mut db, id, status, message)?;
    state::get(&db, id)?.context("delivery attempt missing")
}

fn observed_state(d: &Delivery, remote: Option<&str>) -> (&'static str, &'static str) {
    match (d.receipt.as_deref(), remote) {
        (None, None) => (
            "unknown",
            "No remote build is visible. The original upload remains unresolved.",
        ),
        (None, Some(_)) => (
            "unknown",
            "A build with this version and number exists, but there is no receipt proving this upload owns it.",
        ),
        (Some(_), Some("FAILED" | "INVALID")) => (
            "rejected",
            "Apple rejected the uploaded build during processing",
        ),
        (Some(_), _) if d.status == "rejected" => (
            "rejected",
            "Apple rejected the uploaded build during processing",
        ),
        (Some(_), Some("VALID")) => ("processed", "Apple completed processing"),
        (Some(_), _) if d.status == "processed" => ("processed", "Apple completed processing"),
        (Some(_), Some("PROCESSING")) => ("processing", "Apple is processing the uploaded build"),
        (Some(_), None) if d.status == "processing" => {
            ("processing", "Apple is processing the uploaded build")
        }
        (Some(_), None) => (
            "uploaded",
            "Apple acknowledged the upload. The build is not yet listed.",
        ),
        (Some(_), Some(_)) => (
            "uploaded",
            "Apple acknowledged delivery. Its processing state is unrecognized.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remote_identity_alone_never_claims_a_delivery() {
        let mut d = Delivery {
            run: Uuid::nil(),
            bundle: "test.demo".into(),
            version: "1.0".into(),
            build: 42,
            receipt: None,
            intent: true,
            status: "unknown".into(),
            message: String::new(),
            ipa: None,
            sha256: None,
        };
        assert_eq!(observed_state(&d, Some("VALID")).0, "unknown");
        assert_eq!(observed_state(&d, None).0, "unknown");
        d.receipt = Some(Uuid::new_v4().to_string());
        assert_eq!(observed_state(&d, Some("PROCESSING")).0, "processing");
        d.status = "processed".into();
        assert_eq!(observed_state(&d, None).0, "processed");
        assert_eq!(observed_state(&d, Some("INVALID")).0, "rejected");
    }
}
