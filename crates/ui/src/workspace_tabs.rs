// SPDX-License-Identifier: MIT

use crate::util::remap_path;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TabFile {
    Note(String),
    Attachment(String),
}

impl TabFile {
    pub(crate) fn path(&self) -> &str {
        match self {
            Self::Note(path) | Self::Attachment(path) => path,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct WorkspaceTab {
    pub(crate) id: u64,
    pub(crate) file: Option<TabFile>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct WorkspaceTabs {
    tabs: Vec<WorkspaceTab>,
    active: u64,
    next_id: u64,
}

impl Default for WorkspaceTabs {
    fn default() -> Self {
        Self {
            tabs: vec![WorkspaceTab { id: 0, file: None }],
            active: 0,
            next_id: 1,
        }
    }
}

impl WorkspaceTabs {
    pub(crate) fn tabs(&self) -> &[WorkspaceTab] {
        &self.tabs
    }

    pub(crate) fn active_id(&self) -> u64 {
        self.active
    }

    pub(crate) fn active_file(&self) -> Option<&TabFile> {
        self.file(self.active)
    }

    pub(crate) fn file(&self, id: u64) -> Option<&TabFile> {
        self.tabs.iter().find(|tab| tab.id == id)?.file.as_ref()
    }

    pub(crate) fn contains(&self, id: u64) -> bool {
        self.tabs.iter().any(|tab| tab.id == id)
    }

    pub(crate) fn activate(&mut self, id: u64) {
        if self.contains(id) {
            self.active = id;
        }
    }

    pub(crate) fn new_tab(&mut self) {
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.push(WorkspaceTab { id, file: None });
        self.active = id;
    }

    pub(crate) fn open(&mut self, file: TabFile, new_tab: bool) {
        if let Some(tab) = self
            .tabs
            .iter()
            .find(|tab| tab.file.as_ref() == Some(&file))
        {
            self.active = tab.id;
            return;
        }
        if new_tab && self.active_file().is_some() {
            self.new_tab();
        }
        self.set_active_file(Some(file));
    }

    pub(crate) fn clear_active(&mut self) {
        self.set_active_file(None);
    }

    fn set_active_file(&mut self, file: Option<TabFile>) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == self.active) {
            tab.file = file;
        }
    }

    pub(crate) fn close(&mut self, id: u64) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            self.new_tab();
        } else if self.active == id {
            self.active = self.tabs[index.min(self.tabs.len() - 1)].id;
        }
    }

    pub(crate) fn remap(&mut self, from: &str, to: &str, folder: bool) {
        for file in self.tabs.iter_mut().filter_map(|tab| tab.file.as_mut()) {
            let path = match file {
                TabFile::Note(path) => path,
                TabFile::Attachment(path) if folder => path,
                TabFile::Attachment(_) => continue,
            };
            let matches = if folder {
                path.strip_prefix(from)
                    .is_some_and(|rest| rest.starts_with('/'))
            } else {
                path == from
            };
            if matches {
                *path = remap_path(path, from, to);
            }
        }
    }

    pub(crate) fn retain_files(&mut self, mut keep: impl FnMut(&TabFile) -> bool) {
        self.tabs.retain_mut(|tab| {
            if tab.file.as_ref().is_none_or(&mut keep) {
                return true;
            }
            if self.active == tab.id {
                tab.file = None;
                return true;
            }
            false
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(path: &str) -> TabFile {
        TabFile::Note(path.into())
    }

    #[test]
    fn opening_files_fills_blank_reuses_open_files_and_can_replace_the_current_tab() {
        let mut tabs = WorkspaceTabs::default();
        let first = tabs.active_id();
        tabs.open(note("Work"), true);
        assert_eq!(tabs.active_id(), first);
        tabs.open(note("Daily"), true);
        let second = tabs.active_id();
        tabs.open(note("Work"), true);
        assert_eq!(tabs.active_id(), first);
        tabs.open(note("Inbox"), false);
        assert_eq!(tabs.tabs().len(), 2);
        assert_eq!(tabs.file(first), Some(&note("Inbox")));
        assert_eq!(tabs.file(second), Some(&note("Daily")));
    }

    #[test]
    fn closing_tabs_keeps_a_neighbor_or_creates_a_fresh_blank() {
        let mut tabs = WorkspaceTabs::default();
        let first = tabs.active_id();
        tabs.new_tab();
        let middle = tabs.active_id();
        tabs.new_tab();
        let last = tabs.active_id();
        tabs.activate(middle);
        tabs.close(middle);
        assert_eq!(tabs.active_id(), last);
        tabs.close(first);
        assert_eq!(tabs.active_id(), last);
        tabs.close(last);
        assert_eq!(tabs.tabs().len(), 1);
        assert_ne!(tabs.active_id(), last);
        assert_eq!(tabs.active_file(), None);
    }

    #[test]
    fn folder_changes_distinguish_notes_from_folders_and_include_attachments() {
        let mut tabs = WorkspaceTabs::default();
        tabs.open(note("Work"), true);
        let first = tabs.active_id();
        tabs.open(note("Work/Plan"), true);
        let nested = tabs.active_id();
        tabs.open(TabFile::Attachment("Work/map.png".into()), true);
        tabs.remap("Work", "Inbox", false);
        tabs.remap("Work", "Archive/Work", true);
        assert_eq!(tabs.file(first), Some(&note("Inbox")));
        assert_eq!(tabs.file(nested), Some(&note("Archive/Work/Plan")));
        assert_eq!(tabs.active_file().unwrap().path(), "Archive/Work/map.png");
        tabs.retain_files(|file| !file.path().starts_with("Archive/"));
        assert!(!tabs.contains(nested));
        assert!(tabs.contains(first));
        assert_eq!(tabs.active_file(), None);
    }
}
