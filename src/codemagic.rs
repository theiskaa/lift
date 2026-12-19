use crate::{
    library,
    onboarding::{self, Options},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_yaml_ng::Value as Yaml;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use toml::Value;
use toml_edit::{DocumentMut, Item, Table};

type Fields = BTreeMap<String, Value>;
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
struct Source {
    data: Vec<u8>,
    file: String,
    commit: Option<String>,
}
fn source(root: &Path, reference: Option<&str>) -> Result<Source> {
    if let Some(reference) = reference {
        let git = |args: &[&str]| Command::new("git").arg("-C").arg(root).args(args).output();
        let out = git(&[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{reference}^{{commit}}"),
        ])?;
        ensure!(out.status.success(), "cannot resolve Git ref {reference}");
        let commit = String::from_utf8(out.stdout)?.trim().to_owned();
        let prefix = git(&["rev-parse", "--show-prefix"])?;
        ensure!(prefix.status.success(), "cannot locate the checkout");
        let prefix = String::from_utf8(prefix.stdout)?;
        for file in ["codemagic.yaml", "codemagic.yml"] {
            let o = git(&["show", &format!("{commit}:{}{file}", prefix.trim_end())])?;
            if o.status.success() {
                return Ok(Source {
                    data: o.stdout,
                    file: file.into(),
                    commit: Some(commit),
                });
            }
        }
    } else {
        for file in ["codemagic.yaml", "codemagic.yml"] {
            let path = root.join(file);
            if path.is_file() {
                ensure!(
                    path.canonicalize()?.starts_with(root),
                    "Codemagic YAML resolves outside project"
                );
                return Ok(Source {
                    data: fs::read(path)?,
                    file: file.into(),
                    commit: None,
                });
            }
        }
    }
    bail!(
        "no Codemagic YAML here; use --ref for a historical file, or lift init for a Workflow Editor project"
    )
}
#[derive(Serialize)]
pub struct ItemReport {
    pub location: String,
    pub disposition: &'static str,
    pub detail: String,
}
#[derive(Serialize)]
pub struct Conflict {
    pub field: String,
    pub local: Option<Value>,
    pub proposed: Option<Value>,
}
#[derive(Serialize)]
pub struct Report {
    pub workflow: String,
    pub workflows: Vec<String>,
    pub source: String,
    pub commit: Option<String>,
    pub source_sha256: String,
    pub target_sha256: String,
    pub path: PathBuf,
    pub items: Vec<ItemReport>,
    pub changes: Vec<String>,
    pub proposed: BTreeMap<String, Value>,
    pub conflicts: Vec<Conflict>,
    pub applied: bool,
    pub unchanged: bool,
}
#[derive(Serialize, Deserialize)]
struct Provenance {
    workflow: String,
    source: String,
    source_sha256: String,
    commit: Option<String>,
    generated: Fields,
}
#[derive(Default)]
struct Translation {
    items: Vec<ItemReport>,
    fields: Fields,
    review: Vec<String>,
}
impl Translation {
    fn item(&mut self, loc: &str, kind: &'static str, detail: &str) {
        self.items.push(ItemReport {
            location: loc.to_owned(),
            disposition: kind,
            detail: detail.to_owned(),
        });
    }
    fn review(&mut self, loc: &str, value: &Yaml, kind: &'static str, msg: &str) -> Result<()> {
        let stamp = hash(serde_yaml_ng::to_string(value)?.as_bytes());
        self.review.push(format!("{loc} ({}): {msg}", &stamp[..8]));
        self.item(loc, kind, msg);
        Ok(())
    }
    fn field<T: Serialize>(&mut self, key: &str, value: T) -> Result<()> {
        self.fields.insert(key.into(), Value::try_from(value)?);
        Ok(())
    }
}
fn repo_script(script: &str) -> Option<&str> {
    let path = script
        .strip_prefix("./")
        .or_else(|| script.strip_prefix("sh "))?
        .trim_start_matches("./");
    (path.ends_with(".sh")
        && !path.starts_with('/')
        && !path
            .split('/')
            .any(|s| s.is_empty() || s == ".." || s == ".")
        && path
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/-_.".contains(&c)))
    .then_some(path)
}
fn scripts(t: &mut Translation, value: &Yaml) -> Result<()> {
    let entries = value
        .as_sequence()
        .context("workflow scripts must be a list")?;
    let mut gate = None;
    let mut prepare = vec![];
    let mut defines = BTreeSet::new();
    for (index, entry) in entries.iter().enumerate() {
        let location = format!("scripts[{index}]");
        if entry.as_mapping().is_some_and(|m| {
            m.keys()
                .any(|k| !matches!(k.as_str(), Some("name" | "script")))
        }) {
            t.review(
                &location,
                entry,
                "review",
                "Review this script's extra execution settings and conditions.",
            )?;
            continue;
        }
        let text = entry
            .as_str()
            .or_else(|| entry.get("script").and_then(Yaml::as_str));
        let Some(text) = text.map(str::trim) else {
            t.review(
                &location,
                entry,
                "review",
                "Review this script in the original YAML.",
            )?;
            continue;
        };
        if text == "flutter pub get" && index == 0 {
            t.item(
                &location,
                "translated",
                "Resolve packages in the private Flutter checkout.",
            );
            t.field("build.flutter", true)?;
            continue;
        }
        if let Some(path) = repo_script(text) {
            let filename = Path::new(path).file_name().and_then(|n| n.to_str());
            let command = if text.starts_with("sh ") {
                vec!["sh".to_owned(), path.to_owned()]
            } else {
                vec![format!("./{path}")]
            };
            if matches!(filename, Some("checks.sh" | "check.sh" | "test.sh"))
                && gate.is_none()
                && prepare.is_empty()
            {
                gate = Some(command);
                t.item(&location, "repo_command", &format!("Release gate: {path}"));
            } else if gate.is_some()
                && matches!(filename, Some("fetch.sh" | "prepare.sh" | "bootstrap.sh"))
            {
                prepare.push(command);
                t.item(&location, "repo_command", &format!("Preparation: {path}"));
            } else {
                t.review(
                    &location,
                    entry,
                    "review",
                    "Choose the local phase and order for this repository script.",
                )?;
            }
            continue;
        }
        if matches!(
            text,
            "keychain initialize" | "keychain add-certificates" | "xcode-project use-profiles"
        ) || text.starts_with("app-store-connect fetch-signing-files ")
        {
            t.review(
                &location,
                entry,
                "local_setup",
                "Configure local signing for the app and its extensions.",
            )?;
            continue;
        }
        for line in text.lines().map(str::trim).filter(|l| !l.starts_with('#')) {
            if line.contains(
                "app-store-connect get-latest-build-number --all-versions --platform IOS ",
            ) {
                t.field("build.number", "remote-next")?;
                t.item(
                    &location,
                    "translated",
                    "Configure release.latest to query the highest Apple build across versions.",
                );
            }
            let def = line
                .trim_end_matches('\\')
                .trim()
                .strip_prefix("--dart-define=")
                .and_then(|v| v.split_once('='));
            if let Some((key, value)) = def
                && !key.is_empty()
                && key
                    .bytes()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
                && value.trim_matches('"') == format!("${key}")
            {
                defines.insert(key.to_owned());
            }
        }
        t.review(
            &location,
            entry,
            "review",
            "Review the original shell and its inputs before accepting the local build.",
        )?;
    }
    if let Some(gate) = gate {
        t.field("release.gate", gate)?;
    } else {
        t.review(
            "scripts",
            value,
            "review",
            "Select a local release gate for this workflow.",
        )?;
    }
    if !prepare.is_empty() {
        t.field("release.prepare", prepare)?;
    }
    if !defines.is_empty() {
        t.field("build.dart_defines", defines)?;
    }
    Ok(())
}

fn environment(t: &mut Translation, value: &Yaml) -> Result<()> {
    for (key, value) in value
        .as_mapping()
        .context("environment must be a mapping")?
    {
        let key = key.as_str().context("invalid environment key")?;
        let location = format!("environment.{key}");
        let pin = value.as_str().filter(|text| {
            let parts: Vec<_> = text.split('.').collect();
            parts.len() == 3
                && parts
                    .iter()
                    .all(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
        });
        match (key, pin) {
            ("flutter", Some(pin)) => {
                t.field("build.flutter", true)?;
                t.field("build.flutter_version", pin)?;
                let detail = format!(
                    "Require Flutter {pin} exactly. A local minimum-version check can accept a different SDK."
                );
                t.item(&location, "translated", &detail);
            }
            ("xcode", _) if value.as_str() == Some("latest") => {
                t.item(
                    &location,
                    "local_setup",
                    "Use the active local Xcode installation and check its version.",
                );
            }
            _ => {
                let detail = "Map the cloud environment to local tools or named inputs. Values stay in the source.";
                t.review(&location, value, "local_setup", detail)?;
            }
        }
    }
    Ok(())
}

fn translate(workflow: &Yaml) -> Result<Translation> {
    let mut translation = Translation::default();
    let map = workflow
        .as_mapping()
        .context("workflow must be a mapping")?;
    if !map.contains_key("triggering") {
        translation.item(
            "triggering",
            "translated",
            "Manual workflow. Lift starts it on request.",
        );
    }
    if !map.contains_key("scripts") {
        translation.review(
            "scripts",
            &Yaml::Null,
            "review",
            "Select a local release gate for this workflow.",
        )?;
    }
    for (key, value) in map {
        let key = key.as_str().context("invalid workflow key")?;
        match key {
            "name" | "instance_type" => translation.item(key,"reviewed","Cloud runner metadata. Lift runs on this Mac."),
            "max_build_duration" => translation.item(key,"reviewed","The Codemagic time limit applies only to the cloud runner."),
            "scripts" => scripts(&mut translation,value)?,
            "environment" => environment(&mut translation,value)?,
            "artifacts" => translation.item(key,"reviewed","Original artifact patterns stay in the YAML. Lift check retains the inspected xcarchive."),
            "integrations" => translation.review(key,value,"local_setup","Bind the integration to a local credential profile.")?,
            "publishing" => translation.review(key,value,"review","Review publishing actions and destinations before delivery.")?,
            "triggering" | "when" => translation.review(key,value,"review","Review cloud triggers and conditions before enabling releases.")?,
            _ => translation.review(key,value,"review","Unsupported workflow setting. Review the original YAML.")?,
        }
    }
    let review = std::mem::take(&mut translation.review);
    translation.field("migration.review", review)?;
    Ok(translation)
}

fn read_field<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    key.split('.').try_fold(v, |v, k| v.get(k))
}
fn item(value: &Value) -> Result<Item> {
    let mut values = toml::Table::new();
    values.insert("value".into(), value.clone());
    Ok(toml::to_string(&values)?.parse::<DocumentMut>()?["value"].clone())
}
fn set(doc: &mut DocumentMut, key: &str, value: Option<&Value>) -> Result<()> {
    let parts: Vec<_> = key.split('.').collect();
    let mut t = doc.as_item_mut();
    for part in &parts[..parts.len() - 1] {
        if t.get(part).is_none() {
            if value.is_none() {
                return Ok(());
            }
            let table = t
                .as_table_like_mut()
                .context("manifest section is not a table")?;
            table.insert(part, Item::Table(Table::new()));
        }
        t = t.get_mut(part).context("invalid manifest section")?;
    }
    let table = t
        .as_table_like_mut()
        .context("manifest section is not a table")?;
    let last = parts.last().unwrap();
    match value {
        Some(v) => {
            table.insert(last, item(v)?);
        }
        None => {
            table.remove(last);
        }
    }
    Ok(())
}

#[derive(Default, clap::Args)]
pub struct ImportOptions {
    /// Name under workflows in codemagic.yaml.
    #[arg(long)]
    pub workflow: Option<String>,
    /// Read YAML from this Git revision.
    #[arg(long = "ref")]
    pub reference: Option<String>,
    #[arg(long)]
    pub apply: bool,
    /// Require the source digest printed by an earlier preview.
    #[arg(long)]
    pub expect_source: Option<String>,
    /// Require the target digest (or "absent") printed by an earlier preview.
    #[arg(long)]
    pub expect_target: Option<String>,
    /// Keep the current value of this conflicting field. Repeat per field.
    #[arg(long, value_name = "FIELD")]
    pub keep_local: Vec<String>,
    /// Apply the proposed value for this conflicting field. Repeat per field.
    #[arg(long, value_name = "FIELD")]
    pub take_import: Vec<String>,
    #[command(flatten)]
    pub project: Options,
}

fn workflow_document(data: &[u8]) -> Result<(Yaml, Vec<String>)> {
    let mut yaml: Yaml =
        serde_yaml_ng::from_slice(data).map_err(|_| anyhow::anyhow!("invalid Codemagic YAML"))?;
    yaml.apply_merge().context("resolve YAML merges")?;
    let workflows = yaml
        .get("workflows")
        .and_then(Yaml::as_mapping)
        .context("no workflows in Codemagic YAML")?;
    let names: Vec<String> = workflows
        .keys()
        .map(|s| {
            s.as_str()
                .map(str::to_owned)
                .context("invalid workflow name")
        })
        .collect::<Result<_>>()?;
    Ok((yaml, names))
}

pub fn workflow_names(root: &Path) -> Result<Vec<String>> {
    let src = source(root, None)?;
    Ok(workflow_document(&src.data)?.1)
}

pub fn import(root: &Path, options: &ImportOptions) -> Result<Report> {
    let _lock = onboarding::lock_for_apply(root, options.apply)?;
    let src = source(root, options.reference.as_deref())?;
    let digest = hash(&src.data);
    let (yaml, names) = workflow_document(&src.data)?;
    let workflows = &yaml["workflows"];
    let wf = options
        .workflow
        .as_deref()
        .or_else(|| {
            if names.len() == 1 {
                Some(&names[0])
            } else {
                None
            }
        })
        .with_context(|| format!("select --workflow from {}", names.join(", ")))?;
    let mut trans = translate(
        workflows
            .get(wf)
            .with_context(|| format!("unknown workflow; choose {}", names.join(", ")))?,
    )?;
    for key in yaml
        .as_mapping()
        .context("invalid YAML root")?
        .keys()
        .filter_map(Yaml::as_str)
        .filter(|k| !matches!(*k, "workflows" | "definitions"))
    {
        let msg = format!("Review top-level {key} in the original YAML.");
        trans.item(key, "review", &msg);
        trans
            .fields
            .get_mut("migration.review")
            .unwrap()
            .as_array_mut()
            .unwrap()
            .push(Value::String(msg));
    }
    let path = root.join("lift.toml");
    let current = onboarding::current(&path)?;
    let target_sha = current
        .as_ref()
        .map(|s| hash(s.as_bytes()))
        .unwrap_or_else(|| "absent".into());
    ensure!(
        options.expect_source.as_ref().is_none_or(|s| s == &digest),
        "source changed since preview"
    );
    ensure!(
        options
            .expect_target
            .as_ref()
            .is_none_or(|s| s == &target_sha),
        "target changed since preview"
    );
    let initial = match &current {
        Some(s) => s.clone(),
        None => toml::to_string_pretty(&onboarding::draft(root, &options.project)?)?,
    };
    crate::project::Project::parse(&initial)?;
    let local: Value = toml::from_str(&initial)?;
    let previous: Option<Provenance> = read_field(&local, "migration.codemagic")
        .cloned()
        .map(Value::try_into)
        .transpose()?;
    if let Some(p) = &previous {
        ensure!(
            p.workflow == wf,
            "this manifest already imports workflow {}; choose its original workflow",
            p.workflow
        );
    }
    let mut report = Report {
        workflow: wf.into(),
        workflows: names.clone(),
        source: src.file.clone(),
        commit: src.commit.clone(),
        source_sha256: digest.clone(),
        target_sha256: target_sha,
        path: path.clone(),
        items: trans.items,
        changes: vec![],
        proposed: trans.fields.clone(),
        conflicts: vec![],
        applied: false,
        unchanged: false,
    };
    if previous.as_ref().is_some_and(|p| p.source_sha256 == digest) {
        report.unchanged = true;
        return Ok(report);
    }
    let mut doc = initial.parse::<DocumentMut>()?;
    // Inventory-only manifests from the first release have identity but no build settings.
    if local.get("build").is_none() {
        let detected = onboarding::draft(root, &options.project)?;
        ensure!(
            local["apple"]["bundle"] == detected["apple"]["bundle"]
                && local["apple"]
                    .get("team")
                    .is_none_or(|t| t == &detected["apple"]["team"]),
            "selected Xcode target does not match this manifest's destination"
        );
        for (key, value) in detected["build"]
            .as_table()
            .context("missing detected build settings")?
        {
            let field = format!("build.{key}");
            set(&mut doc, &field, Some(value))?;
            if !trans.fields.contains_key(&field) {
                report.changes.push(field);
            }
        }
    }
    if local.get("release").is_none() && !trans.fields.contains_key("release.gate") {
        set(&mut doc, "release.gate", Some(&Value::Array(vec![])))?;
        report.changes.push("release.gate".into());
    }
    let empty = Fields::new();
    let base = previous.as_ref().map(|p| &p.generated).unwrap_or(&empty);
    let mut keep: BTreeSet<_> = options.keep_local.iter().cloned().collect();
    let mut take: BTreeSet<_> = options.take_import.iter().cloned().collect();
    ensure!(keep.is_disjoint(&take), "choose one resolution per field");
    for key in base
        .keys()
        .chain(trans.fields.keys())
        .collect::<BTreeSet<_>>()
    {
        let before = base.get(key);
        let now = read_field(&local, key);
        let proposed = trans.fields.get(key);
        if now == proposed || (previous.is_some() && before == proposed) {
            continue;
        }
        if current.is_some() && now != before && !take.remove(key) {
            if keep.remove(key) {
                continue;
            }
            report.conflicts.push(Conflict {
                field: key.clone(),
                local: now.cloned(),
                proposed: proposed.cloned(),
            });
            continue;
        }
        set(&mut doc, key, proposed)?;
        report.changes.push(key.clone());
    }
    ensure!(
        keep.is_empty() && take.is_empty(),
        "a selected field has no conflict; preview again"
    );
    if !report.conflicts.is_empty() {
        return Ok(report);
    }
    let provenance = Provenance {
        workflow: wf.into(),
        source: src.file,
        source_sha256: digest.clone(),
        commit: src.commit,
        generated: trans.fields,
    };
    let prov = toml::to_string(&provenance)?
        .parse::<DocumentMut>()?
        .into_item();
    if !doc.contains_key("migration") {
        doc["migration"] = Item::Table(Table::new());
    }
    doc["migration"]
        .as_table_like_mut()
        .context("migration must be a TOML table")?
        .insert("codemagic", prov);
    let rendered = doc.to_string();
    crate::project::Project::parse(&rendered)?;
    if options.apply {
        let again = source(root, options.reference.as_deref())?;
        ensure!(
            hash(&again.data) == digest && again.commit == report.commit,
            "Codemagic source changed during import; retry"
        );
        library::install(root, current.as_deref(), &rendered)?;
        report.applied = true;
    }
    Ok(report)
}
