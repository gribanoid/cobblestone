// SPDX-License-Identifier: MIT

use dioxus::prelude::*;

use super::command_palette::{move_selection, use_return_focus};
use super::workspace::{is_primary_modifier, primary_modifier};
use crate::models::VaultNode;
use crate::ops::{AppOp, Ops};
use crate::state::{AppCtx, ModalState};
use crate::workspace_tabs::TabFile;

const MATCH_LIMIT: usize = 60;
const CSS: Asset = asset!("/assets/file-switcher.css");

#[derive(Clone, PartialEq)]
struct FileEntry {
    file: TabFile,
    title: String,
    path: String,
    search_title: String,
    search_path: String,
}

impl FileEntry {
    fn new(file: TabFile, title: &str, path: String) -> Self {
        Self {
            file,
            title: title.into(),
            search_title: title.to_lowercase(),
            search_path: path.to_lowercase(),
            path,
        }
    }

    fn rank(&self, query: &str, words: &[&str]) -> Option<usize> {
        let path = match self.file {
            TabFile::Note(_) => self
                .search_path
                .strip_suffix(".md")
                .unwrap_or(&self.search_path),
            TabFile::Attachment(_) => &self.search_path,
        };
        let name = self.search_path.rsplit('/').next().unwrap_or_default();
        let stem = path.rsplit('/').next().unwrap_or_default();
        if [
            self.search_path.as_str(),
            path,
            stem,
            name,
            &self.search_title,
        ]
        .contains(&query)
        {
            Some(0)
        } else if self.search_title.starts_with(query) || name.starts_with(query) {
            Some(1)
        } else if self.search_title.contains(query) || name.contains(query) {
            Some(2)
        } else if words
            .iter()
            .all(|w| self.search_title.contains(w) || self.search_path.contains(w))
        {
            Some(3)
        } else if words.len() == 1
            && [self.search_title.as_str(), stem].iter().any(|text| {
                let mut chars = text.chars();
                query.chars().all(|needle| chars.any(|c| c == needle))
            })
        {
            Some(4)
        } else {
            None
        }
    }
}

fn collect_files(nodes: &[VaultNode], files: &mut Vec<FileEntry>) {
    for node in nodes {
        match node {
            VaultNode::Folder { children, .. } => collect_files(children, files),
            VaultNode::Note { slug, title, .. } => files.push(FileEntry::new(
                TabFile::Note(slug.clone()),
                title,
                format!("{slug}.md"),
            )),
            VaultNode::File { name, path, .. } => files.push(FileEntry::new(
                TabFile::Attachment(path.clone()),
                name,
                path.clone(),
            )),
        }
    }
}

#[derive(PartialEq)]
struct SearchResults {
    rows: Vec<usize>,
    total: usize,
}

fn search_files(files: &[FileEntry], query: &str) -> SearchResults {
    let query = query.trim().replace('\\', "/").to_lowercase();
    if query.is_empty() {
        return SearchResults {
            rows: (0..files.len().min(MATCH_LIMIT)).collect(),
            total: files.len(),
        };
    }
    let words: Vec<_> = query.split_whitespace().collect();
    let mut ranked: [Vec<usize>; 5] = Default::default();
    let mut total = 0;
    for (i, file) in files.iter().enumerate() {
        if let Some(rank) = file.rank(&query, &words) {
            total += 1;
            if ranked[rank].len() < MATCH_LIMIT {
                ranked[rank].push(i);
            }
        }
    }
    SearchResults {
        rows: ranked.into_iter().flatten().take(MATCH_LIMIT).collect(),
        total,
    }
}

fn new_note_target(query: &str, files: &[FileEntry]) -> Option<(String, Option<String>)> {
    let path = query.trim().replace('\\', "/");
    let slug = path
        .rsplit_once('.')
        .filter(|(_, ext)| ext.eq_ignore_ascii_case("md"))
        .map_or(path.as_str(), |(stem, _)| stem)
        .trim();
    if slug
        .split('/')
        .any(|s| s.trim().is_empty() || matches!(s, "." | ".."))
    {
        return None;
    }
    let expected = format!("{slug}.md").to_lowercase();
    let query_path = path.to_lowercase();
    if files
        .iter()
        .any(|f| f.search_path == expected || f.search_path == query_path)
    {
        return None;
    }
    let (folder, title) = slug
        .rsplit_once('/')
        .map_or((None, slug), |(dir, title)| (Some(dir.to_owned()), title));
    Some((title.to_owned(), folder))
}

