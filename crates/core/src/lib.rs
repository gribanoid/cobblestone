// SPDX-License-Identifier: MIT

mod note_change;
mod projects;
mod trash;

pub use cobblestone_markdown::{LinkEdit, NoteChange, NoteChangePreview, NoteLinkUpdates};
pub use projects::{ProjectEntry, ProjectsConfig, resolve_vault_root};
pub use trash::{TrashEntry, TrashKind};

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use chrono::Local;
use cobblestone_markdown::{LinkIndex, wikilinks};
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------

pub struct Store {
    pub root: PathBuf,
}

impl Store {
    /// Default vault directory: `~/Documents/CobblestoneVault`.
    pub fn default_vault_root() -> Result<PathBuf> {
        let home = dirs::home_dir().context("Cannot locate home directory")?;
        Ok(home.join("Documents").join("CobblestoneVault"))
    }

    /// Initialise the store from `CB_DIR`, projects.toml, or the default vault.
    pub fn init() -> Result<Self> {
        Self::with_root(resolve_vault_root()?)
    }

    /// Initialise a store at an arbitrary root (used in tests and desktop).
    pub fn with_root(root: PathBuf) -> Result<Self> {
        fs::create_dir_all(&root)
            .with_context(|| format!("Cannot create storage directory: {}", root.display()))?;
        Ok(Self { root })
    }

    // -----------------------------------------------------------------------
    // Note CRUD
    // -----------------------------------------------------------------------

    pub fn list_notes(&self) -> Result<Vec<Note>> {
        let mut notes = Vec::new();
        collect_notes_recursive(&self.root, &self.root, &mut notes)?;
        notes.sort_by_key(|note| std::cmp::Reverse(note.modified_raw));
        Ok(notes)
    }

    /// Hierarchical vault tree (folders + notes) for file-tree UIs.
    pub fn list_tree(&self) -> Result<Vec<VaultNode>> {
        read_tree_dir(&self.root, &self.root)
    }

    pub fn create_folder(&self, path: &str) -> Result<()> {
        let path = normalize_folder_path(path)?;
        let dir = self.checked_path(&path)?;
        fs::create_dir_all(&dir).with_context(|| format!("Cannot create folder '{}'", path))
    }

    pub fn read(&self, name: &str) -> Result<String> {
        let id = resolve_note_id(name)?;
        let path = self.note_file_path(&id)?;
        fs::read_to_string(&path).with_context(|| format!("Note '{id}' not found"))
    }

