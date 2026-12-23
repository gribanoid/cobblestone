// SPDX-License-Identifier: MIT

use dioxus::prelude::*;

use crate::actions::{reveal_folder, schedule_search, toggle_expand_all};
use crate::components::commands::BuiltinCommand;
use crate::components::tree::VaultTree;
use crate::icons::{
    IconCheck, IconChevronsUpDown, IconFile, IconFolder, IconFolderPlus, IconMoreHorizontal,
    IconSearch, IconSettings, IconSquarePen,
};
use crate::models::{SearchHit, VaultNode};
use crate::ops::{AppOp, Ops};
use crate::state::{AppCtx, ModalState, TreeSort};
use crate::util::sort_vault_tree;

mod resize;
use resize::{SidebarDivider, SidebarWidth};

#[component]
pub fn Sidebar() -> Element {
    let mut ctx = use_context::<AppCtx>();
    let ops = use_context::<Ops>();
    let focus_gen = ctx.focus_search_gen;
    let search_mode = *ctx.sidebar_search.read();
    use_effect(move || {
        if *focus_gen.read() == 0 {
            return;
        }
        if *ctx.sidebar_search.peek() {
            focus_search_input();
        } else {
            ctx.sidebar_search.set(true);
            if !ctx.search_query.peek().trim().is_empty() {
                ops.send(AppOp::Search);
            }
        }
    });
    let project_label = ctx.project_label;
    let size = use_signal(SidebarWidth::default);
    let width = size.read().pixels();

    rsx! {
        aside { class: "sidebar", id: "vault-sidebar", width: "{width}px",
            nav { class: "sidebar-header", aria_label: "Vault navigation",
                "data-compact": (width < 180).to_string(),
                button {
                    id: "sidebar-files", class: "icon-tool-btn", r#type: "button",
                    title: "Files", aria_label: "Files", aria_pressed: !search_mode,
                    onclick: move |_| ctx.sidebar_search.set(false),
                    IconFolder {}
                }
                button {
                    id: "sidebar-search", class: "icon-tool-btn", r#type: "button",
                    title: "Search vault", aria_label: "Search vault", aria_pressed: search_mode,
                    onclick: move |_| *ctx.focus_search_gen.write() += 1,
                    IconSearch {}
                }
                if !search_mode {
                    FileTools { compact: width < 150 }
                }
            }
            if search_mode {
                SidebarSearch {}
            } else {
                SidebarFiles {}
            }
            div { class: "sidebar-footer",
                button {
                    class: "vault-switcher",
                    r#type: "button",
                    title: "Switch vault",
                    aria_label: "Switch vault ({project_label})",
                    onclick: move |_| {
                        ctx.modal.set(ModalState::Projects);
                    },
                    span { class: "vault-switcher-name", "{project_label}" }
                    span { class: "vault-switcher-chevron", aria_hidden: "true",
                        IconChevronsUpDown {}
                    }
                }
                button {
                    class: "icon-tool-btn sidebar-settings-btn",
                    r#type: "button",
                    title: "Settings",
                    aria_label: "Settings",
                    onclick: move |_| {
                        ctx.modal.set(ModalState::Settings);
                    },
                    IconSettings {}
                }
            }
            SidebarDivider { size }
        }
    }
}

fn focus_search_input() {
    document::eval(
        "const input = document.getElementById('search'); input?.focus(); input?.select();",
    );
}

fn close_file_options(mut open: Signal<bool>) {
    open.set(false);
    document::eval("document.getElementById('file-options')?.focus()");
}

