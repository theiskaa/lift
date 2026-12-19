use crate::{archive::Inspection, checks::Check, project::Project};
use anyhow::{Context, Result, bail, ensure};
use plist::{Dictionary, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
use uuid::Uuid;

pub(super) fn sha(path: &Path) -> Result<String> {
    ensure!(
        fs::symlink_metadata(path)?.is_file(),
        "expected a regular IPA file"
    );
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn command(name: &str) -> Command {
    let mut cmd = Command::new(name);
    cmd.env_clear().stdin(Stdio::null());
    for k in [
        "HOME",
        "PATH",
        "USER",
        "LOGNAME",
        "TMPDIR",
        "LANG",
        "DEVELOPER_DIR",
        "TOOLCHAINS",
    ] {
        if let Some(v) = env::var_os(k) {
            cmd.env(k, v);
        }
    }
    cmd
}
fn output(cmd: &mut Command, label: &str) -> Result<Output> {
    let out = cmd.output().with_context(|| format!("start {label}"))?;
    ensure!(out.status.success(), "{label} failed ({})", out.status);
    Ok(out)
}
pub(super) fn branches(run: &Check, p: &Project) -> Result<()> {
    let branches = &p
        .release
        .as_ref()
        .context("checked manifest has no release settings")?
        .branches;
    if branches.is_empty() {
        return Ok(());
    }
    let commit = run
        .commit
        .as_deref()
        .context("checked source commit is missing")?;
    let git = || {
        let mut cmd = command("git");
        cmd.current_dir(&run.checkout)
            .env("GIT_TERMINAL_PROMPT", "0");
        if let Some(sock) = env::var_os("SSH_AUTH_SOCK") {
            cmd.env("SSH_AUTH_SOCK", sock);
        }
        cmd
    };
    let remotes = String::from_utf8(output(git().arg("remote"), "list project remotes")?.stdout)?;
    for branch in branches {
        let name = branch.strip_prefix("refs/heads/").unwrap_or(branch);
        let reference = format!("refs/heads/{name}");
        let tip = if remotes.is_empty() {
            reference
        } else {
            let configured = git()
                .args(["config", "--get", &format!("branch.{name}.remote")])
                .output()?;
            let configured = String::from_utf8(configured.stdout)?;
            let remote = if remotes.lines().any(|v| v == configured.trim()) {
                configured.trim()
            } else if remotes.lines().any(|v| v == "origin") {
                "origin"
            } else if remotes.lines().count() == 1 {
                remotes.lines().next().unwrap()
            } else {
                continue;
            };
            let upstream = git()
                .args(["config", "--get", &format!("branch.{name}.merge")])
                .output()?;
            let upstream = String::from_utf8(upstream.stdout)?;
            let reference =
                if !configured.trim().is_empty() && upstream.trim().starts_with("refs/heads/") {
                    upstream.trim()
                } else {
                    &reference
                };
            let found = git()
                .args(["ls-remote", "--refs", "--", remote, reference])
                .output()?;
            if !found.status.success() {
                continue;
            }
            let refs = String::from_utf8(found.stdout)?;
            let Some((sha, _)) = refs
                .lines()
                .filter_map(|s| s.split_once('\t'))
                .find(|(_, r)| *r == reference)
            else {
                continue;
            };
            sha.to_owned()
        };
        if git()
            .args(["merge-base", "--is-ancestor", "--", commit, &tip])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?
            .success()
        {
            return Ok(());
        }
    }
    bail!(
        "the checked commit could not be confirmed on a configured release branch. Fetch updated refs and verify the release branch is reachable"
    )
}

pub(super) struct Credentials {
    key_id: String,
    issuer: String,
    path: PathBuf,
}
impl Credentials {
    pub(super) fn load(run: &Check, p: &Project) -> Result<Self> {
        let mut values = BTreeMap::new();
        if let Some(path) = p.release.as_ref().and_then(|r| r.env_file.as_ref()) {
            let path = run.checkout.join(path);
            if path.try_exists()? {
                for line in dotenvy::from_path_iter(&path)
                    .map_err(|_| anyhow::anyhow!("cannot open the release environment file"))?
                {
                    let (k, v) = line.map_err(|_| {
                        anyhow::anyhow!("invalid release environment assignment (value suppressed)")
                    })?;
                    values.insert(k, v);
                }
            }
        }
        let val = |k: &str| {
            env::var(k)
                .ok()
                .or_else(|| values.get(k).cloned())
                .filter(|s| !s.is_empty())
        };
        let provision = p.build.as_ref().and_then(|b| b.provisioning.as_ref());
        let key_id = val("LIFT_ASC_KEY_ID")
            .or_else(|| provision.and_then(|p| val(&p.key_id_env)))
            .context("set LIFT_ASC_KEY_ID or configure build.provisioning")?;
        let issuer = val("LIFT_ASC_ISSUER_ID")
            .or_else(|| provision.and_then(|p| val(&p.issuer_env)))
            .context("set LIFT_ASC_ISSUER_ID or configure build.provisioning")?;
        ensure!(
            key_id.bytes().all(|v| v.is_ascii_alphanumeric()),
            "invalid Apple key ID"
        );
        let path = val("LIFT_ASC_KEY_PATH")
            .map(PathBuf::from)
            .or_else(|| {
                let dir = provision
                    .and_then(|p| p.key_dir_env.as_deref())
                    .and_then(val)
                    .map(PathBuf::from)
                    .or_else(|| {
                        env::var_os("HOME")
                            .map(|h| PathBuf::from(h).join(".appstoreconnect/private_keys"))
                    })?;
                Some(dir.join(format!("AuthKey_{key_id}.p8")))
            })
            .context("set LIFT_ASC_KEY_PATH")?;
        let path = run
            .checkout
            .join(path)
            .canonicalize()
            .context("locate App Store Connect key")?;
        ensure!(path.is_file(), "expected an App Store Connect key file");
        Ok(Self {
            key_id,
            issuer,
            path,
        })
    }
    pub(super) fn export(&self, run: &Check, archive: &Path, tmp: &Path) -> Result<PathBuf> {
        let options = tmp.join("ExportOptions.plist");
        let mut plist = Dictionary::new();
        for (k, v) in [
            ("method", "app-store-connect"),
            ("destination", "export"),
            ("signingStyle", "automatic"),
            ("teamID", &run.team),
        ] {
            plist.insert(k.into(), Value::String(v.into()));
        }
        plist.insert(
            "manageAppVersionAndBuildNumber".into(),
            Value::Boolean(false),
        );
        plist.insert("uploadSymbols".into(), Value::Boolean(true));
        Value::Dictionary(plist).to_file_xml(&options)?;
        let dir = tmp.join("export");
        output(
            command("xcodebuild")
                .arg("-exportArchive")
                .arg("-archivePath")
                .arg(archive)
                .arg("-exportOptionsPlist")
                .arg(options)
                .arg("-exportPath")
                .arg(&dir)
                .arg("-allowProvisioningUpdates")
                .arg("-authenticationKeyPath")
                .arg(&self.path)
                .args([
                    "-authenticationKeyID",
                    &self.key_id,
                    "-authenticationKeyIssuerID",
                    &self.issuer,
                ]),
            "Xcode distribution export",
        )?;
        exactly_one(&dir, "ipa")
    }
    fn altool(&self, action: &str, ipa: &Path) -> Command {
        let mut cmd = command("xcrun");
        cmd.args(["altool", action, "-f"])
            .arg(ipa)
            .args([
                "-t",
                "ios",
                "--api-key",
                &self.key_id,
                "--api-issuer",
                &self.issuer,
            ])
            .arg("--p8-file-path")
            .arg(&self.path)
            .env("API_PRIVATE_KEYS_DIR", self.path.parent().unwrap());
        cmd
    }
    pub(super) fn validate(&self, ipa: &Path) -> Result<()> {
        output(
            &mut self.altool("--validate-app", ipa),
            "Apple IPA validation",
        )?;
        Ok(())
    }
    pub(super) fn upload(&self, ipa: &Path) -> Result<Uuid> {
        let out = output(&mut self.altool("--upload-app", ipa), "Apple upload")?;
        let mut bytes = out.stdout;
        bytes.push(b'\n');
        bytes.extend(out.stderr);
        receipt(&String::from_utf8_lossy(&bytes))
            .context("Apple's response did not identify a single delivery UUID")
    }
}

pub(super) fn receipt(text: &str) -> Option<Uuid> {
    let mut ids = BTreeSet::new();
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        for label in [
            "delivery uuid:",
            "delivery id:",
            "delivery id =",
            "delivery uuid =",
        ] {
            if let Some(at) = lower.find(label) {
                let value = line[at + label.len()..]
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .trim_matches(|c: char| !c.is_ascii_hexdigit() && c != '-');
                if let Ok(id) = value.parse::<Uuid>() {
                    ids.insert(id);
                }
            }
        }
    }
    if ids.len() == 1 {
        ids.into_iter().next()
    } else {
        None
    }
}

fn files_with_ext(dir: &Path, ext: &str) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir)? {
        let path = e?.path();
        if path.extension().and_then(|e| e.to_str()) == Some(ext) {
            out.push(path);
        }
    }
    Ok(out)
}
fn exactly_one(dir: &Path, ext: &str) -> Result<PathBuf> {
    let mut paths = files_with_ext(dir, ext)?;
    ensure!(paths.len() == 1, "expected one .{ext} in {}", dir.display());
    Ok(paths.remove(0))
}
fn plist_bytes(bytes: Vec<u8>) -> Result<Dictionary> {
    Ok(plist::from_reader(io::Cursor::new(bytes))?)
}
fn string<'a>(dict: &'a Dictionary, key: &str) -> Result<&'a str> {
    dict.get(key)
        .and_then(Value::as_string)
        .with_context(|| format!("missing {key}"))
}

