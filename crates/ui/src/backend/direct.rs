// SPDX-License-Identifier: MIT

use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use cobblestone_core::{ProjectsConfig, Store, attachment_mime_type};
use cobblestone_markdown::{NoteChange, NoteChangePreview};
use cobblestone_plugin_host::{SharedPluginHost, bootstrap_builtins_shared};
use cobblestone_plugin_omnisearch::search_snippet;

use super::VaultBackend;
use crate::models::{NoteContent, NoteGraph, NoteInfo, TrashEntry, VaultNode};

pub struct DirectStore {
    store: Mutex<Arc<Mutex<Store>>>,
    host: Option<SharedPluginHost>,
}

impl DirectStore {
    pub fn new(store: Store) -> Self {
        Self {
            store: Mutex::new(Arc::new(Mutex::new(store))),
            host: None,
        }
    }

    pub fn shared_with_plugins(
        store: Store,
    ) -> Result<(super::SharedBackend, SharedPluginHost), String> {
        let store = Arc::new(Mutex::new(store));
        let host =
            bootstrap_builtins_shared(Arc::clone(&store), None).map_err(|e| e.to_string())?;
        let host = Arc::new(Mutex::new(host));
        let backend = Arc::new(Self {
            store: Mutex::new(store),
            host: Some(Arc::clone(&host)),
        });
        Ok((backend, host))
    }

    fn with_store<R>(&self, f: impl FnOnce(&Store) -> Result<R, String>) -> Result<R, String> {
        let current = self.store.lock().map_err(|e| e.to_string())?;
        let store = current.lock().map_err(|e| e.to_string())?;
        f(&store)
    }

