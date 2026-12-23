// SPDX-License-Identifier: MIT

use dioxus::prelude::*;

use super::command_palette::CommandPaletteModal;
use super::settings::SettingsModal;
use super::trash::TrashModal;
use crate::ops::{AppOp, Ops};
use crate::state::{AppCtx, ModalState, RenameKind};

#[component]
pub fn Modals() -> Element {
    let ctx = use_context::<AppCtx>();
    match ctx.modal.read().clone() {
        ModalState::None => rsx! {},
        ModalState::NewNote { folder, title } => rsx! { NewNoteModal { folder, title } },
        ModalState::NewFolder { parent, name } => rsx! { NewFolderModal { parent, name } },
        ModalState::Rename { kind, value } => rsx! { RenameModal { kind, value } },
        ModalState::LinkReview(review) => rsx! { LinkReviewModal { review } },
        ModalState::Delete { title, message, .. } => rsx! { DeleteModal { title, message } },
        ModalState::Projects => rsx! { ProjectsModal {} },
        ModalState::Trash => rsx! { TrashModal {} },
        ModalState::Settings => rsx! { SettingsModal {} },
        ModalState::FileSwitcher => rsx! { super::file_switcher::FileSwitcher {} },
        ModalState::CommandPalette => rsx! { CommandPaletteModal {} },
        ModalState::PromptValue {
            title,
            default,
            pending_command,
        } => rsx! {
            PromptValueModal {
                title,
                default_value: default,
                pending_command,
            }
        },
    }
}

#[component]
fn PromptValueModal(title: String, default_value: String, pending_command: String) -> Element {
    let mut ctx = use_context::<AppCtx>();
    let ops = use_context::<Ops>();
    let mut value = use_signal(|| default_value.clone());
    let cmd = pending_command.clone();

    rsx! {
        div { class: "modal-backdrop", style: "display:flex",
            div { class: "modal",
                h3 { "{title}" }
                input {
                    class: "modal-input",
                    r#type: "text",
                    value: "{value}",
                    onmounted: move |e| { drop(e.data().set_focus(true)); },
                    oninput: move |e| value.set(e.value()),
                    onkeydown: move |e| {
                        if e.data().key() == Key::Enter {
                            ops.send(AppOp::ConfirmPluginPrompt {
                                command: cmd.clone(),
                                value: value.read().clone(),
                            });
                        }
                    },
                }
                div { class: "modal-actions",
                    button {
                        class: "tb-btn",
                        onclick: move |_| ctx.modal.set(ModalState::None),
                        "Cancel"
                    }
                    button {
                        class: "tb-btn primary",
                        onclick: move |_| {
                            ops.send(AppOp::ConfirmPluginPrompt {
                                command: pending_command.clone(),
                                value: value.read().clone(),
                            });
                        },
                        "OK"
                    }
                }
            }
        }
    }
}

