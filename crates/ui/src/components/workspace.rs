// SPDX-License-Identifier: MIT

use dioxus::prelude::*;

use super::commands::BuiltinCommand;
use crate::icons::{IconFile, IconImage, IconSearch, IconSquarePen};
use crate::models::NoteInfo;
use crate::ops::{AppOp, Ops};
use crate::state::AppCtx;
use crate::workspace_tabs::{TabFile, WorkspaceTab};

const CSS: Asset = asset!("/assets/workspace.css");

#[component]
pub(crate) fn TabStrip() -> Element {
    let ctx = use_context::<AppCtx>();
    let ops = use_context::<Ops>();
    let active = use_memo(move || ctx.tabs.read().active_id());
    use_effect(move || {
        let id = active();
        document::eval(&format!(
            "document.getElementById('workspace-tab-{id}')?.parentElement?.scrollIntoView({{block:'nearest', inline:'nearest'}})"
        ));
    });

    let tabs = ctx.tabs.read();
    let notes = ctx.notes.read();
    rsx! {
        document::Stylesheet { href: CSS }
        div { class: "workspace-tab-bar",
            div {
                class: "workspace-tab-list", role: "tablist", aria_label: "Open files",
                onkeydown: move |event| {
                    let tabs = ctx.tabs.peek();
                    let open = tabs.tabs();
                    let Some(index) = open.iter().position(|tab| tab.id == tabs.active_id()) else { return };
                    let target = match event.key() {
                        Key::ArrowLeft => (index + open.len() - 1) % open.len(),
                        Key::ArrowRight => (index + 1) % open.len(),
                        Key::Home => 0,
                        Key::End => open.len() - 1,
                        _ => return,
                    };
                    event.prevent_default();
                    let id = open[target].id;
                    document::eval(&format!("document.getElementById('workspace-tab-{id}')?.focus()"));
                    ops.send(AppOp::ActivateTab(id));
                },
                for tab in tabs.tabs() {
                    FileTab {
                        key: "{tab.id}", tab: tab.clone(),
                        title: tab_title(tab.file.as_ref(), &notes).to_owned(),
                        selected: tab.id == active(),
                    }
                }
            }
            button { class: "workspace-tab-add", r#type: "button", title: "New tab", aria_label: "New tab",
                onclick: move |_| ops.send(AppOp::NewTab),
                svg {
                    view_box: "0 0 16 16", fill: "none", stroke: "currentColor", stroke_width: "1.5",
                    stroke_linecap: "round", "aria-hidden": "true", path { d: "M8 3v10M3 8h10" }
                }
            }
        }
    }
}

fn tab_title<'a>(file: Option<&'a TabFile>, notes: &'a [NoteInfo]) -> &'a str {
    let Some(file) = file else {
        return "New tab";
    };
    if let TabFile::Note(slug) = file
        && let Some(note) = notes
            .iter()
            .find(|note| note.slug == *slug && !note.title.is_empty())
    {
        return &note.title;
    }
    file.path().rsplit('/').next().unwrap_or(file.path())
}

#[component]
fn FileTab(tab: WorkspaceTab, title: String, selected: bool) -> Element {
    let ctx = use_context::<AppCtx>();
    let ops = use_context::<Ops>();
    let id = tab.id;
    let tabindex = if selected { "0" } else { "-1" };
    let tooltip = tab.file.as_ref().map_or("New tab", TabFile::path);
    rsx! {
        div { class: "workspace-tab", "data-active": "{selected}",
            button {
                id: "workspace-tab-{id}", class: "workspace-tab-label", r#type: "button", role: "tab",
                aria_controls: "workspace-panel", aria_selected: selected, tabindex, title: tooltip,
                onclick: move |_| ops.send(AppOp::ActivateTab(id)),
                match tab.file {
                    Some(TabFile::Attachment(_)) => rsx! { IconImage {} },
                    Some(TabFile::Note(_)) => rsx! { IconFile {} },
                    None => rsx! {},
                }
                span { class: "workspace-tab-title", "{title}" }
                if selected && *ctx.is_dirty.read() {
                    span { class: "workspace-tab-dirty", role: "img", aria_label: "Unsaved changes" }
                }
            }
            button {
                class: "workspace-tab-close", r#type: "button", tabindex,
                aria_label: "Close {title}", title: "Close {title}",
                onclick: move |_| ops.send(AppOp::CloseTab(id)),
                svg {
                    view_box: "0 0 16 16", fill: "none", stroke: "currentColor", stroke_width: "1.5",
                    stroke_linecap: "round", "aria-hidden": "true", path { d: "M4.5 4.5l7 7m0-7-7 7" }
                }
            }
        }
    }
}

#[component]
pub(crate) fn NewTab() -> Element {
    let ctx = use_context::<AppCtx>();
    let ops = use_context::<Ops>();
    let notes = ctx.notes.read();
    let history = ctx.recent_notes.read();
    let recent: Vec<_> = history
        .slugs()
        .filter_map(|slug| notes.iter().find(|note| note.slug == slug))
        .take(3)
        .collect();
    rsx! {
        section { class: "workspace-empty", aria_label: "New tab",
            div { class: "workspace-start",
                div { class: "workspace-empty-actions",
                    for command in [BuiltinCommand::NewNote, BuiltinCommand::OpenFile, BuiltinCommand::CommandPalette] {
                        button {
                            r#type: "button", onclick: move |_| command.run(ctx, ops),
                            match command {
                                BuiltinCommand::NewNote => rsx! { IconSquarePen {} },
                                BuiltinCommand::OpenFile => rsx! { IconSearch {} },
                                _ => rsx! {
                                    svg {
                                        view_box: "0 0 24 24", fill: "none", stroke: "currentColor",
                                        stroke_width: "1.75", stroke_linecap: "round", stroke_linejoin: "round", "aria-hidden": "true",
                                        rect { x: "3", y: "4", width: "18", height: "16", rx: "3" }
                                        path { d: "m7 9 3 3-3 3m6 0h4" }
                                    }
                                },
                            }
                            span { "{command.title()}" }
                            if let Some(keys) = command.shortcut() { kbd { "{keys}" } }
                        }
                    }
                }
                if !recent.is_empty() {
                    nav { class: "workspace-recent", aria_label: "Recent notes",
                        h3 { "Recent notes" }
                        for note in recent {
                            button {
                                key: "{note.slug}", r#type: "button", title: "{note.slug}.md",
                                onclick: {
                                    let slug = note.slug.clone();
                                    move |_| ops.send(AppOp::OpenNote(slug.clone()))
                                },
                                IconFile {}
                                span { "{note.title}" }
                                if let Some((folder, _)) = note.slug.rsplit_once('/') {
                                    small { "{folder}" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