#[component]
fn FileTools(compact: bool) -> Element {
    let mut ctx = use_context::<AppCtx>();
    let ops = use_context::<Ops>();
    let mut open = use_signal(|| false);
    let mut new_folder = move || {
        open.set(false);
        ctx.modal.set(ModalState::NewFolder {
            parent: None,
            name: String::new(),
        });
    };
    use_effect(move || {
        if *ctx.modal.read() != ModalState::None {
            open.set(false);
        }
    });
    rsx! {
        div {
            class: "sidebar-tools",
            onkeydown: move |event| {
                if !*open.peek() { return; }
                let direction = match event.key() {
                    Key::Escape | Key::Tab => {
                        event.stop_propagation();
                        close_file_options(open);
                        return;
                    }
                    Key::ArrowUp => -1,
                    Key::ArrowDown => 1,
                    _ => return,
                };
                event.prevent_default();
                let focus = document::eval(r#"
                    const step = await dioxus.recv();
                    const items = [...document.querySelectorAll('#file-options-menu button')];
                    const i = items.indexOf(document.activeElement);
                    items.at((i + step) % items.length)?.focus();
                "#);
                let _ = focus.send(direction);
            },
            button {
                class: "icon-tool-btn", r#type: "button", title: "New note", aria_label: "New note",
                onclick: move |_| BuiltinCommand::NewNote.run(ctx, ops),
                IconSquarePen {}
            }
            if !compact {
                button {
                    class: "icon-tool-btn", r#type: "button", title: "New folder", aria_label: "New folder",
                    onclick: move |_| new_folder(),
                    IconFolderPlus {}
                }
            }
            button {
                id: "file-options", class: "icon-tool-btn", r#type: "button",
                title: "File options", aria_label: "File options", aria_expanded: *open.read(),
                aria_haspopup: "menu",
                onclick: move |_| open.toggle(),
                IconMoreHorizontal {}
            }
            if *open.read() {
                div { class: "sort-menu-catcher", onclick: move |_| open.set(false) }
                div {
                    id: "file-options-menu", class: "sort-menu", role: "menu", aria_label: "File options",
                    onmounted: move |_| {
                        document::eval("document.querySelector('#file-options-menu button')?.focus()");
                    },
                    if compact {
                        button {
                            class: "sort-menu-item", r#type: "button", role: "menuitem",
                            onclick: move |_| new_folder(),
                            span { class: "sort-menu-check", IconFolderPlus {} }
                            "New folder"
                        }
                    }
                    if ctx.tree.read().iter().any(|node| matches!(node, VaultNode::Folder { .. })) {
                        button {
                            class: "sort-menu-item", r#type: "button", role: "menuitem",
                            onclick: move |_| {
                                close_file_options(open);
                                toggle_expand_all(ctx);
                            },
                            span { class: "sort-menu-check", IconChevronsUpDown {} }
                            if ctx.expanded.read().is_empty() { "Expand all folders" } else { "Collapse all folders" }
                        }
                    }
                    div { class: "sort-menu-heading", "Sort by" }
                    SortMenuItems { tree_sort: ctx.tree_sort, sort_open: open }
                }
            }
        }
    }
}

#[component]
fn SidebarFiles() -> Element {
    let ctx = use_context::<AppCtx>();
    let sorted_tree = use_memo(move || {
        let mut nodes = ctx.tree.read().clone();
        sort_vault_tree(&mut nodes, *ctx.tree_sort.read());
        nodes
    });
    rsx! {
        div { class: "note-list", id: "note-list",
            if sorted_tree.read().is_empty() {
                div { class: "empty-state", "No notes yet" }
            } else {
                VaultTree { nodes: sorted_tree() }
            }
        }
    }
}

#[component]
fn SidebarSearch() -> Element {
    let ctx = use_context::<AppCtx>();
    let ops = use_context::<Ops>();
    let search = ctx.search_query;
    let active = ctx.active_slug;
    let search_results = ctx.search_results.read();
    let query = search.read();
    let literal = [query.trim().to_lowercase()];
    let note_terms = use_note_search_terms(query.trim());
    rsx! {
        div { class: "search-wrap",
            input {
                id: "search", class: "search-input", r#type: "search",
                aria_label: "Search notes and folders", placeholder: "Search notes and folders…",
                autocomplete: "off", value: "{search}",
                onmounted: move |_| focus_search_input(),
                oninput: move |event| schedule_search(ctx, ops, event.value()),
            }
        }
        div { class: "note-list sidebar-search-results", id: "note-list", aria_label: "Search results",
            if query.trim().is_empty() {
                div { class: "empty-state", "Type to search this vault." }
            } else if let Some(results) = search_results.as_ref() {
                if results.is_empty() {
                    div { class: "empty-state", role: "status", "No matching notes or folders" }
                }
                for hit in results {
                    {
                        let (title, path, preview, terms) = match hit {
                            SearchHit::Folder { name, path } => (name, path, "", literal.as_slice()),
                            SearchHit::Note(note) => (&note.title, &note.slug, note.preview.as_str(), note_terms.as_slice()),
                        };
                        let folder = matches!(hit, SearchHit::Folder { .. });
                        let location = if folder { format!("Folder · {path}") } else { format!("{path}.md") };
                        let target = path.clone();
                        let selected = !folder && active.read().as_ref() == Some(path);
                        rsx! {
                            button {
                                key: "{location}", class: if selected { "note-item active" } else { "note-item" },
                                r#type: "button", title: "{location}",
                                onclick: move |_| {
                                    if folder {
                                        reveal_folder(ctx, target.clone());
                                    } else {
                                        ops.send(AppOp::OpenNote(target.clone()));
                                    }
                                },
                                span { class: "note-item-title",
                                    if folder { IconFolder {} } else { IconFile {} }
                                    span { {highlighted(title, terms)} }
                                }
                                span { class: "note-item-meta",
                                    if folder { "Folder · " }
                                    {highlighted(path, terms)}
                                    if !folder { ".md" }
                                }
                                if let Some(excerpt) = matching_excerpt(preview, title, terms) {
                                    span { class: "search-excerpt", {excerpt} }
                                }
                            }
                        }
                    }
                }
            } else {
                div { class: "empty-state", role: "status", "Searching…" }
            }
        }
    }
}

fn use_note_search_terms(query: &str) -> Vec<String> {
    #[cfg(feature = "desktop")]
    if let Some(host) = try_use_context::<cobblestone_plugin_host::SharedPluginHost>()
        && host.lock().is_ok_and(|host| host.is_enabled("omni-search"))
    {
        return cobblestone_plugin_omnisearch::tokenize(query);
    }
    vec![query.to_lowercase()]
}

fn matching_excerpt(preview: &str, title: &str, terms: &[String]) -> Option<Element> {
    if preview.is_empty() || preview.trim_start_matches('#').trim() == title {
        return None;
    }
    let lower = preview.to_lowercase();
    terms
        .iter()
        .any(|term| lower.contains(term))
        .then(|| highlighted(preview, terms))
}

fn highlighted(text: &str, terms: &[String]) -> Element {
    rsx! {
        for (part, matched) in match_segments(text, terms) {
            if matched { mark { "{part}" } } else { "{part}" }
        }
    }
}

fn match_segments<'a>(text: &'a str, terms: &[String]) -> Vec<(&'a str, bool)> {
    let lower = text.to_lowercase();
    let mut segments = Vec::new();
    let (mut offset, mut end) = (0, 0);
    let (mut start, mut matched) = (0, false);
    for (pos, c) in text.char_indices() {
        for term in terms {
            if lower[offset..].starts_with(term) {
                end = end.max(offset + term.len());
            }
        }
        if matched != (offset < end) {
            if start != pos {
                segments.push((&text[start..pos], matched));
            }
            start = pos;
            matched = !matched;
        }
        offset += c.to_lowercase().map(char::len_utf8).sum::<usize>();
    }
    if start < text.len() {
        segments.push((&text[start..], matched));
    }
    segments
}

