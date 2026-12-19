use super::{Worker, seal, state};
use crate::{
    archive,
    project::{Build, NumberPolicy, Project, Release},
    store,
};
use anyhow::{Context, Result, ensure};
use rusqlite::params;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    env, fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    process::Command,
};

type Values = BTreeMap<String, String>;

fn fingerprint(w: &Worker, files: &[String]) -> Result<BTreeMap<String, String>> {
    use sha2::{Digest, Sha256};
    let manifest_dir = w
        .manifest
        .parent()
        .context("manifest has no directory")?
        .to_str()
        .context("non-UTF8 manifest path")?;
    let mut result = BTreeMap::new();
    for name in files {
        let path = w.checkout.join(name.replace("{manifest}", manifest_dir));
        let mut file =
            fs::File::open(&path).with_context(|| format!("open declared release input {name}"))?;
        let mut hash = Sha256::new();
        std::io::copy(&mut file, &mut hash)?;
        result.insert(name.clone(), format!("{:x}", hash.finalize()));
    }
    Ok(result)
}

fn inputs(w: &Worker, release: &Release) -> Result<Values> {
    let mut values = Values::new();
    if let Some(file) = &release.env_file {
        let path = w.checkout.join(file);
        match dotenvy::from_path_iter(&path) {
            Ok(entries) => {
                for entry in entries {
                    let (k, v) = entry.map_err(|_| {
                        anyhow::anyhow!(
                            "invalid assignment in {} (value suppressed)",
                            path.display()
                        )
                    })?;
                    values.insert(k, v);
                }
            }
            Err(dotenvy::Error::Io(e)) if e.kind() == ErrorKind::NotFound => {}
            Err(_) => anyhow::bail!("cannot read local input file {}", path.display()),
        }
    }
    Ok(values)
}
fn value(values: &Values, key: &str) -> Result<String> {
    env::var(key)
        .ok()
        .or_else(|| values.get(key).cloned())
        .filter(|s| !s.is_empty())
        .with_context(|| format!("missing local input {key}"))
}
fn command(
    w: &Worker,
    root: &Path,
    args: &[String],
    values: &Values,
    allow: &[String],
) -> Result<Command> {
    let directory = w.manifest.parent().context("manifest has no directory")?;
    let directory = match directory.strip_prefix(&w.checkout) {
        Ok(relative) => root.join(relative),
        Err(_) => directory.to_owned(),
    };
    let mut expanded = Vec::new();
    for arg in args {
        expanded.push(arg.replace(
            "{manifest}",
            directory.to_str().context("non-UTF8 manifest path")?,
        ));
    }
    let (program, tail) = expanded
        .split_first()
        .context("empty command in lift.toml")?;
    let mut cmd = w.command(root, program);
    cmd.args(tail);
    for key in allow {
        cmd.env(key, value(values, key)?);
    }
    Ok(cmd)
}
fn git(w: &Worker, root: &Path, args: &[&str]) -> Result<String> {
    w.capture(w.command(root, "git").args(args), "git")
}
fn clean(w: &Worker, root: &Path, commit: &str) -> Result<()> {
    ensure!(
        git(w, root, &["rev-parse", "HEAD"])? == commit,
        "HEAD changed during check"
    );
    ensure!(
        git(
            w,
            root,
            &["status", "--porcelain", "--untracked-files=normal"]
        )?
        .is_empty(),
        "checkout has uncommitted changes: {}",
        root.display()
    );
    Ok(())
}

fn container(b: &Build) -> Result<(&str, &Path)> {
    match (&b.project, &b.workspace) {
        (Some(p), None) => Ok(("-project", p)),
        (None, Some(p)) => Ok(("-workspace", p)),
        _ => anyhow::bail!("configure exactly one of build.project and build.workspace"),
    }
}

