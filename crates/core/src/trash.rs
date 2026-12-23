// SPDX-License-Identifier: MIT

use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::{Store, atomic_write, is_attachment_file, native_move_noclobber, resolve_note_id};

const TRASH_ROOT: &str = ".cobblestone/trash";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrashKind {
    Note,
    Folder,
    Attachment,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashEntry {
    pub id: String,
    /// Original vault-relative path, including the extension for files.
    pub original_path: String,
    pub kind: TrashKind,
    /// Unix timestamp in milliseconds.
    pub deleted_at: i64,
}

impl Store {
    pub fn trash_note(&self, name: &str) -> Result<TrashEntry> {
        self.trash_path(&format!("{}.md", resolve_note_id(name)?), TrashKind::Note)
    }

    /// Check the current Markdown immediately before moving the note. A rejected
    /// revision returns `None`. Independent writers are not locked.
    pub fn trash_note_if(
        &self,
        name: &str,
        is_current: impl FnOnce(&str) -> bool,
    ) -> Result<Option<TrashEntry>> {
        let id = resolve_note_id(name)?;
        self.trash_path_if(&format!("{id}.md"), TrashKind::Note, || {
            Ok(is_current(&self.read(&id)?))
        })
    }

    pub fn trash_folder(&self, path: &str) -> Result<TrashEntry> {
        self.trash_path(path, TrashKind::Folder)
    }

    pub fn trash_file(&self, path: &str) -> Result<TrashEntry> {
        self.trash_path(path, TrashKind::Attachment)
    }

    fn trash_path(&self, relative: &str, kind: TrashKind) -> Result<TrashEntry> {
        self.trash_path_if(relative, kind, || Ok(true))?
            .context("Move to trash was declined")
    }

    fn trash_path_if(
        &self,
        relative: &str,
        kind: TrashKind,
        allowed: impl FnOnce() -> Result<bool>,
    ) -> Result<Option<TrashEntry>> {
        validate_original_path(relative, kind)?;
        let source = self.checked_path(relative)?;
        validate_payload(&source, kind)?;
        let root = self.checked_path(TRASH_ROOT)?;
        fs::create_dir_all(&root).context("Cannot create the vault trash directory")?;
        let directory = tempfile::Builder::new()
            .prefix("entry-")
            .tempdir_in(&root)?;
        let id = directory
            .path()
            .file_name()
            .and_then(|name| name.to_str())
            .context("Trash entry has no id")?
            .to_owned();
        let entry = TrashEntry {
            id,
            original_path: relative.to_owned(),
            kind,
            deleted_at: chrono::Utc::now().timestamp_millis(),
        };
        let manifest = directory.path().join("entry.toml");
        atomic_write(&manifest, toml::to_string(&entry)?.as_bytes(), false)?;
        if !allowed()? {
            return Ok(None);
        }

        // Keep the directory before moving data into it: dropping a temporary
        // directory after an error must never delete a successfully moved item.
        let directory = directory.keep();
        if let Err(error) = native_move_noclobber(&source, &directory.join("item")) {
            let _ = fs::remove_file(manifest);
            let _ = fs::remove_dir(directory);
            return Err(error).with_context(|| {
                format!("Cannot move '{relative}' to trash; the original was left in place")
            });
        }
        Ok(Some(entry))
    }

    /// Return complete entries, newest first. An interrupted operation without
    /// a payload is ignored; damaged metadata is reported without deleting it.
    pub fn list_trash(&self) -> Result<Vec<TrashEntry>> {
        let root = self.checked_path(TRASH_ROOT)?;
        let directories = match fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error).context("Cannot read the vault trash directory"),
        };
        let mut entries = Vec::new();
        for directory in directories {
            let directory = directory?;
            let file_type = match directory.file_type() {
                Ok(file_type) => file_type,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(error.into()),
            };
            if !file_type.is_dir() {
                continue;
            }
            let Some(id) = directory.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if validate_id(&id).is_err() {
                continue;
            }
            match self.read_trash_entry(&id) {
                Ok(Some((entry, _))) => entries.push(entry),
                Ok(None) => {}
                Err(error)
                    if error
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == ErrorKind::NotFound)
                        && fs::symlink_metadata(directory.path().join("item"))
                            .is_err_and(|e| e.kind() == ErrorKind::NotFound) => {}
                Err(error) => return Err(error),
            }
        }
        entries.sort_by(|a, b| {
            b.deleted_at
                .cmp(&a.deleted_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(entries)
    }

    /// Restore an item to its original path. A later file or folder at that
    /// path is never replaced, even if it appears during the restore.
    pub fn restore_trash(&self, id: &str) -> Result<TrashEntry> {
        self.restore_trash_if(id, |_| true)
    }

    /// Validate the stored entry against a caller's policy before creating any
    /// destination directories or moving the item.
    pub fn restore_trash_if(
        &self,
        id: &str,
        allowed: impl FnOnce(&TrashEntry) -> bool,
    ) -> Result<TrashEntry> {
        let (entry, directory) = self
            .read_trash_entry(id)?
            .context("Trash entry no longer exists")?;
        if !allowed(&entry) {
            bail!("Restoring this trash entry is not allowed");
        }
        let destination = self.checked_path(&entry.original_path)?;
        if destination.symlink_metadata().is_ok() {
            bail!(
                "Cannot restore '{}': that path already exists",
                entry.original_path
            );
        }
        fs::create_dir_all(destination.parent().context("Restore path has no parent")?)?;
        native_move_noclobber(&directory.join("item"), &destination).with_context(|| {
            format!(
                "Cannot restore '{}'; the item remains in trash",
                entry.original_path
            )
        })?;

        // The payload has already been restored. Leftover metadata is harmless
        // and is ignored by listing if cleanup is interrupted or denied.
        let _ = fs::remove_file(directory.join("entry.toml"));
        let _ = fs::remove_dir(directory);
        Ok(entry)
    }

    fn read_trash_entry(&self, id: &str) -> Result<Option<(TrashEntry, PathBuf)>> {
        validate_id(id)?;
        let directory = self.checked_path(&format!("{TRASH_ROOT}/{id}"))?;
        let payload = self.checked_path(&format!("{TRASH_ROOT}/{id}/item"))?;
        match fs::symlink_metadata(&payload) {
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        }
        let manifest = self.checked_path(&format!("{TRASH_ROOT}/{id}/entry.toml"))?;
        if !fs::symlink_metadata(&manifest)?.is_file() {
            bail!("Trash entry '{id}' metadata is not a regular file");
        }
        let entry: TrashEntry = toml::from_str(&fs::read_to_string(&manifest)?)
            .with_context(|| format!("Trash entry '{id}' metadata is damaged"))?;
        if entry.id != id {
            bail!("Trash entry '{id}' metadata has a different id");
        }
        validate_original_path(&entry.original_path, entry.kind)?;
        validate_payload(&payload, entry.kind)?;
        Ok(Some((entry, directory)))
    }
}

fn validate_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 80
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        bail!("Invalid trash entry id");
    }
    Ok(())
}

