// SPDX-License-Identifier: MIT

//! Serialized app operations — mirrors the former TypeScript async queue.
//! Driven by [`use_coroutine`] so vault mutations never interleave.

use dioxus::prelude::*;
use futures::StreamExt;

use crate::actions::navigate_tabs;
use crate::actions::{
    ImageAttachment, apply_drop, attach_image, confirm_delete, confirm_rename, create_folder,
    create_note, flush_save, load_project, move_note_to_folder, open_note, run_search,
    switch_vault, toggle_reading,
};
use crate::backend::SharedBackend;
use crate::state::AppCtx;
use crate::workspace_tabs::TabFile;

#[cfg(feature = "desktop")]
use cobblestone_plugin_host::SharedPluginHost;

#[cfg(feature = "desktop")]
use crate::actions::{confirm_plugin_prompt, run_plugin_command};

#[derive(Debug)]
pub enum AppOp {
    ReloadTree,
    Search,
    OpenNote(String),
    OpenFile {
        file: TabFile,
        new_tab: bool,
    },
    NewTab,
    ActivateTab(u64),
    CloseTab(u64),
    CreateNote {
        title: String,
        folder: Option<String>,
    },
    CreateFolder {
        name: String,
        parent: Option<String>,
    },
    ConfirmRename(String),
    ConfirmDelete,
    RestoreTrash {
        id: String,
        project_revision: u64,
        done: futures::channel::oneshot::Sender<Result<(), String>>,
    },
    Drop {
        dest: Option<String>,
    },
    MoveNote {
        slug: String,
        folder: Option<String>,
    },
    Save,
    SwitchVault(String),
    ToggleReading,
    ResolveDiskChange {
        keep_draft: bool,
        editor_revision: u64,
    },
    AttachImage {
        request: ImageAttachment,
        complete: futures::channel::oneshot::Sender<()>,
    },
    /// Run a first-party plugin command id (desktop host).
    RunPluginCommand(String),
    /// Finish a PromptValue modal and run the pending plugin command.
    ConfirmPluginPrompt {
        command: String,
        value: String,
    },
}

pub type Ops = Coroutine<AppOp>;

pub fn spawn_ops(ctx: AppCtx, backend: SharedBackend) -> Ops {
    #[cfg(feature = "desktop")]
    let host = try_use_context::<SharedPluginHost>();

    use_coroutine(move |mut rx: UnboundedReceiver<AppOp>| {
        let backend = backend.clone();
        #[cfg(feature = "desktop")]
        let host = host.clone();
        async move {
            loop {
                #[cfg(feature = "desktop")]
                let op = {
                    use futures::future::{Either, select};
                    let tick = tokio::time::sleep(std::time::Duration::from_secs(2));
                    futures::pin_mut!(tick);
                    match select(rx.next(), tick).await {
                        Either::Left((op, _)) => op,
                        Either::Right(_) => {
                            crate::actions::check_external_note(ctx, backend.clone()).await;
                            continue;
                        }
                    }
                };
                #[cfg(not(feature = "desktop"))]
                let op = rx.next().await;
                let Some(op) = op else { break };
                dispatch(
                    ctx,
                    backend.clone(),
                    #[cfg(feature = "desktop")]
                    host.clone(),
                    op,
                )
                .await;
            }
        }
    })
}

async fn dispatch(
    ctx: AppCtx,
    backend: SharedBackend,
    #[cfg(feature = "desktop")] host: Option<SharedPluginHost>,
    op: AppOp,
) {
    match op {
        AppOp::ReloadTree => load_project(ctx, backend).await,
        AppOp::Search => {
            run_search(
                ctx,
                backend,
                #[cfg(feature = "desktop")]
                host,
            )
            .await
        }
        AppOp::OpenFile { file, new_tab } => {
            navigate_tabs(ctx, backend, |tabs| {
                tabs.open(file.clone(), new_tab);
            })
            .await
        }
        AppOp::NewTab => {
            navigate_tabs(ctx, backend, |tabs| {
                tabs.new_tab();
            })
            .await
        }
        AppOp::ActivateTab(id) => {
            navigate_tabs(ctx, backend, |tabs| {
                tabs.activate(id);
            })
            .await
        }
        AppOp::CloseTab(id) => {
            navigate_tabs(ctx, backend, |tabs| {
                tabs.close(id);
            })
            .await
        }
        AppOp::OpenNote(slug) => open_note(ctx, backend, slug).await,
        AppOp::CreateNote { title, folder } => create_note(ctx, backend, title, folder).await,
        AppOp::CreateFolder { name, parent } => create_folder(ctx, backend, name, parent).await,
        AppOp::ConfirmRename(value) => confirm_rename(ctx, backend, value).await,
        AppOp::ConfirmDelete => confirm_delete(ctx, backend).await,
        AppOp::RestoreTrash {
            id,
            project_revision,
            done,
        } => {
            let _ =
                done.send(crate::actions::restore_trash(ctx, backend, &id, project_revision).await);
        }
        AppOp::Drop { dest } => apply_drop(ctx, backend, dest).await,
        AppOp::MoveNote { slug, folder } => move_note_to_folder(ctx, backend, slug, folder).await,
        AppOp::Save => {
            let _ = flush_save(ctx, backend).await;
        }
        AppOp::SwitchVault(path) => switch_vault(ctx, backend, path).await,
        AppOp::ToggleReading => toggle_reading(ctx),
        AppOp::ResolveDiskChange {
            keep_draft,
            editor_revision,
        } => {
            if editor_revision == *ctx.editor_revision.peek() {
                crate::actions::resolve_disk_change(ctx, backend, keep_draft).await;
            }
        }
        AppOp::AttachImage { request, complete } => {
            attach_image(ctx, backend, request).await;
            let _ = complete.send(());
        }
        #[cfg(not(feature = "desktop"))]
        AppOp::RunPluginCommand(_) | AppOp::ConfirmPluginPrompt { .. } => {
            let mut ctx = ctx;
            ctx.show_error("Plugins run in the desktop app / CLI only");
        }
        #[cfg(feature = "desktop")]
        AppOp::RunPluginCommand(id) => run_plugin_command(ctx, backend, host, id).await,
        #[cfg(feature = "desktop")]
        AppOp::ConfirmPluginPrompt { command, value } => {
            confirm_plugin_prompt(ctx, backend, host, command, value).await
        }
    }
}
