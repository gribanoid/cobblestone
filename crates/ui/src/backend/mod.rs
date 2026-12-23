// SPDX-License-Identifier: MIT

use std::sync::Arc;

use async_trait::async_trait;
use cobblestone_markdown::{NoteChange, NoteChangePreview};

use crate::models::{NoteContent, NoteGraph, NoteInfo, TrashEntry, VaultNode};

#[cfg(feature = "desktop")]
mod direct;
#[cfg(feature = "web")]
mod http;

#[cfg(feature = "desktop")]
pub use direct::DirectStore;
#[cfg(feature = "web")]
pub use http::HttpApi;

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait VaultBackend: Send + Sync {
    async fn list_tree(&self) -> Result<Vec<VaultNode>, String>;
    async fn get_note_if_exists(&self, slug: &str) -> Result<Option<NoteContent>, String>;
    async fn get_note(&self, slug: &str) -> Result<NoteContent, String> {
        self.get_note_if_exists(slug)
            .await?
            .ok_or_else(|| format!("Note '{slug}' not found"))
    }
    async fn save_note(&self, slug: &str, content: &str) -> Result<(), String>;
    async fn create_note(&self, title: &str, folder: Option<&str>) -> Result<String, String> {
        self.create_note_with_content(title, folder, &format!("# {title}\n\n"))
            .await
    }
    async fn create_note_with_content(
        &self,
        title: &str,
        folder: Option<&str>,
        content: &str,
    ) -> Result<String, String>;
    async fn create_folder(&self, path: &str) -> Result<(), String>;
    async fn preview_note_change(
        &self,
        from: &str,
        change: &NoteChange,
    ) -> Result<NoteChangePreview, String>;
    async fn apply_note_change(
        &self,
        preview: &NoteChangePreview,
        update_links: bool,
    ) -> Result<String, String>;
    async fn move_note(&self, slug: &str, folder: Option<&str>) -> Result<String, String>;
    async fn move_folder(&self, path: &str, dest_parent: Option<&str>) -> Result<String, String>;
    async fn delete_note(&self, slug: &str) -> Result<(), String>;
    async fn rename_note(&self, slug: &str, title: &str) -> Result<String, String>;
    async fn rename_folder(&self, path: &str, name: &str) -> Result<String, String>;
    async fn delete_folder(&self, path: &str) -> Result<(), String>;
    async fn search_notes(&self, query: &str) -> Result<Vec<NoteInfo>, String>;
    async fn note_graph(&self, slug: &str) -> Result<NoteGraph, String>;

    /// Save raw image bytes into `folder` (vault-relative, `None` = root).
    /// Returns the vault-relative path; its file name is unique vault-wide.
    async fn save_attachment(
        &self,
        folder: Option<&str>,
        filename: &str,
        bytes: &[u8],
    ) -> Result<String, String>;

    /// Browser-usable `src` for an embed target (bare name or vault path).
    async fn attachment_src(&self, name: &str) -> Result<String, String>;

    /// Delete an attachment by vault-relative path.
    async fn delete_file(&self, path: &str) -> Result<(), String>;

    async fn list_trash(&self) -> Result<Vec<TrashEntry>, String>;
    async fn restore_trash(&self, id: &str) -> Result<(), String>;

    /// Display name of the current vault / project.
    async fn vault_label(&self) -> Result<String, String> {
        Ok("Vault".into())
    }

    /// Absolute path of the current vault (desktop).
    async fn vault_path(&self) -> Result<String, String> {
        Err("Vault path not available".into())
    }

    /// Switch the active vault root (desktop). Reloads tree afterward via ops.
    async fn switch_vault(&self, _path: &str) -> Result<(), String> {
        Err("Switching projects is only available in the desktop app".into())
    }

    async fn list_projects(&self) -> Result<Vec<(String, String)>, String> {
        Ok(Vec::new())
    }

    async fn add_project(&self, _name: &str, _path: &str) -> Result<(), String> {
        Err("Adding projects is only available in the desktop app".into())
    }
}

pub type SharedBackend = Arc<dyn VaultBackend>;