    async fn with_store_background<R: Send + 'static>(
        &self,
        operation: impl FnOnce(&Store) -> Result<R, String> + Send + 'static,
    ) -> Result<R, String> {
        let current = self.store.lock().map_err(|e| e.to_string())?.clone();
        let run = move || {
            let store = current.lock().map_err(|e| e.to_string())?;
            operation(&store)
        };
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => runtime
                .spawn_blocking(run)
                .await
                .map_err(|e| e.to_string())?,
            Err(_) => run(),
        }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl VaultBackend for DirectStore {
    async fn list_tree(&self) -> Result<Vec<VaultNode>, String> {
        self.with_store(|s| {
            s.list_tree()
                .map(|t| t.into_iter().map(VaultNode::from).collect())
                .map_err(|e| e.to_string())
        })
    }

    async fn get_note_if_exists(&self, slug: &str) -> Result<Option<NoteContent>, String> {
        self.with_store(|store| {
            let content = match store.read(slug) {
                Ok(content) => content,
                Err(error) => {
                    if error
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                    {
                        return Ok(None);
                    }
                    return Err(error.to_string());
                }
            };
            let title = content
                .lines()
                .find(|l| l.starts_with("# "))
                .map(|l| l.trim_start_matches("# ").to_string())
                .unwrap_or_else(|| slug.to_string());
            Ok(Some(NoteContent {
                slug: slug.to_string(),
                title,
                content,
            }))
        })
    }

    async fn save_note(&self, slug: &str, content: &str) -> Result<(), String> {
        self.with_store(|s| s.write(slug, content).map_err(|e| e.to_string()))
    }

    async fn create_note_with_content(
        &self,
        title: &str,
        folder: Option<&str>,
        content: &str,
    ) -> Result<String, String> {
        self.with_store(|store| {
            let slug = store
                .note_id_from_title(folder, title)
                .map_err(|e| e.to_string())?;
            if store.exists(&slug) {
                return Err(format!("Note '{slug}' already exists"));
            }
            store.create(&slug, content).map_err(|e| e.to_string())?;
            Ok(slug)
        })
    }

    async fn create_folder(&self, path: &str) -> Result<(), String> {
        self.with_store(|s| s.create_folder(path).map_err(|e| e.to_string()))
    }

    async fn preview_note_change(
        &self,
        from: &str,
        change: &NoteChange,
    ) -> Result<NoteChangePreview, String> {
        let from = from.to_owned();
        let change = change.clone();
        self.with_store_background(move |store| {
            store
                .preview_note_change(&from, &change)
                .map_err(|e| e.to_string())
        })
        .await
    }

    async fn apply_note_change(
        &self,
        preview: &NoteChangePreview,
        update_links: bool,
    ) -> Result<String, String> {
        let preview = preview.clone();
        self.with_store_background(move |store| {
            store
                .apply_note_change(&preview, update_links)
                .map_err(|e| e.to_string())
        })
        .await
    }

    async fn move_note(&self, slug: &str, folder: Option<&str>) -> Result<String, String> {
        self.with_store(|s| s.move_note(slug, folder).map_err(|e| e.to_string()))
    }

    async fn move_folder(&self, path: &str, dest_parent: Option<&str>) -> Result<String, String> {
        self.with_store(|s| s.move_folder(path, dest_parent).map_err(|e| e.to_string()))
    }

    async fn delete_note(&self, slug: &str) -> Result<(), String> {
        self.with_store(|s| s.trash_note(slug).map(|_| ()).map_err(|e| e.to_string()))
    }

    async fn rename_note(&self, slug: &str, title: &str) -> Result<String, String> {
        self.with_store(|s| s.rename_note(slug, title).map_err(|e| e.to_string()))
    }

    async fn rename_folder(&self, path: &str, name: &str) -> Result<String, String> {
        self.with_store(|s| s.rename_folder(path, name).map_err(|e| e.to_string()))
    }

    async fn delete_folder(&self, path: &str) -> Result<(), String> {
        self.with_store(|s| s.trash_folder(path).map(|_| ()).map_err(|e| e.to_string()))
    }

    async fn search_notes(&self, query: &str) -> Result<Vec<NoteInfo>, String> {
        self.with_store(|s| {
            let results = s.search(query).map_err(|e| e.to_string())?;
            let terms = [query.to_lowercase()];
            Ok(results
                .into_iter()
                .map(|(mut note, lines)| {
                    note.preview = lines
                        .first()
                        .map(|s| search_snippet(s, &terms))
                        .unwrap_or_default();
                    NoteInfo::from(&note)
                })
                .collect())
        })
    }

    async fn note_graph(&self, slug: &str) -> Result<NoteGraph, String> {
        self.with_store(|s| {
            s.note_graph(slug)
                .map(NoteGraph::from)
                .map_err(|e| e.to_string())
        })
    }

    async fn save_attachment(
        &self,
        folder: Option<&str>,
        filename: &str,
        bytes: &[u8],
    ) -> Result<String, String> {
        self.with_store(|s| {
            s.save_attachment(folder, filename, bytes)
                .map_err(|e| e.to_string())
        })
    }

    async fn attachment_src(&self, name: &str) -> Result<String, String> {
        let bytes = self.with_store(|s| s.read_attachment(name).map_err(|e| e.to_string()))?;
        let mime = attachment_mime_type(name);
        Ok(format!("data:{mime};base64,{}", base64_encode(&bytes)))
    }

    async fn delete_file(&self, path: &str) -> Result<(), String> {
        self.with_store(|s| s.trash_file(path).map(|_| ()).map_err(|e| e.to_string()))
    }

    async fn list_trash(&self) -> Result<Vec<TrashEntry>, String> {
        self.with_store(|s| {
            s.list_trash()
                .map(|entries| {
                    entries
                        .into_iter()
                        .map(|entry| TrashEntry {
                            id: entry.id,
                            original_path: entry.original_path,
                        })
                        .collect()
                })
                .map_err(|e| e.to_string())
        })
    }

    async fn restore_trash(&self, id: &str) -> Result<(), String> {
        self.with_store(|s| s.restore_trash(id).map(|_| ()).map_err(|e| e.to_string()))
    }

    async fn vault_label(&self) -> Result<String, String> {
        self.with_store(|s| {
            Ok(s.root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| s.root.display().to_string()))
        })
    }

    async fn vault_path(&self) -> Result<String, String> {
        self.with_store(|s| Ok(s.root.display().to_string()))
    }

    async fn switch_vault(&self, path: &str) -> Result<(), String> {
        let path = existing_project_folder(path)?;
        let mut cfg = ProjectsConfig::load().map_err(|e| e.to_string())?;
        let name = cfg
            .projects
            .iter()
            .find(|project| Path::new(&project.path).canonicalize().ok().as_ref() == Some(&path))
            .map(|project| project.name.clone())
            .ok_or_else(|| format!("Project is not registered: {}", path.display()))?;
        cfg.set_last_opened(&name);
        let new_store = Store::with_root(path).map_err(|e| e.to_string())?;
        let new_store = Arc::new(Mutex::new(new_store));
        let new_host = self
            .host
            .as_ref()
            .map(|_| bootstrap_builtins_shared(Arc::clone(&new_store), None))
            .transpose()
            .map_err(|e| e.to_string())?;
        let mut host = self
            .host
            .as_ref()
            .map(|host| host.lock())
            .transpose()
            .map_err(|e| e.to_string())?;
        let mut store = self.store.lock().map_err(|e| e.to_string())?;
        cfg.save().map_err(|e| e.to_string())?;
        *store = new_store;
        if let (Some(current), Some(next)) = (&mut host, new_host) {
            **current = next;
        }
        Ok(())
    }

    async fn list_projects(&self) -> Result<Vec<(String, String)>, String> {
        let cfg = ProjectsConfig::load().map_err(|e| e.to_string())?;
        Ok(cfg.projects.into_iter().map(|p| (p.name, p.path)).collect())
    }

    async fn add_project(&self, name: &str, path: &str) -> Result<(), String> {
        let path = existing_project_folder(path)?;
        let mut cfg = ProjectsConfig::load().map_err(|e| e.to_string())?;
        cfg.add(name, &path).map_err(|e| e.to_string())?;
        cfg.save().map_err(|e| e.to_string())
    }
}