fn xcode(w: &Worker, root: &Path, b: &Build) -> Result<Command> {
    let (flag, path) = container(b)?;
    ensure!(
        path.is_relative()
            && root
                .join(path)
                .canonicalize()
                .is_ok_and(|p| p.starts_with(root)),
        "Xcode input is missing or outside checkout: {}",
        path.display()
    );
    let mut cmd = w.command(root, "xcodebuild");
    cmd.arg(flag)
        .arg(path)
        .args([
            "-scheme",
            &b.scheme,
            "-configuration",
            "Release",
            "-destination",
            "generic/platform=iOS",
        ])
        .arg("-derivedDataPath")
        .arg(w.dir.join("scratch/DerivedData"));
    Ok(cmd)
}

#[derive(Deserialize)]
struct Target {
    #[serde(rename = "buildSettings")]
    settings: BTreeMap<String, serde_json::Value>,
}
fn settings(
    w: &Worker,
    root: &Path,
    b: &Build,
    p: &Project,
) -> Result<BTreeMap<String, serde_json::Value>> {
    let output = w.capture(
        xcode(w, root, b)?.args(["-showBuildSettings", "-json"]),
        "read Xcode Release settings",
    )?;
    let targets: Vec<Target> =
        serde_json::from_str(&output).context("invalid Xcode build settings JSON")?;
    let mut targets = targets.into_iter().filter(|t| {
        t.settings
            .get("PRODUCT_BUNDLE_IDENTIFIER")
            .and_then(|s| s.as_str())
            == Some(&p.apple.bundle)
    });
    let target = targets
        .next()
        .context("configured bundle ID is missing from scheme settings")?;
    ensure!(
        targets.next().is_none(),
        "ambiguous app target for bundle ID"
    );
    ensure!(
        target
            .settings
            .get("DEVELOPMENT_TEAM")
            .and_then(|s| s.as_str())
            == Some(p.team()?),
        "Xcode signing team differs from manifest"
    );
    Ok(target.settings)
}

fn flutter_version(root: &Path) -> Result<String> {
    #[derive(Deserialize)]
    struct Pubspec {
        version: String,
    }
    let p: Pubspec = serde_yaml_ng::from_str(&fs::read_to_string(root.join("pubspec.yaml"))?)?;
    Ok(p.version.split('+').next().unwrap().into())
}

fn provision(cmd: &mut Command, b: &Build, values: &Values) -> Result<()> {
    if let Some(profile) = &b.provisioning {
        let id = value(values, &profile.key_id_env)?;
        let issuer = value(values, &profile.issuer_env)?;
        ensure!(
            id.bytes().all(|c| c.is_ascii_alphanumeric()),
            "invalid App Store Connect key ID"
        );
        let dir = profile
            .key_dir_env
            .as_ref()
            .and_then(|key| value(values, key).ok())
            .map(PathBuf::from)
            .or_else(|| {
                env::var_os("HOME").map(|h| PathBuf::from(h).join(".appstoreconnect/private_keys"))
            })
            .context("no App Store Connect key directory")?;
        let key = dir.join(format!("AuthKey_{id}.p8"));
        ensure!(key.is_file(), "App Store Connect key file is missing");
        cmd.arg("-allowProvisioningUpdates")
            .arg("-authenticationKeyPath")
            .arg(key)
            .args([
                "-authenticationKeyID",
                &id,
                "-authenticationKeyIssuerID",
                &issuer,
            ]);
    }
    Ok(())
}

fn os_version(version: &str) -> Result<Vec<u32>> {
    let mut parts = version
        .split('.')
        .map(str::parse)
        .collect::<Result<Vec<u32>, _>>()?;
    while parts.last() == Some(&0) {
        parts.pop();
    }
    Ok(parts)
}