#[component]
pub(super) fn FileSwitcher() -> Element {
    let mut ctx = use_context::<AppCtx>();
    let ops = use_context::<Ops>();
    let mut query = use_signal(String::new);
    let mut selected = use_signal(|| 0usize);
    use_return_focus();

    let files = use_memo(move || {
        let mut files = Vec::new();
        collect_files(&ctx.tree.read(), &mut files);
        let history = ctx.recent_notes.read();
        let recent: Vec<_> = history.slugs().collect();
        files.sort_by_cached_key(|f| {
            let recency = match &f.file {
                TabFile::Note(slug) => recent.iter().position(|&s| s == slug),
                TabFile::Attachment(_) => None,
            };
            (
                recency.unwrap_or(usize::MAX),
                f.search_title.clone(),
                f.path.clone(),
            )
        });
        files
    });
    let matches = use_memo(move || search_files(&files.read(), &query.read()));
    let create = use_memo(move || new_note_target(&query.read(), &files.read()));
    let count = matches.read().rows.len() + usize::from(create.read().is_some());
    let active = (*selected.read()).min(count.saturating_sub(1));
    let active_id = (count > 0).then(|| format!("file-option-{active}"));
    let modifier = primary_modifier();
    let mut choose = move |index: usize, new_tab: bool| {
        let file = matches
            .peek()
            .rows
            .get(index)
            .map(|&i| files.peek()[i].file.clone());
        if let Some(file) = file {
            ctx.modal.set(ModalState::None);
            ops.send(AppOp::OpenFile { file, new_tab });
        } else if let Some((title, folder)) = create.peek().clone() {
            ctx.modal.set(ModalState::None);
            ops.send(AppOp::CreateNote { title, folder });
        }
    };

    use_effect(move || {
        let _ = *selected.read();
        let _ = query.read();
        document::eval(
            "requestAnimationFrame(() => document.querySelector('#file-results [aria-selected=true]')?.scrollIntoView({block: 'nearest'}));",
        );
    });

    rsx! {
        document::Stylesheet { href: CSS }
        div {
            class: "modal-backdrop file-switcher-backdrop",
            onclick: move |_| ctx.modal.set(ModalState::None),
            div {
                class: "file-switcher", role: "dialog", aria_modal: "true", aria_label: "Go to file",
                onclick: move |e| e.stop_propagation(),
                onkeydown: move |e| {
                    if e.is_composing() { return; }
                    match e.key() {
                        Key::Escape => {
                            e.prevent_default();
                            e.stop_propagation();
                            ctx.modal.set(ModalState::None);
                        }
                        Key::Tab => {
                            e.prevent_default();
                            document::eval("const input = document.getElementById('file-query'); const close = document.getElementById('file-close'); (document.activeElement === input ? close : input)?.focus();");
                        }
                        _ => {}
                    }
                },
                div { class: "file-switcher-input-row",
                    input {
                        id: "file-query", r#type: "text", role: "combobox", aria_label: "Find or create a note",
                        aria_controls: "file-results", aria_expanded: "true", aria_autocomplete: "list",
                        aria_activedescendant: active_id, autocomplete: "off", spellcheck: "false",
                        placeholder: "Find or create a note…", value: "{query}",
                        onmounted: move |e| {
                            spawn(async move { let _ = e.data().set_focus(true).await; });
                        },
                        oninput: move |e| { query.set(e.value()); selected.set(0); },
                        onkeydown: move |e| {
                            if e.is_composing() { return; }
                            match e.key() {
                                Key::ArrowDown | Key::ArrowUp => {
                                    e.prevent_default();
                                    e.stop_propagation();
                                    selected.set(move_selection(active, count, e.key() == Key::ArrowUp));
                                }
                                Key::Enter => {
                                    e.prevent_default();
                                    e.stop_propagation();
                                    let m = e.modifiers();
                                    let primary = is_primary_modifier(m);
                                    if m.alt() || ((m.ctrl() || m.meta()) && !primary) { return; }
                                    if !m.shift() {
                                        choose(active, primary);
                                    } else if !primary && create.peek().is_some() {
                                        choose(matches.peek().rows.len(), false);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    button { id: "file-close", r#type: "button", aria_label: "Close file search", title: "Close",
                        onclick: move |_| ctx.modal.set(ModalState::None), "×"
                    }
                }
                div { id: "file-results", class: "file-switcher-results", role: "listbox", aria_label: "Files",
                    for (index, &i) in matches.read().rows.iter().enumerate() {
                        {
                            let entries = files.read();
                            let file = &entries[i];
                            rsx! {
                                div {
                                    key: "{file.path}", id: "file-option-{index}", class: "file-option",
                                    role: "option", aria_selected: index == active, title: "{file.path}",
                                    onpointermove: move |_| { if *selected.peek() != index { selected.set(index); } },
                                    onclick: move |e| choose(index, is_primary_modifier(e.modifiers()) && !e.modifiers().alt()),
                                    span { class: "file-option-title", "{file.title}" }
                                    if file.path.contains('/') || file.path.strip_suffix(".md").unwrap_or(&file.path) != file.title {
                                        span { class: "file-option-path", "{file.path}" }
                                    }
                                }
                            }
                        }
                    }
                    if create.read().is_some() {
                        div {
                            id: "file-option-{count - 1}", class: "file-option",
                            role: "option", aria_selected: active == count - 1,
                            onpointermove: move |_| { if *selected.peek() != count - 1 { selected.set(count - 1); } },
                            onclick: move |_| choose(count - 1, false),
                            span { class: "file-option-title", "Create “{query.read().trim()}”" }
                        }
                    }
                }
                if count == 0 {
                    p { class: "file-switcher-empty", role: "status",
                        if query.read().trim().is_empty() { "No files in this vault" } else { "No matching files" }
                    }
                }
                if count > 0 {
                    footer { class: "file-switcher-footer",
                        if matches.read().total > MATCH_LIMIT {
                            span { "{MATCH_LIMIT} of {matches.read().total} files" }
                        }
                        if count > 1 {
                            span { kbd { "↑ ↓" } " to navigate" }
                        }
                        if !matches.read().rows.is_empty() {
                            span { kbd { "{modifier} ↵" } " to open in a new tab" }
                        }
                        if create.read().is_some() {
                            span { kbd { "Shift ↵" } " to create" }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(slug: &str, title: &str) -> FileEntry {
        FileEntry::new(TabFile::Note(slug.into()), title, format!("{slug}.md"))
    }

    #[test]
    fn file_search_ranks_titles_and_disambiguates_nested_paths() {
        let files = [
            note("Архив/Годовой план", "Годовой план"),
            note("Работа/План", "План"),
            note("Работа/2026", "Годовой план"),
        ];
        assert_eq!(search_files(&files, "ПЛАН").rows, [1, 0, 2]);
        assert_eq!(search_files(&files, "работа план").rows, [1, 2]);
        assert_eq!(search_files(&files, "работа\\2026.md").rows, [2]);
        assert_eq!(search_files(&files, "гдпл").rows, [0, 2]);
        assert_eq!(search_files(&files, "").rows, [0, 1, 2]);
    }

    #[test]
    fn results_are_bounded_without_hiding_exact_matches_at_the_end_of_large_vaults() {
        let mut files: Vec<_> = (0..1000)
            .map(|i| note(&format!("Plan {i}"), &format!("Plan {i}")))
            .collect();
        files.push(note("Plan", "Plan"));
        let all = search_files(&files, "");
        assert_eq!(all.total, 1001);
        assert_eq!(all.rows.len(), MATCH_LIMIT);
        let exact = search_files(&files, "plan");
        assert_eq!(exact.total, 1001);
        assert_eq!(exact.rows.len(), MATCH_LIMIT);
        assert_eq!(exact.rows[0], 1000);
    }

    #[test]
    fn attachments_are_searchable_by_extension_and_path() {
        let tree = [VaultNode::Folder {
            name: "Assets".into(),
            path: "Assets".into(),
            children: vec![VaultNode::File {
                name: "Report.pdf".into(),
                path: "Assets/Report.pdf".into(),
                modified: String::new(),
                size: 8,
            }],
        }];
        let mut files = Vec::new();
        collect_files(&tree, &mut files);
        assert_eq!(search_files(&files, "assets pdf").rows, [0]);
        assert!(matches!(&files[0].file, TabFile::Attachment(path) if path == "Assets/Report.pdf"));
        assert!(new_note_target("Assets/Report.pdf", &files).is_none());
    }

    #[test]
    fn create_preserves_folder_and_rejects_existing_or_invalid_targets() {
        let files = [note("Projects/Today", "Today")];
        assert_eq!(
            new_note_target(" Projects\\Tomorrow.md ", &files),
            Some(("Tomorrow".into(), Some("Projects".into())))
        );
        assert_eq!(
            new_note_target("Today", &files),
            Some(("Today".into(), None))
        );
        for invalid in [
            "",
            "Projects/",
            "Projects/Today",
            "projects/today.md",
            "../escape",
            "/absolute",
            "a//b",
        ] {
            assert_eq!(new_note_target(invalid, &files), None);
        }
    }
}