#[component]
#[cfg(feature = "desktop")]
fn ProjectsModal() -> Element {
    let mut ctx = use_context::<AppCtx>();
    let ops = use_context::<Ops>();
    let backend = use_context::<crate::backend::SharedBackend>();
    let mut projects = use_signal(Vec::<(String, String)>::new);
    let mut new_name = use_signal(String::new);
    let mut new_path = use_signal(String::new);
    let mut current_path = use_signal(String::new);
    let mut pending = use_signal(|| false);

    use_effect({
        let backend = backend.clone();
        move || {
            let backend = backend.clone();
            spawn(async move {
                match backend.list_projects().await {
                    Ok(list) => projects.set(list),
                    Err(e) => ctx.show_error(e),
                }
                if let Ok(p) = backend.vault_path().await {
                    current_path.set(p);
                }
            });
        }
    });

    rsx! {
        div { class: "modal-backdrop", id: "projects-modal", style: "display:flex",
            div { class: "modal projects-modal",
                role: "dialog",
                aria_modal: "true",
                aria_labelledby: "projects-title",
                h3 { id: "projects-title", "Projects" }
                p { class: "modal-hint", "Open a Markdown folder as a Cobblestone project (local vault)." }
                div { class: "projects-list",
                    for (name, path) in projects.read().clone() {
                        {
                            let path_open = path.clone();
                            let active = *current_path.read() == path;
                            rsx! {
                                button {
                                    class: if active { "project-row active" } else { "project-row" },
                                    r#type: "button",
                                    disabled: *pending.read() || *ctx.busy.read() || active,
                                    onclick: move |_| {
                                        ops.send(AppOp::SwitchVault(path_open.clone()));
                                    },
                                    div { class: "project-row-name", "{name}" }
                                    div { class: "project-row-path", "{path}" }
                                }
                            }
                        }
                    }
                }
                h4 { class: "projects-create-title", "Open a folder" }
                p { class: "modal-hint", "Choose an existing folder or enter its full path. Give it a name to add it to your projects." }
                ProjectFolderPicker { new_name, new_path, current_path, pending }
                input {
                    class: "modal-input",
                    r#type: "text",
                    placeholder: "Project name",
                    aria_label: "Project name",
                    disabled: *pending.read() || *ctx.busy.read(),
                    value: "{new_name}",
                    oninput: move |e| new_name.set(e.value()),
                }
                input {
                    class: "modal-input",
                    r#type: "text",
                    placeholder: "Absolute folder path",
                    aria_label: "Absolute folder path",
                    disabled: *pending.read() || *ctx.busy.read(),
                    value: "{new_path}",
                    oninput: move |e| new_path.set(e.value()),
                }
                div { class: "modal-actions",
                    button {
                        class: "tb-btn",
                        onclick: move |_| ctx.modal.set(ModalState::None),
                        "Cancel"
                    }
                    button {
                        class: "tb-btn primary",
                        disabled: *pending.read() || *ctx.busy.read(),
                        onclick: move |_| {
                            if *pending.peek() || *ctx.busy.peek() { return; }
                            let name = new_name.peek().trim().to_string();
                            let path = new_path.peek().trim().to_string();
                            if name.is_empty() || path.is_empty() {
                                ctx.show_error("Enter project name and absolute folder path");
                                return;
                            }
                            let backend = backend.clone();
                            let ops = ops;
                            let mut ctx = ctx;
                            pending.set(true);
                            spawn(async move {
                                if let Err(e) = backend.add_project(&name, &path).await {
                                    pending.set(false);
                                    ctx.show_error(e);
                                    return;
                                }
                                if let Ok(list) = backend.list_projects().await {
                                    projects.set(list);
                                }
                                pending.set(false);
                                ops.send(AppOp::SwitchVault(path));
                            });
                        },
                        "Add & open"
                    }
                }
            }
        }
    }
}

#[component]
#[cfg(not(feature = "desktop"))]
fn ProjectsModal() -> Element {
    let mut ctx = use_context::<AppCtx>();
    rsx! {
        div { class: "modal-backdrop",
            div { class: "modal", role: "dialog", aria_modal: "true", aria_labelledby: "projects-title",
                h3 { id: "projects-title", "Projects" }
                p { "The browser uses the project selected when starting cb web. Switch projects in the desktop app or restart the server with another project." }
                div { class: "modal-actions",
                    button {
                        class: "tb-btn",
                        onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                        onclick: move |_| ctx.modal.set(ModalState::None),
                        "Close"
                    }
                }
            }
        }
    }
}

#[component]
#[cfg(feature = "desktop")]
fn ProjectFolderPicker(
    mut new_name: Signal<String>,
    mut new_path: Signal<String>,
    current_path: Signal<String>,
    mut pending: Signal<bool>,
) -> Element {
    let mut ctx = use_context::<AppCtx>();
    rsx! {
            button {
                class: "tb-btn project-folder-picker",
                r#type: "button",
                disabled: *pending.read() || *ctx.busy.read(),
                onclick: move |_| {
                    if *pending.peek() || *ctx.busy.peek() { return; }
                    pending.set(true);
                    let initial = if new_path.peek().trim().is_empty() {
                        current_path.peek().clone()
                    } else { new_path.peek().clone() };
                    spawn(async move {
                        if let Some(folder) = crate::desktop::pick_folder(Some(std::path::Path::new(&initial))).await {
                            if let Some(path) = folder.to_str() {
                                new_path.set(path.to_owned());
                                if new_name.peek().trim().is_empty() {
                                    let name = folder.file_name().and_then(|s| s.to_str()).unwrap_or("Project");
                                    new_name.set(name.to_owned());
                                }
                            } else {
                                ctx.show_error("The selected folder path is not valid UTF-8");
                            }
                        }
                        pending.set(false);
                    });
                },
                crate::icons::IconFolder {}
                "Choose folder…"
            }
    }
}

