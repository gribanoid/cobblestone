// SPDX-License-Identifier: MIT

use dioxus::prelude::*;

use crate::backend::SharedBackend;
use crate::ops::{AppOp, Ops};
use crate::state::{AppCtx, ModalState};

#[component]
pub fn TrashModal() -> Element {
    let mut ctx = use_context::<AppCtx>();
    let ops = use_context::<Ops>();
    let backend = use_context::<SharedBackend>();
    let mut entries = use_resource(move || {
        let backend = backend.clone();
        async move { backend.list_trash().await }
    });
    let mut restoring = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let project_revision = *ctx.project_revision.read();

    rsx! {
        div { class: "modal-backdrop",
            section { class: "modal trash-modal", role: "dialog", aria_modal: "true", aria_labelledby: "trash-title",
                h3 { id: "trash-title", "Trash" }
                if let Some(message) = error.read().as_ref() {
                    p { role: "alert", "{message}" }
                }
                match entries.read().as_ref() {
                    None => rsx! { p { "Loading Trash…" } },
                    Some(Err(message)) => rsx! { p { role: "alert", "{message}" } },
                    Some(Ok(items)) if items.is_empty() => rsx! { p { "Trash is empty." } },
                    Some(Ok(items)) => rsx! {
                        ul { class: "trash-list",
                            for item in items {
                                li { key: "{item.id}",
                                    span { title: "{item.original_path}", "{item.original_path}" }
                                    button {
                                        class: "tb-btn",
                                        r#type: "button",
                                        disabled: *restoring.read(),
                                        aria_label: "Restore {item.original_path}",
                                        onclick: {
                                            let id = item.id.clone();
                                            move |_| {
                                                if *restoring.peek() {
                                                    return;
                                                }
                                                restoring.set(true);
                                                error.set(None);
                                                let (done, result) = futures::channel::oneshot::channel();
                                                ops.send(AppOp::RestoreTrash { id: id.clone(), project_revision, done });
                                                spawn(async move {
                                                    match result.await {
                                                        Ok(Ok(())) => entries.restart(),
                                                        Ok(Err(message)) => error.set(Some(message)),
                                                        Err(_) => error.set(Some("Restore was interrupted.".into())),
                                                    }
                                                    restoring.set(false);
                                                });
                                            }
                                        },
                                        "Restore"
                                    }
                                }
                            }
                        }
                    },
                }
                div { class: "modal-actions",
                    button {
                        class: "tb-btn",
                        r#type: "button",
                        onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                        onclick: move |_| ctx.modal.set(ModalState::None),
                        "Close"
                    }
                }
            }
        }
    }
}
