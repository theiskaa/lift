use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fs,
    path::{Component, Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::project::Project;

#[derive(Serialize)]
pub struct Inspection {
    pub archive: PathBuf,
    pub team: String,
    pub app: Bundle,
    pub extensions: Vec<Bundle>,
}

#[derive(Serialize)]
pub struct Bundle {
    #[serde(skip)]
    pub(crate) path: PathBuf,
    pub id: String,
    pub version: String,
    pub build: String,
    pub executable: String,
    pub minimum_os: Option<String>,
    pub symbol_uuids: BTreeMap<String, Uuid>,
}

#[derive(Deserialize)]
struct ArchiveInfo {
    #[serde(rename = "ApplicationProperties")]
    app: Properties,
}

#[derive(Deserialize)]
struct Properties {
    #[serde(rename = "ApplicationPath")]
    path: PathBuf,
    #[serde(rename = "CFBundleIdentifier")]
    id: String,
    #[serde(rename = "CFBundleShortVersionString")]
    version: String,
    #[serde(rename = "CFBundleVersion")]
    build: String,
    #[serde(rename = "Team")]
    team: String,
}

#[derive(Deserialize)]
struct BundleInfo {
    #[serde(rename = "CFBundleIdentifier")]
    id: String,
    #[serde(rename = "CFBundleShortVersionString")]
    version: String,
    #[serde(rename = "CFBundleVersion")]
    build: String,
    #[serde(rename = "CFBundleExecutable")]
    executable: String,
    #[serde(rename = "CFBundleSupportedPlatforms")]
    platforms: Vec<String>,
    #[serde(rename = "MinimumOSVersion")]
    minimum_os: Option<String>,
}

fn inside(root: &Path, path: &Path) -> Result<PathBuf> {
    let real = path
        .canonicalize()
        .with_context(|| format!("locate {}", path.display()))?;
    ensure!(
        real.starts_with(root),
        "{} resolves outside the archive",
        path.display()
    );
    Ok(real)
}

fn uuid_map(binary: &Path) -> Result<BTreeMap<String, Uuid>> {
    let out = Command::new("/usr/bin/dwarfdump")
        .arg("--uuid")
        .arg(binary)
        .output()
        .context("run dwarfdump (install the Xcode command line tools)")?;
    ensure!(
        out.status.success(),
        "dwarfdump failed for {}: {}",
        binary.display(),
        String::from_utf8_lossy(&out.stderr).trim()
    );
    let text = std::str::from_utf8(&out.stdout)?;
    let mut uuids = BTreeMap::new();
    for line in text.lines().filter(|line| !line.is_empty()) {
        let mut fields = line.split_whitespace();
        ensure!(
            fields.next() == Some("UUID:"),
            "unexpected dwarfdump output for {}",
            binary.display()
        );
        let uuid = fields
            .next()
            .context("missing Mach-O UUID")?
            .parse::<Uuid>()?;
        let arch = fields
            .next()
            .and_then(|s| s.strip_prefix('('))
            .and_then(|s| s.strip_suffix(')'))
            .filter(|s| !s.is_empty())
            .context("missing Mach-O architecture")?;
        ensure!(
            uuids.insert(arch.to_owned(), uuid).is_none(),
            "duplicate UUID entry for architecture {arch}"
        );
    }
    ensure!(!uuids.is_empty(), "no Mach-O UUIDs in {}", binary.display());
    Ok(uuids)
}

fn read_bundle(root: &Path, path: &Path) -> Result<Bundle> {
    let info_path = inside(root, &path.join("Info.plist"))?;
    let info: BundleInfo =
        plist::from_file(&info_path).with_context(|| format!("read {}", info_path.display()))?;
    ensure!(
        [&info.id, &info.build, &info.version]
            .iter()
            .all(|s| !s.trim().is_empty()),
        "empty bundle identity, version or build in {}",
        info_path.display()
    );
    ensure!(
        info.platforms.iter().any(|platform| platform == "iPhoneOS"),
        "{} is not an iOS device bundle (platforms: {:?})",
        info.id,
        info.platforms
    );
    let executable = Path::new(&info.executable);
    ensure!(
        executable.file_name() == Some(executable.as_os_str()),
        "invalid CFBundleExecutable in {}",
        info_path.display()
    );
    let binary = inside(root, &path.join(executable))?;
    let name = path
        .file_name()
        .context("bundle has no filename")?
        .to_string_lossy();
    let symbols = inside(
        root,
        &root
            .join("dSYMs")
            .join(format!("{name}.dSYM/Contents/Resources/DWARF"))
            .join(executable),
    )?;
    let symbol_uuids = uuid_map(&binary)?;
    ensure!(
        symbol_uuids == uuid_map(&symbols)?,
        "dSYM UUID mismatch for {} ({})",
        info.id,
        symbols.display()
    );
    Ok(Bundle {
        path: path.to_owned(),
        id: info.id,
        version: info.version,
        build: info.build,
        executable: info.executable,
        minimum_os: info.minimum_os,
        symbol_uuids,
    })
}

pub fn inspect(path: &Path, project: Option<&Project>) -> Result<Inspection> {
    let root = path
        .canonicalize()
        .with_context(|| format!("locate archive {}", path.display()))?;
    let info = inside(&root, &root.join("Info.plist"))?;
    let metadata: ArchiveInfo = plist::from_file(&info)
        .with_context(|| format!("read archive metadata {}", info.display()))?;
    let props = metadata.app;
    let parts: Vec<_> = props.path.components().collect();
    ensure!(
        matches!(parts.as_slice(), [Component::Normal(dir), Component::Normal(_)] if *dir == OsStr::new("Applications"))
            && props.path.extension() == Some(OsStr::new("app")),
        "unsupported ApplicationPath: {}",
        props.path.display()
    );
    let app_path = inside(&root, &root.join("Products").join(&props.path))?;
    let app = read_bundle(&root, &app_path)?;
    ensure!(
        app.id == props.id && app.version == props.version && app.build == props.build,
        "archive metadata expects {} {} ({}), app contains {} {} ({})",
        props.id,
        props.version,
        props.build,
        app.id,
        app.version,
        app.build
    );
    ensure!(!props.team.trim().is_empty(), "archive has no Apple team");
    let mut extensions = Vec::new();
    let plugins = app_path.join("PlugIns");
    if plugins.try_exists()? {
        for entry in fs::read_dir(inside(&root, &plugins)?)? {
            let path = entry?.path();
            if path.extension() == Some(OsStr::new("appex")) {
                let extension = read_bundle(&root, &path)?;
                ensure!(
                    extension.version == app.version && extension.build == app.build,
                    "extension {} is {} ({}), expected {} ({})",
                    extension.id,
                    extension.version,
                    extension.build,
                    app.version,
                    app.build
                );
                extensions.push(extension);
            }
        }
    }
    extensions.sort_by(|a, b| a.id.cmp(&b.id));
    let found: BTreeSet<_> = extensions.iter().map(|ext| ext.id.clone()).collect();
    ensure!(
        found.len() == extensions.len(),
        "duplicate extension bundle ID"
    );
    if let Some(p) = project {
        ensure!(
            app.id == p.apple.bundle,
            "expected bundle {}, found {}",
            p.apple.bundle,
            app.id
        );
        if let Some(team) = &p.apple.team {
            ensure!(
                *team == props.team,
                "expected team {team}, found {}",
                props.team
            );
        }
        for (label, expected, actual) in [
            ("version", &p.inspect.version, &app.version),
            ("build", &p.inspect.build, &app.build),
        ] {
            if let Some(expected) = expected {
                ensure!(
                    expected == actual,
                    "expected {label} {expected}, found {actual}"
                );
            }
        }
        if let Some(expected) = &p.inspect.extensions {
            ensure!(
                *expected == found,
                "extension set differs: missing {:?}, unexpected {:?}",
                expected.difference(&found).collect::<Vec<_>>(),
                found.difference(expected).collect::<Vec<_>>()
            );
        }
    }
    Ok(Inspection {
        archive: root,
        team: props.team,
        app,
        extensions,
    })
}