#[component]
fn NewNoteModal(folder: Option<String>, title: String) -> Element {
    let mut ctx = use_context::<AppCtx>();
    let ops = use_context::<Ops>();
    let mut draft = use_signal(|| title);
    let hint = folder.clone().unwrap_or_else(|| "Root".into());

    rsx! {
        div { class: "modal-backdrop", id: "note-modal", style: "display:flex",
            div { class: "modal",
                h3 { "New note" }
                p { id: "note-modal-hint", "Folder: {hint}" }
                input {
                    id: "note-title-input",
                    class: "modal-input",
                    r#type: "text",
                    placeholder: "Note title",
                    autocomplete: "off",
                    value: "{draft}",
                    onmounted: move |e| { drop(e.data().set_focus(true)); },
                    oninput: move |e| draft.set(e.value()),
                    onkeydown: {
                        let folder = folder.clone();
                        move |e| {
                            if e.data().key() == Key::Enter {
                                e.prevent_default();
                                submit_new_note(ops, draft.peek().clone(), folder.clone());
                            }
                        }
                    },
                }
                div { class: "modal-actions",
                    button {
                        class: "tb-btn",
                        onclick: move |_| ctx.modal.set(ModalState::None),
                        "Cancel"
                    }
                    button {
                        class: "tb-btn primary",
                        onclick: move |_| {
                            submit_new_note(ops, draft.peek().clone(), folder.clone());
                        },
                        "Create"
                    }
                }
            }
        }
    }
}

fn submit_new_note(ops: Ops, raw: String, folder: Option<String>) {
    let title = {
        let t = raw.trim();
        if t.is_empty() {
            format!("Note {}", now_ms())
        } else {
            t.to_string()
        }
    };
    ops.send(AppOp::CreateNote { title, folder });
}

#[component]
fn NewFolderModal(parent: Option<String>, name: String) -> Element {
    let mut ctx = use_context::<AppCtx>();
    let ops = use_context::<Ops>();
    let mut draft = use_signal(|| name);
    let hint = parent.clone().unwrap_or_else(|| "Root".into());

    rsx! {
        div { class: "modal-backdrop", id: "folder-modal", style: "display:flex",
            div { class: "modal",
                h3 { "New folder" }
                p { id: "folder-modal-hint", "Parent: {hint}" }
                input {
                    id: "folder-name-input",
                    class: "modal-input",
                    r#type: "text",
                    placeholder: "Folder name",
                    autocomplete: "off",
                    value: "{draft}",
                    onmounted: move |e| { drop(e.data().set_focus(true)); },
                    oninput: move |e| draft.set(e.value()),
                    onkeydown: {
                        let parent = parent.clone();
                        move |e| {
                            if e.data().key() == Key::Enter {
                                e.prevent_default();
                                let n = draft.peek().trim().to_string();
                                if !n.is_empty() {
                                    ops.send(AppOp::CreateFolder {
                                        name: n,
                                        parent: parent.clone(),
                                    });
                                }
                            }
                        }
                    },
                }
                div { class: "modal-actions",
                    button {
                        class: "tb-btn",
                        onclick: move |_| ctx.modal.set(ModalState::None),
                        "Cancel"
                    }
                    button {
                        class: "tb-btn primary",
                        onclick: move |_| {
                            let n = draft.peek().trim().to_string();
                            if !n.is_empty() {
                                ops.send(AppOp::CreateFolder {
                                    name: n,
                                    parent: parent.clone(),
                                });
                            }
                        },
                        "Create"
                    }
                }
            }
        }
    }
}