fn validate_original_path(relative: &str, kind: TrashKind) -> Result<()> {
    if relative.is_empty()
        || relative.contains('\\')
        || relative.chars().any(char::is_control)
        || relative
            .split('/')
            .any(|part| part.is_empty() || part.starts_with('.'))
        || Path::new(relative)
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        bail!("Trash paths must name visible files or folders inside the vault");
    }
    #[cfg(windows)]
    if relative.contains(':') {
        bail!("Trash paths cannot contain Windows stream names");
    }
    match kind {
        TrashKind::Note
            if Path::new(relative)
                .extension()
                .is_none_or(|ext| ext != "md") =>
        {
            bail!("Trash note path must end in .md");
        }
        TrashKind::Attachment if !is_attachment_file(Path::new(relative)) => {
            bail!("Only supported attachments can be moved to trash this way");
        }
        _ => {}
    }
    Ok(())
}

fn validate_payload(path: &Path, kind: TrashKind) -> Result<()> {
    let metadata =
        fs::symlink_metadata(path).with_context(|| format!("Cannot read '{}'", path.display()))?;
    let valid = match kind {
        TrashKind::Folder => metadata.is_dir(),
        TrashKind::Note | TrashKind::Attachment => metadata.is_file(),
    };
    if !valid {
        bail!(
            "Trash item is not a regular {}",
            if kind == TrashKind::Folder {
                "folder"
            } else {
                "file"
            }
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::with_root(directory.path().join("vault")).unwrap();
        (directory, store)
    }

    fn payload(store: &Store, entry: &TrashEntry) -> PathBuf {
        store.root.join(TRASH_ROOT).join(&entry.id).join("item")
    }

    #[test]
    fn listing_empty_trash_does_not_create_storage() {
        let (_directory, store) = store();
        assert!(store.list_trash().unwrap().is_empty());
        assert!(!store.root.join(".cobblestone").exists());
    }

    #[test]
    fn conditional_trash_preserves_conflicting_notes_and_discards_staged_entries() {
        let (_directory, store) = store();
        let name = "Работа/План";
        let text = "# План\r\nСохранённая правка";
        store.create(name, text).unwrap();
        assert!(
            store
                .trash_note_if(name, |old| old == "draft")
                .unwrap()
                .is_none()
        );
        assert_eq!(store.read(name).unwrap(), text);
        assert_eq!(
            fs::read_dir(store.root.join(TRASH_ROOT)).unwrap().count(),
            0
        );

        let entry = store
            .trash_note_if(name, |old| old == text)
            .unwrap()
            .unwrap();
        assert_eq!(entry.original_path, "Работа/План.md");
        assert_eq!(fs::read_to_string(payload(&store, &entry)).unwrap(), text);
        assert!(store.trash_note_if(name, |_| true).is_err());
        assert_eq!(store.list_trash().unwrap(), vec![entry]);
    }

    #[test]
    fn only_conditional_trash_requires_readable_markdown() {
        let (_directory, store) = store();
        let path = store.root.join("invalid.md");
        fs::write(&path, [0xff]).unwrap();
        assert!(store.trash_note_if("invalid", |_| true).is_err());
        assert_eq!(fs::read(&path).unwrap(), [0xff]);
        assert_eq!(
            fs::read_dir(store.root.join(TRASH_ROOT)).unwrap().count(),
            0
        );
        let entry = store.trash_note("invalid").unwrap();
        assert_eq!(fs::read(payload(&store, &entry)).unwrap(), [0xff]);
    }

    #[test]
    fn rejected_restore_keeps_the_entry_and_leaves_the_destination_untouched() {
        let (_directory, store) = store();
        store.create("notes/plan", "saved").unwrap();
        let entry = store.trash_note("notes/plan").unwrap();
        let parent = store.root.join("notes");
        fs::remove_dir(&parent).unwrap();
        assert!(
            store
                .restore_trash_if(&entry.id, |item| item.kind == TrashKind::Folder)
                .is_err()
        );
        assert!(!parent.exists());
        assert_eq!(store.list_trash().unwrap(), vec![entry.clone()]);
        assert_eq!(
            store
                .restore_trash_if(&entry.id, |item| item == &entry)
                .unwrap(),
            entry
        );
        assert_eq!(store.read("notes/plan").unwrap(), "saved");
    }

    #[test]
    fn deleted_note_is_hidden_and_restores_exact_contents_and_path() {
        let (_directory, store) = store();
        let text = "# Привет\r\n\r\nUnique searchable content 🪨\r\n";
        store.create("Работа/Привет", text).unwrap();
        let entry = store.trash_note("Работа/Привет").unwrap();
        assert_eq!(entry.original_path, "Работа/Привет.md");
        assert_eq!(entry.kind, TrashKind::Note);
        assert!(entry.deleted_at > 0);
        assert!(!store.exists("Работа/Привет"));
        assert!(store.list_notes().unwrap().is_empty());
        assert!(store.search("Unique searchable").unwrap().is_empty());
        assert!(!store.list_tree().unwrap().iter().any(|item| {
            matches!(item, crate::VaultNode::Folder { name, .. } if name == ".cobblestone")
        }));
        assert_eq!(store.list_trash().unwrap(), vec![entry.clone()]);
        fs::remove_dir(store.root.join("Работа")).unwrap();
        assert_eq!(store.restore_trash(&entry.id).unwrap(), entry);
        assert_eq!(store.read("Работа/Привет").unwrap(), text);
        assert!(store.list_trash().unwrap().is_empty());
    }

    #[test]
    fn deleted_folder_restores_notes_attachments_and_hidden_children() {
        let (_directory, store) = store();
        store
            .create("Projects/Work/nested/Note", "keep note")
            .unwrap();
        store.create_folder("Projects/Work/empty").unwrap();
        fs::write(store.root.join("Projects/Work/image.png"), b"image bytes").unwrap();
        fs::write(
            store.root.join("Projects/Work/.settings"),
            "hidden settings",
        )
        .unwrap();
        let entry = store.trash_folder("Projects/Work").unwrap();
        assert_eq!(entry.kind, TrashKind::Folder);
        assert!(!store.root.join("Projects/Work").exists());
        assert!(store.read_attachment("image.png").is_err());
        store.restore_trash(&entry.id).unwrap();
        assert_eq!(
            store.read("Projects/Work/nested/Note").unwrap(),
            "keep note"
        );
        assert_eq!(store.read_attachment("image.png").unwrap(), b"image bytes");
        assert!(store.root.join("Projects/Work/empty").is_dir());
        assert_eq!(
            fs::read_to_string(store.root.join("Projects/Work/.settings")).unwrap(),
            "hidden settings"
        );
    }

    #[test]
    fn attachment_roundtrip_keeps_bytes_and_rejects_other_file_types() {
        let (_directory, store) = store();
        let path = store
            .save_attachment(Some("images"), "scan.pdf", &[0, 255, 17])
            .unwrap();
        let entry = store.trash_file(&path).unwrap();
        assert_eq!(entry.kind, TrashKind::Attachment);
        assert!(store.read_attachment("scan.pdf").is_err());
        store.restore_trash(&entry.id).unwrap();
        assert_eq!(store.read_attachment(&path).unwrap(), [0, 255, 17]);
        store.create("note", "keep").unwrap();
        assert!(store.trash_file("note.md").is_err());
        assert_eq!(store.read("note").unwrap(), "keep");
    }

    #[test]
    fn restore_never_replaces_a_later_file_or_folder() {
        let (_directory, store) = store();
        store.create("note", "deleted content").unwrap();
        let entry = store.trash_note("note").unwrap();
        store.create("note", "new content").unwrap();
        assert!(store.restore_trash(&entry.id).is_err());
        assert_eq!(store.read("note").unwrap(), "new content");
        assert_eq!(
            fs::read_to_string(payload(&store, &entry)).unwrap(),
            "deleted content"
        );
        store.delete("note").unwrap();
        store.create_folder("note.md").unwrap();
        assert!(store.restore_trash(&entry.id).is_err());
        assert!(store.root.join("note.md").is_dir());
        assert_eq!(store.list_trash().unwrap(), vec![entry]);

        store.create("folder/child", "keep child").unwrap();
        let folder = store.trash_folder("folder").unwrap();
        store.create_folder("folder").unwrap();
        assert!(store.restore_trash(&folder.id).is_err());
        assert!(store.root.join("folder").is_dir());
        assert!(
            fs::read_dir(store.root.join("folder"))
                .unwrap()
                .next()
                .is_none()
        );
        assert!(payload(&store, &folder).join("child.md").is_file());
    }

    #[test]
    fn repeated_deletions_keep_independent_versions() {
        let (_directory, store) = store();
        store.create("note", "first").unwrap();
        let first = store.trash_note("note").unwrap();
        store.create("note", "second").unwrap();
        let second = store.trash_note("note").unwrap();
        assert_ne!(first.id, second.id);
        assert_eq!(store.list_trash().unwrap().len(), 2);
        store.restore_trash(&second.id).unwrap();
        assert_eq!(store.read("note").unwrap(), "second");
        assert!(store.restore_trash(&first.id).is_err());
        assert_eq!(
            fs::read_to_string(payload(&store, &first)).unwrap(),
            "first"
        );
    }

    #[test]
    fn simultaneous_trash_and_restore_each_have_one_winner() {
        let (_directory, store) = store();
        store.create("note", "one copy").unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let attempts: Vec<_> = (0..8)
            .map(|_| {
                let root = store.root.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let store = Store::with_root(root).unwrap();
                    barrier.wait();
                    store.trash_note("note").ok()
                })
            })
            .collect();
        let entries: Vec<_> = attempts
            .into_iter()
            .filter_map(|t| t.join().unwrap())
            .collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(store.list_trash().unwrap(), entries);
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let attempts: Vec<_> = (0..8)
            .map(|_| {
                let root = store.root.clone();
                let id = entries[0].id.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let store = Store::with_root(root).unwrap();
                    barrier.wait();
                    store.restore_trash(&id).is_ok()
                })
            })
            .collect();
        assert_eq!(
            attempts
                .into_iter()
                .map(|t| usize::from(t.join().unwrap()))
                .sum::<usize>(),
            1
        );
        assert_eq!(store.read("note").unwrap(), "one copy");
        assert!(store.list_trash().unwrap().is_empty());
    }

    #[test]
    fn unsafe_paths_ids_and_forged_metadata_cannot_restore_outside_the_vault() {
        let (_directory, store) = store();
        for path in [
            "",
            ".",
            "..",
            "../outside",
            "/absolute",
            "a/../b",
            "a//b",
            ".cobblestone",
            "a/.hidden",
            "a\\b",
        ] {
            assert!(store.trash_folder(path).is_err(), "accepted {path:?}");
        }
        for id in ["", ".", "..", "../item", "/absolute", "a/b", "a\\b", "a:b"] {
            assert!(store.restore_trash(id).is_err(), "accepted {id:?}");
        }
        store.create("note", "protected").unwrap();
        let mut entry = store.trash_note("note").unwrap();
        let manifest = payload(&store, &entry).parent().unwrap().join("entry.toml");
        for path in [
            "../outside.md",
            "/absolute.md",
            ".cobblestone/draft.md",
            "folder/../outside.md",
        ] {
            entry.original_path = path.into();
            fs::write(&manifest, toml::to_string(&entry).unwrap()).unwrap();
            assert!(store.restore_trash(&entry.id).is_err());
            assert_eq!(
                fs::read_to_string(payload(&store, &entry)).unwrap(),
                "protected"
            );
        }
        entry.original_path = "note.md".into();
        entry.kind = TrashKind::Folder;
        fs::write(&manifest, toml::to_string(&entry).unwrap()).unwrap();
        assert!(store.restore_trash(&entry.id).is_err());
    }

    #[test]
    fn interrupted_records_are_ignored_but_damaged_payload_records_are_preserved() {
        let (_directory, store) = store();
        let interrupted = store.root.join(TRASH_ROOT).join("entry-interrupted");
        fs::create_dir_all(&interrupted).unwrap();
        fs::write(interrupted.join("entry.toml"), "unfinished metadata").unwrap();
        assert!(store.list_trash().unwrap().is_empty());
        fs::write(interrupted.join("item"), "keep data").unwrap();
        assert!(store.list_trash().is_err());
        assert!(store.restore_trash("entry-interrupted").is_err());
        assert_eq!(
            fs::read_to_string(interrupted.join("item")).unwrap(),
            "keep data"
        );
    }

    #[test]
    fn listing_tolerates_entries_being_restored_concurrently() {
        let (_directory, store) = store();
        let mut entries = Vec::new();
        for index in 0..50 {
            let name = format!("note-{index}");
            store.create(&name, "keep").unwrap();
            entries.push(store.trash_note(&name).unwrap());
        }
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let reader_root = store.root.clone();
        let reader_barrier = barrier.clone();
        let reader = std::thread::spawn(move || {
            let reader = Store::with_root(reader_root).unwrap();
            reader_barrier.wait();
            for _ in 0..100 {
                reader.list_trash().unwrap();
            }
        });
        barrier.wait();
        for entry in entries {
            store.restore_trash(&entry.id).unwrap();
        }
        reader.join().unwrap();
        assert!(store.list_trash().unwrap().is_empty());
        assert_eq!(store.list_notes().unwrap().len(), 50);
    }

    #[cfg(unix)]
    #[test]
    fn trash_rejects_symlinks_at_sources_storage_and_restore_destinations() {
        use std::os::unix::fs::symlink;
        let (directory, store) = store();
        let outside = directory.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("secret.md"), "external").unwrap();
        symlink(&outside, store.root.join("link")).unwrap();
        symlink(outside.join("secret.md"), store.root.join("linked.md")).unwrap();
        assert!(store.trash_folder("link").is_err());
        assert!(store.trash_note("link/secret").is_err());
        assert!(store.trash_note("linked").is_err());
        store.create("folder/note", "recover me").unwrap();
        symlink(&outside, store.root.join(".cobblestone")).unwrap();
        assert!(store.trash_note("folder/note").is_err());
        assert_eq!(store.read("folder/note").unwrap(), "recover me");
        fs::remove_file(store.root.join(".cobblestone")).unwrap();
        let entry = store.trash_note("folder/note").unwrap();
        fs::remove_dir(store.root.join("folder")).unwrap();
        symlink(&outside, store.root.join("folder")).unwrap();
        assert!(store.restore_trash(&entry.id).is_err());
        assert!(!outside.join("note.md").exists());
        assert_eq!(
            fs::read_to_string(payload(&store, &entry)).unwrap(),
            "recover me"
        );
        assert_eq!(
            fs::read_to_string(outside.join("secret.md")).unwrap(),
            "external"
        );
    }

    #[cfg(unix)]
    #[test]
    fn restore_rejects_linked_metadata_and_payloads() {
        use std::os::unix::fs::symlink;
        let (directory, store) = store();
        let outside = directory.path().join("outside.txt");
        fs::write(&outside, "external").unwrap();
        store.create("note", "deleted").unwrap();
        let entry = store.trash_note("note").unwrap();
        let item = payload(&store, &entry);
        let original = item.with_file_name("kept-item");
        fs::rename(&item, &original).unwrap();
        symlink(&outside, &item).unwrap();
        assert!(store.restore_trash(&entry.id).is_err());
        assert!(store.list_trash().is_err());
        fs::remove_file(&item).unwrap();
        fs::rename(&original, &item).unwrap();
        let manifest = item.with_file_name("entry.toml");
        fs::remove_file(&manifest).unwrap();
        symlink(&outside, manifest).unwrap();
        assert!(store.restore_trash(&entry.id).is_err());
        assert_eq!(fs::read_to_string(&item).unwrap(), "deleted");
        assert_eq!(fs::read_to_string(&outside).unwrap(), "external");
        assert!(!store.exists("note"));
    }
}
