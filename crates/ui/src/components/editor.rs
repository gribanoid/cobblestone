// SPDX-License-Identifier: MIT

use std::cell::LazyCell;
use std::collections::HashMap;

use cobblestone_markdown::LinkIndex;
use dioxus::dioxus_core::Task;
use dioxus::prelude::*;

use crate::actions::{mark_dirty, toggle_theme};
use crate::backend::SharedBackend;
use crate::components::codemirror::{CodeMirrorEditor, use_codemirror};
use crate::components::md_editor::MarkdownEditor;
use crate::components::workspace::NewTab;
use crate::icons::{IconBookOpen, IconPanelRight, IconPencil, IconSunMoon};
use crate::markdown::{embed_image_names, render_note_body};
use crate::ops::{AppOp, Ops};
use crate::state::{AppCtx, DiskChange, EditorMode, ModalState};

#[component]
pub fn EditorArea() -> Element {
    let mut ctx = use_context::<AppCtx>();
    let ops = use_context::<Ops>();
    let backend = use_context::<SharedBackend>();
    let active = ctx.active_slug;
    let mut title = ctx.active_title;
    let mut content = ctx.active_content;
    let is_dirty = ctx.is_dirty;
    let mut panel_open = ctx.panel_open;
    let editor_mode = ctx.editor_mode;
    let project_label = ctx.project_label;

    let codemirror_ready = use_codemirror();
    let mut image_srcs = use_signal(HashMap::<String, String>::new);
    let mut image_revision = use_signal(|| None);
    let mut pending_images = use_signal(|| None::<Task>);
    let image_names = use_memo(move || embed_image_names(&content.read()));

    use_effect(move || {
        let request = ctx.reading_jump.read().clone();
        let Some((revision, target)) = request else {
            return;
        };
        ctx.reading_jump.set(None);
        if revision != *ctx.editor_revision.peek() || *editor_mode.peek() != EditorMode::Reading {
            return;
        }
        spawn(async move {
            let mut scroll = document::eval(include_str!("../../assets/reading_jump.js"));
            if scroll.send((revision, target)).is_ok()
                && let Ok(false) = scroll.recv::<bool>().await
                && revision == *ctx.editor_revision.peek()
                && *editor_mode.peek() == EditorMode::Reading
            {
                ctx.show_notice("Linked section not found");
            }
        });
    });

    use_effect(move || {
        let slug = active.read().clone();
        let revision = (*ctx.editor_revision.read(), *ctx.attachment_revision.read());
        let names = image_names.read().clone();
        let pending = *pending_images.peek();
        if let Some(task) = pending {
            task.cancel();
        }
        if *image_revision.peek() != Some(revision) {
            image_srcs.write().clear();
            image_revision.set(Some(revision));
        }
        if slug.is_none() || names.is_empty() {
            return;
        }
        let backend = backend.clone();
        pending_images.set(Some(spawn(async move {
            for name in names {
                if image_srcs.peek().contains_key(&name) {
                    continue;
                }
                let source = backend.attachment_src(&name).await;
                if (*ctx.editor_revision.peek(), *ctx.attachment_revision.peek()) != revision
                    || *active.peek() != slug
                {
                    return;
                }
                if let Ok(src) = source {
                    image_srcs.write().insert(name, src);
                }
            }
        })));
    });

    if active.read().is_none() {
        return rsx! { NewTab {} };
    }

    let mode = *editor_mode.read();
    let disk_change = ctx.disk_change.read();
    let save_status = if disk_change.is_some() {
        "Disk change detected"
    } else if *is_dirty.read() {
        "Unsaved changes"
    } else {
        "Saved"
    };
    let view_action = if mode.is_editing() {
        "Open reading view"
    } else {
        "Edit note"
    };
    let slug = active.peek().clone().unwrap_or_default();
    let editor_revision = *ctx.editor_revision.read();
    let note_key = format!("{slug}:{editor_revision}");
    let preview_html = if mode == EditorMode::Reading {
        let notes = ctx.notes.read();
        let index = LazyCell::new(|| {
            LinkIndex::new(
                notes
                    .iter()
                    .map(|note| (note.slug.as_str(), note.title.as_str())),
            )
        });
        let html = render_note_body(
            &content.read(),
            &|name| image_srcs.read().get(name).cloned(),
            &|target| {
                if target.is_empty() {
                    Some(slug.clone())
                } else {
                    index.resolve(target).map(str::to_owned)
                }
            },
        );
        #[cfg(feature = "desktop")]
        let html = {
            use cobblestone_plugin_host::SharedPluginHost;
            if let Some(host) = try_use_context::<SharedPluginHost>()
                && let Ok(host) = host.lock()
            {
                let slug = active.peek().clone().unwrap_or_default();
                let path = if slug.ends_with(".md") {
                    slug
                } else {
                    format!("{slug}.md")
                };
                host.process_html(&html, &path)
            } else {
                html
            }
        };
        html
    } else {
        String::new()
    };

    rsx! {
        div { class: "editor-container", id: "editor-area",
            div { class: "toolbar",
                input {
                    id: "note-title",
                    aria_label: "Note title",
                    class: "note-title-input",
                    r#type: "text",
                    placeholder: "Note title",
                    autocomplete: "off",
                    value: "{title}",
                    readonly: !mode.is_editing(),
                    oninput: move |e| {
                        title.set(e.value());
                        crate::actions::record_edit(ctx);
                    },
                    onblur: move |_| {
                        if *is_dirty.peek() && !matches!(&*ctx.modal.peek(), ModalState::LinkReview(_)) {
                            ops.send(AppOp::Save);
                        }
                    },
                    onkeydown: move |event| {
                        if event.is_composing() { return; }
                        match event.key() {
                            Key::Enter if mode.is_editing() => {
                                event.prevent_default();
                                if !event.is_auto_repeating() {
                                    ops.send(AppOp::SubmitTitle {
                                        editor_revision,
                                        project_revision: *ctx.project_revision.peek(),
                                    });
                                }
                            }
                            Key::Escape => {
                                title.set(ctx.persisted_title.peek().clone());
                                ops.send(AppOp::Save);
                            }
                            _ => {}
                        }
                    },
                }
                div { class: "toolbar-actions",
                    span {
                        class: if *is_dirty.read() {
                            "edit-indicator unsaved"
                        } else {
                            "edit-indicator saved"
                        },
                        id: "save-indicator",
                        title: save_status,
                        "aria-label": save_status,
                    }
                    button {
                        class: "icon-btn",
                        r#type: "button",
                        title: view_action,
                        aria_label: view_action,
                        onclick: move |_| ops.send(AppOp::ToggleReading),
                        if mode.is_editing() {
                            IconBookOpen {}
                        } else {
                            IconPencil {}
                        }
                    }
                    button {
                        id: "theme-btn",
                        class: "icon-btn",
                        r#type: "button",
                        title: "Toggle theme",
                        aria_label: "Toggle theme",
                        onclick: move |_| toggle_theme(ctx),
                        IconSunMoon {}
                    }
                    button {
                        id: "panel-btn",
                        class: if *panel_open.read() {
                            "icon-btn active"
                        } else {
                            "icon-btn"
                        },
                        r#type: "button",
                        title: "Note info",
                        aria_label: "Toggle note info",
                        aria_pressed: (*panel_open.read()).to_string(),
                        onclick: move |_| {
                            let next = !*panel_open.peek();
                            panel_open.set(next);
                        },
                        IconPanelRight {}
                    }
                }
            }
            if let Some(change) = disk_change.as_ref() {
                section { class: "disk-conflict", aria_label: "Changes on disk",
                    p { role: "status",
                        if matches!(change, DiskChange::Missing) {
                            "This note was moved or deleted on disk."
                        } else {
                            "This note changed on disk. Autosave is paused."
                        }
                    }
                    if let DiskChange::Modified(note) = change {
                        details {
                            summary { "View version on disk" }
                            pre { "{note.content}" }
                        }
                    }
                    div { class: "disk-conflict-actions",
                        if *is_dirty.read() {
                            button {
                                class: "tb-btn primary",
                                r#type: "button",
                                onclick: move |_| ops.send(AppOp::ResolveDiskChange { keep_draft: true, editor_revision }),
                                "Save draft as a copy"
                            }
                        }
                        button {
                            class: "tb-btn",
                            r#type: "button",
                            onclick: move |_| ops.send(AppOp::ResolveDiskChange { keep_draft: false, editor_revision }),
                            if matches!(change, DiskChange::Missing) {
                                "Discard draft and close"
                            } else if *is_dirty.read() {
                                "Discard draft and reload"
                            } else {
                                "Reload from disk"
                            }
                        }
                    }
                }
            }
            div { class: "editor-wrap", "data-note-key": "{note_key}",
                match mode {
                    EditorMode::LivePreview => rsx! {
                        MarkdownEditor { key: "{note_key}", image_srcs: image_srcs }
                    },
                    EditorMode::Source => match *codemirror_ready.read() {
                        Some(true) => rsx! {
                            CodeMirrorEditor {
                                key: "{note_key}",
                                value: content,
                                preferences: ctx.editor_preferences,
                                insert: ctx.editor_insert,
                                on_change: move |text| {
                                    content.set(text);
                                    mark_dirty(ctx, ops);
                                },
                            }
                        },
                        Some(false) => rsx! {
                            textarea {
                                class: "source-editor",
                                aria_label: "Markdown source",
                                value: "{content}",
                                oninput: move |e| {
                                    content.set(e.value());
                                    mark_dirty(ctx, ops);
                                },
                            }
                        },
                        None => rsx! { p { class: "modal-hint", "Loading editor…" } },
                    },
                    EditorMode::Reading => rsx! {
                        div {
                            class: "markdown-body reading-view",
                            id: "reading-view",
                            "data-revision": "{editor_revision}",
                            dangerous_inner_html: "{preview_html}",
                        }
                    },
                }
            }
            div { class: "status-bar",
                span { title: "{project_label}", "{project_label}" }
            }
        }
    }
}
