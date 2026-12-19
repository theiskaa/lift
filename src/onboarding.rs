use crate::{
    library,
    project::{NumberPolicy, Project},
};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    env,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::NamedTempFile;
use uuid::Uuid;
use walkdir::WalkDir;

#[derive(Default, clap::Args)]
pub struct Options {
    /// Shared Xcode scheme to archive.
    #[arg(long)]
    pub scheme: Option<String>,
    /// Checkout-relative Xcode project or workspace.
    #[arg(long)]
    pub container: Option<PathBuf>,
    #[arg(long)]
    pub name: Option<String>,
    #[arg(long)]
    pub team: Option<String>,
    #[arg(long)]
    pub bundle: Option<String>,
    /// Checkout-relative shell script for the project's release checks.
    #[arg(long)]
    pub gate: Option<String>,
}
fn setting<'a>(objects: &'a Value, target: &Value, key: &str) -> Option<&'a str> {
    let list = target["buildConfigurationList"].as_str()?;
    let conf = objects[list]["buildConfigurations"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .map(|k| &objects[k])
        .find(|c| c["name"] == "Release")?;
    conf["buildSettings"][key]
        .as_str()
        .filter(|s| !s.is_empty() && !s.contains('$'))
}
struct Target {
    scheme: String,
    name: String,
    container: PathBuf,
    bundle: Option<String>,
    team: Option<String>,
    extensions: BTreeSet<String>,
}
fn workspace_projects(workspace: &Path) -> Result<BTreeSet<PathBuf>> {
    let content = fs::read_to_string(workspace.join("contents.xcworkspacedata"))?;
    let xml = roxmltree::Document::parse(&content)?;
    let base = workspace.parent().context("workspace has no parent")?;
    let mut projects = BTreeSet::new();
    for file in xml.descendants().filter(|n| n.has_tag_name("FileRef")) {
        let mut path = base.to_owned();
        let mut nodes: Vec<_> = file.ancestors().filter(|n| n.is_element()).collect();
        nodes.reverse();
        for node in nodes {
            if let Some((kind, component)) =
                node.attribute("location").and_then(|l| l.split_once(':'))
            {
                match kind {
                    "group" => path.push(component),
                    "container" | "self" => path = base.join(component),
                    "absolute" => path = PathBuf::from(component),
                    _ => continue,
                }
            }
        }
        if path.extension().is_some_and(|s| s == "xcodeproj")
            && let Ok(path) = path.canonicalize()
        {
            projects.insert(path);
        }
    }
    Ok(projects)
}
fn targets(root: &Path, opts: &Options) -> Result<Vec<Target>> {
    let flutter = root.join("pubspec.yaml").is_file() && root.join("ios").is_dir();
    let selected = opts
        .container
        .as_ref()
        .map(|p| root.join(p).canonicalize())
        .transpose()?;
    if let Some(p) = &selected {
        ensure!(
            p.starts_with(root),
            "Xcode container must be inside the checkout"
        );
    }
    let members = selected
        .as_ref()
        .filter(|p| p.extension().is_some_and(|s| s == "xcworkspace"))
        .map(|p| workspace_projects(p))
        .transpose()?;
    let mut found = vec![];
    let start = if flutter {
        root.join("ios")
    } else {
        root.to_owned()
    };
    let mut walk = WalkDir::new(start)
        .follow_links(false)
        .into_iter()
        .filter_entry(library::visible);
    while let Some(entry) = walk.next() {
        let e = entry?;
        let dir = e.path();
        if dir.extension().and_then(|s| s.to_str()) != Some("xcodeproj") || !e.file_type().is_dir()
        {
            continue;
        }
        walk.skip_current_dir();
        let sibling = dir.with_extension("xcworkspace");
        if selected
            .as_deref()
            .is_some_and(|p| p != dir && !members.as_ref().is_some_and(|m| m.contains(dir)))
        {
            continue;
        }
        let container = if let Some(p) = &selected {
            p.clone()
        } else if sibling.join("contents.xcworkspacedata").is_file()
            && workspace_projects(&sibling)?.contains(dir)
        {
            sibling
        } else {
            dir.to_owned()
        };
        ensure!(
            container.is_dir(),
            "Xcode container missing: {}",
            container.display()
        );
        let out = Command::new("/usr/bin/plutil")
            .args(["-convert", "json", "-o", "-"])
            .arg(dir.join("project.pbxproj"))
            .output()?;
        ensure!(
            out.status.success(),
            "cannot read {}",
            dir.join("project.pbxproj").display()
        );
        let parsed: Value = serde_json::from_slice(&out.stdout)?;
        let obj = &parsed["objects"];
        let project = &obj[parsed["rootObject"]
            .as_str()
            .context("Xcode project lacks root object")?];
        let ids = project["targets"]
            .as_array()
            .context("Xcode project lacks targets")?;
        for id in ids.iter().filter_map(Value::as_str) {
            let t = &obj[id];
            if t["productType"] != "com.apple.product-type.application" {
                continue;
            }
            let get = |key: &str| {
                setting(obj, t, key)
                    .or_else(|| setting(obj, project, key))
                    .map(str::to_owned)
            };
            if get("SDKROOT").is_some_and(|s| s != "iphoneos") {
                continue;
            }
            let name = t["name"].as_str().context("Xcode target lacks name")?;
            let mut schemes = BTreeSet::new();
            for base in BTreeSet::from([dir, container.as_path()]) {
                let folder = base.join("xcshareddata/xcschemes");
                if !folder.is_dir() {
                    continue;
                }
                for entry in fs::read_dir(folder)? {
                    let f = entry?.path();
                    if f.extension().is_none_or(|e| e != "xcscheme") {
                        continue;
                    }
                    let s = fs::read_to_string(&f)?;
                    let doc = roxmltree::Document::parse(&s)?;
                    if doc.descendants().any(|n| {
                        n.has_tag_name("BuildActionEntry")
                            && n.attribute("buildForArchiving") == Some("YES")
                            && n.descendants()
                                .any(|b| b.attribute("BlueprintIdentifier") == Some(id))
                    }) {
                        schemes.insert(f.file_stem().unwrap().to_string_lossy().into_owned());
                    }
                }
            }
            if schemes.is_empty() {
                schemes.insert(name.to_owned());
            }
            let mut extensions = BTreeSet::new();
            // Only extensions embedded in this app's copy phase belong to its release.
            for phase in t["buildPhases"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|k| &obj[k])
                .filter(|x| x["isa"] == "PBXCopyFilesBuildPhase")
            {
                for file in phase["files"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    if let Some(product) = obj[file]["fileRef"].as_str() {
                        for ext in ids
                            .iter()
                            .filter_map(Value::as_str)
                            .map(|k| &obj[k])
                            .filter(|x| {
                                x["productReference"] == product
                                    && x["productType"] == "com.apple.product-type.app-extension"
                            })
                        {
                            if let Some(bundle) = setting(obj, ext, "PRODUCT_BUNDLE_IDENTIFIER") {
                                extensions.insert(bundle.to_owned());
                            }
                        }
                    }
                }
            }
            let display = get("INFOPLIST_KEY_CFBundleDisplayName")
                .or_else(|| {
                    let file = get("INFOPLIST_FILE")?;
                    let file = dir.parent()?.join(file).canonicalize().ok()?;
                    if !file.starts_with(root) {
                        return None;
                    }
                    let plist = plist::Value::from_file(file).ok()?;
                    plist
                        .as_dictionary()?
                        .get("CFBundleDisplayName")?
                        .as_string()
                        .filter(|s| !s.contains('$') && !s.is_empty())
                        .map(str::to_owned)
                })
                .or_else(|| get("PRODUCT_NAME"))
                .unwrap_or_else(|| name.to_owned());
            for scheme in schemes {
                if opts.scheme.as_ref().is_none_or(|s| s == &scheme) {
                    found.push(Target {
                        scheme,
                        name: display.clone(),
                        container: container.strip_prefix(root)?.into(),
                        bundle: get("PRODUCT_BUNDLE_IDENTIFIER"),
                        team: get("DEVELOPMENT_TEAM"),
                        extensions: extensions.clone(),
                    });
                }
            }
        }
    }
    Ok(found)
}