    pub fn write(&self, name: &str, content: &str) -> Result<()> {
        let id = resolve_note_id(name)?;
        let path = self.note_file_path(&id)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("Cannot create parent directory for '{id}'"))?;
        }
        atomic_write(&path, content.as_bytes(), true)
            .with_context(|| format!("Cannot write note '{id}'"))
    }

    /// Create a note without replacing an existing file, including one created concurrently.
    pub fn create(&self, name: &str, content: &str) -> Result<()> {
        let path = self.note_file_path(name)?;
        let parent = path.parent().context("Note has no parent directory")?;
        fs::create_dir_all(parent)?;
        atomic_write(&path, content.as_bytes(), false)
            .with_context(|| format!("Cannot create note '{name}'"))
    }

    /// Stage a replacement and check the existing note just before publishing it.
    /// Returns false on a version conflict. Independent writers are not locked.
    pub fn replace_if(
        &self,
        name: &str,
        content: &str,
        is_current: impl FnOnce(&str) -> bool,
    ) -> Result<bool> {
        let path = self.note_file_path(name)?;
        let file = stage_write(&path, content.as_bytes(), true)?;
        let current = self.read(name)?;
        if !is_current(&current) {
            return Ok(false);
        }
        if current != content {
            file.persist(path)?;
        }
        Ok(true)
    }

    pub fn delete(&self, name: &str) -> Result<()> {
        let id = resolve_note_id(name)?;
        let path = self.note_file_path(&id)?;
        fs::remove_file(&path).with_context(|| format!("Note '{id}' not found"))
    }

    /// Move a note into `dest_folder` (or vault root when `None`/empty).
    /// Returns the new note id.
    pub fn move_note(&self, from: &str, dest_folder: Option<&str>) -> Result<String> {
        let from_id = resolve_note_id(from)?;
        let from_path = self.note_file_path(&from_id)?;
        if !from_path.is_file() {
            bail!("Note '{from_id}' not found");
        }

        let file_name = from_id.rsplit('/').next().context("Invalid note id")?;
        let new_id = match dest_folder {
            Some(folder) if !folder.trim().is_empty() => {
                let folder = normalize_folder_path(folder)?;
                format!("{folder}/{file_name}")
            }
            _ => file_name.to_string(),
        };

        if from_id == new_id {
            return Ok(new_id);
        }
        self.move_note_to(&from_id, &new_id)?;
        Ok(new_id)
    }

    /// Move or rename a note to an explicit id without changing its contents.
    pub fn move_note_to(&self, from: &str, to: &str) -> Result<()> {
        let from_id = resolve_note_id(from)?;
        let new_id = resolve_note_id(to)?;
        let from_path = self.note_file_path(&from_id)?;
        if !from_path.is_file() {
            bail!("Note '{from_id}' not found");
        }
        if from_id == new_id {
            return Ok(());
        }
        if self.exists(&new_id) {
            bail!("Note '{new_id}' already exists");
        }

        let to_path = self.note_file_path(&new_id)?;
        if let Some(parent) = to_path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("Cannot create parent directory for '{new_id}'"))?;
        }
        move_file_noclobber(&from_path, &to_path)
            .map_err(|error| anyhow::anyhow!("Cannot move '{from_id}' to '{new_id}': {error}"))?;
        Ok(())
    }

    /// Move a folder into `dest_parent` (or vault root when `None`/empty).
    /// Returns the new folder path.
    pub fn move_folder(&self, from: &str, dest_parent: Option<&str>) -> Result<String> {
        let from = normalize_folder_path(from)?;
        let from_dir = self.checked_path(&from)?;
        if !from_dir.is_dir() {
            bail!("Folder '{from}' not found");
        }

        let name = from.rsplit('/').next().context("Invalid folder path")?;
        let new_path = match dest_parent {
            Some(parent) if !parent.trim().is_empty() => {
                let parent = normalize_folder_path(parent)?;
                if parent == from || parent.starts_with(&format!("{from}/")) {
                    bail!("Cannot move folder into itself or a subfolder");
                }
                format!("{parent}/{name}")
            }
            _ => name.to_string(),
        };

        if from == new_path {
            return Ok(new_path);
        }

        let to_dir = self.checked_path(&new_path)?;
        if to_dir.exists() {
            bail!("Folder '{new_path}' already exists");
        }

        if let Some(parent) = to_dir.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("Cannot create parent directory for '{new_path}'"))?;
        }

        fs::rename(&from_dir, &to_dir)
            .with_context(|| format!("Cannot move folder '{from}' to '{new_path}'"))?;
        Ok(new_path)
    }

    /// Rename a note (updates file id from title and `#` heading in content).
    pub fn rename_note(&self, from: &str, new_title: &str) -> Result<String> {
        let from_id = resolve_note_id(from)?;
        let new_title = new_title.trim();
        if new_title.is_empty() {
            bail!("Note title cannot be empty");
        }
        let new_file = filename_from_title(new_title)?;

        let new_id = match from_id.rsplit_once('/') {
            Some((parent, _)) => format!("{parent}/{new_file}"),
            None => new_file,
        };

        let from_path = self.note_file_path(&from_id)?;
        if !from_path.is_file() {
            bail!("Note '{from_id}' not found");
        }

        if from_id == new_id {
            update_file_title(&from_path, new_title)
                .with_context(|| format!("Cannot write note '{from_id}'"))?;
            return Ok(new_id);
        }

        if self.exists(&new_id) {
            bail!("Note '{new_id}' already exists");
        }

        let to_path = self.note_file_path(&new_id)?;
        if let Some(parent) = to_path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("Cannot create parent directory for '{new_id}'"))?;
        }
        move_file_noclobber(&from_path, &to_path)
            .map_err(|error| anyhow::anyhow!("Cannot rename '{from_id}' to '{new_id}': {error}"))?;
        // Read after the atomic move so an edit made immediately before it is
        // preserved. Copying then deleting the source can discard a newer save.
        if let Err(error) = update_file_title(&to_path, new_title) {
            if let Err(rollback) = move_file_noclobber(&to_path, &from_path) {
                return Err(error.context(format!(
                    "Note moved to '{new_id}', but its title could not be updated; \
                     could not move it back to '{from_id}': {rollback}"
                )));
            }
            return Err(error.context(format!("Cannot update title; note remains at '{from_id}'")));
        }
        Ok(new_id)
    }

    /// Rename a folder in place (same parent, new name). Returns the new path.
    pub fn rename_folder(&self, from: &str, new_name: &str) -> Result<String> {
        let from = normalize_folder_path(from)?;
        let new_name = new_name.trim();
        if new_name.is_empty() {
            bail!("Folder name cannot be empty");
        }
        if new_name.contains('/') || new_name.contains('\\') {
            bail!("Folder name cannot contain path separators");
        }
        validate_path_components(new_name)?;

        let new_path = match from.rsplit_once('/') {
            Some((parent, _)) => format!("{parent}/{new_name}"),
            None => new_name.to_string(),
        };

        let from_dir = self.checked_path(&from)?;
        if !from_dir.is_dir() {
            bail!("Folder '{from}' not found");
        }
        if from == new_path {
            return Ok(new_path);
        }

        let to_dir = self.checked_path(&new_path)?;
        if to_dir.exists() {
            bail!("Folder '{new_path}' already exists");
        }

        fs::rename(&from_dir, &to_dir)
            .with_context(|| format!("Cannot rename folder '{from}' to '{new_path}'"))?;
        Ok(new_path)
    }

    /// Delete a folder and all contents recursively.
    pub fn delete_folder(&self, path: &str) -> Result<()> {
        let path = normalize_folder_path(path)?;
        let dir = self.checked_path(&path)?;
        if !dir.is_dir() {
            bail!("Folder '{path}' not found");
        }
        if dir == self.root {
            bail!("Cannot delete vault root");
        }
        fs::remove_dir_all(&dir).with_context(|| format!("Cannot delete folder '{path}'"))?;
        Ok(())
    }

    /// Delete a non-note file (attachment) by vault-relative path.
    pub fn delete_file(&self, rel: &str) -> Result<()> {
        let rel = rel.trim().replace('\\', "/");
        let rel = rel.trim_start_matches('/');
        validate_path_components(rel)?;
        let path = self.checked_path(rel)?;
        if !path.is_file() {
            bail!("File '{rel}' not found");
        }
        if !is_attachment_file(&path) {
            bail!("Only attachments can be deleted this way: '{rel}'");
        }
        fs::remove_file(&path).with_context(|| format!("Cannot delete '{rel}'"))
    }

    pub fn exists(&self, name: &str) -> bool {
        self.note_file_path(name)
            .ok()
            .is_some_and(|path| path.exists())
    }

    /// Return the stored spelling of an existing note's vault-relative id.
    pub fn canonical_note_id(&self, name: &str) -> Result<String> {
        let path = self.note_file_path(name)?.canonicalize()?;
        if !path.is_file() || path.extension().is_none_or(|ext| ext != "md") {
            bail!("Expected a Markdown note");
        }
        relative_note_id(&self.root.canonicalize()?, &path)
    }

    /// Returns the on-disk path for `name` (relative note id).
    pub fn path_for(&self, name: &str) -> PathBuf {
        self.note_file_path(name)
            .unwrap_or_else(|_| self.root.join(name))
    }

    /// Build a note id from an optional folder path and a human title.
    pub fn note_id_from_title(&self, folder: Option<&str>, title: &str) -> Result<String> {
        let file = filename_from_title(title)?;
        match folder {
            Some(folder) if !folder.trim().is_empty() => {
                let folder = normalize_folder_path(folder)?;
                Ok(format!("{folder}/{file}"))
            }
            _ => Ok(file),
        }
    }

    /// Directory for pasted / attached images: `<vault>/attachments`.
    pub fn attachments_dir(&self) -> PathBuf {
        self.root.join("attachments")
    }

    /// Save raw bytes into `folder` (vault-relative; `None` / `""` = vault root),
    /// returning the vault-relative path. The file name is made unique across
    /// the whole vault so a bare `![[name]]` embed always resolves to it.
    /// An empty `filename` gets the default `Pasted image <stamp>.png`.
    pub fn save_attachment(
        &self,
        folder: Option<&str>,
        filename: &str,
        bytes: &[u8],
    ) -> Result<String> {
        let dir = match folder.map(str::trim).filter(|f| !f.is_empty()) {
            Some(f) => self.checked_path(&normalize_folder_path(f)?)?,
            None => self.root.clone(),
        };
        fs::create_dir_all(&dir).with_context(|| format!("Cannot create {}", dir.display()))?;
        let safe = if filename.trim().is_empty() {
            pasted_image_filename("png")
        } else {
            sanitize_attachment_name(filename)?
        };
        let taken = self.attachment_names()?;
        let dest = unique_attachment_path(&dir, &safe, &taken)?;
        atomic_write(&dest, bytes, false)
            .with_context(|| format!("Cannot write attachment {}", dest.display()))?;
        let rel = dest
            .strip_prefix(&self.root)
            .context("Attachment outside vault")?;
        Ok(rel.to_string_lossy().replace('\\', "/"))
    }

    /// Lower-cased file names of every attachment in the vault.
    fn attachment_names(&self) -> Result<std::collections::HashSet<String>> {
        let mut out = std::collections::HashSet::new();
        for path in self.attachment_files()? {
            if let Some(n) = path.file_name().and_then(|n| n.to_str()) {
                out.insert(n.to_lowercase());
            }
        }
        Ok(out)
    }

    fn attachment_files(&self) -> Result<Vec<PathBuf>> {
        fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let path = entry.path();
                if entry.file_type()?.is_symlink()
                    || entry.file_name().to_string_lossy().starts_with('.')
                {
                    continue;
                }
                if path.is_dir() {
                    walk(&path, out)?;
                } else if entry.file_type()?.is_file() && is_attachment_file(&path) {
                    out.push(path);
                }
            }
            Ok(())
        }
        let mut out = Vec::new();
        walk(&self.root, &mut out)?;
        Ok(out)
    }

    /// Resolve an embed target to a file inside the vault, vault-style:
    /// a path with `/` is vault-relative; a bare name is looked up in the
    /// vault root, then `attachments/`, then anywhere (shortest path wins).
    pub fn attachment_path(&self, target: &str) -> Result<PathBuf> {
        let target = target.trim().trim_start_matches('/').replace('\\', "/");
        if target.is_empty() {
            bail!("Invalid attachment path");
        }
        validate_path_components(&target)?;
        let root = fs::canonicalize(&self.root).unwrap_or_else(|_| self.root.clone());
        let inside = |p: PathBuf| -> Result<PathBuf> {
            let canon =
                fs::canonicalize(&p).with_context(|| format!("Attachment not found: {target}"))?;
            if !canon.starts_with(&root) {
                bail!("Attachment path escaped the vault");
            }
            Ok(canon)
        };
        if target.contains('/') {
            return inside(self.root.join(&target));
        }
        for candidate in [
            self.root.join(&target),
            self.attachments_dir().join(&target),
        ] {
            if candidate.is_file() {
                return inside(candidate);
            }
        }
        let wanted = target.to_lowercase();
        let found = self
            .attachment_files()?
            .into_iter()
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.to_lowercase() == wanted)
            })
            .min_by_key(|p| p.components().count());
        match found {
            Some(p) => inside(p),
            None => bail!("Attachment not found: {target}"),
        }
    }

    /// Read an attachment's bytes (vault-relative path or bare name).
    pub fn read_attachment(&self, rel: &str) -> Result<Vec<u8>> {
        let path = self.attachment_path(rel)?;
        fs::read(&path).with_context(|| format!("Attachment not found: {rel}"))
    }

    fn note_file_path(&self, name: &str) -> Result<PathBuf> {
        let id = resolve_note_id(name)?;
        self.checked_path(&format!("{id}.md"))
    }

    // Symlinks inside a vault can point outside it or form cycles. The vault
    // root itself may be a symlink chosen by the user.
    fn checked_path(&self, relative: &str) -> Result<PathBuf> {
        let mut path = self.root.clone();
        for component in Path::new(relative).components() {
            let Component::Normal(name) = component else {
                bail!("Path must stay within the vault");
            };
            path.push(name);
            match fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    bail!(
                        "Symbolic links inside the vault are not supported: {}",
                        path.display()
                    );
                }
                Ok(metadata) if !metadata.is_file() && !metadata.is_dir() => {
                    bail!("Unsupported vault entry: {}", path.display());
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(path)
    }

    pub fn search(&self, query: &str) -> Result<Vec<(Note, Vec<String>)>> {
        if query.trim().is_empty() {
            return Ok(vec![]);
        }
        let q = query.to_lowercase();
        let mut results = Vec::new();
        let mut paths = Vec::new();
        collect_md_paths_recursive(&self.root, &mut paths)?;

        for path in paths {
            let (note, content) = match Note::from_path_with_content(&self.root, &path) {
                Ok(pair) => pair,
                Err(e) => {
                    eprintln!("warning: skipping {}: {e}", path.display());
                    continue;
                }
            };
            let matches: Vec<String> = content
                .lines()
                .filter(|l| l.to_lowercase().contains(&q))
                .map(|l| l.trim().to_string())
                .take(3)
                .collect();

            if note.title.to_lowercase().contains(&q)
                || note.name.to_lowercase().contains(&q)
                || !matches.is_empty()
            {
                results.push((note, matches));
            }
        }
        results.sort_by_key(|(note, _)| std::cmp::Reverse(note.modified_raw));
        Ok(results)
    }

    /// Outgoing wikilinks and backlinks for a note (for graph / info panels).
    pub fn note_graph(&self, slug: &str) -> Result<NoteGraph> {
        let current_path = self.note_file_path(slug)?;
        let (current, body) = Note::from_path_with_content(&self.root, &current_path)?;
        let candidate = LinkIndex::new([(current.name.as_str(), current.title.as_str())]);
        let mut paths = Vec::new();
        collect_md_paths_recursive(&self.root, &mut paths)?;
        let mut notes = Vec::with_capacity(paths.len());
        for path in paths {
            let (note, incoming) = if path == current_path {
                (current.clone(), Vec::new())
            } else {
                let Ok((note, text)) = Note::from_path_with_content(&self.root, &path) else {
                    continue;
                };
                let incoming = wikilinks(&text)
                    .filter(|link| candidate.resolve(link.note).is_some())
                    .map(|link| link.note.to_owned())
                    .collect();
                (note, incoming)
            };
            let linked = LinkedNote {
                slug: note.name,
                title: note.title,
            };
            notes.push((note.modified_raw, linked, incoming));
        }
        let index = LinkIndex::new(
            notes
                .iter()
                .map(|(_, note, _)| (note.slug.as_str(), note.title.as_str())),
        );
        let targets: HashSet<_> = wikilinks(&body)
            .filter_map(|link| index.resolve(link.note))
            .collect();
        let mut outgoing = Vec::new();
        let mut backlinks = Vec::new();
        for (modified, note, incoming) in &notes {
            if targets.contains(note.slug.as_str()) {
                outgoing.push((*modified, note.clone()));
            }
            if incoming
                .iter()
                .any(|target| index.resolve(target) == Some(current.name.as_str()))
            {
                backlinks.push((*modified, note.clone()));
            }
        }
        let newest_first = |mut links: Vec<(u64, LinkedNote)>| {
            links.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
            links.into_iter().map(|(_, note)| note).collect()
        };
        Ok(NoteGraph {
            outgoing: newest_first(outgoing),
            backlinks: newest_first(backlinks),
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinkedNote {
    pub slug: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NoteGraph {
    pub outgoing: Vec<LinkedNote>,
    pub backlinks: Vec<LinkedNote>,
}

// ---------------------------------------------------------------------------
// Vault tree
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum VaultNode {
    Folder {
        name: String,
        path: String,
        children: Vec<VaultNode>,
    },
    Note {
        slug: String,
        title: String,
        created: String,
        modified: String,
        size: u64,
        preview: String,
        tags: Vec<String>,
    },
    /// Non-note file shown in the tree (images, PDFs — attachments).
    File {
        name: String,
        /// Vault-relative path including the extension.
        path: String,
        modified: String,
        size: u64,
    },
}

/// Extensions listed in the vault tree besides `.md` notes.
pub const ATTACHMENT_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "svg", "avif", "bmp", "pdf",
];

pub fn attachment_mime_type(name: &str) -> &'static str {
    let extension = name.rsplit_once('.').map_or("", |(_, ext)| ext);
    match extension.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

fn is_attachment_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ATTACHMENT_EXTS.contains(&e.to_ascii_lowercase().as_str()))
}

// ---------------------------------------------------------------------------
// Note metadata
// ---------------------------------------------------------------------------

fn format_file_time(t: std::time::SystemTime) -> String {
    let dt: chrono::DateTime<Local> = t.into();
    dt.format("%Y-%m-%d %H:%M").to_string()
}

fn is_created_stamp(line: &str) -> bool {
    let t = line.trim();
    t.starts_with("*Created:") && t.ends_with('*')
}

fn note_title(name: &str, content: &str) -> String {
    content
        .lines()
        .find(|l| l.starts_with("# "))
        .map(|l| l.trim_start_matches("# ").trim())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| name.rsplit('/').next().unwrap_or(name))
        .to_owned()
}

fn set_content_title(content: &str, title: &str) -> String {
    if content.starts_with("# ") {
        let line_end = content.find('\n').map_or(content.len(), |end| {
            content[..end].trim_end_matches('\r').len()
        });
        format!("# {title}{}", &content[line_end..])
    } else {
        format!("# {title}\n\n{content}")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Note {
    pub name: String,
    pub title: String,
    /// Stored as a `String` so serialisation is cross-platform.
    pub path: String,
    pub created: String,
    pub modified: String,
    pub modified_raw: u64,
    pub size: u64,
    pub preview: String,
    pub tags: Vec<String>,
}

impl Note {
    pub fn from_path(root: &Path, path: &Path) -> Result<Self> {
        let (note, _) = Self::from_path_with_content(root, path)?;
        Ok(note)
    }

    /// Like `from_path` but also returns the raw file content.
    fn from_path_with_content(root: &Path, path: &Path) -> Result<(Self, String)> {
        let content =
            fs::read_to_string(path).with_context(|| format!("Cannot read {}", path.display()))?;
        let meta = fs::metadata(path).with_context(|| format!("Cannot stat {}", path.display()))?;
        let name = relative_note_id(root, path)?;

        let title = note_title(&name, &content);

        let preview: String = content
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty() && !is_created_stamp(l))
            .take(2)
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(120)
            .collect();

        let tags = extract_tags(&content);

        let created_time = meta.created().ok().or_else(|| meta.modified().ok());
        let created = created_time.map(format_file_time).unwrap_or_default();

        let sys_time = meta.modified().ok();
        let modified_raw = sys_time
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let modified = sys_time.map(format_file_time).unwrap_or_default();

        let note = Self {
            name,
            title,
            path: path.to_string_lossy().into_owned(),
            created,
            modified,
            modified_raw,
            size: meta.len(),
            preview,
            tags,
        };
        Ok((note, content))
    }
}

// ---------------------------------------------------------------------------
// Public helpers
// ---------------------------------------------------------------------------

/// Convert an arbitrary string into a URL/filename-safe slug.
///
/// Rules:
/// - lower-case
/// - alphanumeric characters and `-` are kept
/// - everything else becomes `-`
/// - leading/trailing/consecutive `-` are collapsed
///
/// Returns an empty string for inputs that contain no alphanumeric characters.
pub fn slugify(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// Extract `#tag` tokens from note content.
///
/// A token qualifies as a tag when it:
/// - starts with `#`
/// - has at least one alphanumeric character after `#`
/// - appears after a word boundary (not at the very start of a line,
///   which would be a Markdown heading)
///
/// Only alphanumeric characters, `-`, and `_` are included in the tag name —
/// trailing punctuation like `#rust,` yields the tag `rust`.
pub fn extract_tags(content: &str) -> Vec<String> {
    let mut tags = Vec::new();
    for line in content.lines() {
        // Skip Markdown headings (# / ## / ### etc.)
        if line.starts_with('#') {
            continue;
        }
        for word in line.split_whitespace() {
            if word.starts_with('#') && word.len() > 1 {
                let tag: String = word
                    .trim_start_matches('#')
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '-' || *c == '_')
                    .collect();
                if !tag.is_empty() && !tags.contains(&tag) {
                    tags.push(tag);
                }
            }
        }
    }
    tags
}

/// Extract `[[wikilink]]` targets from note content (deduplicated, in order).
pub fn extract_wikilinks(content: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    wikilinks(content)
        .map(|link| link.destination)
        .filter(|destination| seen.insert(*destination))
        .map(str::to_owned)
        .collect()
}

// ---------------------------------------------------------------------------
// Private helpers
// ---------------------------------------------------------------------------

fn move_file_noclobber(from: &Path, to: &Path) -> Result<()> {
    match native_move_noclobber(from, to) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {
            Err(error).context("Cannot move notes between filesystems; copy the note instead")
        }
        Err(error) => Err(error).context("Cannot atomically move note without replacing a file"),
    }
}

#[cfg(any(
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android",
    target_os = "redox"
))]
fn native_move_noclobber(from: &Path, to: &Path) -> std::io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).map_err(Into::into)
}