#[component]
fn SortMenuItems(mut tree_sort: Signal<TreeSort>, sort_open: Signal<bool>) -> Element {
    let current = *tree_sort.read();
    rsx! {
        for mode in TreeSort::ALL {
            button {
                class: "sort-menu-item",
                r#type: "button",
                role: "menuitemradio",
                aria_checked: current == mode,
                onclick: move |_| {
                    tree_sort.set(mode);
                    close_file_options(sort_open);
                },
                span { class: "sort-menu-check",
                    if current == mode {
                        IconCheck {}
                    }
                }
                span { "{mode.label()}" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_unicode_without_changing_original_text_or_offsets() {
        let text = "İ🪨 ВАЖНО и важно!";
        assert_eq!(
            match_segments(text, &["важно".into()]),
            [
                ("İ🪨 ", false),
                ("ВАЖНО", true),
                (" и ", false),
                ("важно", true),
                ("!", false)
            ]
        );
    }

    #[test]
    fn preserves_literal_markup_and_combines_overlapping_terms() {
        assert_eq!(
            match_segments("<b>Banana</b>", &["ban".into(), "ana".into()]),
            [("<b>", false), ("Banana", true), ("</b>", false)]
        );
        assert_eq!(
            match_segments("A + B", &["+".into()]),
            [("A ", false), ("+", true), (" B", false)]
        );
        assert_eq!(match_segments("A + B", &[]), [("A + B", false)]);
        assert!(match_segments("", &["a".into()]).is_empty());
    }

    #[test]
    fn ignores_duplicate_headings_and_unrelated_previews() {
        let terms = ["plan".into()];
        assert!(matching_excerpt("# Plan", "Plan", &terms).is_none());
        assert!(matching_excerpt("Unrelated content", "Plan", &terms).is_none());
    }
}