pub(super) fn verify_ipa(ipa: &Path, archive: &Inspection, tmp: &Path) -> Result<()> {
    let dir = tmp.join("unpacked");
    fs::create_dir(&dir)?;
    output(
        command("ditto").args(["-x", "-k"]).arg(ipa).arg(&dir),
        "unpack exported IPA",
    )?;
    let app = exactly_one(&dir.join("Payload"), "app")?;
    let mut targets = vec![app.clone()];
    if app.join("PlugIns").try_exists()? {
        targets.extend(files_with_ext(&app.join("PlugIns"), "appex")?);
    }
    let mut remaining: BTreeMap<_, _> = std::iter::once(&archive.app)
        .chain(&archive.extensions)
        .map(|b| (b.id.as_str(), b))
        .collect();
    for path in targets {
        ensure!(
            path.canonicalize()?.starts_with(dir.canonicalize()?),
            "bundle outside exported payload"
        );
        let info: Dictionary = plist::from_file(path.join("Info.plist"))?;
        let id = string(&info, "CFBundleIdentifier")?;
        let b = remaining
            .remove(id)
            .context("unexpected or duplicate signed bundle")?;
        ensure!(
            (path == app) == (id == archive.app.id)
                && string(&info, "CFBundleVersion")? == b.build
                && string(&info, "CFBundleShortVersionString")? == b.version,
            "export changed bundle identity for {id}"
        );
        let executable = string(&info, "CFBundleExecutable")?;
        ensure!(executable == b.executable, "executable changed for {id}");
        let uuids = output(
            command("dwarfdump")
                .arg("--uuid")
                .arg(path.join(executable)),
            "read exported binary UUIDs",
        )?;
        let expected: BTreeSet<_> = b.symbol_uuids.values().copied().collect();
        let actual = String::from_utf8(uuids.stdout)?
            .lines()
            .map(|line| {
                line.strip_prefix("UUID: ")
                    .and_then(|s| s.split_whitespace().next())
                    .context("unreadable binary UUID")?
                    .parse::<Uuid>()
                    .context("invalid binary UUID")
            })
            .collect::<Result<BTreeSet<_>>>()?;
        ensure!(
            expected == actual,
            "exported executable differs from checked archive for {id}"
        );
        output(
            command("codesign")
                .args(["--verify", "--strict", "--deep"])
                .arg(&path),
            "verify exported code signature",
        )?;
        let signer = output(
            command("codesign").arg("-dvv").arg(&path),
            "inspect distribution signer",
        )?;
        let signer = String::from_utf8_lossy(&signer.stderr);
        ensure!(
            signer
                .lines()
                .any(|l| l.starts_with("Authority=Apple Distribution:")
                    || l.starts_with("Authority=iPhone Distribution:"))
                && signer
                    .lines()
                    .any(|l| l == format!("TeamIdentifier={}", archive.team)),
            "unexpected distribution signer for {id}"
        );
        let ent = plist_bytes(
            output(
                command("codesign")
                    .args(["-d", "--entitlements", "-", "--xml"])
                    .arg(&path),
                "read signed entitlements",
            )?
            .stdout,
        )?;
        let app_id = string(&ent, "application-identifier")?;
        ensure!(
            app_id
                .split_once('.')
                .is_some_and(|(_, suffix)| suffix == id)
                && string(&ent, "com.apple.developer.team-identifier")? == archive.team
                && ent.get("beta-reports-active").and_then(Value::as_boolean) == Some(true)
                && ent
                    .get("get-task-allow")
                    .is_none_or(|v| v.as_boolean() == Some(false)),
            "invalid distribution entitlements for {id}"
        );
        let profile = plist_bytes(
            output(
                command("security")
                    .args(["cms", "-D", "-i"])
                    .arg(path.join("embedded.mobileprovision")),
                "read distribution profile",
            )?
            .stdout,
        )?;
        ensure!(
            profile
                .get("TeamIdentifier")
                .and_then(Value::as_array)
                .is_some_and(|v| v.iter().any(|x| x.as_string() == Some(&archive.team)))
                && !profile.contains_key("ProvisionedDevices")
                && profile
                    .get("ProvisionsAllDevices")
                    .is_none_or(|v| v.as_boolean() == Some(false)),
            "unexpected distribution profile for {id}"
        );
    }
    ensure!(remaining.is_empty(), "missing extensions in exported IPA");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_only_one_labeled_upload_receipt() {
        let id = "d9933070-363e-4dbb-a610-7d91b11366d2";
        let other = Uuid::nil();
        assert_eq!(
            receipt(&format!("Upload finished. Delivery UUID: {id}")),
            id.parse().ok()
        );
        assert_eq!(receipt(&format!("Request ID: {id}")), None);
        assert_eq!(
            receipt(&format!("Delivery UUID: {id}\nDelivery ID: {other}")),
            None
        );
    }

    #[test]
    #[ignore = "requires a local checked archive and its already exported IPA"]
    fn inspect_local_export() {
        let archive = env::var_os("LIFT_FIXTURE_ARCHIVE").expect("LIFT_FIXTURE_ARCHIVE");
        let ipa = env::var_os("LIFT_FIXTURE_IPA").expect("LIFT_FIXTURE_IPA");
        let inspection = crate::archive::inspect(Path::new(&archive), None).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        verify_ipa(Path::new(&ipa), &inspection, tmp.path()).unwrap();
    }
}