#[cfg(windows)]
fn native_move_noclobber(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    let from: Vec<_> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<_> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    if from[..from.len() - 1].contains(&0) || to[..to.len() - 1].contains(&0) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "File path contains a null character",
        ));
    }
    // Both pointers remain valid, NUL-terminated UTF-16 for this call. No flags
    // means neither replacing a destination nor copying across volumes.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(any(
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android",
    target_os = "redox",
    windows
)))]
fn native_move_noclobber(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Atomic note moves are not supported on this platform",
    ))
}

fn update_file_title(path: &Path, title: &str) -> Result<()> {
    let content = fs::read_to_string(path)?;
    atomic_write(path, set_content_title(&content, title).as_bytes(), true)
}

fn atomic_write(path: &Path, content: &[u8], overwrite: bool) -> Result<()> {
    let file = stage_write(path, content, overwrite)?;
    if overwrite {
        file.persist(path)?;
    } else {
        file.persist_noclobber(path)?;
    }
    Ok(())
}

fn stage_write(path: &Path, content: &[u8], overwrite: bool) -> Result<tempfile::NamedTempFile> {
    let parent = path.parent().context("File has no parent directory")?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    if overwrite {
        match fs::metadata(path) {
            Ok(metadata) => {
                if metadata.permissions().readonly() {
                    bail!("File is read-only: {}", path.display());
                }
                file.as_file().set_permissions(metadata.permissions())?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    file.write_all(content)?;
    file.as_file().sync_all()?;
    Ok(file)
}

fn collect_md_paths_recursive(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in
        fs::read_dir(dir).with_context(|| format!("Cannot read directory: {}", dir.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_symlink() || entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect_md_paths_recursive(&path, out)?;
        } else if entry.file_type()?.is_file() && path.extension().is_some_and(|e| e == "md") {
            out.push(path);
        }
    }
    Ok(())
}

fn collect_notes_recursive(root: &Path, dir: &Path, out: &mut Vec<Note>) -> Result<()> {
    let mut paths = Vec::new();
    collect_md_paths_recursive(dir, &mut paths)?;
    for path in paths {
        match Note::from_path(root, &path) {
            Ok(note) => out.push(note),
            Err(e) => eprintln!("warning: skipping {}: {e}", path.display()),
        }
    }
    Ok(())
}

fn read_tree_dir(root: &Path, dir: &Path) -> Result<Vec<VaultNode>> {
    let mut folders = Vec::new();
    let mut notes = Vec::new();
    let mut files = Vec::new();

    for entry in
        fs::read_dir(dir).with_context(|| format!("Cannot read directory: {}", dir.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if entry.file_type()?.is_symlink() || name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            let rel = relative_note_id(root, &path)?;
            let children = read_tree_dir(root, &path)?;
            folders.push(VaultNode::Folder {
                name,
                path: rel,
                children,
            });
        } else if entry.file_type()?.is_file() && path.extension().is_some_and(|e| e == "md") {
            match Note::from_path(root, &path) {
                Ok(note) => notes.push(VaultNode::Note {
                    slug: note.name,
                    title: note.title,
                    created: note.created,
                    modified: note.modified,
                    size: note.size,
                    preview: note.preview,
                    tags: note.tags,
                }),
                Err(e) => eprintln!("warning: skipping {}: {e}", path.display()),
            }
        } else if entry.file_type()?.is_file() && is_attachment_file(&path) {
            let meta = entry.metadata().ok();
            let rel = path
                .strip_prefix(root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| name.clone());
            files.push(VaultNode::File {
                name,
                path: rel,
                modified: meta
                    .as_ref()
                    .and_then(|m| m.modified().ok())
                    .map(format_file_time)
                    .unwrap_or_default(),
                size: meta.map(|m| m.len()).unwrap_or(0),
            });
        }
    }

    folders.sort_by(|a, b| node_label(a).cmp(node_label(b)));
    notes.sort_by(|a, b| node_label(a).cmp(node_label(b)));
    files.sort_by(|a, b| node_label(a).cmp(node_label(b)));
    Ok(folders.into_iter().chain(notes).chain(files).collect())
}

fn node_label(node: &VaultNode) -> &str {
    match node {
        VaultNode::Folder { name, .. } | VaultNode::File { name, .. } => name,
        VaultNode::Note { title, .. } => title,
    }
}

fn relative_note_id(root: &Path, path: &Path) -> Result<String> {
    let rel = path
        .strip_prefix(root)
        .with_context(|| format!("Path {} is outside vault root", path.display()))?;
    let rel = rel.with_extension("");
    Ok(rel.to_string_lossy().replace('\\', "/"))
}

/// Resolve a note id used in CRUD APIs (relative path without `.md`, as on disk).
pub fn resolve_note_id(name: &str) -> Result<String> {
    let name = name.trim().replace('\\', "/");
    if name.is_empty() {
        bail!("Note id cannot be empty");
    }
    if name.starts_with('/') {
        bail!("Note id must be relative");
    }
    validate_path_components(&name)?;
    Ok(name)
}

fn sanitize_attachment_name(filename: &str) -> Result<String> {
    let name = filename.trim().replace('\\', "/");
    let name = name.rsplit('/').next().unwrap_or(&name).trim();
    if name.is_empty() || name == "." || name == ".." {
        bail!("Attachment filename cannot be empty");
    }
    let safe: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | '\0' => '-',
            c if c.is_control() => '-',
            c => c,
        })
        .collect();
    if safe.is_empty() {
        bail!("Attachment filename cannot be empty");
    }
    Ok(safe)
}

/// `taken`: lower-cased names already used anywhere in the vault.
fn unique_attachment_path(
    dir: &Path,
    filename: &str,
    taken: &std::collections::HashSet<String>,
) -> Result<PathBuf> {
    let free = |name: &str| !taken.contains(&name.to_lowercase()) && !dir.join(name).exists();
    if free(filename) {
        return Ok(dir.join(filename));
    }
    let stem = Path::new(filename)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("image");
    let ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("png");
    for i in 1..10_000 {
        let alt = format!("{stem} {i}.{ext}");
        if free(&alt) {
            return Ok(dir.join(alt));
        }
    }
    bail!("Cannot allocate unique attachment name for '{filename}'");
}

/// vault-style default name for a clipboard paste.
pub fn pasted_image_filename(ext: &str) -> String {
    let stamp = Local::now().format("%Y%m%d%H%M%S");
    let ext = ext.trim_start_matches('.').to_ascii_lowercase();
    let ext = if ext.is_empty() { "png" } else { ext.as_str() };
    format!("Pasted image {stamp}.{ext}")
}

fn normalize_folder_path(path: &str) -> Result<String> {
    let path = path.trim().replace('\\', "/");
    if path.is_empty() {
        bail!("Folder path cannot be empty");
    }
    if path.starts_with('/') {
        bail!("Folder path must be relative");
    }
    validate_path_components(&path)?;
    Ok(path)
}

fn validate_path_components(path: &str) -> Result<()> {
    for part in path.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            bail!("Invalid path component in '{path}'");
        }
    }
    Ok(())
}

