// SPDX-License-Identifier: MIT

//! Serialized app operations — mirrors the former TypeScript async queue.
//! Driven by [`use_coroutine`] so vault mutations never interleave.

use dioxus::prelude::*;
use futures::StreamExt;

use crate::actions::{
    ImageAttachment, apply_drop, attach_image, confirm_delete, confirm_rename, create_folder,
    create_note, flush_save, load_project, move_note_to_folder, navigate_tabs, open_note,
    run_search, switch_vault, toggle_reading,
};
use crate::backend::SharedBackend;
use crate::state::{AppCtx, ModalState};
use crate::workspace_tabs::{TabFile, WorkspaceTabs};

#[cfg(feature = "desktop")]
use cobblestone_plugin_host::SharedPluginHost;

#[cfg(feature = "desktop")]
use crate::actions::{confirm_plugin_prompt, run_plugin_command};

#[derive(Debug)]
pub enum AppOp {
    ReloadTree,
    Search,
    OpenNote(String),
    FollowLink {
        slug: String,
        target: crate::state::ReadingTarget,
        editor_revision: u64,
    },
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
    SubmitTitle {
        editor_revision: u64,
        project_revision: u64,
    },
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

fn can_focus_body(ctx: AppCtx) -> bool {
    ctx.editor_mode.peek().is_editing()
        && ctx.disk_change.peek().is_none()
        && *ctx.modal.peek() == ModalState::None
}

pub(crate) fn focus_note_body(ctx: AppCtx) {
    if !can_focus_body(ctx) {
        return;
    }
    let Some(slug) = ctx.active_slug.peek().clone() else {
        return;
    };
    let eval = document::eval(
        r#"
        const key = await dioxus.recv();
        for (let frame = 0; frame < 30; frame++) {
            await new Promise(requestAnimationFrame);
            const wrap = document.querySelector('#editor-area .editor-wrap');
            if (wrap?.dataset.noteKey !== key) continue;
            const active = document.activeElement;
            if (active && active !== document.body && active.id !== 'note-title') return;
            if (document.querySelector('.modal-backdrop, .disk-conflict')) return;
            const field = wrap.querySelector('.cm-content[contenteditable=true], textarea.source-editor, .cb-md-input, .cb-md-textarea');
            if (field) { field.focus(); return; }
        }
        "#,
    );
    let _ = eval.send(format!("{slug}:{}", *ctx.editor_revision.peek()));
}

pub fn spawn_ops(ctx: AppCtx, backend: SharedBackend) -> Ops {
    #[cfg(feature = "desktop")]
    let host = try_use_context::<SharedPluginHost>();

    use_coroutine(move |mut rx: UnboundedReceiver<AppOp>| {
        let backend = backend.clone();
        #[cfg(feature = "desktop")]
        let host = host.clone();
        async move {
            #[cfg(feature = "desktop")]
            let mut ticks = {
                let mut timer = tokio::time::interval(std::time::Duration::from_millis(250));
                timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                timer
            };
            #[cfg(feature = "desktop")]
            let mut last_check = std::time::Instant::now();
            loop {
                #[cfg(feature = "desktop")]
                let op = {
                    use futures::future::{Either, select};
                    let tick = ticks.tick();
                    futures::pin_mut!(tick);
                    match select(tick, rx.next()).await {
                        Either::Right((op, _)) => op,
                        Either::Left(_) => {
                            check_for_changes(ctx, &backend, &host, &mut last_check).await;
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

#[cfg(feature = "desktop")]
async fn check_for_changes(
    mut ctx: AppCtx,
    backend: &SharedBackend,
    host: &Option<SharedPluginHost>,
    last_check: &mut std::time::Instant,
) {
    if *ctx.modal.peek() != crate::state::ModalState::None {
        return;
    }
    let change = ctx
        .vault_watch
        .peek()
        .as_ref()
        .and_then(|watch| watch.take_changes());
    if let Some(change) = change {
        if change == crate::vault_watch::Change::Vault {
            *ctx.attachment_revision.write() += 1;
        }
        crate::actions::refresh_vault(ctx, backend.clone(), host.clone()).await;
    } else if last_check.elapsed() >= std::time::Duration::from_secs(2) {
        crate::actions::check_external_note(ctx, backend.clone()).await;
    } else {
        return;
    }
    *last_check = std::time::Instant::now();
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
            navigate_tabs(ctx, backend, |tabs| tabs.open(file.clone(), new_tab)).await
        }
        AppOp::NewTab => navigate_tabs(ctx, backend, WorkspaceTabs::new_tab).await,
        AppOp::ActivateTab(id) => navigate_tabs(ctx, backend, |tabs| tabs.activate(id)).await,
        AppOp::CloseTab(id) => navigate_tabs(ctx, backend, |tabs| tabs.close(id)).await,
        AppOp::OpenNote(slug) => open_note(ctx, backend, slug).await,
        AppOp::FollowLink {
            slug,
            target,
            editor_revision,
        } => {
            if editor_revision == *ctx.editor_revision.peek() {
                crate::actions::follow_link(ctx, backend, slug, target).await;
            }
        }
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
        AppOp::SubmitTitle {
            editor_revision,
            project_revision,
        } => {
            if editor_revision != *ctx.editor_revision.peek()
                || project_revision != *ctx.project_revision.peek()
                || !can_focus_body(ctx)
            {
                return;
            }
            if flush_save(ctx, backend).await {
                focus_note_body(ctx);
            }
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

#[cfg(all(test, feature = "desktop"))]
mod tests {
    use super::*;
    use crate::backend::DirectStore;
    use crate::state::ModalState;
    use cobblestone_core::Store;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[test]
    fn following_links_keeps_reading_and_rejects_stale_requests() {
        use crate::state::{EditorMode, ReadingTarget};

        let dir = tempfile::tempdir().unwrap();
        let store = Store::with_root(dir.path().to_owned()).unwrap();
        store
            .write("Index", "# Index\n\n[[work/plan#Сроки]]")
            .unwrap();
        store
            .write("work/plan", "# План\n\n## Сроки\n\nDetails ^step")
            .unwrap();
        let backend: SharedBackend = Arc::new(DirectStore::new(store));
        let mut dom = VirtualDom::new(|| {
            AppCtx::provide();
            rsx! {}
        });
        dom.rebuild_in_place();
        dom.in_scope(ScopeId::APP, || {
            let mut ctx = consume_context::<AppCtx>();
            futures::executor::block_on(async {
                load_project(ctx, backend.clone()).await;
                open_note(ctx, backend.clone(), "Index".into()).await;
                toggle_reading(ctx);
                let source = *ctx.editor_revision.peek();
                let jump = |slug: &str, fragment: &str, editor_revision| AppOp::FollowLink {
                    slug: slug.into(),
                    target: ReadingTarget::from_fragment(Some(fragment.into())),
                    editor_revision,
                };
                dispatch(
                    ctx,
                    backend.clone(),
                    None,
                    jump("work/plan", "Сроки", source),
                )
                .await;
                let revision = *ctx.editor_revision.peek();
                assert_ne!(source, revision);
                assert_eq!(*ctx.editor_mode.peek(), EditorMode::Reading);
                assert_eq!(
                    *ctx.reading_jump.peek(),
                    Some((revision, ReadingTarget::Heading("Сроки".into())))
                );
                ctx.reading_jump.set(None);
                dispatch(ctx, backend.clone(), None, jump("Index", "Stale", source)).await;
                assert!(ctx.reading_jump.peek().is_none());
                assert_eq!(ctx.active_slug.peek().as_deref(), Some("work/plan"));
                dispatch(
                    ctx,
                    backend.clone(),
                    None,
                    jump("work/plan", "^step", revision),
                )
                .await;
                assert_eq!(
                    *ctx.reading_jump.peek(),
                    Some((revision, ReadingTarget::Block("step".into())))
                );
                assert_eq!(ctx.tabs.peek().tabs().len(), 2);

                ctx.reading_jump.set(None);
                ctx.active_content.set("Unsaved work".into());
                ctx.is_dirty.set(true);
                std::fs::write(dir.path().join("work/plan.md"), "# External").unwrap();
                dispatch(ctx, backend, None, jump("Index", "Blocked", revision)).await;
                assert!(ctx.reading_jump.peek().is_none());
                assert_eq!(ctx.active_slug.peek().as_deref(), Some("work/plan"));
                assert_eq!(&*ctx.active_content.peek(), "Unsaved work");
                assert!(ctx.disk_change.peek().is_some());
            });
        });
    }

    #[test]
    fn watcher_delivers_external_changes_after_a_dialog_closes() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::with_root(dir.path().to_owned()).unwrap();
        store.create_folder("Work").unwrap();
        let backend: SharedBackend = Arc::new(DirectStore::new(store));
        let mut dom = VirtualDom::new(|| {
            AppCtx::provide();
            rsx! {}
        });
        dom.rebuild_in_place();
        dom.in_scope(ScopeId::APP, || {
            let mut ctx = consume_context::<AppCtx>();
            futures::executor::block_on(async {
                load_project(ctx, backend.clone()).await;
                assert!(ctx.vault_watch.peek().is_some(), "{:?}", ctx.error.peek());
                ctx.modal.set(ModalState::Settings);
                std::fs::write(dir.path().join("Work/Plan.md"), "# Plan").unwrap();
                let mut last_check = Instant::now();
                let deadline = Instant::now() + Duration::from_secs(10);
                while ctx.notes.peek().is_empty() {
                    assert!(Instant::now() < deadline, "file change was not delivered");
                    std::thread::sleep(Duration::from_millis(50));
                    check_for_changes(ctx, &backend, &None, &mut last_check).await;
                    assert!(ctx.notes.peek().is_empty());
                    ctx.modal.set(ModalState::None);
                    check_for_changes(ctx, &backend, &None, &mut last_check).await;
                    ctx.modal.set(ModalState::Settings);
                }
                assert_eq!(ctx.notes.peek()[0].slug, "Work/Plan");
            });
        });
    }
}
