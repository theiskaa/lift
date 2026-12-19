//! Short IDs used in terminal views. JSON and storage always use the original IDs.
use crate::{library, store};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::Connection;
use uuid::Uuid;

pub enum Kind {
    Project,
    Check,
}

pub struct Ids(Vec<(String, Uuid)>);

pub fn is_prefix(s: &str) -> bool {
    (8..32).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Ids {
    pub fn load(kind: Kind) -> Result<Self> {
        let db = store::reader(&store::db_path()?)?;
        let version = store::version(&db)?;
        let sql = match kind {
            Kind::Project if version >= 3 => {
                "SELECT id,coalesce((SELECT target FROM aliases WHERE old=id),id) FROM (SELECT id FROM projects UNION SELECT project FROM checkouts UNION SELECT old FROM aliases UNION SELECT target FROM aliases)"
            }
            Kind::Project => "SELECT id,id FROM projects",
            Kind::Check if version >= 2 => "SELECT id,id FROM checks",
            Kind::Check => return Ok(Self(vec![])),
        };
        Self::read(&db, sql)
    }
    fn read(db: &Connection, sql: &str) -> Result<Self> {
        let mut q = db.prepare(sql)?;
        let mut rows = q.query([])?;
        let mut ids = vec![];
        while let Some(r) = rows.next()? {
            let id: Uuid = r.get::<_, String>(0)?.parse()?;
            ids.push((id.simple().to_string(), r.get::<_, String>(1)?.parse()?));
        }
        ids.sort_unstable();
        Ok(Self(ids))
    }
    pub fn short(&self, id: Uuid) -> String {
        let hex = id.simple().to_string();
        // The closest different IDs on either side share the longest possible prefix.
        let split = self.0.partition_point(|(key, _)| key < &hex);
        let left = self.0[..split]
            .iter()
            .rev()
            .find(|(_, target)| *target != id);
        let right = self.0[split..].iter().find(|(_, target)| *target != id);
        let len = left
            .into_iter()
            .chain(right)
            .map(|(other, _)| {
                hex.bytes()
                    .zip(other.bytes())
                    .take_while(|(a, b)| a == b)
                    .count()
                    + 1
            })
            .max()
            .unwrap_or(8)
            .clamp(8, 32);
        hex[..len].to_owned()
    }
    fn resolve(&self, prefix: &str) -> Result<Uuid> {
        let prefix = prefix.to_ascii_lowercase();
        let mut found = self
            .0
            .iter()
            .filter(|(s, _)| s.starts_with(&prefix))
            .map(|(_, id)| *id);
        let id = found
            .next()
            .with_context(|| format!("unknown ID {prefix}"))?;
        ensure!(
            found.all(|other| other == id),
            "ambiguous ID {prefix}; use more characters or the full UUID"
        );
        Ok(id)
    }
}
pub fn resolve(s: &str, kind: Kind) -> Result<Uuid> {
    if let Ok(id) = s.parse() {
        return Ok(id);
    }
    if !is_prefix(s) {
        bail!("expected a UUID or at least 8 hexadecimal characters")
    }
    Ids::load(kind)?.resolve(s)
}
pub fn project(s: &str) -> Result<library::Entry> {
    let id = resolve(s, Kind::Project)?;
    library::saved(id)
}