/// Note filename stem (= slug / note id for root notes): same as title, trimmed.
fn filename_from_title(title: &str) -> Result<String> {
    let name = title.trim();
    if name.is_empty() {
        bail!("Note title cannot be empty");
    }
    if name.contains('/') || name.contains('\\') {
        bail!("Note title cannot contain path separators");
    }
    validate_path_components(name)?;
    Ok(name.to_string())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    // ── Helpers ────────────────────────────────────────────────────────────

    fn temp_store() -> (TempDir, Store) {
        let dir = TempDir::new().expect("tempdir");
        let store = Store::with_root(dir.path().to_path_buf()).expect("store");
        (dir, store)
    }

    // ── slugify ────────────────────────────────────────────────────────────

    #[test]
    fn slugify_basic() {
        assert_eq!(slugify("Hello World"), "hello-world");
    }

    #[test]
    fn slugify_special_chars() {
        assert_eq!(slugify("Hello, World!"), "hello-world");
    }

    #[test]
    fn slugify_empty_string() {
        assert_eq!(slugify(""), "");
    }

    #[test]
    fn slugify_already_a_slug() {
        assert_eq!(slugify("hello-world"), "hello-world");
    }

    #[test]
    fn slugify_numbers() {
        assert_eq!(slugify("Note 123"), "note-123");
    }

    #[test]
    fn slugify_consecutive_spaces() {
        assert_eq!(slugify("a   b"), "a-b");
    }

    #[test]
    fn slugify_leading_trailing_dashes() {
        assert_eq!(slugify("  hello  "), "hello");
    }

    #[test]
    fn slugify_only_special_chars() {
        assert_eq!(slugify("!!!"), "");
    }

    #[test]
    fn slugify_mixed_case() {
        assert_eq!(slugify("MyCamelCase"), "mycamelcase");
    }

    #[test]
    fn slugify_hyphen_preserved() {
        assert_eq!(slugify("my-note"), "my-note");
    }

    // ── extract_tags ───────────────────────────────────────────────────────

    #[test]
    fn tags_basic() {
        let tags = extract_tags("Hello #rust #programming world");
        assert!(tags.contains(&"rust".to_string()));
        assert!(tags.contains(&"programming".to_string()));
    }

    #[test]
    fn tags_empty_content() {
        assert!(extract_tags("No tags here").is_empty());
    }

    #[test]
    fn tags_heading_not_a_tag() {
        // Lines that start with # are headings — should be skipped
        assert!(extract_tags("# My Heading").is_empty());
        assert!(extract_tags("## Section").is_empty());
    }

    #[test]
    fn tags_deduplication() {
        let tags = extract_tags("word #rust another #rust");
        assert_eq!(tags.iter().filter(|t| *t == "rust").count(), 1);
    }

    #[test]
    fn tags_strip_trailing_punctuation() {
        // #rust, should yield "rust", not "rust,"
        let tags = extract_tags("Check out #rust, it's great");
        assert!(tags.contains(&"rust".to_string()), "got: {tags:?}");
        assert!(!tags.iter().any(|t| t.contains(',')));
    }

    #[test]
    fn tags_multiline() {
        let content = "line one #alpha\nline two #beta\n# Heading #notag";
        let tags = extract_tags(content);
        assert!(tags.contains(&"alpha".to_string()));
        assert!(tags.contains(&"beta".to_string()));
        assert!(!tags.contains(&"notag".to_string()));
    }

    // ── Store::exists / write / read / delete ──────────────────────────────

    #[test]
    fn store_write_and_read_roundtrip() {
        let (_dir, store) = temp_store();
        store.write("test-note", "# Test\n\nContent").unwrap();
        assert_eq!(store.read("test-note").unwrap(), "# Test\n\nContent");
    }

    #[test]
    fn conditional_edits_never_create_notes_and_discard_conflicting_writes() {
        let (dir, store) = temp_store();
        assert!(store.replace_if("Plan", "new", |_| true).is_err());
        assert!(!store.exists("Plan"));
        store.create("Plan", "draft").unwrap();
        assert!(
            !store
                .replace_if("Plan", "new", |old| old == "previous")
                .unwrap()
        );
        assert_eq!(store.read("Plan").unwrap(), "draft");
        assert!(
            store
                .replace_if("Plan", "new", |old| old == "draft")
                .unwrap()
        );
        assert_eq!(store.read("Plan").unwrap(), "new");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn simultaneous_creates_do_not_overwrite_the_winner() {
        let (dir, _) = temp_store();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let attempts: Vec<_> = (0..8)
            .map(|index| {
                let root = dir.path().to_owned();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let store = Store::with_root(root).unwrap();
                    let content = format!("Content from writer {index}");
                    barrier.wait();
                    store.create("shared", &content).ok().map(|_| content)
                })
            })
            .collect();
        let winners: Vec<_> = attempts
            .into_iter()
            .filter_map(|t| t.join().unwrap())
            .collect();
        assert_eq!(winners.len(), 1);
        assert_eq!(
            fs::read_to_string(dir.path().join("shared.md")).unwrap(),
            winners[0]
        );
    }

    #[cfg(unix)]
    #[test]
    fn saves_replace_complete_files_and_preserve_permissions() {
        use std::io::Read;
        use std::os::unix::fs::PermissionsExt;

        let (_dir, store) = temp_store();
        store.write("note", "old content").unwrap();
        let path = store.path_for("note");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        let mut original = fs::File::open(&path).unwrap();
        store.write("note", "new content").unwrap();
        let mut previous = String::new();
        original.read_to_string(&mut previous).unwrap();
        assert_eq!(
            previous, "old content",
            "save must not truncate the original file"
        );
        assert_eq!(store.read("note").unwrap(), "new content");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );

        fs::set_permissions(&path, fs::Permissions::from_mode(0o440)).unwrap();
        assert!(store.write("note", "should fail").is_err());
        assert_eq!(store.read("note").unwrap(), "new content");
    }

    #[cfg(unix)]
    #[test]
    fn special_files_cannot_be_opened_or_replaced_as_notes() {
        let (_dir, store) = temp_store();
        let pipe = std::process::Command::new("mkfifo")
            .arg(store.root.join("pipe.md"))
            .status()
            .unwrap();
        assert!(pipe.success());
        assert!(store.note_file_path("pipe").is_err());
        assert!(store.write("pipe", "new").is_err());
        assert!(store.list_notes().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn vault_operations_do_not_follow_symbolic_links() {
        use std::os::unix::fs::symlink;

        let (_dir, store) = temp_store();
        let outside = TempDir::new().unwrap();
        fs::write(outside.path().join("secret.md"), "outside note").unwrap();
        fs::write(outside.path().join("image.png"), b"outside image").unwrap();
        symlink(outside.path(), store.root.join("external")).unwrap();
        symlink(&store.root, store.root.join("cycle")).unwrap();
        symlink(
            outside.path().join("secret.md"),
            store.root.join("linked.md"),
        )
        .unwrap();
        store.write("local", "inside note").unwrap();
        assert_eq!(store.list_notes().unwrap().len(), 1);
        assert_eq!(store.list_tree().unwrap().len(), 1);
        assert!(store.search("outside").unwrap().is_empty());
        assert!(store.read("linked").is_err());
        assert!(store.write("linked", "overwrite").is_err());
        assert!(store.write("external/secret", "overwrite").is_err());
        assert!(store.delete("external/secret").is_err());
        assert!(store.delete_file("external/image.png").is_err());
        assert!(store.create_folder("external/new-folder").is_err());
        assert!(store.move_note("local", Some("external")).is_err());
        assert!(store.rename_note("external/secret", "renamed").is_err());
        assert!(store.delete_folder("external").is_err());
        assert!(
            store
                .save_attachment(Some("external"), "photo.png", b"photo")
                .is_err()
        );
        assert!(store.read_attachment("image.png").is_err());
        assert!(store.read_attachment("external/image.png").is_err());
        assert_eq!(
            fs::read_to_string(outside.path().join("secret.md")).unwrap(),
            "outside note"
        );
        assert!(outside.path().join("image.png").is_file());
    }

    #[test]
    fn hidden_notes_are_excluded_from_tree_and_search() {
        let (_dir, store) = temp_store();
        store.write(".trash/removed", "private content").unwrap();
        store.write(".hidden", "private content").unwrap();
        store.write("visible", "public content").unwrap();
        assert_eq!(store.list_tree().unwrap().len(), 1);
        assert_eq!(store.list_notes().unwrap().len(), 1);
        assert!(store.search("private").unwrap().is_empty());
    }

    #[test]
    fn rename_folder_requires_an_existing_folder_and_a_single_name() {
        let (_dir, store) = temp_store();
        assert!(store.rename_folder("missing", "missing").is_err());
        store.create_folder("source").unwrap();
        store.create_folder("target").unwrap();
        assert!(store.rename_folder("source", "target/nested").is_err());
        assert!(store.rename_folder("source", r"target\nested").is_err());
        assert!(store.root.join("source").is_dir());
    }

    #[test]
    fn store_write_preserves_title_as_filename() {
        let (_dir, store) = temp_store();
        store.write("My Note", "content").unwrap();
        assert!(store.exists("My Note"));
        assert!(store.root.join("My Note.md").exists());
    }

    #[test]
    fn store_exists_false_for_missing() {
        let (_dir, store) = temp_store();
        assert!(!store.exists("ghost"));
    }

    #[test]
    fn store_exists_true_after_write() {
        let (_dir, store) = temp_store();
        store.write("hello", "world").unwrap();
        assert!(store.exists("hello"));
    }

    #[test]
    fn store_delete_removes_file() {
        let (_dir, store) = temp_store();
        store.write("del-me", "bye").unwrap();
        assert!(store.exists("del-me"));
        store.delete("del-me").unwrap();
        assert!(!store.exists("del-me"));
    }

    #[test]
    fn store_delete_nonexistent_returns_err() {
        let (_dir, store) = temp_store();
        assert!(store.delete("ghost").is_err());
    }

    #[test]
    fn store_read_nonexistent_returns_err() {
        let (_dir, store) = temp_store();
        assert!(store.read("ghost").is_err());
    }

    #[test]
    fn store_write_empty_id_returns_err() {
        let (_dir, store) = temp_store();
        assert!(store.write("", "content").is_err());
        assert!(store.write("  ", "content").is_err());
    }

    #[test]
    fn store_read_empty_id_returns_err() {
        let (_dir, store) = temp_store();
        assert!(store.read("").is_err());
    }

    #[test]
    fn store_exists_empty_slug_returns_false() {
        let (_dir, store) = temp_store();
        assert!(!store.exists("!!!"));
    }

    // ── list_notes ─────────────────────────────────────────────────────────

    #[test]
    fn list_empty_store() {
        let (_dir, store) = temp_store();
        let notes = store.list_notes().unwrap();
        assert!(notes.is_empty());
    }

    #[test]
    fn list_returns_all_md_files() {
        let (_dir, store) = temp_store();
        store.write("note-a", "# Note A").unwrap();
        store.write("note-b", "# Note B").unwrap();
        // A non-.md file should be ignored
        fs::write(store.root.join("other.txt"), "ignored").unwrap();
        let notes = store.list_notes().unwrap();
        assert_eq!(notes.len(), 2);
    }

    #[test]
    fn list_title_extracted_from_h1() {
        let (_dir, store) = temp_store();
        store.write("my-note", "# Great Title\n\nBody").unwrap();
        let notes = store.list_notes().unwrap();
        assert_eq!(notes[0].title, "Great Title");
    }

    #[test]
    fn list_title_falls_back_to_slug() {
        let (_dir, store) = temp_store();
        store.write("my-note", "No heading here").unwrap();
        let notes = store.list_notes().unwrap();
        assert_eq!(notes[0].title, "my-note");
    }

    #[test]
    fn list_preview_skips_headings() {
        let (_dir, store) = temp_store();
        store.write("p", "# Heading\n\nFirst real line").unwrap();
        let notes = store.list_notes().unwrap();
        assert!(notes[0].preview.contains("First real line"));
        assert!(!notes[0].preview.contains("Heading"));
    }

    #[test]
    fn list_tags_populated() {
        let (_dir, store) = temp_store();
        store.write("t", "# T\n\nContent #rust #coding").unwrap();
        let notes = store.list_notes().unwrap();
        assert!(notes[0].tags.contains(&"rust".to_string()));
        assert!(notes[0].tags.contains(&"coding".to_string()));
    }

    #[test]
    fn list_sorted_newest_first() {
        let (_dir, store) = temp_store();
        store.write("alpha", "# A").unwrap();
        store.write("beta", "# B").unwrap();

        // Set alpha's mtime to epoch+1 s and beta's to epoch+2 s explicitly,
        // so this test is independent of OS/sandbox mtime resolution.
        let t_old = filetime::FileTime::from_unix_time(1, 0);
        let t_new = filetime::FileTime::from_unix_time(2, 0);
        filetime::set_file_mtime(store.path_for("alpha"), t_old).unwrap();
        filetime::set_file_mtime(store.path_for("beta"), t_new).unwrap();

        let notes = store.list_notes().unwrap();
        assert_eq!(notes.len(), 2);
        assert_eq!(
            notes[0].name, "beta",
            "expected 'beta' (newer mtime) first; got '{}'",
            notes[0].name
        );
    }

    // ── search ─────────────────────────────────────────────────────────────

    #[test]
    fn search_finds_by_content() {
        let (_dir, store) = temp_store();
        store
            .write("note-a", "# Note A\n\nRust programming is fun")
            .unwrap();
        store
            .write("note-b", "# Note B\n\nPython is dynamic")
            .unwrap();
        let results = store.search("rust").unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].0.name, "note-a");
    }

    #[test]
    fn search_case_insensitive() {
        let (_dir, store) = temp_store();
        store.write("x", "# Rust Programming\n\ncontent").unwrap();
        assert_eq!(store.search("RUST").unwrap().len(), 1);
        assert_eq!(store.search("rust").unwrap().len(), 1);
        assert_eq!(store.search("Rust").unwrap().len(), 1);
    }

    #[test]
    fn search_by_title() {
        let (_dir, store) = temp_store();
        store.write("x", "# Unique Title Here\n\nbody").unwrap();
        let r = store.search("Unique Title").unwrap();
        assert_eq!(r.len(), 1);
    }

    #[test]
    fn search_no_results() {
        let (_dir, store) = temp_store();
        store.write("x", "# Note\n\nsome content").unwrap();
        assert!(store.search("xyz123abc").unwrap().is_empty());
    }

    #[test]
    fn search_empty_query_returns_empty() {
        let (_dir, store) = temp_store();
        store.write("x", "content").unwrap();
        assert!(store.search("").unwrap().is_empty());
        assert!(store.search("   ").unwrap().is_empty());
    }

    #[test]
    fn search_returns_matching_lines() {
        let (_dir, store) = temp_store();
        store
            .write("n", "# N\n\nfoo bar\nhello world\nbaz")
            .unwrap();
        let results = store.search("hello").unwrap();
        assert_eq!(results.len(), 1);
        assert!(results[0].1.iter().any(|l| l.contains("hello")));
    }

    // ── path_for ───────────────────────────────────────────────────────────

    #[test]
    fn path_for_ends_with_md() {
        let (_dir, store) = temp_store();
        let p = store.path_for("my note");
        assert!(p.to_str().unwrap().ends_with("my note.md"));
    }

    // ── Note::from_path ────────────────────────────────────────────────────

    #[test]
    fn note_from_path_nonexistent_returns_err() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("ghost.md");
        assert!(Note::from_path(dir.path(), &path).is_err());
    }

    #[test]
    fn note_from_path_parses_correctly() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("my-note.md");
        fs::write(&path, "# My Title\n\nPreview text #tag1").unwrap();
        let note = Note::from_path(dir.path(), &path).unwrap();
        assert_eq!(note.name, "my-note");
        assert_eq!(note.title, "My Title");
        assert!(note.preview.contains("Preview text"));
        assert!(note.tags.contains(&"tag1".to_string()));
        assert!(note.size > 0);
    }

    #[test]
    fn nested_note_roundtrip() {
        let (_dir, store) = temp_store();
        store.write("projects/todo", "# Todo\n\nnested").unwrap();
        assert!(store.exists("projects/todo"));
        assert_eq!(store.read("projects/todo").unwrap(), "# Todo\n\nnested");
        let notes = store.list_notes().unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].name, "projects/todo");
    }

    #[test]
    fn list_tree_nested_folders() {
        let (_dir, store) = temp_store();
        store.create_folder("rust").unwrap();
        store.write("rust/intro", "# Intro").unwrap();
        store.write("readme", "# Readme").unwrap();

        let tree = store.list_tree().unwrap();
        assert_eq!(tree.len(), 2);

        let folder = tree.iter().find_map(|n| match n {
            VaultNode::Folder { name, children, .. } if name == "rust" => Some(children),
            _ => None,
        });
        assert!(folder.is_some());
        assert_eq!(folder.unwrap().len(), 1);
    }

    #[test]
    fn vault_attachments_have_a_media_type() {
        for ext in ATTACHMENT_EXTS {
            assert_ne!(
                attachment_mime_type(&format!("file.{ext}")),
                "application/octet-stream"
            );
        }
        assert_eq!(attachment_mime_type("projects/Plan.PDF"), "application/pdf");
        assert_eq!(attachment_mime_type("photo.JpG"), "image/jpeg");
        assert_eq!(
            attachment_mime_type("archive.pdf/README"),
            "application/octet-stream"
        );
    }

    #[test]
    fn attachments_listed_in_tree_and_deletable() {
        let (_dir, store) = temp_store();
        store.create_folder("research").unwrap();
        let rel = store
            .save_attachment(Some("research"), "", b"png-bytes")
            .unwrap();
        assert!(rel.starts_with("research/Pasted image "));
        let tree = store.list_tree().unwrap();
        let files = tree
            .iter()
            .find_map(|n| match n {
                VaultNode::Folder { name, children, .. } if name == "research" => Some(children),
                _ => None,
            })
            .expect("research folder in tree");
        assert!(matches!(&files[0], VaultNode::File { path, .. } if *path == rel));

        // Bare `![[name]]` resolves anywhere; names stay unique vault-wide.
        let bare = rel.rsplit('/').next().unwrap();
        assert_eq!(store.read_attachment(bare).unwrap(), b"png-bytes");
        let again = store.save_attachment(None, bare, b"x").unwrap();
        assert_ne!(again.to_lowercase(), bare.to_lowercase());

        store.delete_file(&rel).unwrap();
        assert!(store.read_attachment(&rel).is_err());
        assert!(store.delete_file("../etc/passwd").is_err());
    }

    #[test]
    fn create_folder_idempotent() {
        let (_dir, store) = temp_store();
        store.create_folder("notes/daily").unwrap();
        store.create_folder("notes/daily").unwrap();
        assert!(store.root.join("notes/daily").is_dir());
    }

    #[test]
    fn move_note_into_folder() {
        let (_dir, store) = temp_store();
        store.create_folder("projects").unwrap();
        store.write("readme", "# Readme").unwrap();
        let new_id = store.move_note("readme", Some("projects")).unwrap();
        assert_eq!(new_id, "projects/readme");
        assert!(!store.exists("readme"));
        assert!(store.exists("projects/readme"));
    }

    #[test]
    fn move_note_to_root() {
        let (_dir, store) = temp_store();
        store.write("projects/todo", "# Todo").unwrap();
        let new_id = store.move_note("projects/todo", None).unwrap();
        assert_eq!(new_id, "todo");
        assert!(store.exists("todo"));
        assert!(!store.exists("projects/todo"));
    }

    #[test]
    fn simultaneous_moves_do_not_overwrite_the_winner() {
        let (dir, store) = temp_store();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let attempts: Vec<_> = (0..8)
            .map(|index| {
                let source = format!("source-{index}/shared");
                let content = format!("Content from source {index}");
                store.create(&source, &content).unwrap();
                let root = dir.path().to_owned();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let store = Store::with_root(root).unwrap();
                    barrier.wait();
                    let moved = store.move_note(&source, None).is_ok();
                    if moved {
                        assert!(!store.exists(&source));
                    } else {
                        assert_eq!(store.read(&source).unwrap(), content);
                    }
                    moved.then_some(content)
                })
            })
            .collect();
        let winners: Vec<_> = attempts
            .into_iter()
            .filter_map(|t| t.join().unwrap())
            .collect();
        assert_eq!(winners.len(), 1);
        assert_eq!(store.read("shared").unwrap(), winners[0]);
    }

    #[test]
    fn no_clobber_move_preserves_colliding_files_and_metadata() {
        let (dir, store) = temp_store();
        store.create("source", "original").unwrap();
        store.create("destination", "keep this").unwrap();
        let from = store.path_for("source");
        let to = store.path_for("destination");
        assert!(move_file_noclobber(&from, &to).is_err());
        assert_eq!(store.read("source").unwrap(), "original");
        assert_eq!(store.read("destination").unwrap(), "keep this");

        let modified = fs::metadata(&from).unwrap().modified().unwrap();
        let moved = dir.path().join("moved.md");
        move_file_noclobber(&from, &moved).unwrap();
        assert!(!from.exists());
        assert_eq!(fs::read_to_string(&moved).unwrap(), "original");
        assert_eq!(modified, fs::metadata(&moved).unwrap().modified().unwrap());
    }

    #[test]
    fn racing_moves_of_one_source_publish_only_one_destination() {
        let (dir, store) = temp_store();
        store.create("shared", "unique content").unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let attempts: Vec<_> = (0..8)
            .map(|index| {
                let root = dir.path().to_owned();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let store = Store::with_root(root).unwrap();
                    let destination = format!("target-{index}");
                    barrier.wait();
                    store
                        .move_note_to("shared", &destination)
                        .ok()
                        .map(|_| destination)
                })
            })
            .collect();
        let winners: Vec<_> = attempts
            .into_iter()
            .filter_map(|t| t.join().unwrap())
            .collect();
        assert_eq!(winners.len(), 1);
        assert!(!store.exists("shared"));
        assert_eq!(store.list_notes().unwrap().len(), 1);
        assert_eq!(store.read(&winners[0]).unwrap(), "unique content");
    }

    #[test]
    fn failed_title_update_rolls_back_the_note_move() {
        let (_dir, store) = temp_store();
        // Invalid UTF-8 cannot be rewritten as a Markdown title, but its bytes
        // must remain at the original path when renaming reports failure.
        fs::write(store.path_for("original"), [0xff, 0xfe]).unwrap();
        assert!(store.rename_note("original", "renamed").is_err());
        assert_eq!(fs::read(store.path_for("original")).unwrap(), [0xff, 0xfe]);
        assert!(!store.exists("renamed"));
    }

    #[cfg(unix)]
    #[test]
    fn readonly_note_title_failure_restores_original_path() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, store) = temp_store();
        store.create("original", "# Original\n\nKeep me").unwrap();
        fs::set_permissions(
            store.path_for("original"),
            fs::Permissions::from_mode(0o444),
        )
        .unwrap();
        assert!(store.rename_note("original", "renamed").is_err());
        assert_eq!(store.read("original").unwrap(), "# Original\n\nKeep me");
        assert!(!store.exists("renamed"));
    }

    #[test]
    fn move_folder_to_root() {
        let (_dir, store) = temp_store();
        store.create_folder("archive/old").unwrap();
        store.write("archive/old/note", "# N").unwrap();
        let new_path = store.move_folder("archive/old", None).unwrap();
        assert_eq!(new_path, "old");
        assert!(store.root.join("old").is_dir());
        assert!(store.exists("old/note"));
        assert!(!store.root.join("archive/old").exists());
    }

    #[test]
    fn move_folder_into_folder() {
        let (_dir, store) = temp_store();
        store.create_folder("src").unwrap();
        store.create_folder("docs").unwrap();
        store.write("src/readme", "# R").unwrap();
        let new_path = store.move_folder("src", Some("docs")).unwrap();
        assert_eq!(new_path, "docs/src");
        assert!(store.exists("docs/src/readme"));
        assert!(!store.root.join("src").exists());
    }

    #[test]
    fn move_folder_into_self_fails() {
        let (_dir, store) = temp_store();
        store.create_folder("a/b").unwrap();
        assert!(store.move_folder("a", Some("a/b")).is_err());
    }

    #[test]
    fn rename_note_updates_slug_and_title() {
        let (_dir, store) = temp_store();
        store.write("hello", "# Hello\r\n\r\nBody\r\n\r\n").unwrap();
        let new_id = store.rename_note("hello", "World").unwrap();
        assert_eq!(new_id, "World");
        assert!(!store.exists("hello"));
        let content = store.read("World").unwrap();
        assert_eq!(content, "# World\r\n\r\nBody\r\n\r\n");
    }

    #[test]
    fn note_id_from_title_preserves_spaces_and_case() {
        let (_dir, store) = temp_store();
        assert_eq!(
            store.note_id_from_title(None, "Привет мир").unwrap(),
            "Привет мир"
        );
    }

    #[test]
    fn distinct_titles_that_would_slugify_to_same_name() {
        let (_dir, store) = temp_store();
        let a = store.note_id_from_title(None, "Привет мир").unwrap();
        let b = store.note_id_from_title(None, "привет-мир").unwrap();
        assert_ne!(a, b);
        store.write(&a, "# Привет мир").unwrap();
        store.write(&b, "# привет-мир").unwrap();
        assert!(store.exists(&a));
        assert!(store.exists(&b));
    }

    #[test]
    fn rename_folder_in_place() {
        let (_dir, store) = temp_store();
        store.create_folder("old").unwrap();
        store.write("old/note", "# N").unwrap();
        let new_path = store.rename_folder("old", "new").unwrap();
        assert_eq!(new_path, "new");
        assert!(store.exists("new/note"));
        assert!(!store.root.join("old").exists());
    }

    #[test]
    fn delete_folder_removes_contents() {
        let (_dir, store) = temp_store();
        store.create_folder("tmp").unwrap();
        store.write("tmp/a", "# A").unwrap();
        store.delete_folder("tmp").unwrap();
        assert!(!store.root.join("tmp").exists());
    }

    // ── wikilinks / note graph ───────────────────────────────────────────────

    #[test]
    fn extract_wikilinks_dedupes() {
        let links = extract_wikilinks(
            "See [[Foo|first]] and [[Foo]] again. `[[Code]]` ![[Image.png]] [[Foo#Part|here]]",
        );
        assert_eq!(links, ["Foo", "Foo#Part"]);
    }

    #[test]
    fn graph_uses_unambiguous_filenames_and_prefers_full_paths() {
        let (_dir, store) = temp_store();
        store.write("work/plan", "# Schedule").unwrap();
        store
            .write("index", "# Index\n\n[[Plan.md#Сроки|дата]]")
            .unwrap();
        assert_eq!(
            store.note_graph("work/plan").unwrap().backlinks[0].slug,
            "index"
        );
        store.write("other/plan", "# Schedule").unwrap();
        assert!(store.note_graph("index").unwrap().outgoing.is_empty());
        assert!(store.note_graph("work/plan").unwrap().backlinks.is_empty());
        store
            .write("index", "# Index\n\n[[work/plan.md#^todo]] [[Schedule]]")
            .unwrap();
        let links = store.note_graph("index").unwrap().outgoing;
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].slug, "work/plan");
        assert!(store.note_graph("other/plan").unwrap().backlinks.is_empty());
    }

    #[test]
    fn graph_matches_aliases_and_fragments_but_skips_markdown_examples() {
        let (_dir, store) = temp_store();
        store
            .write("work/plan", "# План\n\n[[Обзор#^intro|В начало]]")
            .unwrap();
        store
            .write(
                "index",
                "# Обзор\n\n[[work/plan#Сроки|дедлайн]] и [[ПЛАН|план]]",
            )
            .unwrap();
        store
            .write(
                "sample",
                "# Пример\n\n`[[План]]`\n\n```\n[[work/plan]]\n```\n\n![[План]]",
            )
            .unwrap();
        let graph = store.note_graph("work/plan").unwrap();
        assert_eq!(graph.outgoing.len(), 1);
        assert_eq!(graph.outgoing[0].slug, "index");
        assert_eq!(graph.backlinks.len(), 1);
        assert_eq!(graph.backlinks[0].slug, "index");
    }

    #[test]
    fn note_graph_outgoing_and_backlinks() {
        let (_dir, store) = temp_store();
        store.write("alpha", "# Alpha\n\nSee [[Beta]].").unwrap();
        store
            .write("beta", "# Beta\n\nLinks to [[Alpha]].")
            .unwrap();
        store.write("lonely", "# Lonely\n\nNo links.").unwrap();

        let graph = store.note_graph("alpha").unwrap();
        assert_eq!(graph.outgoing.len(), 1);
        assert_eq!(graph.outgoing[0].slug, "beta");
        assert_eq!(graph.backlinks.len(), 1);
        assert_eq!(graph.backlinks[0].slug, "beta");
    }
}
