use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use chrono::NaiveDateTime;
use serde::Serialize;
use uuid::Uuid;

#[derive(Clone, Serialize)]
pub struct Receipt {
    pub version: String,
    pub build: String,
    pub commit: String,
    /// Both legacy writers used the source Mac's local wall clock without an offset.
    pub uploaded_local: String,
    pub delivery: Option<String>,
    pub ipa: Option<PathBuf>,
    pub source: PathBuf,
    pub line: usize,
}

impl Receipt {
    pub fn identity(&self) -> (String, String) {
        (self.version.clone(), self.build.clone())
    }
}

pub fn read_history(file: &Path) -> Result<Vec<Receipt>> {
    let source = file
        .canonicalize()
        .with_context(|| format!("locate {}", file.display()))?;
    let data = fs::read_to_string(&source).with_context(|| format!("read {}", source.display()))?;
    let mut rows = data
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty());
    let (_, header) = rows.next().context("empty history file")?;
    let columns: Vec<_> = header.trim_start_matches('#').trim().split('\t').collect();
    ensure!(
        columns.len() == columns.iter().collect::<BTreeSet<_>>().len(),
        "duplicate history column"
    );
    for key in ["uploaded", "version", "build", "commit"] {
        ensure!(columns.contains(&key), "missing history column {key}");
    }
    rows.filter(|(_, line)| !line.starts_with('#'))
        .map(|(index, line)| {
            let parse = || -> Result<Receipt> {
                let values: Vec<_> = line.split('\t').collect();
                ensure!(
                    values.len() == columns.len(),
                    "expected {} fields, found {}",
                    columns.len(),
                    values.len()
                );
                let fields: BTreeMap<_, _> = columns.iter().copied().zip(values).collect();
                let uploaded = fields["uploaded"];
                NaiveDateTime::parse_from_str(uploaded, "%Y-%m-%d %H:%M:%S")
                    .context("invalid local upload time")?;
                for key in ["version", "build"] {
                    ensure!(
                        fields[key]
                            .split('.')
                            .all(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())),
                        "invalid {key}"
                    );
                }
                let commit = fields["commit"];
                ensure!(
                    matches!(commit.len(), 40 | 64)
                        && commit.bytes().all(|c| c.is_ascii_hexdigit()),
                    "invalid full commit hash"
                );
                let delivery = fields
                    .get("delivery")
                    .copied()
                    .filter(|id| !id.is_empty() && *id != "unknown")
                    .map(|id| Uuid::parse_str(id).map(|v| v.to_string()))
                    .transpose()
                    .context("invalid delivery UUID")?;
                let ipa = fields
                    .get("ipa")
                    .copied()
                    .filter(|p| !p.is_empty())
                    .map(|p| source.parent().unwrap().join(p));
                Ok(Receipt {
                    version: fields["version"].into(),
                    build: fields["build"].into(),
                    commit: commit.to_ascii_lowercase(),
                    uploaded_local: uploaded.into(),
                    delivery,
                    ipa,
                    source: source.clone(),
                    line: index + 1,
                })
            };
            parse().with_context(|| format!("{}:{}", source.display(), index + 1))
        })
        .collect()
}

#[derive(Default, Serialize)]
pub struct ImportSummary {
    pub applied: bool,
    pub added: usize,
    pub enriched: usize,
    pub unchanged: usize,
}

/// Overlay inputs in order so duplicates within a TSV follow the same rules as a later import.
pub fn reconcile(
    existing: Vec<Receipt>,
    incoming: &[Receipt],
) -> Result<(ImportSummary, Vec<Receipt>)> {
    let mut records = BTreeMap::new();
    let mut deliveries = BTreeMap::new();
    for record in existing {
        if let Some(id) = &record.delivery {
            deliveries.insert(id.clone(), record.identity());
        }
        records.insert(record.identity(), record);
    }
    let mut changed = BTreeSet::new();
    let mut summary = ImportSummary::default();
    for record in incoming {
        let key = record.identity();
        let location = format!("{}:{}", record.source.display(), record.line);
        if let Some(id) = &record.delivery {
            if let Some(owner) = deliveries.get(id) {
                ensure!(
                    owner == &key,
                    "{location}: delivery {id} already belongs to {} ({})",
                    owner.0,
                    owner.1
                );
            }
            deliveries.insert(id.clone(), key.clone());
        }
        if let Some(known) = records.get_mut(&key) {
            ensure!(
                known.commit == record.commit && known.uploaded_local == record.uploaded_local,
                "{location}: conflicting commit or timestamp for {} ({})",
                key.0,
                key.1
            );
            if let (Some(old), Some(new)) = (&known.delivery, &record.delivery) {
                ensure!(
                    old == new,
                    "{location}: conflicting delivery for {} ({})",
                    key.0,
                    key.1
                );
            }
            if (known.delivery.is_none() && record.delivery.is_some())
                || (known.ipa.is_none() && record.ipa.is_some())
            {
                known.delivery = known.delivery.clone().or_else(|| record.delivery.clone());
                known.ipa = known.ipa.clone().or_else(|| record.ipa.clone());
                summary.enriched += 1;
                changed.insert(key);
            } else {
                summary.unchanged += 1;
            }
        } else {
            records.insert(key.clone(), record.clone());
            changed.insert(key);
            summary.added += 1;
        }
    }
    Ok((
        summary,
        changed
            .into_iter()
            .map(|key| records.remove(&key).unwrap())
            .collect(),
    ))
}
