// SPDX-License-Identifier: MIT
//! Multi-project (vault) registry — `~/.config/cobblestone/projects.toml`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectEntry {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectsConfig {
    #[serde(default)]
    pub projects: Vec<ProjectEntry>,
    #[serde(default)]
    pub last_opened: Option<String>,
}

impl ProjectsConfig {
    pub fn config_path() -> Result<PathBuf> {
        let home = dirs::home_dir().context("Cannot locate home directory")?;
        Ok(home
            .join(".config")
            .join("cobblestone")
            .join("projects.toml"))
    }

    pub fn load() -> Result<Self> {
        let path = Self::config_path()?;
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw =
            fs::read_to_string(&path).with_context(|| format!("Cannot read {}", path.display()))?;
        toml::from_str(&raw).with_context(|| format!("Invalid TOML in {}", path.display()))
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::config_path()?;
        let parent = path
            .parent()
            .context("Cannot locate project config directory")?;
        fs::create_dir_all(parent)?;
        let raw = toml::to_string_pretty(self)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(raw.as_bytes())?;
        file.persist(&path)?;
        Ok(())
    }

    pub fn add(&mut self, name: impl Into<String>, path: impl AsRef<Path>) -> Result<()> {
        let name = name.into().trim().to_owned();
        if name.is_empty() {
            bail!("Project name cannot be empty");
        }
        if self.projects.iter().any(|p| p.name == name) {
            bail!("Project name is already registered: {name}");
        }
        let path = existing_folder(path.as_ref())?;
        let path_s = path
            .to_str()
            .context("Project path is not valid UTF-8")?
            .to_owned();
        if self.project_at(&path).is_some() {
            bail!("Project folder is already registered: {}", path.display());
        }
        self.projects.push(ProjectEntry { name, path: path_s });
        Ok(())
    }

    fn project_at(&self, canonical: &Path) -> Option<&ProjectEntry> {
        self.projects.iter().find(|entry| {
            let registered = Path::new(&entry.path);
            registered == canonical || registered.canonicalize().ok().as_deref() == Some(canonical)
        })
    }

    pub fn select_folder(&mut self, path: &Path) -> Result<PathBuf> {
        if !path.is_absolute() {
            bail!("Enter an absolute folder path");
        }
        let folder = existing_folder(path)?;
        let name = if let Some(registered) = self.project_at(&folder) {
            registered.name.clone()
        } else {
            let base = folder
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("Vault")
                .trim();
            let base = if base.is_empty() { "Vault" } else { base };
            let mut name = base.to_owned();
            let mut suffix = 2;
            while self.get(&name).is_some() {
                name = format!("{base} ({suffix})");
                suffix += 1;
            }
            self.add(&name, &folder)?;
            name
        };
        self.set_last_opened(&name);
        Ok(folder)
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.projects.len();
        self.projects.retain(|p| p.name != name);
        if self.last_opened.as_deref() == Some(name) {
            self.last_opened = None;
        }
        before != self.projects.len()
    }

    pub fn get(&self, name: &str) -> Option<&ProjectEntry> {
        self.projects.iter().find(|p| p.name == name)
    }

    pub fn set_last_opened(&mut self, name: &str) {
        self.last_opened = Some(name.to_string());
    }

    /// Ensure default vault is registered when config is empty.
    pub fn ensure_default(&mut self, default_root: &Path) -> Result<()> {
        if self.projects.is_empty() {
            let name = default_root
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "CobblestoneVault".into());
            fs::create_dir_all(default_root)?;
            self.add(name.clone(), default_root)?;
            self.set_last_opened(&name);
            self.save()?;
        }
        Ok(())
    }
}

fn existing_folder(path: &Path) -> Result<PathBuf> {
    let path = path
        .canonicalize()
        .with_context(|| format!("Project folder is unavailable: {}", path.display()))?;
    if !path.is_dir() {
        bail!("Project path is not a directory: {}", path.display());
    }
    fs::read_dir(&path)
        .with_context(|| format!("Cannot read project folder: {}", path.display()))?;
    Ok(path)
}

/// Resolve vault root: `CB_DIR` > last_opened project > Store::default_vault_root.
pub fn resolve_vault_root() -> Result<PathBuf> {
    if let Ok(dir) = std::env::var("CB_DIR") {
        let p = PathBuf::from(dir);
        return Ok(p);
    }
    let mut cfg = ProjectsConfig::load()?;
    let default = crate::Store::default_vault_root()?;
    cfg.ensure_default(&default)?;
    if let Some(entry) = cfg.last_opened.as_deref().and_then(|name| cfg.get(name)) {
        let path = PathBuf::from(&entry.path);
        if !path.is_dir() {
            bail!(
                "Project '{}' is unavailable: {}",
                entry.name,
                path.display()
            );
        }
        return Ok(path);
    }
    Ok(default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selecting_folders_reuses_registered_names_and_handles_matching_basenames() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("work").join("Notes");
        let second = root.path().join("personal").join("Notes");
        let third = root.path().join("shared").join("Notes");
        for folder in [&first, &second, &third] {
            fs::create_dir_all(folder).unwrap();
        }
        let mut registry = ProjectsConfig::default();
        registry.add("Work", &first).unwrap();
        assert_eq!(
            registry.select_folder(&first.join(".")).unwrap(),
            first.canonicalize().unwrap()
        );
        assert_eq!(registry.last_opened.as_deref(), Some("Work"));
        registry.select_folder(&second).unwrap();
        registry.select_folder(&third).unwrap();
        assert_eq!(registry.last_opened.as_deref(), Some("Notes (2)"));
        assert_eq!(registry.projects.len(), 3);
        fs::remove_dir(&third).unwrap();
        assert!(registry.select_folder(&third).is_err());
        assert!(!third.exists());
        assert!(registry.select_folder(Path::new(".")).is_err());
        assert_eq!(registry.projects.len(), 3);
    }

    #[test]
    fn add_rejects_missing_directories_and_regular_files_without_mutating_config() {
        let root = tempfile::tempdir().unwrap();
        let mut config = ProjectsConfig::default();
        let missing = root.path().join("unavailable-drive");
        assert!(config.add("Missing", &missing).is_err());
        assert!(!missing.exists());
        let file = root.path().join("file.md");
        fs::write(&file, "note").unwrap();
        assert!(config.add("File", &file).is_err());
        assert!(config.projects.is_empty());
        assert!(config.last_opened.is_none());
    }

    #[test]
    fn add_rejects_duplicate_names_and_paths() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let mut config = ProjectsConfig::default();
        config.add(" Vault ", root.path()).unwrap();
        config.set_last_opened("Vault");
        assert!(config.add("Vault", other.path()).is_err());
        assert!(config.add("Other name", root.path().join(".")).is_err());
        assert_eq!(config.projects.len(), 1);
        assert_eq!(config.last_opened.as_deref(), Some("Vault"));
    }

    #[cfg(unix)]
    #[test]
    fn add_recognizes_a_registered_path_through_its_symlink_alias() {
        let root = tempfile::tempdir().unwrap();
        let alias = root.path().join("alias");
        let folder = root.path().join("vault");
        fs::create_dir(&folder).unwrap();
        std::os::unix::fs::symlink(&folder, &alias).unwrap();
        // Older/manually edited registry entries may retain a symlink path.
        let mut config = ProjectsConfig {
            projects: vec![ProjectEntry {
                name: "Alias".into(),
                path: alias.to_str().unwrap().into(),
            }],
            last_opened: Some("Alias".into()),
        };
        assert!(config.add("Same vault", &folder).is_err());
        assert_eq!(config.projects.len(), 1);
    }
}
