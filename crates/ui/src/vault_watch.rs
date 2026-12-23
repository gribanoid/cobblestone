// SPDX-License-Identifier: MIT

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use notify::event::{CreateKind, MetadataKind, ModifyKind, RemoveKind};
use notify::{
    Config, Event, EventKind, EventKindMask, PollWatcher, RecommendedWatcher, RecursiveMode,
    Watcher,
};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Change {
    Notes,
    Vault,
}

fn classify(root: &Path, event: &Event) -> Option<Change> {
    if event.need_rescan() {
        return Some(Change::Vault);
    }
    if matches!(
        event.kind,
        EventKind::Access(_) | EventKind::Modify(ModifyKind::Metadata(MetadataKind::AccessTime))
    ) {
        return None;
    }
    if event.paths.is_empty() {
        return Some(Change::Vault);
    }
    event
        .paths
        .iter()
        .filter_map(|path| {
            let relative = path.strip_prefix(root).ok()?;
            if relative
                .iter()
                .any(|name| name.as_encoded_bytes().starts_with(b"."))
            {
                return None;
            }
            if matches!(
                event.kind,
                EventKind::Create(CreateKind::Folder) | EventKind::Remove(RemoveKind::Folder)
            ) {
                return Some(Change::Vault);
            }
            if relative.extension().is_some_and(|ext| ext == "md") {
                return Some(Change::Notes);
            }
            Some(Change::Vault)
        })
        .max()
}

struct Pending {
    change: Change,
    first: Instant,
    last: Instant,
}

pub(crate) struct VaultWatch {
    _watcher: Box<dyn Watcher>,
    pending: Arc<Mutex<Option<Pending>>>,
}

impl VaultWatch {
    pub(crate) fn start(root: &Path) -> notify::Result<Self> {
        let root = root.canonicalize()?;
        let pending = Arc::new(Mutex::new(None::<Pending>));
        let handler = {
            let pending = pending.clone();
            let root = root.clone();
            move |event: notify::Result<Event>| {
                let change = match event {
                    Ok(event) => classify(&root, &event),
                    Err(_) => Some(Change::Vault),
                };
                let Some(change) = change else { return };
                let now = Instant::now();
                let mut batch = pending.lock().unwrap();
                let entry = batch.get_or_insert(Pending {
                    change,
                    first: now,
                    last: now,
                });
                entry.change = entry.change.max(change);
                entry.last = now;
            }
        };
        let config = Config::default()
            .with_follow_symlinks(false)
            .with_event_kinds(EventKindMask::CORE)
            .with_poll_interval(Duration::from_secs(3));
        let subscribe = |mut watcher: Box<dyn Watcher>| {
            watcher.watch(&root, RecursiveMode::Recursive)?;
            Ok(watcher)
        };
        let watcher = RecommendedWatcher::new(handler.clone(), config.clone())
            .and_then(|watcher| subscribe(Box::new(watcher)))
            .or_else(|_| subscribe(Box::new(PollWatcher::new(handler, config)?)))?;
        Ok(Self {
            _watcher: watcher,
            pending,
        })
    }

    pub(crate) fn take_changes(&self) -> Option<Change> {
        let mut batch = self.pending.lock().unwrap();
        let pending = batch.as_ref()?;
        if pending.last.elapsed() < Duration::from_millis(180)
            && pending.first.elapsed() < Duration::from_secs(2)
        {
            return None;
        }
        batch.take().map(|pending| pending.change)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{AccessKind, Flag, RenameMode};

    #[test]
    fn ignores_reads_and_hidden_paths_but_tracks_atomic_replacements() {
        let root = Path::new(".hidden-parent").join("vault");
        let write = Event::new(EventKind::Modify(ModifyKind::Any));
        for path in [
            ".cobblestone/recovery/draft",
            "a/.git/index",
            ".tmp",
            "a/.tmp",
        ] {
            assert_eq!(
                classify(&root, &write.clone().add_path(root.join(path))),
                None
            );
        }
        let read = Event::new(EventKind::Access(AccessKind::Read)).add_path(root.join("note.md"));
        assert_eq!(classify(&root, &read), None);
        let rename = Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
            .add_path(root.join("a/.tmp"))
            .add_path(root.join("a/note.md"));
        assert_eq!(classify(&root, &rename), Some(Change::Notes));
        assert_eq!(
            classify(&root, &write.add_path(root.join("img.jpg"))),
            Some(Change::Vault)
        );
        assert_eq!(
            classify(&root, &Event::new(EventKind::Other).set_flag(Flag::Rescan)),
            Some(Change::Vault)
        );
    }
}