#[component]
fn RenameModal(kind: RenameKind, value: String) -> Element {
    let mut ctx = use_context::<AppCtx>();
    let ops = use_context::<Ops>();
    let mut draft = use_signal(|| value);
    let title = match kind {
        RenameKind::Note { .. } => "Rename note",
        RenameKind::Folder { .. } => "Rename folder",
    };

    rsx! {
        div { class: "modal-backdrop", id: "rename-modal", style: "display:flex",
            div { class: "modal",
                h3 { id: "rename-modal-title", "{title}" }
                input {
                    id: "rename-input",
                    class: "modal-input",
                    r#type: "text",
                    placeholder: "Name",
                    autocomplete: "off",
                    value: "{draft}",
                    onmounted: move |e| { drop(e.data().set_focus(true)); },
                    oninput: move |e| draft.set(e.value()),
                    onkeydown: move |e| {
                        if e.data().key() == Key::Enter {
                            e.prevent_default();
                            ops.send(AppOp::ConfirmRename(draft.peek().clone()));
                        }
                    },
                }
                div { class: "modal-actions",
                    button {
                        class: "tb-btn",
                        onclick: move |_| ctx.modal.set(ModalState::None),
                        "Cancel"
                    }
                    button {
                        class: "tb-btn primary",
                        onclick: move |_| {
                            ops.send(AppOp::ConfirmRename(draft.peek().clone()));
                        },
                        "Rename"
                    }
                }
            }
        }
    }
}

#[component]
fn LinkReviewModal(review: crate::state::LinkReview) -> Element {
    let mut ctx = use_context::<AppCtx>();
    let plan = &review.preview;
    let count: usize = plan
        .updates
        .iter()
        .flat_map(|note| &note.edits)
        .map(|edit| edit.count)
        .sum();
    let label = if count == 1 {
        "Update 1 link".to_owned()
    } else {
        format!("Update {count} links")
    };
    let verb = match plan.change {
        cobblestone_markdown::NoteChange::Rename { .. } => "Rename",
        cobblestone_markdown::NoteChange::Move { .. } => "Move",
    };
    let invalid = plan.to.contains(['#', '^', '|', '[', ']']);
    rsx! {
        div {
            class: "modal-backdrop",
            onclick: move |_| ctx.finish_link_review(None),
            div {
                class: "modal link-review", role: "dialog", aria_modal: "true",
                aria_labelledby: "link-review-title",
                onclick: move |event| event.stop_propagation(),
                h3 { id: "link-review-title", "Update links to this note?" }
                div { class: "link-review-path",
                    span { "{plan.from}.md" }
                    span { aria_hidden: "true", "→" }
                    strong { "{plan.to}.md" }
                }
                if invalid {
                    p { "The new name contains a link delimiter. Choose another name or keep the existing links." }
                } else {
                    div { class: "link-review-list", tabindex: "0",
                        for note in &plan.updates {
                            section { key: "{note.slug}",
                                div { class: "link-review-name", "{note.slug}.md" }
                                for edit in &note.edits {
                                    div { class: "link-review-change",
                                        code { "{edit.before}" }
                                        span { aria_hidden: "true", "→" }
                                        code { "{edit.after}" }
                                        if edit.count > 1 {
                                            small { "×{edit.count}" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                div { class: "modal-actions",
                    button {
                        class: "tb-btn", r#type: "button",
                        onmounted: move |e| async move {
                            if invalid { let _ = e.data().set_focus(true).await; }
                        },
                        onclick: move |_| ctx.finish_link_review(None), "Cancel"
                    }
                    button {
                        class: "tb-btn", r#type: "button",
                        onclick: move |_| ctx.finish_link_review(Some(false)), "{verb} only"
                    }
                    if !invalid {
                        button {
                            class: "tb-btn primary", r#type: "button",
                            onmounted: move |e| async move { let _ = e.data().set_focus(true).await; },
                            onclick: move |_| ctx.finish_link_review(Some(true)), "{label}"
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn DeleteModal(title: String, message: String) -> Element {
    let mut ctx = use_context::<AppCtx>();
    let ops = use_context::<Ops>();
    rsx! {
        div { class: "modal-backdrop", id: "confirm-modal", style: "display:flex",
            div { class: "modal",
                h3 { id: "confirm-modal-title", "{title}" }
                p { id: "confirm-modal-message", "{message}" }
                div { class: "modal-actions",
                    button {
                        class: "tb-btn",
                        onclick: move |_| ctx.modal.set(ModalState::None),
                        "Cancel"
                    }
                    button {
                        class: "tb-btn danger",
                        onclick: move |_| ops.send(AppOp::ConfirmDelete),
                        "Move to Trash"
                    }
                }
            }
        }
    }
}

fn now_ms() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