fn existing_project_folder(path: &str) -> Result<std::path::PathBuf, String> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return Err("Enter an absolute folder path".into());
    }
    let folder = path
        .canonicalize()
        .map_err(|e| format!("Project folder is unavailable: {} ({e})", path.display()))?;
    if !folder.is_dir() {
        return Err(format!("Project path is not a folder: {}", path.display()));
    }
    std::fs::read_dir(&folder)
        .map_err(|e| format!("Cannot read project folder: {} ({e})", path.display()))?;
    Ok(folder)
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk[0] as u32;
        let b = chunk.get(1).copied().unwrap_or(0) as u32;
        let c = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (a << 16) | (b << 8) | c;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod project_tests {
    use super::*;

    #[test]
    fn move_can_leave_links_unchanged_without_a_tokio_runtime() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::with_root(root.path().to_owned()).unwrap();
        store.create("Drafts/Plan", "Original").unwrap();
        store.create("Index", "[[Drafts/Plan]]").unwrap();
        let backend = DirectStore::new(store);
        futures::executor::block_on(async {
            let change = NoteChange::Move {
                folder: Some("Archive".into()),
            };
            let preview = backend
                .preview_note_change("Drafts/Plan", &change)
                .await
                .unwrap();
            assert_eq!(preview.updates.len(), 1);
            assert_eq!(preview.updates[0].slug, "Index");
            let slug = backend.apply_note_change(&preview, false).await.unwrap();
            assert_eq!(slug, "Archive/Plan");
            assert_eq!(backend.get_note(&slug).await.unwrap().content, "Original");
            assert_eq!(
                backend.get_note("Index").await.unwrap().content,
                "[[Drafts/Plan]]"
            );
        });
    }

    #[test]
    fn search_previews_keep_the_matching_line_without_changing_note_content() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::with_root(root.path().to_owned()).unwrap();
        let content = "# План\nВведение\nПодробности\nВажная строка";
        store.write("План", content).unwrap();
        let backend = DirectStore::new(store);
        futures::executor::block_on(async {
            let notes = backend.search_notes("ВАЖНАЯ").await.unwrap();
            assert_eq!(notes[0].preview, "Важная строка");
            assert_eq!(backend.get_note("План").await.unwrap().content, content);
        });
    }

    #[test]
    fn unavailable_projects_do_not_switch_or_recreate_missing_folders() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::with_root(root.path().to_owned()).unwrap();
        store.write("Note", "Keep the current project").unwrap();
        let backend = DirectStore::new(store);
        let missing = root.path().join("offline-vault");
        let file = root.path().join("not-a-directory");
        std::fs::write(&file, "file").unwrap();
        futures::executor::block_on(async {
            let initial = backend.vault_path().await.unwrap();
            for path in [
                missing.to_str().unwrap(),
                file.to_str().unwrap(),
                "relative/path",
            ] {
                assert!(backend.add_project("Unavailable", path).await.is_err());
                assert!(backend.switch_vault(path).await.is_err());
                assert_eq!(backend.vault_path().await.unwrap(), initial);
                assert_eq!(
                    backend.get_note("Note").await.unwrap().content,
                    "Keep the current project"
                );
            }
            assert!(!missing.exists());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "file");
        });
    }
}