pub fn draft(root: &Path, opts: &Options) -> Result<toml::Value> {
    let mut candidates = targets(root, opts)?;
    ensure!(
        !candidates.is_empty(),
        "no matching iOS app target; select its Xcode project and scheme with --container and --scheme"
    );
    if candidates.len() > 1 {
        bail!(
            "multiple archive targets; select --container and --scheme: {}",
            candidates
                .iter()
                .map(|c| format!("{} ({})", c.scheme, c.container.display()))
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
    let t = candidates.remove(0);
    let team = opts
        .team
        .clone()
        .or(t.team)
        .context("set --team to the Apple developer team")?;
    let bundle = opts
        .bundle
        .clone()
        .or(t.bundle)
        .context("set --bundle to the app's bundle ID")?;
    let id = library::destination_id(&team, &bundle)?.unwrap_or_else(|| Uuid::new_v4().to_string());
    let flutter = root.join("pubspec.yaml").is_file() && t.container.starts_with("ios");
    let name = opts.name.clone().unwrap_or_else(|| {
        if flutter && t.name == "Runner" {
            root.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        } else {
            t.name
        }
    });
    let gate = opts.gate.clone().or_else(|| {
        [
            "tool/checks.sh",
            "scripts/check.sh",
            "internal/scripts/check.sh",
        ]
        .into_iter()
        .find(|p| root.join(p).is_file())
        .map(str::to_owned)
    });
    let gate: Vec<String> = gate.into_iter().flat_map(|s| ["sh".into(), s]).collect();
    let key = if t.container.extension().is_some_and(|s| s == "xcworkspace") {
        "workspace"
    } else {
        "project"
    };
    let data = json!({
        "schema": 1, "id": id, "name": name,
        "apple": {"team": team, "bundle": bundle},
        "inspect": {"extensions": t.extensions},
        "build": {(key): t.container, "scheme": t.scheme, "flutter": flutter, "number": "git-count"},
        "release": {"gate": gate}
    });
    Ok(toml::Value::try_from(data)?)
}

pub(crate) fn current(path: &Path) -> Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Ok(m) => {
            ensure!(m.is_file(), "manifest must be a regular file");
            Ok(Some(fs::read_to_string(path)?))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
pub(crate) fn write_manifest(root: &Path, original: Option<&str>, new: &str) -> Result<()> {
    let dest = root.join("lift.toml");
    let mut tmp = NamedTempFile::new_in(root)?;
    if original.is_some() {
        tmp.as_file()
            .set_permissions(fs::metadata(&dest)?.permissions())?
    }
    tmp.write_all(new.as_bytes())?;
    tmp.as_file().sync_all()?;
    ensure!(
        current(&dest)?.as_deref() == original,
        "lift.toml changed during preview; retry the import"
    );
    if original.is_none() {
        tmp.persist_noclobber(&dest)?;
    } else {
        tmp.persist(&dest)?;
    }
    File::open(root)?.sync_all()?;
    Ok(())
}
#[derive(Serialize)]
pub struct Init {
    pub path: PathBuf,
    pub manifest: String,
    pub applied: bool,
}
pub fn init(root: &Path, opt: &Options, apply: bool) -> Result<Init> {
    let _lock = lock_for_apply(root, apply)?;
    let path = root.join("lift.toml");
    ensure!(current(&path)?.is_none(), "lift.toml already exists");
    let manifest = toml::to_string_pretty(&draft(root, opt)?)?;
    if apply {
        library::install(root, None, &manifest)?;
    }
    Ok(Init {
        path,
        manifest,
        applied: apply,
    })
}
pub(crate) fn lock_for_apply(root: &Path, apply: bool) -> Result<Option<File>> {
    if !apply {
        return Ok(None);
    }
    let lock = File::open(root)?;
    lock.lock()?;
    Ok(Some(lock))
}

#[derive(Serialize)]
pub struct Finding {
    pub phase: &'static str,
    pub ok: bool,
    pub detail: String,
}
#[derive(Serialize)]
pub struct Diagnosis {
    pub project: String,
    pub ready: bool,
    pub findings: Vec<Finding>,
}
pub fn doctor(manifest: &Path, root: &Path) -> Result<Diagnosis> {
    let p = Project::load(manifest)?;
    let mut findings = vec![];
    let mut check = |phase, ok, detail| findings.push(Finding { phase, ok, detail });
    let executable = |name: &str| {
        env::split_paths(&env::var_os("PATH").unwrap_or_default()).any(|d| {
            use std::os::unix::fs::PermissionsExt;
            fs::metadata(d.join(name))
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
    };
    check(
        "preflight",
        p.team().is_ok(),
        "Apple developer team in lift.toml".into(),
    );
    check(
        "preflight",
        Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["rev-parse", "--show-toplevel"])
            .output()
            .is_ok_and(|o| {
                o.status.success()
                    && PathBuf::from(String::from_utf8_lossy(&o.stdout).trim())
                        .canonicalize()
                        .ok()
                        == root.canonicalize().ok()
            }),
        "Use the Git checkout root".into(),
    );
    check(
        "archive",
        Command::new("/usr/bin/xcrun")
            .args(["--sdk", "iphoneos", "--show-sdk-path"])
            .output()
            .is_ok_and(|o| o.status.success()),
        "Xcode with an iOS SDK (select it with xcode-select)".into(),
    );
    let status = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["status", "--porcelain", "--untracked-files=normal"])
        .output();
    check(
        "preflight",
        status.is_ok_and(|o| o.status.success() && o.stdout.is_empty()),
        "Commit or remove working tree changes before a release check".into(),
    );
    let dir = manifest.parent().context("missing manifest directory")?;
    let expand = |name: &str| root.join(name.replace("{manifest}", &dir.to_string_lossy()));
    let command_ready = |cmd: &[String]| {
        let Some(program) = cmd.first() else {
            return false;
        };
        let command = if program.contains('/') {
            use std::os::unix::fs::PermissionsExt;
            fs::metadata(expand(program))
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        } else {
            executable(program)
        };
        command
            && (!matches!(
                program.as_str(),
                "sh" | "bash" | "swift" | "python3" | "/bin/sh" | "/bin/bash"
            ) || cmd
                .get(1)
                .is_some_and(|f| f.starts_with('-') || expand(f).is_file()))
    };
    let release = p.release.as_ref();
    let build = p.build.as_ref();
    check(
        "preflight",
        release.is_some() && build.is_some(),
        "Configure [release] and [build]".into(),
    );
    if let Some(r) = release {
        check(
            "gate",
            command_ready(&r.gate),
            format!(
                "Supply the project gate {}",
                r.gate
                    .get(1)
                    .or(r.gate.first())
                    .map(String::as_str)
                    .unwrap_or("in release.gate")
            ),
        );
        for args in &r.prepare {
            check(
                "prepare",
                command_ready(args),
                "Configured preparation command and script".into(),
            );
        }
        for file in &r.inputs {
            check(
                "preflight",
                expand(file).is_file(),
                format!("Declared input {file}"),
            );
        }
        if let Some(cmd) = &r.inspect {
            check(
                "inspect",
                command_ready(cmd),
                "Configured archive inspection hook".into(),
            );
        }
    }
    if let Some(b) = build {
        let container = b.project.as_ref().or(b.workspace.as_ref());
        let options = Options {
            scheme: Some(b.scheme.clone()),
            container: container.cloned(),
            ..Default::default()
        };
        let target = if container.is_some() && !(b.project.is_some() && b.workspace.is_some()) {
            targets(root, &options)
                .ok()
                .and_then(|mut v| if v.len() == 1 { v.pop() } else { None })
        } else {
            None
        };
        check(
            "archive",
            target.is_some(),
            format!("Xcode archive target for scheme {}", b.scheme),
        );
        if let Some(t) = target {
            check(
                "archive",
                t.bundle.as_deref().is_none_or(|s| s == p.apple.bundle)
                    && t.team
                        .as_deref()
                        .is_none_or(|s| p.apple.team.as_deref() == Some(s)),
                "App bundle and team agree with statically declared Xcode settings".into(),
            );
        }
        if b.flutter {
            let pin = b.flutter_version.as_deref();
            let installed = Command::new("flutter")
                .args(["--version", "--machine"])
                .current_dir("/")
                .output()
                .ok()
                .filter(|o| o.status.success())
                .and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok())
                .and_then(|v| v["frameworkVersion"].as_str().map(str::to_owned));
            check(
                "prepare",
                installed
                    .as_deref()
                    .is_some_and(|v| pin.is_none_or(|p| v == p)),
                format!(
                    "Flutter SDK (required {}, installed {})",
                    pin.unwrap_or("by project"),
                    installed.as_deref().unwrap_or("unavailable")
                ),
            );
        }
        if matches!(b.number, NumberPolicy::RemoteNext) {
            check(
                "number",
                release
                    .and_then(|r| r.latest.as_ref())
                    .is_some_and(|args| command_ready(args)),
                "Configure release.latest to query the highest Apple build".into(),
            );
        } else {
            check(
                "number",
                Command::new("git")
                    .arg("-C")
                    .arg(root)
                    .args(["rev-parse", "--is-shallow-repository"])
                    .output()
                    .is_ok_and(|o| o.status.success() && o.stdout == b"false\n"),
                "git-count requires full Git history".into(),
            );
        }
        let mut inputs = std::collections::BTreeMap::new();
        if let Some(path) = release.and_then(|r| r.env_file.as_ref()) {
            let path = root.join(path);
            if path.exists() {
                let parsed = dotenvy::from_path_iter(&path)
                    .ok()
                    .and_then(|i| i.collect::<std::result::Result<Vec<_>, _>>().ok());
                check(
                    "preflight",
                    parsed.is_some(),
                    "Parse local environment file".into(),
                );
                inputs.extend(parsed.unwrap_or_default());
            }
        }
        let val = |k: &str| {
            env::var(k)
                .ok()
                .or_else(|| inputs.get(k).cloned())
                .filter(|v| !v.is_empty())
        };
        for key in b
            .dart_defines
            .iter()
            .chain(
                release
                    .into_iter()
                    .flat_map(|r| r.latest_env.iter().chain(&r.inspect_env)),
            )
            .collect::<BTreeSet<_>>()
        {
            check(
                "inputs",
                val(key).is_some(),
                format!("Set local input {key}"),
            );
        }
        if let Some(s) = &b.provisioning {
            for key in [&s.key_id_env, &s.issuer_env] {
                check(
                    "signing",
                    val(key).is_some(),
                    format!("Set local signing reference {key}"),
                );
            }
            let dir = s
                .key_dir_env
                .as_deref()
                .and_then(val)
                .map(PathBuf::from)
                .or_else(|| {
                    env::var_os("HOME")
                        .map(|h| PathBuf::from(h).join(".appstoreconnect/private_keys"))
                });
            let present = dir.zip(val(&s.key_id_env)).is_some_and(|(d, id)| {
                id.chars().all(|c| c.is_ascii_alphanumeric())
                    && d.join(format!("AuthKey_{id}.p8")).is_file()
            });
            check(
                "signing",
                present,
                "App Store Connect key file for the configured key ID".into(),
            );
        }
    }
    if let Some(m) = p.migration {
        for item in m.review {
            check("migration", false, item);
        }
    }
    Ok(Diagnosis {
        project: p.name,
        ready: findings.iter().all(|f| f.ok),
        findings,
    })
}
