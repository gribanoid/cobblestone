// SPDX-License-Identifier: MIT

use dioxus::prelude::*;

use crate::actions::{reveal_folder, schedule_search, toggle_expand_all};
use crate::components::brand::BrandIcon;
use crate::components::tree::VaultTree;
use crate::icons::{
    IconArrowUpDown, IconCheck, IconChevronsUpDown, IconFile, IconFolder, IconFolderPlus,
    IconSearch, IconSettings, IconSquarePen,
};
use crate::models::SearchHit;
use crate::ops::{AppOp, Ops};
use crate::state::{AppCtx, ModalState, TreeSort};
use crate::util::sort_vault_tree;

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

    rsx! {
        aside { class: "sidebar",
            nav { class: "sidebar-header", aria_label: "Vault navigation",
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
                    title: "Switch project",
                    aria_label: "Switch project",
                    onclick: move |_| {
                        ctx.modal.set(ModalState::Projects);
                    },
                    BrandIcon {}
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
        }
    }
}

fn focus_search_input() {
    document::eval(
        "const input = document.getElementById('search'); input?.focus(); input?.select();",
    );
}

#[component]
fn SidebarFiles() -> Element {
    let mut ctx = use_context::<AppCtx>();
    let ops = use_context::<Ops>();
    let tree_sort = ctx.tree_sort;
    let mut sort_open = use_signal(|| false);
    let sorted_tree = use_memo(move || {
        let mut nodes = ctx.tree.read().clone();
        sort_vault_tree(&mut nodes, *tree_sort.read());
        nodes
    });
    rsx! {
        div { class: "sidebar-actions",
            div { class: "sidebar-toolbar",
                button {
                    class: "icon-tool-btn",
                    r#type: "button",
                    title: "New note",
                    aria_label: "New note",
                    onclick: move |_| {
                        sort_open.set(false);
                        ops.send(AppOp::CreateNote {
                            folder: None,
                            title: String::new(),
                        });
                    },
                    IconSquarePen {}
                }
                button {
                    class: "icon-tool-btn",
                    r#type: "button",
                    title: "New folder",
                    aria_label: "New folder",
                    onclick: move |_| {
                        sort_open.set(false);
                        ctx.modal.set(ModalState::NewFolder {
                            parent: None,
                            name: String::new(),
                        });
                    },
                    IconFolderPlus {}
                }
                div { class: "sort-wrap",
                    button {
                        class: if *sort_open.read() {
                            "icon-tool-btn active"
                        } else {
                            "icon-tool-btn"
                        },
                        r#type: "button",
                        title: "Change sort order",
                        aria_label: "Change sort order",
                        aria_expanded: if *sort_open.read() { "true" } else { "false" },
                        onclick: move |e| {
                            e.stop_propagation();
                            let open = *sort_open.peek();
                            sort_open.set(!open);
                        },
                        IconArrowUpDown {}
                    }
                    if *sort_open.read() {
                        div {
                            class: "sort-menu",
                            role: "menu",
                            onclick: move |e| e.stop_propagation(),
                            SortMenuItems { tree_sort, sort_open }
                        }
                    }
                }
                button {
                    class: "icon-tool-btn",
                    r#type: "button",
                    title: "Expand or collapse all folders",
                    aria_label: "Expand or collapse all folders",
                    onclick: move |_| {
                        sort_open.set(false);
                        toggle_expand_all(ctx);
                    },
                    IconChevronsUpDown {}
                }
            }
        }
        if *sort_open.read() {
            div {
                class: "sort-menu-catcher",
                onclick: move |_| sort_open.set(false),
            }
        }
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
            if search.read().trim().is_empty() {
                div { class: "empty-state", "Type to search this vault." }
            } else if let Some(results) = search_results.as_ref() {
                if results.is_empty() {
                    div { class: "empty-state", role: "status", "No matching notes or folders" }
                }
                for hit in results {
                    {
                        let (title, path) = match hit {
                            SearchHit::Folder { name, path } => (name, path),
                            SearchHit::Note(note) => (&note.title, &note.slug),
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
                                    span { "{title}" }
                                }
                                span { class: "note-item-meta", "{location}" }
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

#[component]
fn SortMenuItems(mut tree_sort: Signal<TreeSort>, mut sort_open: Signal<bool>) -> Element {
    let current = *tree_sort.read();
    rsx! {
        for mode in TreeSort::ALL {
            if needs_sort_separator(mode) {
                div { class: "tree-context-separator" }
            }
            button {
                class: if current == mode {
                    "sort-menu-item selected"
                } else {
                    "sort-menu-item"
                },
                r#type: "button",
                role: "menuitemradio",
                aria_checked: if current == mode { "true" } else { "false" },
                onclick: move |_| {
                    tree_sort.set(mode);
                    sort_open.set(false);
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

fn needs_sort_separator(mode: TreeSort) -> bool {
    matches!(mode, TreeSort::ModifiedNew | TreeSort::CreatedNew)
}
