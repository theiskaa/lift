use super::Library;
use anyhow::Result;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

/// Coalesce native filesystem notifications. The periodic sweep also reconnects offline roots.
pub struct DiscoveryWatch {
    watcher: RecommendedWatcher,
    rx: Receiver<()>,
    paths: BTreeMap<PathBuf, RecursiveMode>,
    due: Option<Instant>,
    last: Instant,
}

impl DiscoveryWatch {
    pub fn new() -> Result<Self> {
        let (tx, rx) = mpsc::sync_channel(1);
        let watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            let refresh = event.map_or(true, |e| {
                e.need_rescan()
                    || e.paths.iter().any(|p| {
                        if p.components().any(|c| {
                            matches!(
                                c.as_os_str().to_str(),
                                Some(
                                    ".git"
                                        | ".build"
                                        | "target"
                                        | "node_modules"
                                        | "Pods"
                                        | "DerivedData"
                                )
                            )
                        }) {
                            return false;
                        }
                        matches!(
                            p.file_name().and_then(|v| v.to_str()),
                            Some("lift.toml" | ".liftignore" | "codemagic.yml" | "codemagic.yaml")
                        ) || matches!(
                            e.kind,
                            EventKind::Create(_)
                                | EventKind::Remove(_)
                                | EventKind::Modify(notify::event::ModifyKind::Name(_))
                        ) && (p.is_dir() || p.extension().is_none())
                    })
            });
            if refresh {
                let _ = tx.try_send(());
            }
        })?;
        Ok(Self {
            watcher,
            rx,
            paths: BTreeMap::new(),
            due: None,
            last: Instant::now(),
        })
    }
    pub fn sync(&mut self, lib: &Library) {
        let mut paths = BTreeMap::new();
        for path in &lib.roots {
            if path.is_dir() {
                paths.insert(path.clone(), RecursiveMode::Recursive);
            }
        }
        for p in lib.projects.iter().flat_map(|p| &p.checkouts) {
            if let Some(dir) = p.path.parent()
                && dir.is_dir()
                && !lib.roots.iter().any(|r| dir.starts_with(r))
            {
                paths.insert(dir.into(), RecursiveMode::NonRecursive);
            }
        }
        self.paths.retain(|p, m| {
            if paths.get(p) == Some(m) {
                true
            } else {
                let _ = self.watcher.unwatch(p);
                false
            }
        });
        for (p, m) in paths {
            if !self.paths.contains_key(&p) && self.watcher.watch(&p, m).is_ok() {
                self.paths.insert(p, m);
            }
        }
    }
    pub fn changed(&mut self) -> bool {
        let now = Instant::now();
        if self.rx.try_recv().is_ok() {
            self.due.get_or_insert(now + Duration::from_millis(450));
        }
        if self.due.is_some_and(|due| now >= due) || self.last.elapsed() >= Duration::from_secs(60)
        {
            self.due = None;
            self.last = now;
            true
        } else {
            false
        }
    }
}