fn verify_bundles(
    w: &Worker,
    working: &Path,
    report: &archive::Inspection,
    settings: &BTreeMap<String, serde_json::Value>,
) -> Result<()> {
    let target = settings
        .get("IPHONEOS_DEPLOYMENT_TARGET")
        .and_then(|v| v.as_str())
        .context("missing iOS deployment target")?;
    let app_os = report
        .app
        .minimum_os
        .as_deref()
        .context("app has no minimum OS version")?;
    ensure!(
        os_version(target)? == os_version(app_os)?,
        "app minimum OS differs from Xcode deployment target"
    );
    w.success(
        w.command(working, "/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(&report.app.path),
        "verify archive signature",
    )?;
    for bundle in std::iter::once(&report.app).chain(&report.extensions) {
        let signed = w.capture(
            w.command(working, "/usr/bin/codesign")
                .args(["-d", "--entitlements", "-", "--xml"])
                .arg(&bundle.path),
            "read signed entitlements",
        )?;
        let entitlements = plist::Value::from_reader_xml(signed.as_bytes())?;
        let dict = entitlements
            .as_dictionary()
            .context("missing signed entitlements")?;
        let identifier = dict
            .get("application-identifier")
            .and_then(plist::Value::as_string)
            .and_then(|v| v.split_once('.'))
            .map(|(_, bundle)| bundle);
        ensure!(
            identifier == Some(bundle.id.as_str())
                && dict
                    .get("com.apple.developer.team-identifier")
                    .and_then(plist::Value::as_string)
                    == Some(&report.team),
            "signed identity differs for {}",
            bundle.id
        );
        let minimum = os_version(
            bundle
                .minimum_os
                .as_deref()
                .context("missing bundle minimum OS")?,
        )?;
        for arch in bundle.symbol_uuids.keys() {
            let output = w.capture(
                w.command(working, "/usr/bin/xcrun")
                    .args(["vtool", "-arch", arch, "-show-build"])
                    .arg(bundle.path.join(&bundle.executable)),
                "read Mach-O deployment target",
            )?;
            let fields = output
                .lines()
                .filter_map(|line| line.trim().split_once(char::is_whitespace))
                .map(|(k, v)| (k, v.trim()))
                .collect::<BTreeMap<_, _>>();
            let version = if fields.get("cmd") == Some(&"LC_VERSION_MIN_IPHONEOS") {
                fields.get("version")
            } else if fields.get("platform") == Some(&"IOS") {
                fields.get("minos")
            } else {
                None
            };
            ensure!(
                os_version(version.context("missing Mach-O iOS version")?)? == minimum,
                "Mach-O minimum OS differs for {} ({arch})",
                bundle.id
            );
        }
    }
    Ok(())
}

fn validate_inputs(w: &Worker, b: &Build, release: &Release) -> Result<()> {
    for (key, message) in &release.inspect_warnings {
        ensure!(
            key.parse::<i32>().is_ok_and(|n| (10..=63).contains(&n)) && !message.trim().is_empty(),
            "inspect_warnings requires exit codes 10 through 63 with a message"
        );
    }
    let (_, input) = container(b)?;
    ensure!(
        input.is_relative() && !b.scheme.trim().is_empty(),
        "configure a checkout-relative Xcode input and scheme"
    );
    ensure!(
        !release.gate.is_empty(),
        "configure release.gate with the project check command"
    );
    if matches!(
        release.gate.first().map(String::as_str),
        Some("sh" | "bash" | "/bin/sh" | "/bin/bash")
    ) && let Some(path) = release
        .gate
        .get(1)
        .filter(|s| !s.starts_with('-') && !s.contains("{manifest}"))
    {
        ensure!(
            w.checkout.join(path).is_file(),
            "missing release gate {path} in {}",
            w.checkout.display()
        );
    }
    Ok(())
}

fn prepare_flutter(
    w: &Worker,
    b: &Build,
    working: &Path,
    scratch: &Path,
    values: &Values,
    version: &str,
    build: &str,
) -> Result<()> {
    let mut flutter = w.command(working, "flutter");
    flutter
        .args([
            "build",
            "ios",
            "--release",
            "--config-only",
            "--no-codesign",
        ])
        .arg(format!("--build-name={version}"))
        .arg(format!("--build-number={build}"));
    if !b.dart_defines.is_empty() {
        let mut defines = Values::new();
        for name in &b.dart_defines {
            defines.insert(name.clone(), value(values, name)?);
        }
        let file = scratch.join("defines.json");
        fs::write(&file, serde_json::to_vec(&defines)?)?;
        flutter.arg("--dart-define-from-file").arg(&file);
        let result = w.success(&mut flutter, "prepare Flutter Release settings");
        fs::remove_file(file)?;
        result?;
    } else {
        w.success(&mut flutter, "prepare Flutter Release settings")?;
    }
    Ok(())
}

pub(super) fn run(w: &Worker, p: &Project, config: &str) -> Result<String> {
    ensure!(
        p.migration.as_ref().is_none_or(|m| m.review.is_empty()),
        "resolve migration.review in lift.toml before checking this workflow; run lift doctor"
    );
    let b = p.build.as_ref().context("missing [build] in lift.toml")?;
    let release = p
        .release
        .as_ref()
        .context("missing [release] in lift.toml")?;
    validate_inputs(w, b, release)?;
    let root = w.checkout.as_path();
    ensure!(
        Path::new(&git(w, root, &["rev-parse", "--show-toplevel"])?).canonicalize()? == root,
        "--checkout must name the Git root"
    );
    let commit = git(w, root, &["rev-parse", "HEAD"])?;
    clean(w, root, &commit)?;
    let db = store::writer(&w.db)?;
    db.execute(
        "UPDATE checks SET git_commit=?2 WHERE id=?1",
        params![w.id.to_string(), commit],
    )?;
    let scratch = w.dir.join("scratch");
    fs::create_dir(&scratch)?;
    let source_inputs = fingerprint(w, &release.inputs)?;
    fs::write(
        w.dir.join("inputs.json"),
        serde_json::to_vec_pretty(&source_inputs)?,
    )?;
    let values = inputs(w, release)?;
    let toolchain = w.capture(
        w.command(root, "xcodebuild").arg("-version"),
        "xcodebuild -version",
    )?;
    w.event("preflight", &toolchain.replace('\n', " · "))?;
    let version = if b.flutter {
        let flutter = w.capture(
            w.command(root, "flutter").args(["--version", "--machine"]),
            "read Flutter version",
        )?;
        let tool: serde_json::Value =
            serde_json::from_str(&flutter).context("invalid Flutter version response")?;
        let installed = tool["frameworkVersion"]
            .as_str()
            .context("Flutter version missing")?;
        if let Some(pin) = &b.flutter_version {
            ensure!(
                pin == installed,
                "Flutter {pin} required by manifest, found {installed}"
            );
        }
        w.event("preflight", &format!("Flutter {installed}"))?;
        flutter_version(root)?
    } else {
        settings(w, root, b, p)?
            .get("MARKETING_VERSION")
            .and_then(|s| s.as_str())
            .context("missing MARKETING_VERSION")?
            .to_owned()
    };
    ensure!(
        !version.is_empty()
            && version
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit())),
        "invalid marketing version"
    );
    let candidate = match b.number {
        NumberPolicy::GitCount => {
            ensure!(
                git(w, root, &["rev-parse", "--is-shallow-repository"])? == "false",
                "git-count needs full history"
            );
            git(w, root, &["rev-list", "--count", "HEAD"])?.parse::<i64>()?
        }
        NumberPolicy::RemoteNext => {
            let args = release
                .latest
                .as_ref()
                .context("remote-next requires release.latest")?;
            let mut latest = command(w, root, args, &values, &release.latest_env)?;
            for key in &release.latest_optional_env {
                if let Ok(val) = value(&values, key) {
                    latest.env(key, val);
                }
            }
            let raw = w.capture(&mut latest, "latest build lookup")?;
            ensure!(
                !raw.is_empty() && raw.bytes().all(|c| c.is_ascii_digit()),
                "latest build lookup must return one nonnegative integer"
            );
            raw.parse::<i64>().context("build number out of range")?
        }
    };
    let build = state::reserve(w, p, &commit, &version, candidate, &b.number)?.to_string();
    w.event(
        "preflight",
        &format!("Reserved {version} ({build}) for {}", &commit[..8]),
    )?;
    let mut branch_ok = release.branches.is_empty();
    for branch in &release.branches {
        if w.command(root, "git")
            .args(["merge-base", "--is-ancestor", &commit, branch])
            .status()?
            .success()
        {
            branch_ok = true;
            break;
        }
    }
    if !branch_ok {
        w.event("preflight","Commit is outside the configured release branches. Shipping requires a branch recheck.")?;
    }
    let flutter_root = scratch.join("checkout");
    let working = if b.flutter {
        for name in &b.dart_defines {
            value(&values, name)?;
        }
        w.success(
            w.command(root, "git")
                .args(["clone", "--quiet", "--no-checkout", "--local"])
                .arg(root)
                .arg(&flutter_root),
            "create private Flutter checkout",
        )?;
        w.success(
            w.command(&flutter_root, "git")
                .args(["checkout", "--quiet", "--detach", &commit]),
            "checkout selected commit",
        )?;
        w.success(
            w.command(&flutter_root, "flutter").args(["pub", "get"]),
            "resolve Flutter packages",
        )?;
        clean(w, &flutter_root, &commit)?;
        flutter_root.as_path()
    } else {
        root
    };
    w.event("gate", "Running project checks")?;
    w.success(
        &mut command(w, working, &release.gate, &values, &[])?,
        "project gate",
    )?;
    clean(w, working, &commit)?;
    clean(w, root, &commit)?;
    w.event("prepare", "Preparing release inputs")?;
    for args in &release.prepare {
        w.success(
            &mut command(w, working, args, &values, &[])?,
            "project preparation",
        )?;
    }
    if b.flutter {
        prepare_flutter(w, b, working, &scratch, &values, &version, &build)?;
    }
    let settings = settings(w, working, b, p)?;
    let archive = scratch.join("Release.xcarchive");
    let mut xcode = xcode(w, working, b)?;
    xcode.arg("archive").arg("-archivePath").arg(&archive);
    if !b.flutter {
        xcode.arg(format!("CURRENT_PROJECT_VERSION={build}"));
    }
    provision(&mut xcode, b, &values)?;
    w.event("archive", "Archiving for iOS")?;
    w.success(&mut xcode, "xcodebuild archive")?;
    clean(w, working, &commit)?;
    clean(w, root, &commit)?;
    w.event(
        "inspect",
        "Checking archive identity, extensions, symbols and signatures",
    )?;
    let original_digest = seal::digest(&archive)?;
    let report = archive::inspect(&archive, Some(p))?;
    ensure!(
        report.app.version == version && report.app.build == build,
        "archive version or build differs from reservation"
    );
    let app = &report.app.path;
    verify_bundles(w, working, &report, &settings)?;
    if let Some(args) = &release.inspect {
        let mut hook = command(w, working, args, &values, &release.inspect_env)?;
        hook.env("LIFT_ARCHIVE", &archive)
            .env("LIFT_APP", app)
            .env("LIFT_VERSION", &version)
            .env("LIFT_BUILD", &build)
            .env("LIFT_TEAM", p.team()?)
            .env("LIFT_BUNDLE", &p.apple.bundle)
            .env("LIFT_SCRATCH", &scratch)
            .env(
                "LIFT_DEPLOYMENT",
                settings
                    .get("IPHONEOS_DEPLOYMENT_TARGET")
                    .and_then(|v| v.as_str())
                    .unwrap_or(""),
            );
        let began = std::time::Instant::now();
        let result = hook.status().context("start project archive checks")?;
        w.tool_event("project archive checks", result, began)?;
        if !result.success() {
            let warning = result
                .code()
                .and_then(|code| release.inspect_warnings.get(&code.to_string()));
            match warning {
                Some(message) => w.event("inspect", &format!("Warning: {message}"))?,
                None => anyhow::bail!("project archive checks failed ({result})"),
            }
        }
    }
    clean(w, root, &commit)?;
    ensure!(
        fs::read_to_string(&w.manifest)? == config,
        "manifest changed during check"
    );
    ensure!(
        source_inputs == fingerprint(w, &release.inputs)?,
        "declared release inputs changed during check"
    );
    w.event("seal", "Sealing inspected archive")?;
    let digest = seal::digest(&archive)?;
    ensure!(
        digest == original_digest,
        "archive changed during inspection"
    );
    fs::rename(archive, w.dir.join("Release.xcarchive"))?;
    Ok(digest)
}
