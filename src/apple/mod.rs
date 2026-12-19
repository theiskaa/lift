//! App Store Connect build lookup and explicit promotion of a delivered iOS build.
pub mod beta;
mod promotion;
mod transport;
pub use promotion::{Promotion, promote};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::Value;
use transport::{Api, Client};
use uuid::Uuid;

#[derive(Debug, Serialize)]
pub struct RemoteBuild {
    pub app_id: String,
    pub id: String,
    pub processing_state: String,
    pub upload_id: Option<String>,
    pub internal_build_state: Option<String>,
    pub external_build_state: Option<String>,
    pub audience: Option<String>,
}

fn parameter(text: &str) -> String {
    use std::fmt::Write;
    let mut encoded = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(byte as char);
        } else {
            write!(encoded, "%{byte:02X}").unwrap();
        }
    }
    encoded
}

fn id(resource: &Value, kind: &str) -> Result<String> {
    ensure!(
        resource["type"] == kind,
        "expected an Apple {kind} resource"
    );
    let id = resource["id"]
        .as_str()
        .context("Apple resource is missing its ID")?;
    ensure!(
        !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "invalid Apple resource ID"
    );
    Ok(id.into())
}

fn single(doc: &Value) -> Result<Option<&Value>> {
    let data = doc["data"]
        .as_array()
        .context("Apple did not return a collection")?;
    ensure!(
        data.len() <= 1 && doc["links"]["next"].is_null(),
        "Apple matched multiple records"
    );
    Ok(data.first())
}
fn related<'a>(resource: &'a Value, key: &str) -> Option<&'a str> {
    resource["relationships"][key]["data"]["id"].as_str()
}
fn included<'a>(doc: &'a Value, resource: &Value, rel: &str, kind: &str) -> Option<&'a Value> {
    let key = related(resource, rel)?;
    doc["included"]
        .as_array()?
        .iter()
        .find(|v| v["type"] == kind && v["id"] == key)
}

fn lookup(
    api: &impl Api,
    bundle: &str,
    version: &str,
    number: &str,
) -> Result<Option<RemoteBuild>> {
    let apps = api.request(
        "GET",
        &format!("/v1/apps?filter[bundleId]={}&limit=2", parameter(bundle)),
        None,
    )?;
    let app = single(&apps)?.context("Apple account does not contain the expected bundle")?;
    ensure!(
        app["attributes"]["bundleId"] == bundle,
        "Apple app bundle differs from the recorded delivery"
    );
    let app_id = id(app, "apps")?;
    let path = format!(
        "/v1/builds?filter[app]={app_id}&filter[version]={}&filter[preReleaseVersion.version]={}&filter[preReleaseVersion.platform]=IOS&include=preReleaseVersion,buildBetaDetail,buildUpload&limit=2",
        parameter(number),
        parameter(version)
    );
    let doc = api.request("GET", &path, None)?;
    let Some(build) = single(&doc)? else {
        return Ok(None);
    };
    let prerelease = included(&doc, build, "preReleaseVersion", "preReleaseVersions")
        .context("Apple returned a build without its prerelease version")?;
    ensure!(
        prerelease["attributes"]["version"] == version
            && prerelease["attributes"]["platform"] == "IOS"
            && build["attributes"]["version"] == number,
        "remote build identity differs from recorded delivery"
    );
    let beta = included(&doc, build, "buildBetaDetail", "buildBetaDetails");
    Ok(Some(RemoteBuild {
        app_id,
        id: id(build, "builds")?,
        processing_state: build["attributes"]["processingState"]
            .as_str()
            .context("missing Apple processing state")?
            .into(),
        upload_id: related(build, "buildUpload").map(str::to_owned),
        internal_build_state: beta
            .and_then(|v| v["attributes"]["internalBuildState"].as_str())
            .map(str::to_owned),
        external_build_state: beta
            .and_then(|v| v["attributes"]["externalBuildState"].as_str())
            .map(str::to_owned),
        audience: build["attributes"]["buildAudienceType"]
            .as_str()
            .map(str::to_owned),
    }))
}

/// A matching version and number alone cannot establish ownership of a lost upload.
pub fn build(bundle: &str, version: &str, number: &str) -> Result<Option<RemoteBuild>> {
    lookup(&Client::connect()?, bundle, version, number)
}

pub fn processing(run: Uuid) -> Result<RemoteBuild> {
    let (bundle, version, number) = crate::delivery::delivered_identity(run)?;
    build(&bundle, &version, &number)?.context("Apple has not listed this delivered build yet")
}

#[cfg(test)]
mod tests;
