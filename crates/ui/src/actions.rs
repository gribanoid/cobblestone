// SPDX-License-Identifier: MIT

use std::collections::HashSet;

use cobblestone_markdown::NoteChange;
use dioxus::prelude::*;

#[cfg(feature = "desktop")]
use cobblestone_plugin_api::WorkspaceApi;

use crate::backend::SharedBackend;
use crate::models::{NoteContent, NoteGraph};
use crate::models::{SearchHit, VaultNode};
use crate::ops::{AppOp, Ops};
use crate::recent::{self, RecentNotes};
use crate::state::{
    AppCtx, ContextAction, ContextMenuItem, ContextMenuState, DeleteKind, DiskChange, DragPayload,
    EditorMode, ModalState, ReadingTarget, RenameKind,
};
use crate::timeutil::delay_ms;
use crate::util::{
    can_drop_note_or_folder, collect_folder_paths, content_with_title, expand_folder_path,
    find_matching_folders, flatten_tree, remap_path, strip_leading_heading,
};
use crate::workspace_tabs::{TabFile, WorkspaceTabs};

pub(crate) async fn load_project(mut ctx: AppCtx, backend: SharedBackend) {
    let path = backend.vault_path().await.ok();
    ctx.project_path.set(path.clone());
    #[cfg(feature = "desktop")]
    {
        let watch = path.as_deref().and_then(|root| {
            crate::vault_watch::VaultWatch::start(root.as_ref())
                .map_err(|error| ctx.show_error(format!("Could not watch vault: {error}")))
                .ok()
        });
        ctx.vault_watch.set(watch);
        crate::recovery::begin(ctx);
    }
    let history = RecentNotes::load(path).await;
    ctx.recent_notes.set(history);
    reload_tree(ctx, backend.clone()).await;
    #[cfg(feature = "desktop")]
    crate::recovery::restore(ctx, backend).await;
}

pub async fn reload_tree(mut ctx: AppCtx, backend: SharedBackend) {
    if let Ok(label) = backend.vault_label().await {
        ctx.project_label.set(label);
    }
    match backend.list_tree().await {
        Ok(tree) => {
            let notes = flatten_tree(&tree);
            let open_note = ctx.active_slug.peek().clone();
            let known: HashSet<_> = notes.iter().map(|note| note.slug.as_str()).collect();
            ctx.tabs.write().retain_files(|file| match file {
                TabFile::Note(slug) => {
                    open_note.as_ref() == Some(slug) || known.contains(slug.as_str())
                }
                TabFile::Attachment(path) => contains_attachment(&tree, path),
            });
            ctx.tree.set(tree);
            ctx.notes.set(notes);
            if ctx.search_query.peek().trim().is_empty() {
                ctx.search_results.set(None);
            }
            recent::remove_missing(ctx).await;
        }
        Err(e) => ctx.show_error(e),
    }
}

fn contains_attachment(nodes: &[VaultNode], target: &str) -> bool {
    nodes.iter().any(|node| match node {
        VaultNode::File { path, .. } => path == target,
        VaultNode::Folder { path, children, .. } => {
            target
                .strip_prefix(path)
                .is_some_and(|rest| rest.starts_with('/'))
                && contains_attachment(children, target)
        }
        VaultNode::Note { .. } => false,
    })
}

pub async fn run_search(
    mut ctx: AppCtx,
    backend: SharedBackend,
    #[cfg(feature = "desktop")] host: Option<cobblestone_plugin_host::SharedPluginHost>,
) {
    let seq = *ctx.search_gen.peek();
    let q = ctx.search_query.peek().trim().to_string();
    if q.is_empty() {
        if seq == *ctx.search_gen.peek() {
            ctx.search_results.set(None);
            reload_tree(ctx, backend).await;
        }
        return;
    }

    #[cfg(feature = "desktop")]
    let notes_result = {
        let ranked = host.as_ref().and_then(|host| {
            let host = host.lock().ok()?;
            if !host.is_enabled("omni-search") {
                return None;
            }
            cobblestone_plugin_omnisearch::search_vault(&host.app, &q, 50).ok()
        });
        if let Some(hits) = ranked {
            let known = ctx.notes.peek();
            Ok(hits
                .into_iter()
                .map(|hit| note_info_from_omni(&known, &hit.path, &hit.snippet))
                .collect())
        } else {
            backend.search_notes(&q).await
        }
    };
    #[cfg(not(feature = "desktop"))]
    let notes_result = backend.search_notes(&q).await;

    match notes_result {
        Ok(notes) => {
            if seq != *ctx.search_gen.peek() {
                return;
            }
            let mut hits: Vec<SearchHit> = find_matching_folders(&ctx.tree.peek(), &q)
                .into_iter()
                .map(|(path, name)| SearchHit::Folder { path, name })
                .collect();
            hits.extend(notes.into_iter().map(SearchHit::Note));
            ctx.search_results.set(Some(hits));
        }
        Err(e) => {
            if seq == *ctx.search_gen.peek() {
                ctx.search_results.set(Some(Vec::new()));
                ctx.show_error(e);
            }
        }
    }
}

#[cfg(feature = "desktop")]
fn note_info_from_omni(
    known: &[crate::models::NoteInfo],
    path: &str,
    snippet: &str,
) -> crate::models::NoteInfo {
    let slug = path.strip_suffix(".md").unwrap_or(path).to_owned();
    if let Some(n) = known.iter().find(|n| n.slug == slug) {
        let mut n = n.clone();
        if !snippet.is_empty() {
            n.preview = snippet.to_string();
        }
        return n;
    }
    let title = slug.rsplit('/').next().unwrap_or(&slug).to_string();
    crate::models::NoteInfo {
        slug,
        title,
        created: String::new(),
        modified: String::new(),
        size: 0,
        preview: snippet.to_string(),
        tags: Vec::new(),
    }
}

/// Leave search mode and expand the folder (and parents) in the vault tree.
pub fn reveal_folder(mut ctx: AppCtx, path: String) {
    {
        let mut expanded = ctx.expanded.write();
        expand_folder_path(&mut expanded, &path);
    }
    ctx.sidebar_search.set(false);
}

async fn remap_tabs_and_history(mut ctx: AppCtx, from: &str, to: &str, folder: bool) {
    ctx.tabs.write().remap(from, to, folder);
    recent::remap(ctx, from, to, folder).await;
}

pub async fn flush_save(mut ctx: AppCtx, backend: SharedBackend) -> bool {
    if !*ctx.is_dirty.peek() {
        return true;
    }
    let Some(slug_at_start) = ctx.active_slug.peek().clone() else {
        return true;
    };
    let revision = *ctx.dirty_gen.peek();
    let draft_title = ctx.active_title.peek().clone();
    let title = draft_title.trim().to_string();
    if title.is_empty() {
        ctx.show_error("Note title cannot be empty");
        return false;
    }
    let content = ctx.active_content.peek().clone();
    let persisted = ctx.persisted_title.peek().clone();
    if !check_saved_content(ctx, backend.clone(), &slug_at_start).await {
        return false;
    }

    if persisted != title {
        if strip_leading_heading(&ctx.saved_content.peek()) != content {
            let body = content_with_title(&content, &persisted);
            if let Err(error) = backend.save_note(&slug_at_start, &body).await {
                ctx.show_error(error);
                return false;
            }
            ctx.saved_content.set(body);
        }
        if *ctx.dirty_gen.peek() != revision {
            return false;
        }
        return change_note(
            ctx,
            backend,
            slug_at_start,
            NoteChange::Rename { title },
            true,
        )
        .await;
    }

    let slug = slug_at_start;
    let file_content = content_with_title(&content, &title);
    match backend.save_note(&slug, &file_content).await {
        Ok(()) => {
            if ctx.active_slug.peek().as_deref() == Some(slug.as_str()) {
                ctx.persisted_title.set(title);
                ctx.saved_content.set(file_content);
                if *ctx.dirty_gen.peek() == revision {
                    ctx.is_dirty.set(false);
                    #[cfg(feature = "desktop")]
                    crate::recovery::clear(ctx);
                } else {
                    #[cfg(feature = "desktop")]
                    crate::recovery::persist(ctx);
                }
            }
            reload_tree(ctx, backend.clone()).await;
            refresh_graph(ctx, backend, &slug).await;
            !*ctx.is_dirty.peek()
        }
        Err(e) => {
            ctx.show_error(e);
            false
        }
    }
}

async fn check_saved_content(mut ctx: AppCtx, backend: SharedBackend, slug: &str) -> bool {
    match backend.get_note_if_exists(slug).await {
        Ok(Some(note)) if note.content == *ctx.saved_content.peek() => {
            set_disk_change(ctx, None);
            true
        }
        Ok(note) => {
            set_disk_change(ctx, Some(disk_change(note)));
            false
        }
        Err(e) => {
            ctx.show_error(format!(
                "Could not verify the note on disk; unsaved edits were kept: {e}"
            ));
            false
        }
    }
}

fn disk_change(note: Option<NoteContent>) -> DiskChange {
    note.map_or(DiskChange::Missing, DiskChange::Modified)
}

fn set_disk_change(mut ctx: AppCtx, change: Option<DiskChange>) {
    if *ctx.disk_change.peek() != change {
        ctx.disk_change.set(change);
    }
}

pub(crate) fn apply_disk_note(mut ctx: AppCtx, note: NoteContent) {
    if !matches!(ctx.tabs.peek().active_file(), Some(TabFile::Note(slug)) if *slug == note.slug) {
        ctx.tabs
            .write()
            .open(TabFile::Note(note.slug.clone()), false);
    }
    *ctx.editor_revision.write() += 1;
    *ctx.dirty_gen.write() += 1;
    ctx.active_slug.set(Some(note.slug));
    ctx.active_title.set(note.title.clone());
    ctx.persisted_title.set(note.title);
    ctx.active_content.set(strip_leading_heading(&note.content));
    ctx.saved_content.set(note.content);
    ctx.disk_change.set(None);
    ctx.is_dirty.set(false);
    ctx.graph.set(None);
    ctx.editor_insert.set(None);
}

/// Check only the active document, without scanning or reindexing the vault
/// when its contents have stayed the same.
#[cfg(feature = "desktop")]
pub async fn check_external_note(ctx: AppCtx, backend: SharedBackend) {
    if *ctx.modal.peek() == ModalState::None && reconcile_open_note(ctx, &backend).await {
        refresh_vault_views(ctx, backend, None).await;
    }
}

#[cfg(feature = "desktop")]
pub(crate) async fn refresh_vault(
    ctx: AppCtx,
    backend: SharedBackend,
    host: Option<cobblestone_plugin_host::SharedPluginHost>,
) {
    reconcile_open_note(ctx, &backend).await;
    refresh_vault_views(ctx, backend, host).await;
}

#[cfg(feature = "desktop")]
async fn refresh_vault_views(
    ctx: AppCtx,
    backend: SharedBackend,
    host: Option<cobblestone_plugin_host::SharedPluginHost>,
) {
    reload_tree(ctx, backend.clone()).await;
    if *ctx.sidebar_search.peek() && !ctx.search_query.peek().trim().is_empty() {
        run_search(ctx, backend.clone(), host).await;
    }
    let active = ctx.active_slug.peek().clone();
    if let Some(slug) = active {
        refresh_graph(ctx, backend, &slug).await;
    }
}

#[cfg(feature = "desktop")]
async fn reconcile_open_note(mut ctx: AppCtx, backend: &SharedBackend) -> bool {
    let Some(slug) = ctx.active_slug.peek().clone() else {
        return false;
    };
    let Ok(note) = backend.get_note_if_exists(&slug).await else {
        return false;
    };
    if note
        .as_ref()
        .is_some_and(|note| note.content == *ctx.saved_content.peek())
    {
        set_disk_change(ctx, None);
        return false;
    }
    if *ctx.is_dirty.peek() {
        set_disk_change(ctx, Some(disk_change(note)));
        return false;
    }
    if let Some(note) = note {
        apply_disk_note(ctx, note);
        ctx.show_notice("Reloaded changes from disk");
    } else {
        clear_editor(ctx);
        ctx.show_notice("The open note was moved or deleted on disk");
    }
    true
}

pub async fn resolve_disk_change(mut ctx: AppCtx, backend: SharedBackend, keep_draft: bool) {
    if ctx.disk_change.peek().is_none() {
        return;
    }
    let Some(slug) = ctx.active_slug.peek().clone() else {
        return;
    };
    let revision = *ctx.dirty_gen.peek();
    let note = if keep_draft {
        let title = ctx.active_title.peek().clone();
        let body = ctx.active_content.peek().clone();
        match create_draft_copy(&backend, &title, &body).await {
            Ok(note) => Some(note),
            Err(error) => {
                ctx.show_error(format!("Could not save a copy: {error}"));
                return;
            }
        }
    } else {
        match backend.get_note_if_exists(&slug).await {
            Ok(note) => note,
            Err(error) => {
                ctx.show_error(error);
                return;
            }
        }
    };
    if revision != *ctx.dirty_gen.peek() {
        if keep_draft {
            ctx.show_notice("Saved a copy. Your newer edits are still in the editor.");
            reload_tree(ctx, backend).await;
        } else {
            ctx.show_error("The draft changed while checking the disk version. Try again.");
        }
        return;
    }
    #[cfg(feature = "desktop")]
    crate::recovery::clear(ctx);
    if let Some(note) = note {
        let slug = note.slug.clone();
        apply_disk_note(ctx, note);
        if keep_draft {
            recent::record(ctx, &slug).await;
            ctx.show_notice("Saved your draft as a separate note");
        }
        refresh_graph(ctx, backend.clone(), &slug).await;
    } else {
        clear_editor(ctx);
    }
    reload_tree(ctx, backend).await;
}

pub(crate) async fn create_draft_copy(
    backend: &SharedBackend,
    title: &str,
    body: &str,
) -> Result<NoteContent, String> {
    let base: String = title
        .chars()
        .take(60)
        .map(|c| {
            if c == '/' || c == '\\' || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    let base = if base.trim().is_empty() {
        "Note"
    } else {
        base.trim()
    };
    for index in 1..=1000 {
        let title = if index == 1 {
            format!("{base} (recovered)")
        } else {
            format!("{base} (recovered {index})")
        };
        let content = content_with_title(body, &title);
        match backend
            .create_note_with_content(&title, None, &content)
            .await
        {
            Ok(slug) => {
                return Ok(NoteContent {
                    slug,
                    title,
                    content,
                });
            }
            Err(_)
                if backend
                    .get_note_if_exists(&title)
                    .await
                    .is_ok_and(|note| note.is_some()) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        }
    }
    Err("Too many recovered notes with the same title".into())
}

// Predict only the title change we requested. Reading a new baseline after
// renaming could silently accept external edits absent from the editor.
fn renamed_saved_content(content: &str, title: &str) -> String {
    if content.starts_with("# ") {
        let line_end = content.find('\n').map_or(content.len(), |end| {
            content[..end].trim_end_matches('\r').len()
        });
        format!("# {title}{}", &content[line_end..])
    } else {
        format!("# {title}\n\n{content}")
    }
}

pub async fn refresh_graph(mut ctx: AppCtx, backend: SharedBackend, slug: &str) {
    match backend.note_graph(slug).await {
        Ok(g) => {
            if ctx.active_slug.peek().as_deref() == Some(slug) {
                ctx.graph.set(Some(g));
            }
        }
        Err(_) => {
            if ctx.active_slug.peek().as_deref() == Some(slug) {
                ctx.graph.set(Some(NoteGraph::default()));
            }
        }
    }
}

pub async fn open_note(ctx: AppCtx, backend: SharedBackend, slug: String) {
    navigate_tabs(ctx, backend, |tabs| {
        tabs.open(TabFile::Note(slug.clone()), true);
    })
    .await;
}

pub(crate) async fn navigate_tabs(
    ctx: AppCtx,
    backend: SharedBackend,
    change: impl Fn(&mut WorkspaceTabs),
) {
    navigate(ctx, backend, change, None).await;
}

pub(crate) async fn follow_link(
    mut ctx: AppCtx,
    backend: SharedBackend,
    slug: String,
    target: ReadingTarget,
) {
    if ctx.active_slug.peek().as_ref() != Some(&slug)
        && !ctx.notes.peek().iter().any(|note| note.slug == slug)
    {
        ctx.show_notice("Linked note not found");
        return;
    }
    navigate(
        ctx,
        backend,
        |tabs| tabs.open(TabFile::Note(slug.clone()), true),
        Some(target),
    )
    .await;
}

async fn navigate(
    mut ctx: AppCtx,
    backend: SharedBackend,
    change: impl Fn(&mut WorkspaceTabs),
    reading_target: Option<ReadingTarget>,
) {
    let jump = |mut ctx: AppCtx, target| {
        ctx.editor_mode.set(EditorMode::Reading);
        ctx.reading_jump
            .set(Some((*ctx.editor_revision.peek(), target)));
    };
    let mut next = ctx.tabs.peek().clone();
    change(&mut next);
    if next.active_file() == ctx.tabs.peek().active_file() {
        ctx.tabs.set(next);
        if let Some(target) = reading_target {
            jump(ctx, target);
        }
        return;
    }
    let save_and_refresh_tabs = async |next: &mut WorkspaceTabs| {
        if !*ctx.is_dirty.peek() {
            return true;
        }
        if !flush_save(ctx, backend.clone()).await {
            return false;
        }
        next.clone_from(&ctx.tabs.peek());
        change(next);
        true
    };
    if !save_and_refresh_tabs(&mut next).await {
        return;
    }
    let target = next.active_file().cloned();
    let note = if let Some(TabFile::Note(slug)) = &target {
        match backend.get_note(slug).await {
            Ok(note) => Some(note),
            Err(error) => {
                ctx.show_error(error);
                reload_tree(ctx, backend).await;
                return;
            }
        }
    } else {
        None
    };
    if !save_and_refresh_tabs(&mut next).await || next.active_file() != target.as_ref() {
        return;
    }
    ctx.tabs.set(next);
    if let Some(note) = note {
        let slug = note.slug.clone();
        apply_disk_note(ctx, note);
        if let Some(target) = reading_target {
            jump(ctx, target);
        } else {
            ctx.editor_mode
                .set(ctx.editor_preferences.peek().editing_mode());
        }
        recent::record(ctx, &slug).await;
        refresh_graph(ctx, backend, &slug).await;
    } else {
        clear_editor_fields(ctx);
    }
}

pub async fn switch_vault(mut ctx: AppCtx, backend: SharedBackend, path: String) {
    if *ctx.busy.peek() {
        return;
    }
    ctx.busy.set(true);
    if !flush_save(ctx, backend.clone()).await {
        ctx.busy.set(false);
        return;
    }
    match backend.switch_vault(&path).await {
        Ok(()) => {
            *ctx.project_revision.write() += 1;
            ctx.notes.write().clear();
            ctx.tree.write().clear();
            clear_editor(ctx);
            ctx.tabs.set(WorkspaceTabs::default());
            ctx.sidebar_search.set(false);
            ctx.search_query.set(String::new());
            ctx.search_results.set(None);
            *ctx.search_gen.write() += 1;
            ctx.expanded.write().clear();
            ctx.tasks_panel.set(false);
            ctx.modal.set(ModalState::None);
            load_project(ctx, backend).await;
        }
        Err(e) => ctx.show_error(e),
    }
    ctx.busy.set(false);
}

pub fn toggle_reading(mut ctx: AppCtx) {
    if ctx.active_slug.peek().is_none() {
        return;
    }
    let mode = if ctx.editor_mode.peek().is_editing() {
        crate::state::EditorMode::Reading
    } else {
        ctx.editor_preferences.peek().editing_mode()
    };
    ctx.editor_mode.set(mode);
}

/// Run a plugin command on the desktop host.
#[cfg(feature = "desktop")]
fn command_needs_prompt(
    host: &cobblestone_plugin_host::PluginHost,
    id: &str,
) -> Option<(String, String)> {
    if let Some(rest) = id.strip_prefix("quick-capture:choice-")
        && let Ok(idx) = rest.parse::<usize>()
        && cobblestone_plugin_quick_capture::QuickCapturePlugin::choice_needs_prompt(&host.app, idx)
    {
        return Some(("Capture value".into(), String::new()));
    }
    if id == "quick-capture:run"
        && cobblestone_plugin_quick_capture::QuickCapturePlugin::choice_needs_prompt(&host.app, 0)
    {
        return Some(("Capture value".into(), String::new()));
    }
    if id == "dynamic-templates:new" {
        return Some(("Note title".into(), chrono_lite_stamp()));
    }
    None
}

#[cfg(feature = "desktop")]
fn chrono_lite_stamp() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("Untitled-{secs}")
}

#[cfg(feature = "desktop")]
fn read_clipboard_text() -> String {
    arboard::Clipboard::new()
        .ok()
        .and_then(|mut c| c.get_text().ok())
        .unwrap_or_default()
}

#[cfg(feature = "desktop")]
pub async fn run_plugin_command(
    mut ctx: AppCtx,
    backend: SharedBackend,
    host: Option<cobblestone_plugin_host::SharedPluginHost>,
    id: String,
) {
    let Some(host) = host else {
        ctx.show_error("Plugin host not available");
        return;
    };

    // Pre-prompt for commands that need a value (avoids blocking the UI thread).
    let needs = host.lock().ok().and_then(|h| command_needs_prompt(&h, &id));
    if let Some((title, default)) = needs {
        ctx.modal.set(ModalState::PromptValue {
            title,
            default,
            pending_command: id,
        });
        return;
    }

    execute_plugin_command(ctx, backend, host, id, None).await;
}

#[cfg(feature = "desktop")]
pub async fn confirm_plugin_prompt(
    mut ctx: AppCtx,
    backend: SharedBackend,
    host: Option<cobblestone_plugin_host::SharedPluginHost>,
    command: String,
    value: String,
) {
    let Some(host) = host else {
        ctx.show_error("Plugin host not available");
        return;
    };
    ctx.modal.set(ModalState::None);
    execute_plugin_command(ctx, backend, host, command, Some(value)).await;
}

#[cfg(feature = "desktop")]
async fn execute_plugin_command(
    mut ctx: AppCtx,
    backend: SharedBackend,
    host: cobblestone_plugin_host::SharedPluginHost,
    id: String,
    prompt_value: Option<String>,
) {
    ctx.modal.set(ModalState::None);
    if !flush_save(ctx, backend.clone()).await {
        return;
    }
    let active = ctx.active_slug.peek().clone();
    let revision = *ctx.dirty_gen.peek();
    let result = host.lock().map_err(|e| e.to_string()).map(|host| {
        let path = active.as_ref().map(|slug| format!("{slug}.md"));
        host.workspace.set_active_file_path(path);
        host.set_editor_context(String::new(), read_clipboard_text());
        host.set_prompt_value(prompt_value);

        let result = host.execute_command(&id);
        host.set_prompt_value(None);
        let opens = host.workspace.take_open_requests();
        let inserts = host.take_inserts();
        let notices = host.take_notices();
        let ui = host.take_ui_actions();
        (result, opens, inserts, notices, ui)
    });

    match result {
        Ok((result, opens, inserts, notices, ui)) => {
            if let Err(err) = result {
                ctx.show_error(err.to_string());
            }
            for msg in notices {
                ctx.show_notice(msg);
            }
            if !inserts.is_empty() && opens.is_empty() {
                ctx.editor_insert.set(Some(inserts.join("\n")));
            }
            for action in ui {
                match action {
                    cobblestone_plugin_host::HostUiAction::FocusSearch => {
                        let mut g = ctx.focus_search_gen.write();
                        *g += 1;
                    }
                    cobblestone_plugin_host::HostUiAction::ShowTasksPanel => {
                        ctx.panel_open.set(true);
                        ctx.tasks_panel.set(true);
                    }
                }
            }
            if opens.is_empty() {
                if inserts.is_empty()
                    && let Some(slug) = active
                    && let Ok(note) = backend.get_note(&slug).await
                    && *ctx.dirty_gen.peek() == revision
                {
                    let body = strip_leading_heading(&note.content);
                    ctx.saved_content.set(note.content);
                    if *ctx.active_content.peek() != body {
                        ctx.active_content.set(body);
                        *ctx.editor_revision.write() += 1;
                    }
                    refresh_graph(ctx, backend.clone(), &slug).await;
                }
            } else {
                for path in opens {
                    let slug = path.strip_suffix(".md").unwrap_or(&path).to_owned();
                    open_note(ctx, backend.clone(), slug).await;
                }
            }
            reload_tree(ctx, backend).await;
        }
        Err(e) => ctx.show_error(e),
    }
}

pub async fn create_note(
    mut ctx: AppCtx,
    backend: SharedBackend,
    title: String,
    folder: Option<String>,
) {
    if *ctx.busy.peek() {
        return;
    }
    ctx.busy.set(true);
    ctx.modal.set(ModalState::None);
    if !flush_save(ctx, backend.clone()).await {
        ctx.busy.set(false);
        return;
    }
    let created = if title.trim().is_empty() {
        create_untitled_note(ctx, &backend, folder.as_deref()).await
    } else {
        backend.create_note(&title, folder.as_deref()).await
    };
    match created {
        Ok(slug) => {
            ctx.sidebar_search.set(false);
            if let Some(f) = &folder {
                expand_folder_path(&mut ctx.expanded.write(), f);
            }
            reload_tree(ctx, backend.clone()).await;
            open_note(ctx, backend, slug.clone()).await;
            if ctx.active_slug.peek().as_ref() == Some(&slug) {
                crate::ops::focus_note_body(ctx);
            }
        }
        Err(e) => {
            ctx.modal.set(ModalState::NewNote { folder, title });
            ctx.show_error(e);
        }
    }
    ctx.busy.set(false);
}

pub(crate) fn untitled_names(
    notes: &[crate::models::NoteInfo],
    folder: &str,
) -> impl Iterator<Item = String> + use<> {
    let known: HashSet<String> = notes
        .iter()
        .filter_map(|note| {
            let (parent, name) = note.slug.rsplit_once('/').unwrap_or(("", &note.slug));
            (parent == folder && name.starts_with("Untitled")).then(|| name.to_owned())
        })
        .collect();
    (0u32..)
        .map(|number| {
            if number == 0 {
                "Untitled".into()
            } else {
                format!("Untitled {number}")
            }
        })
        .filter(move |title| !known.contains(title))
}

async fn create_untitled_note(
    ctx: AppCtx,
    backend: &SharedBackend,
    folder: Option<&str>,
) -> Result<String, String> {
    let names = untitled_names(&ctx.notes.peek(), folder.unwrap_or_default());
    for title in names {
        match backend.create_note(&title, folder).await {
            Ok(slug) => return Ok(slug),
            Err(error) => {
                let slug =
                    folder.map_or_else(|| title.clone(), |folder| format!("{folder}/{title}"));
                if !backend
                    .get_note_if_exists(&slug)
                    .await
                    .is_ok_and(|file| file.is_some())
                {
                    return Err(error);
                }
            }
        }
    }
    Err("Could not allocate an untitled note name".into())
}

pub async fn create_folder(
    mut ctx: AppCtx,
    backend: SharedBackend,
    name: String,
    parent: Option<String>,
) {
    if name.trim().is_empty() {
        return;
    }
    ctx.modal.set(ModalState::None);
    let path = match &parent {
        Some(p) => format!("{p}/{name}"),
        None => name,
    };
    match backend.create_folder(&path).await {
        Ok(()) => {
            if let Some(p) = &parent {
                ctx.expanded.write().insert(p.clone());
            }
            ctx.expanded.write().insert(path);
            reload_tree(ctx, backend).await;
        }
        Err(e) => ctx.show_error(e),
    }
}

pub async fn confirm_rename(mut ctx: AppCtx, backend: SharedBackend, value: String) {
    let ModalState::Rename { kind, .. } = ctx.modal.peek().clone() else {
        return;
    };
    let name = value.trim().to_string();
    if name.is_empty() {
        return;
    }
    ctx.modal.set(ModalState::None);
    let active_before = ctx.active_slug.peek().clone();
    if !flush_save(ctx, backend.clone()).await {
        return;
    }
    match kind {
        RenameKind::Note { slug } => {
            let slug = note_after_save(ctx, active_before.as_deref(), slug);
            change_note(
                ctx,
                backend,
                slug,
                NoteChange::Rename { title: name },
                false,
            )
            .await;
        }
        RenameKind::Folder { path } => match backend.rename_folder(&path, &name).await {
            Ok(new_path) => {
                remap_tabs_and_history(ctx, &path, &new_path, true).await;
                let expanded: HashSet<_> = ctx
                    .expanded
                    .peek()
                    .iter()
                    .map(|p| remap_path(p, &path, &new_path))
                    .collect();
                ctx.expanded.set(expanded);
                let active = ctx.active_slug.peek().clone();
                if let Some(slug) = active
                    && slug.starts_with(&format!("{path}/"))
                {
                    ctx.active_slug
                        .set(Some(remap_path(&slug, &path, &new_path)));
                }
                reload_tree(ctx, backend).await;
            }
            Err(e) => ctx.show_error(e),
        },
    }
}

pub async fn confirm_delete(mut ctx: AppCtx, backend: SharedBackend) {
    let ModalState::Delete { kind, .. } = ctx.modal.peek().clone() else {
        return;
    };
    ctx.modal.set(ModalState::None);
    let active_before = ctx.active_slug.peek().clone();
    if !flush_save(ctx, backend.clone()).await {
        return;
    }
    match kind {
        DeleteKind::Note { slug } => {
            let slug = note_after_save(ctx, active_before.as_deref(), slug);
            match backend.delete_note(&slug).await {
                Ok(()) => {
                    if ctx.active_slug.peek().as_deref() == Some(slug.as_str()) {
                        note_was_trashed(ctx);
                    }
                    ctx.show_notice("Note moved to Trash");
                    reload_tree(ctx, backend).await;
                }
                Err(e) => ctx.show_error(e),
            }
        }
        DeleteKind::Folder { path } => match backend.delete_folder(&path).await {
            Ok(()) => {
                let active = ctx.active_slug.peek().clone();
                if let Some(slug) = active
                    && slug.starts_with(&format!("{path}/"))
                {
                    note_was_trashed(ctx);
                }
                let expanded: HashSet<String> = ctx
                    .expanded
                    .peek()
                    .iter()
                    .filter(|p| *p != &path && !p.starts_with(&format!("{path}/")))
                    .cloned()
                    .collect();
                ctx.expanded.set(expanded);
                *ctx.attachment_revision.write() += 1;
                ctx.show_notice("Folder moved to Trash");
                reload_tree(ctx, backend).await;
            }
            Err(e) => ctx.show_error(e),
        },
        DeleteKind::File { path } => match backend.delete_file(&path).await {
            Ok(()) => {
                *ctx.attachment_revision.write() += 1;
                ctx.show_notice("File moved to Trash");
                reload_tree(ctx, backend).await;
            }
            Err(e) => ctx.show_error(e),
        },
    }
}

fn note_was_trashed(ctx: AppCtx) {
    // Web requests yield, so the editor can receive another edit after the
    // pre-delete save. Let the user recover it instead of clearing the editor.
    if *ctx.is_dirty.peek() {
        set_disk_change(ctx, Some(DiskChange::Missing));
    } else {
        clear_editor(ctx);
    }
}

pub async fn restore_trash(
    mut ctx: AppCtx,
    backend: SharedBackend,
    id: &str,
    project_revision: u64,
) -> Result<(), String> {
    if *ctx.project_revision.peek() != project_revision {
        return Err("Project changed. Reopen Trash and try again.".into());
    }
    backend.restore_trash(id).await?;
    *ctx.attachment_revision.write() += 1;
    reload_tree(ctx, backend).await;
    ctx.show_notice("Restored from Trash");
    Ok(())
}

pub async fn move_note_to_folder(
    ctx: AppCtx,
    backend: SharedBackend,
    slug: String,
    folder: Option<String>,
) {
    if !can_drop_note_or_folder(true, Some(&slug), None, folder.as_deref()) {
        return;
    }
    let active_before = ctx.active_slug.peek().clone();
    if !flush_save(ctx, backend.clone()).await {
        return;
    }
    let move_slug = note_after_save(ctx, active_before.as_deref(), slug);
    change_note(ctx, backend, move_slug, NoteChange::Move { folder }, false).await;
}

async fn change_note(
    mut ctx: AppCtx,
    backend: SharedBackend,
    slug: String,
    change: NoteChange,
    inline: bool,
) -> bool {
    let generation = *ctx.dirty_gen.peek();
    let active = ctx.active_slug.peek().clone();
    let source_open = active.as_ref() == Some(&slug);
    let preview = match backend.preview_note_change(&slug, &change).await {
        Ok(preview) => preview,
        Err(error) => {
            ctx.show_error(error);
            return false;
        }
    };
    if generation != *ctx.dirty_gen.peek() {
        return false;
    }
    let Some(update_links) = ctx.review_links(&preview).await else {
        if inline && generation == *ctx.dirty_gen.peek() {
            ctx.active_title.set(ctx.persisted_title.peek().clone());
            ctx.is_dirty.set(false);
            #[cfg(feature = "desktop")]
            crate::recovery::clear(ctx);
        }
        return false;
    };
    let rewrite_open = update_links
        && preview
            .updates
            .iter()
            .any(|entry| Some(&entry.slug) == active.as_ref());
    if let Some(current) = &active
        && (source_open || rewrite_open)
        && !check_saved_content(ctx, backend.clone(), current).await
    {
        return false;
    }
    if generation != *ctx.dirty_gen.peek() {
        ctx.show_notice("The draft changed. Review the change again.");
        return false;
    }
    let new_slug = match backend.apply_note_change(&preview, update_links).await {
        Ok(slug) => slug,
        Err(error) => {
            ctx.show_error(error);
            return false;
        }
    };
    if source_open {
        ctx.active_slug.set(Some(new_slug.clone()));
        if let NoteChange::Rename { title } = &change {
            let baseline = renamed_saved_content(&ctx.saved_content.peek(), title);
            ctx.saved_content.set(baseline);
            ctx.persisted_title.set(title.clone());
            if generation == *ctx.dirty_gen.peek() {
                ctx.active_title.set(title.clone());
            }
        }
        #[cfg(feature = "desktop")]
        if *ctx.is_dirty.peek() {
            crate::recovery::persist(ctx);
        }
    }
    if let NoteChange::Move {
        folder: Some(folder),
    } = &change
    {
        expand_folder_path(&mut ctx.expanded.write(), folder);
    }
    remap_tabs_and_history(ctx, &slug, &new_slug, false).await;
    let current = ctx.active_slug.peek().clone();
    if let Some(current) = &current
        && (source_open || rewrite_open)
    {
        if rewrite_open && generation == *ctx.dirty_gen.peek() {
            match backend.get_note(current).await {
                Ok(note) if generation == *ctx.dirty_gen.peek() => apply_disk_note(ctx, note),
                Ok(note) => set_disk_change(ctx, Some(DiskChange::Modified(note))),
                Err(error) => {
                    ctx.show_error(error);
                    set_disk_change(ctx, Some(DiskChange::Missing));
                }
            }
        } else if check_saved_content(ctx, backend.clone(), current).await
            && inline
            && generation == *ctx.dirty_gen.peek()
        {
            ctx.is_dirty.set(false);
        }
        #[cfg(feature = "desktop")]
        if !*ctx.is_dirty.peek() {
            crate::recovery::clear(ctx);
        }
    }
    reload_tree(ctx, backend.clone()).await;
    if let Some(current) = current {
        refresh_graph(ctx, backend, &current).await;
    }
    !*ctx.is_dirty.peek() && ctx.disk_change.peek().is_none()
}

// Saving a title edit can rename the active note before a queued operation runs.
fn note_after_save(ctx: AppCtx, active_before: Option<&str>, target: String) -> String {
    if active_before == Some(target.as_str()) {
        ctx.active_slug.peek().clone().unwrap_or(target)
    } else {
        target
    }
}

pub async fn move_folder_to_parent(
    mut ctx: AppCtx,
    backend: SharedBackend,
    folder_path: String,
    dest: Option<String>,
) {
    if !can_drop_note_or_folder(false, None, Some(&folder_path), dest.as_deref()) {
        return;
    }
    let affects_active = ctx
        .active_slug
        .peek()
        .as_ref()
        .is_some_and(|s| s.starts_with(&format!("{folder_path}/")));
    if affects_active && !flush_save(ctx, backend.clone()).await {
        return;
    }
    match backend.move_folder(&folder_path, dest.as_deref()).await {
        Ok(new_path) => {
            remap_tabs_and_history(ctx, &folder_path, &new_path, true).await;
            if let Some(d) = &dest {
                ctx.expanded.write().insert(d.clone());
            }
            ctx.expanded.write().insert(new_path.clone());
            let expanded: HashSet<_> = ctx
                .expanded
                .peek()
                .iter()
                .map(|p| remap_path(p, &folder_path, &new_path))
                .collect();
            ctx.expanded.set(expanded);
            let active = ctx.active_slug.peek().clone();
            if let Some(slug) = active
                && slug.starts_with(&format!("{folder_path}/"))
            {
                ctx.active_slug
                    .set(Some(remap_path(&slug, &folder_path, &new_path)));
            }
            reload_tree(ctx, backend).await;
        }
        Err(e) => ctx.show_error(e),
    }
}

pub async fn apply_drop(mut ctx: AppCtx, backend: SharedBackend, dest: Option<String>) {
    let Some(drag) = ctx.drag.peek().clone() else {
        return;
    };
    ctx.drag.set(None);
    match drag.payload {
        DragPayload::Note { slug } => move_note_to_folder(ctx, backend, slug, dest).await,
        DragPayload::Folder { path } => move_folder_to_parent(ctx, backend, path, dest).await,
    }
}

pub fn clear_editor(mut ctx: AppCtx) {
    ctx.tabs.write().clear_active();
    clear_editor_fields(ctx);
}

fn clear_editor_fields(mut ctx: AppCtx) {
    *ctx.editor_revision.write() += 1;
    ctx.active_slug.set(None);
    ctx.active_title.set(String::new());
    ctx.active_content.set(String::new());
    ctx.persisted_title.set(String::new());
    ctx.saved_content.set(String::new());
    ctx.disk_change.set(None);
    ctx.graph.set(None);
    ctx.is_dirty.set(false);
    ctx.editor_insert.set(None);
}

/// Where an attached file goes.
#[derive(Debug)]
pub enum AttachTarget {
    /// Pasted / dropped into the open note: saved next to it, `![[name]]`
    /// inserted at the caret.
    ActiveNote,
    /// Dropped onto a sidebar folder (`""` = vault root): saved there only.
    Folder(String),
}

#[derive(Debug)]
pub struct ImageAttachment {
    pub target: AttachTarget,
    pub filename: String,
    pub bytes: Vec<u8>,
    pub editor_revision: u64,
    pub project_revision: u64,
}

/// Save an image (vault-style). Empty `filename` → `Pasted image <stamp>.png`.
/// For [`AttachTarget::ActiveNote`] the editor edit triggers autosave.
pub async fn attach_image(mut ctx: AppCtx, backend: SharedBackend, request: ImageAttachment) {
    if *ctx.project_revision.peek() != request.project_revision {
        ctx.show_error("Project changed before the image could be attached. Please try again.");
        return;
    }
    if matches!(request.target, AttachTarget::ActiveNote)
        && *ctx.editor_revision.peek() != request.editor_revision
    {
        ctx.show_error("Note changed before the image could be attached. Please try again.");
        return;
    }
    let revision = *ctx.editor_revision.peek();
    let (folder, note) = match request.target {
        AttachTarget::ActiveNote => {
            let Some(slug) = ctx.active_slug.peek().clone() else {
                ctx.show_error("Open a note to attach an image");
                return;
            };
            (
                slug.rsplit_once('/').map(|(dir, _)| dir.to_string()),
                Some(slug),
            )
        }
        AttachTarget::Folder(f) => ((!f.is_empty()).then_some(f), None),
    };
    match backend
        .save_attachment(folder.as_deref(), &request.filename, &request.bytes)
        .await
    {
        Ok(rel) => {
            let name = rel.rsplit('/').next().unwrap_or(&rel);
            if let Some(slug) = note
                && ctx.active_slug.peek().as_deref() == Some(slug.as_str())
                && *ctx.editor_revision.peek() == revision
            {
                ctx.editor_insert.set(Some(format!("![[{name}]]")));
            }
            if let Some(f) = folder {
                expand_folder_path(&mut ctx.expanded.write(), &f);
            }
            reload_tree(ctx, backend).await;
        }
        Err(e) => ctx.show_error(format!("Could not save image: {e}")),
    }
}

pub(crate) fn record_edit(mut ctx: AppCtx) -> u64 {
    ctx.is_dirty.set(true);
    #[cfg(feature = "desktop")]
    crate::recovery::persist(ctx);
    let mut generation = ctx.dirty_gen.write();
    *generation += 1;
    *generation
}

pub fn mark_dirty(ctx: AppCtx, ops: Ops) {
    let seq = record_edit(ctx);
    spawn(async move {
        delay_ms(800).await;
        if *ctx.dirty_gen.peek() == seq && *ctx.is_dirty.peek() {
            ops.send(AppOp::Save);
        }
    });
}

pub fn schedule_search(mut ctx: AppCtx, ops: Ops, query: String) {
    ctx.search_query.set(query);
    ctx.search_results.set(None);
    let seq = {
        let mut g = ctx.search_gen.write();
        *g += 1;
        *g
    };
    spawn(async move {
        delay_ms(200).await;
        if *ctx.search_gen.peek() == seq {
            ops.send(AppOp::Search);
        }
    });
}

#[cfg(all(test, feature = "desktop"))]
mod tests {
    use super::*;
    use crate::backend::DirectStore;
    use cobblestone_core::Store;
    use std::sync::Arc;

    fn state_root() -> Element {
        AppCtx::provide();
        rsx! {}
    }

    #[test]
    fn rename_baseline_matches_storage_without_accepting_new_body_text() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::with_root(dir.path().to_owned()).unwrap();
        for original in [
            "# Original\n\nBody",
            "# Original\r\n\r\nBody",
            "Body only",
            "# Original",
        ] {
            store.write("Original", original).unwrap();
            let expected = renamed_saved_content(original, "Renamed");
            store.rename_note("Original", "Renamed").unwrap();
            assert_eq!(expected, store.read("Renamed").unwrap());
            store
                .write("Renamed", "# Renamed\n\nExternal edit")
                .unwrap();
            assert_ne!(expected, store.read("Renamed").unwrap());
            store.delete("Renamed").unwrap();
        }
    }

    #[test]
    fn folder_operations_leave_same_named_note_open() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::with_root(dir.path().to_owned()).unwrap();
        store.write("Work", "# Work\n\nKeep this note.").unwrap();
        store.write("Work/Plan", "# Plan\n").unwrap();
        store.create_folder("Archive").unwrap();
        let backend: SharedBackend = Arc::new(DirectStore::new(store));
        let mut dom = VirtualDom::new(state_root);
        dom.rebuild_in_place();
        dom.in_scope(ScopeId::APP, || {
            let mut ctx = consume_context::<AppCtx>();
            futures::executor::block_on(async {
                open_note(ctx, backend.clone(), "Work".into()).await;
                move_folder_to_parent(ctx, backend.clone(), "Work".into(), Some("Archive".into()))
                    .await;
                assert_eq!(ctx.active_slug.peek().as_deref(), Some("Work"));
                assert!(ctx.active_content.peek().contains("Keep this note."));

                backend.create_folder("Work").await.unwrap();
                ctx.modal.set(ModalState::Delete {
                    kind: DeleteKind::Folder {
                        path: "Work".into(),
                    },
                    title: "Delete folder".into(),
                    message: "Work".into(),
                });
                confirm_delete(ctx, backend.clone()).await;
                assert_eq!(ctx.active_slug.peek().as_deref(), Some("Work"));
                assert!(backend.get_note("Work").await.is_ok());
            });
        });
    }

    #[test]
    fn queued_images_cannot_follow_the_user_to_another_note_or_project() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::with_root(dir.path().to_owned()).unwrap();
        let backend: SharedBackend = Arc::new(DirectStore::new(store));
        let mut dom = VirtualDom::new(state_root);
        dom.rebuild_in_place();
        dom.in_scope(ScopeId::APP, || {
            let mut ctx = consume_context::<AppCtx>();
            ctx.active_slug.set(Some("Other".into()));
            ctx.editor_revision.set(1);
            futures::executor::block_on(async {
                attach_image(
                    ctx,
                    backend.clone(),
                    ImageAttachment {
                        target: AttachTarget::ActiveNote,
                        filename: "stale.png".into(),
                        bytes: vec![1, 2, 3],
                        editor_revision: 0,
                        project_revision: 0,
                    },
                )
                .await;
                assert!(
                    ctx.error
                        .peek()
                        .as_deref()
                        .unwrap()
                        .starts_with("Note changed")
                );
                assert!(ctx.editor_insert.peek().is_none());

                ctx.project_revision.set(1);
                attach_image(
                    ctx,
                    backend.clone(),
                    ImageAttachment {
                        target: AttachTarget::Folder(String::new()),
                        filename: "stale.png".into(),
                        bytes: vec![1, 2, 3],
                        editor_revision: 1,
                        project_revision: 0,
                    },
                )
                .await;
                assert!(
                    ctx.error
                        .peek()
                        .as_deref()
                        .unwrap()
                        .starts_with("Project changed")
                );
                assert!(!dir.path().join("attachments").exists());
                assert!(!dir.path().join("stale.png").exists());
            });
        });
    }

    #[test]
    fn unsaved_draft_survives_restart_and_clears_only_after_save() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::with_root(dir.path().to_owned()).unwrap();
        store.write("Note", "# Note\n\nOriginal").unwrap();
        let backend: SharedBackend = Arc::new(DirectStore::new(store));
        let mut dom = VirtualDom::new(state_root);
        dom.rebuild_in_place();
        dom.in_scope(ScopeId::APP, || {
            let mut ctx = consume_context::<AppCtx>();
            futures::executor::block_on(async {
                load_project(ctx, backend.clone()).await;
                open_note(ctx, backend.clone(), "Note".into()).await;
                ctx.active_content.set("The last unsaved sentence".into());
                ctx.active_title.set(String::new());
                ctx.is_dirty.set(true);
                crate::recovery::persist(ctx);
                assert!(!flush_save(ctx, backend.clone()).await);
            });
        });
        drop(dom);
        let mut restored = VirtualDom::new(state_root);
        restored.rebuild_in_place();
        restored.in_scope(ScopeId::APP, || {
            let mut ctx = consume_context::<AppCtx>();
            futures::executor::block_on(async {
                load_project(ctx, backend.clone()).await;
                assert_eq!(ctx.active_slug.peek().as_deref(), Some("Note"));
                assert_eq!(&*ctx.active_content.peek(), "The last unsaved sentence");
                assert!(*ctx.is_dirty.peek());
                assert_eq!(
                    backend.get_note("Note").await.unwrap().content,
                    "# Note\n\nOriginal"
                );
                ctx.active_title.set("Note".into());
                assert!(flush_save(ctx, backend.clone()).await);
                assert!(
                    std::fs::read_dir(dir.path().join(".cobblestone/recovery"))
                        .unwrap()
                        .all(
                            |entry| entry.unwrap().path().extension().and_then(|s| s.to_str())
                                != Some("json")
                        )
                );
                assert!(
                    backend
                        .get_note("Note")
                        .await
                        .unwrap()
                        .content
                        .contains("last unsaved")
                );
            });
        });
    }

    #[test]
    fn draft_recovery_preserves_external_edits_and_existing_recovery_copies() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::with_root(dir.path().to_owned()).unwrap();
        store.write("Note", "# Note\n\nOriginal").unwrap();
        store
            .write("Note (recovered)", "# Keep\n\nExisting recovery")
            .unwrap();
        let backend: SharedBackend = Arc::new(DirectStore::new(store));
        let mut dom = VirtualDom::new(state_root);
        dom.rebuild_in_place();
        dom.in_scope(ScopeId::APP, || {
            let mut ctx = consume_context::<AppCtx>();
            futures::executor::block_on(async {
                load_project(ctx, backend.clone()).await;
                open_note(ctx, backend.clone(), "Note".into()).await;
                ctx.active_content.set("Unsaved draft".into());
                ctx.is_dirty.set(true);
                crate::recovery::persist(ctx);
                backend
                    .save_note("Note", "# Note\n\nExternal edit")
                    .await
                    .unwrap();
                clear_editor(ctx);
                load_project(ctx, backend.clone()).await;
                assert_eq!(
                    ctx.active_slug.peek().as_deref(),
                    Some("Note (recovered 2)")
                );
                assert_eq!(&*ctx.active_content.peek(), "Unsaved draft");
                assert!(flush_save(ctx, backend.clone()).await);
                assert_eq!(
                    backend.get_note("Note").await.unwrap().content,
                    "# Note\n\nExternal edit"
                );
                assert_eq!(
                    backend.get_note("Note (recovered)").await.unwrap().content,
                    "# Keep\n\nExisting recovery"
                );
                assert!(
                    backend
                        .get_note("Note (recovered 2)")
                        .await
                        .unwrap()
                        .content
                        .contains("Unsaved draft")
                );
            });
        });
    }

    #[test]
    fn saving_or_renaming_the_open_note_preserves_external_edits() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::with_root(dir.path().to_owned()).unwrap();
        store.write("Note", "# Note\n\nOriginal").unwrap();
        let backend: SharedBackend = Arc::new(DirectStore::new(store));
        let mut dom = VirtualDom::new(state_root);
        dom.rebuild_in_place();
        dom.in_scope(ScopeId::APP, || {
            let mut ctx = consume_context::<AppCtx>();
            futures::executor::block_on(async {
                load_project(ctx, backend.clone()).await;
                open_note(ctx, backend.clone(), "Note".into()).await;
                backend
                    .save_note("Note", "# Note\n\nExternal edit")
                    .await
                    .unwrap();
                ctx.active_content.set("Local draft".into());
                ctx.is_dirty.set(true);
                crate::recovery::persist(ctx);
                assert!(!flush_save(ctx, backend.clone()).await);
                assert!(*ctx.is_dirty.peek());
                assert_eq!(&*ctx.active_content.peek(), "Local draft");
                assert_eq!(
                    backend.get_note("Note").await.unwrap().content,
                    "# Note\n\nExternal edit"
                );

                ctx.is_dirty.set(false);
                ctx.modal.set(ModalState::Rename {
                    kind: RenameKind::Note {
                        slug: "Note".into(),
                    },
                    value: "Note".into(),
                });
                confirm_rename(ctx, backend.clone(), "Renamed".into()).await;
                assert!(backend.get_note("Renamed").await.is_err());
                assert_eq!(
                    backend.get_note("Note").await.unwrap().content,
                    "# Note\n\nExternal edit"
                );
            });
        });
    }

    #[test]
    fn vault_refresh_tracks_files_and_search_without_an_open_note() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::with_root(dir.path().to_owned()).unwrap();
        let (backend, host) = DirectStore::shared_with_plugins(store).unwrap();
        let mut dom = VirtualDom::new(state_root);
        dom.rebuild_in_place();
        dom.in_scope(ScopeId::APP, || {
            let mut ctx = consume_context::<AppCtx>();
            futures::executor::block_on(async {
                ctx.sidebar_search.set(true);
                ctx.search_query.set("cobalt".into());
                let folder = dir.path().join("Projects");
                std::fs::create_dir(&folder).unwrap();
                std::fs::write(folder.join("Plan.md"), "# Plan\n\ncobalt").unwrap();
                std::fs::write(folder.join("map.png"), b"map").unwrap();
                refresh_vault(ctx, backend.clone(), Some(host.clone())).await;
                assert!(ctx.active_slug.peek().is_none());
                assert!(contains_attachment(&ctx.tree.peek(), "Projects/map.png"));
                assert!(matches!(
                    ctx.search_results.peek().as_deref(),
                    Some([SearchHit::Note(note)]) if note.slug == "Projects/Plan"
                ));

                let map = TabFile::Attachment("Projects/map.png".into());
                navigate_tabs(ctx, backend.clone(), |tabs| tabs.open(map.clone(), false)).await;
                std::fs::rename(folder.join("Plan.md"), dir.path().join("Moved.md")).unwrap();
                std::fs::remove_file(folder.join("map.png")).unwrap();
                refresh_vault(ctx, backend.clone(), Some(host.clone())).await;
                assert!(ctx.tabs.peek().active_file().is_none());
                assert_eq!(ctx.notes.peek()[0].slug, "Moved");
                assert!(matches!(
                    ctx.search_results.peek().as_deref(),
                    Some([SearchHit::Note(note)]) if note.slug == "Moved"
                ));

                std::fs::remove_file(dir.path().join("Moved.md")).unwrap();
                refresh_vault(ctx, backend, Some(host)).await;
                assert!(ctx.notes.peek().is_empty());
                assert!(matches!(ctx.search_results.peek().as_deref(), Some([])));
            });
        });
    }

    #[test]
    fn vault_refresh_updates_backlinks_and_preserves_a_missing_dirty_note() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::with_root(dir.path().to_owned()).unwrap();
        store.write("Note", "# Note\n\nOriginal").unwrap();
        let backend: SharedBackend = Arc::new(DirectStore::new(store));
        let mut dom = VirtualDom::new(state_root);
        dom.rebuild_in_place();
        dom.in_scope(ScopeId::APP, || {
            let mut ctx = consume_context::<AppCtx>();
            futures::executor::block_on(async {
                open_note(ctx, backend.clone(), "Note".into()).await;
                let revision = *ctx.editor_revision.peek();
                std::fs::write(dir.path().join("Other.md"), "[[Note]]").unwrap();
                refresh_vault(ctx, backend.clone(), None).await;
                assert_eq!(*ctx.editor_revision.peek(), revision);
                assert_eq!(ctx.graph.peek().as_ref().unwrap().backlinks[0].slug, "Other");

                ctx.active_content.set("Keep me".into());
                ctx.is_dirty.set(true);
                std::fs::remove_file(dir.path().join("Note.md")).unwrap();
                refresh_vault(ctx, backend.clone(), None).await;
                assert_eq!(*ctx.disk_change.peek(), Some(DiskChange::Missing));
                assert!(matches!(ctx.tabs.peek().active_file(), Some(TabFile::Note(slug)) if slug == "Note"));
                assert_eq!(&*ctx.active_content.peek(), "Keep me");
                assert!(*ctx.is_dirty.peek());
                assert_eq!(ctx.notes.peek().len(), 1);
                assert_eq!(ctx.notes.peek()[0].slug, "Other");
                assert!(!dir.path().join("Note.md").exists());

                std::fs::write(dir.path().join("Note.md"), "# Note\n\nOriginal").unwrap();
                refresh_vault(ctx, backend.clone(), None).await;
                assert!(ctx.disk_change.peek().is_none());
                assert_eq!(&*ctx.active_content.peek(), "Keep me");
                assert!(flush_save(ctx, backend.clone()).await);
                std::fs::remove_file(dir.path().join("Note.md")).unwrap();
                refresh_vault(ctx, backend, None).await;
                assert!(ctx.active_slug.peek().is_none());
                assert!(ctx.tabs.peek().active_file().is_none());
                assert!(ctx.graph.peek().is_none());
            });
        });
    }

    #[test]
    fn external_reload_and_conflict_copy_preserve_both_versions() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::with_root(dir.path().to_owned()).unwrap();
        store.write("Note", "# Note\n\nOriginal").unwrap();
        store
            .write("Note (recovered)", "Previous recovery")
            .unwrap();
        let backend: SharedBackend = Arc::new(DirectStore::new(store));
        let mut dom = VirtualDom::new(state_root);
        dom.rebuild_in_place();
        dom.in_scope(ScopeId::APP, || {
            let mut ctx = consume_context::<AppCtx>();
            futures::executor::block_on(async {
                open_note(ctx, backend.clone(), "Note".into()).await;
                backend
                    .save_note("Note", "# Note\n\nFrom disk")
                    .await
                    .unwrap();
                check_external_note(ctx, backend.clone()).await;
                assert_eq!(&*ctx.active_content.peek(), "From disk");
                ctx.active_content.set("Local edits".into());
                ctx.is_dirty.set(true);
                backend
                    .save_note("Note", "# Note\n\nNew disk text")
                    .await
                    .unwrap();
                assert!(!flush_save(ctx, backend.clone()).await);
                assert!(matches!(
                    &*ctx.disk_change.peek(),
                    Some(DiskChange::Modified(_))
                ));
                resolve_disk_change(ctx, backend.clone(), true).await;
                assert_eq!(
                    ctx.active_slug.peek().as_deref(),
                    Some("Note (recovered 2)")
                );
                assert!(!*ctx.is_dirty.peek());
                assert_eq!(
                    backend.get_note("Note").await.unwrap().content,
                    "# Note\n\nNew disk text"
                );
                assert_eq!(
                    backend.get_note("Note (recovered)").await.unwrap().content,
                    "Previous recovery"
                );
                assert_eq!(
                    backend
                        .get_note("Note (recovered 2)")
                        .await
                        .unwrap()
                        .content,
                    "# Note (recovered 2)\n\nLocal edits"
                );
            });
        });
    }

    #[test]
    fn missing_dirty_note_is_not_recreated_by_autosave() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::with_root(dir.path().to_owned()).unwrap();
        store.write("Note", "# Note\n\nOriginal").unwrap();
        let backend: SharedBackend = Arc::new(DirectStore::new(store));
        let mut dom = VirtualDom::new(state_root);
        dom.rebuild_in_place();
        dom.in_scope(ScopeId::APP, || {
            let mut ctx = consume_context::<AppCtx>();
            futures::executor::block_on(async {
                open_note(ctx, backend.clone(), "Note".into()).await;
                ctx.active_content.set("Local edits".into());
                ctx.is_dirty.set(true);
                std::fs::rename(dir.path().join("Note.md"), dir.path().join("External.md"))
                    .unwrap();
                assert!(!flush_save(ctx, backend.clone()).await);
                assert_eq!(*ctx.disk_change.peek(), Some(DiskChange::Missing));
                assert_eq!(&*ctx.active_content.peek(), "Local edits");
                assert!(!dir.path().join("Note.md").exists());
                resolve_disk_change(ctx, backend.clone(), false).await;
                assert!(ctx.active_slug.peek().is_none());
                assert!(dir.path().join("External.md").exists());
            });
        });
    }

    #[test]
    fn cancelling_an_inline_rename_keeps_body_edits_and_retry_updates_self_links() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::with_root(dir.path().to_owned()).unwrap();
        store.write("Plan", "# Plan\n\n[[Plan]]").unwrap();
        store.write("Index", "# Index\n\n[[Plan|start]]").unwrap();
        let backend: SharedBackend = Arc::new(DirectStore::new(store));
        let mut dom = VirtualDom::new(state_root);
        dom.rebuild_in_place();
        dom.in_scope(ScopeId::APP, || {
            let mut ctx = consume_context::<AppCtx>();
            futures::executor::block_on(async {
                load_project(ctx, backend.clone()).await;
                open_note(ctx, backend.clone(), "Plan".into()).await;
                ctx.active_content.set("Edited [[Plan]]".into());
                ctx.active_title.set("Draft".into());
                record_edit(ctx);
                let save = flush_save(ctx, backend.clone());
                futures::pin_mut!(save);
                assert!(futures::poll!(&mut save).is_pending());
                assert!(matches!(&*ctx.modal.peek(), ModalState::LinkReview(_)));
                ctx.dismiss_overlays();
                assert!(!save.await);
                assert_eq!(&*ctx.active_title.peek(), "Plan");
                assert_eq!(&*ctx.active_content.peek(), "Edited [[Plan]]");
                assert_eq!(
                    backend.get_note("Plan").await.unwrap().content,
                    "# Plan\n\nEdited [[Plan]]"
                );
                assert!(!*ctx.is_dirty.peek());

                ctx.active_title.set("Draft".into());
                record_edit(ctx);
                let retry = flush_save(ctx, backend.clone());
                futures::pin_mut!(retry);
                assert!(futures::poll!(&mut retry).is_pending());
                ctx.finish_link_review(Some(true));
                assert!(retry.await);
                assert_eq!(ctx.active_slug.peek().as_deref(), Some("Draft"));
                assert_eq!(&*ctx.active_content.peek(), "Edited [[Draft]]");
                assert_eq!(
                    ctx.tabs.peek().active_file(),
                    Some(&TabFile::Note("Draft".into()))
                );
                assert_eq!(
                    backend.get_note("Index").await.unwrap().content,
                    "# Index\n\n[[Draft|start]]"
                );
                assert_eq!(
                    &*ctx.saved_content.peek(),
                    &backend.get_note("Draft").await.unwrap().content
                );
                assert!(!*ctx.is_dirty.peek());
            });
        });
    }

    #[test]
    fn moving_a_linked_note_refreshes_the_open_backlink_only_when_requested() {
        for update_links in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let store = Store::with_root(dir.path().to_owned()).unwrap();
            store.write("Work/Plan", "# Plan").unwrap();
            store.write("Index", "# Index\n\n[[Work/Plan]]").unwrap();
            let backend: SharedBackend = Arc::new(DirectStore::new(store));
            let mut dom = VirtualDom::new(state_root);
            dom.rebuild_in_place();
            dom.in_scope(ScopeId::APP, || {
                let mut ctx = consume_context::<AppCtx>();
                futures::executor::block_on(async {
                    load_project(ctx, backend.clone()).await;
                    open_note(ctx, backend.clone(), "Index".into()).await;
                    let moving =
                        move_note_to_folder(ctx, backend.clone(), "Work/Plan".into(), None);
                    futures::pin_mut!(moving);
                    assert!(futures::poll!(&mut moving).is_pending());
                    ctx.finish_link_review(Some(update_links));
                    moving.await;
                    let expected = if update_links {
                        "[[Plan]]"
                    } else {
                        "[[Work/Plan]]"
                    };
                    assert_eq!(&*ctx.active_content.peek(), expected);
                    assert_eq!(
                        &*ctx.saved_content.peek(),
                        &backend.get_note("Index").await.unwrap().content
                    );
                    assert!(ctx.disk_change.peek().is_none());
                    assert!(!*ctx.is_dirty.peek());
                    assert_eq!(backend.get_note("Plan").await.unwrap().content, "# Plan");
                });
            });
        }
    }

    #[test]
    fn sidebar_rename_keeps_recovery_baseline_in_sync() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::with_root(dir.path().to_owned()).unwrap();
        store.write("Note", "# Note\n\nOriginal").unwrap();
        let backend: SharedBackend = Arc::new(DirectStore::new(store));
        let mut dom = VirtualDom::new(state_root);
        dom.rebuild_in_place();
        dom.in_scope(ScopeId::APP, || {
            let mut ctx = consume_context::<AppCtx>();
            futures::executor::block_on(async {
                load_project(ctx, backend.clone()).await;
                open_note(ctx, backend.clone(), "Note".into()).await;
                ctx.modal.set(ModalState::Rename {
                    kind: RenameKind::Note {
                        slug: "Note".into(),
                    },
                    value: "Note".into(),
                });
                confirm_rename(ctx, backend.clone(), "Renamed".into()).await;
                assert_eq!(
                    &*ctx.saved_content.peek(),
                    &backend.get_note("Renamed").await.unwrap().content
                );
                ctx.active_content.set("Unsaved after rename".into());
                ctx.is_dirty.set(true);
                crate::recovery::persist(ctx);
                clear_editor(ctx);
                load_project(ctx, backend.clone()).await;
                assert_eq!(ctx.active_slug.peek().as_deref(), Some("Renamed"));
                assert!(flush_save(ctx, backend.clone()).await);
                assert!(
                    backend
                        .get_note("Renamed")
                        .await
                        .unwrap()
                        .content
                        .contains("Unsaved after rename")
                );
            });
        });
    }
    #[test]
    fn new_note_dialog_leaves_the_vault_untouched_until_confirmed() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::with_root(dir.path().to_owned()).unwrap();
        store.write("Untitled", "# Untitled").unwrap();
        store
            .write("Work/Ideas/Untitled 1", "# Untitled 1")
            .unwrap();
        let backend: SharedBackend = Arc::new(DirectStore::new(store));
        let mut dom = VirtualDom::new(state_root);
        dom.rebuild_in_place();
        dom.in_scope(ScopeId::APP, || {
            let mut ctx = consume_context::<AppCtx>();
            futures::executor::block_on(async {
                load_project(ctx, backend.clone()).await;
                let folder = Some("Work/Ideas".to_owned());
                handle_context_action(
                    ctx,
                    ContextAction::NewNote {
                        folder: folder.clone(),
                    },
                );
                assert_eq!(
                    *ctx.modal.peek(),
                    ModalState::NewNote {
                        folder: folder.clone(),
                        title: String::new()
                    }
                );
                ctx.dismiss_overlays();
                assert!(!dir.path().join("Work/Ideas/Untitled.md").exists());
                assert_eq!(ctx.notes.peek().len(), 2);
                assert_eq!(
                    untitled_names(&ctx.notes.peek(), "").next().unwrap(),
                    "Untitled 1"
                );
                assert_eq!(
                    untitled_names(&ctx.notes.peek(), "Work/Ideas")
                        .next()
                        .unwrap(),
                    "Untitled"
                );
                create_note(ctx, backend.clone(), "План".into(), folder.clone()).await;
                assert_eq!(ctx.active_slug.peek().as_deref(), Some("Work/Ideas/План"));
                assert!(ctx.expanded.peek().contains("Work"));
                assert!(ctx.expanded.peek().contains("Work/Ideas"));
                assert_eq!(&*ctx.active_content.peek(), "");
                ctx.active_title.set("Черновик".into());
                assert_eq!(ctx.draft_title_or("План".into()), "Черновик");
                ctx.active_title.set("План".into());
                create_note(ctx, backend.clone(), "План".into(), folder.clone()).await;
                assert_eq!(
                    *ctx.modal.peek(),
                    ModalState::NewNote {
                        folder,
                        title: "План".into()
                    }
                );
                assert_eq!(
                    backend.get_note("Work/Ideas/План").await.unwrap().content,
                    "# План\n\n"
                );
            });
        });
    }

    #[test]
    fn tabs_save_and_remap_edited_notes_on_switch_and_close() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::with_root(dir.path().to_owned()).unwrap();
        let backend: SharedBackend = Arc::new(DirectStore::new(store));
        let mut dom = VirtualDom::new(state_root);
        dom.rebuild_in_place();
        dom.in_scope(ScopeId::APP, || {
            let mut ctx = consume_context::<AppCtx>();
            futures::executor::block_on(async {
                create_note(ctx, backend.clone(), String::new(), None).await;
                let first = ctx.tabs.peek().active_id();
                ctx.active_content.set("First draft".into());
                ctx.is_dirty.set(true);
                create_note(ctx, backend.clone(), String::new(), None).await;
                let second = ctx.tabs.peek().active_id();
                assert_ne!(first, second);
                assert_eq!(ctx.active_slug.peek().as_deref(), Some("Untitled 1"));
                assert_eq!(
                    backend.get_note("Untitled").await.unwrap().content,
                    "# Untitled\n\nFirst draft"
                );

                navigate_tabs(ctx, backend.clone(), |tabs| tabs.activate(first)).await;
                ctx.active_title.set("Research".into());
                ctx.active_content.set("Edited before switching".into());
                ctx.is_dirty.set(true);
                navigate_tabs(ctx, backend.clone(), |tabs| tabs.activate(second)).await;
                assert_eq!(ctx.tabs.peek().active_id(), second);
                assert_eq!(
                    ctx.tabs.peek().file(first),
                    Some(&TabFile::Note("Research".into()))
                );
                assert_eq!(
                    backend.get_note("Research").await.unwrap().content,
                    "# Research\n\nEdited before switching"
                );
                assert!(backend.get_note("Untitled").await.is_err());

                ctx.active_title.set("Reviewed".into());
                ctx.active_content.set("Edited before closing".into());
                ctx.is_dirty.set(true);
                navigate_tabs(ctx, backend.clone(), |tabs| tabs.close(second)).await;
                assert_eq!(ctx.tabs.peek().active_id(), first);
                assert_eq!(ctx.active_slug.peek().as_deref(), Some("Research"));
                assert_eq!(&*ctx.active_content.peek(), "Edited before switching");
                assert_eq!(
                    backend.get_note("Reviewed").await.unwrap().content,
                    "# Reviewed\n\nEdited before closing"
                );
                assert!(!ctx.tabs.peek().contains(second));
            });
        });
    }

    #[test]
    fn tabs_preserve_invalid_drafts_and_allow_closing_a_background_tab_during_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::with_root(dir.path().to_owned()).unwrap();
        store.write("First", "# First").unwrap();
        store.write("Second", "# Second").unwrap();
        let backend: SharedBackend = Arc::new(DirectStore::new(store));
        let mut dom = VirtualDom::new(state_root);
        dom.rebuild_in_place();
        dom.in_scope(ScopeId::APP, || {
            let mut ctx = consume_context::<AppCtx>();
            futures::executor::block_on(async {
                let path = backend
                    .save_attachment(None, "map.png", b"map")
                    .await
                    .unwrap();
                let file = TabFile::Attachment(path);
                open_note(ctx, backend.clone(), "First".into()).await;
                let first = ctx.tabs.peek().active_id();
                open_note(ctx, backend.clone(), "Second".into()).await;
                let second = ctx.tabs.peek().active_id();
                ctx.active_title.set(String::new());
                ctx.active_content.set("Keep this draft".into());
                ctx.is_dirty.set(true);
                let revision = *ctx.editor_revision.peek();
                open_note(ctx, backend.clone(), "Second".into()).await;
                assert_eq!(*ctx.editor_revision.peek(), revision);
                assert!(ctx.error.peek().is_none());
                navigate_tabs(ctx, backend.clone(), |tabs| tabs.open(file.clone(), true)).await;
                assert_eq!(ctx.tabs.peek().active_id(), second);
                assert_eq!(ctx.tabs.peek().tabs().len(), 2);
                assert_eq!(&*ctx.active_content.peek(), "Keep this draft");
                assert!(*ctx.is_dirty.peek());

                ctx.active_title.set("Second".into());
                backend
                    .save_note("Second", "# Second\n\nExternal edit")
                    .await
                    .unwrap();
                check_external_note(ctx, backend.clone()).await;
                navigate_tabs(ctx, backend.clone(), |tabs| tabs.close(first)).await;
                assert!(!ctx.tabs.peek().contains(first));
                assert_eq!(ctx.tabs.peek().active_id(), second);
                assert!(ctx.disk_change.peek().is_some());
                assert_eq!(&*ctx.active_content.peek(), "Keep this draft");
                navigate_tabs(ctx, backend.clone(), |tabs| tabs.close(second)).await;
                assert_eq!(ctx.tabs.peek().active_id(), second);
                resolve_disk_change(ctx, backend.clone(), false).await;

                navigate_tabs(ctx, backend.clone(), |tabs| tabs.open(file.clone(), true)).await;
                let attachment = ctx.tabs.peek().active_id();
                assert_eq!(ctx.tabs.peek().active_file(), Some(&file));
                assert!(ctx.active_slug.peek().is_none());
                navigate_tabs(ctx, backend.clone(), |tabs| tabs.close(attachment)).await;
                assert_eq!(ctx.tabs.peek().active_id(), second);
                assert_eq!(&*ctx.active_content.peek(), "External edit");
            });
        });
    }
}

pub fn toggle_folder(mut ctx: AppCtx, path: String) {
    let mut expanded = ctx.expanded.write();
    if !expanded.remove(&path) {
        expanded.insert(path);
    }
}

/// Expand every folder, or collapse all if any folder is already open.
pub fn toggle_expand_all(mut ctx: AppCtx) {
    let folders = collect_folder_paths(&ctx.tree.peek());
    if folders.is_empty() {
        return;
    }
    let any_open = {
        let expanded = ctx.expanded.peek();
        folders.iter().any(|p| expanded.contains(p))
    };
    if any_open {
        ctx.expanded.set(HashSet::new());
    } else {
        ctx.expanded.set(folders.into_iter().collect());
    }
}

pub fn open_context_menu(mut ctx: AppCtx, x: f64, y: f64, items: Vec<ContextMenuItem>) {
    ctx.context_menu.set(Some(ContextMenuState { x, y, items }));
}

pub fn close_context_menu(mut ctx: AppCtx) {
    ctx.context_menu.set(None);
}

pub fn handle_context_action(mut ctx: AppCtx, action: ContextAction) {
    close_context_menu(ctx);
    match action {
        ContextAction::NewNote { folder } => {
            ctx.modal.set(ModalState::NewNote {
                folder,
                title: if *ctx.sidebar_search.peek() {
                    ctx.search_query.peek().trim().to_string()
                } else {
                    String::new()
                },
            });
        }
        ContextAction::NewFolder { parent } => {
            if let Some(p) = &parent {
                ctx.expanded.write().insert(p.clone());
            }
            ctx.modal.set(ModalState::NewFolder {
                parent,
                name: String::new(),
            });
        }
        ContextAction::RenameNote { slug } => {
            let title = ctx
                .notes
                .peek()
                .iter()
                .find(|n| n.slug == slug)
                .map(|n| n.title.clone())
                .unwrap_or_else(|| slug.rsplit('/').next().unwrap_or(&slug).to_string());
            ctx.modal.set(ModalState::Rename {
                kind: RenameKind::Note { slug },
                value: title,
            });
        }
        ContextAction::RenameFolder { path } => {
            let name = path.rsplit('/').next().unwrap_or(&path).to_string();
            ctx.modal.set(ModalState::Rename {
                kind: RenameKind::Folder { path },
                value: name,
            });
        }
        ContextAction::DeleteNote { slug } => {
            ctx.modal.set(ModalState::Delete {
                kind: DeleteKind::Note { slug },
                title: "Move note to Trash?".into(),
                message: "You can restore it from the command palette or Settings.".into(),
            });
        }
        ContextAction::DeleteFolder { path } => {
            ctx.modal.set(ModalState::Delete {
                kind: DeleteKind::Folder { path },
                title: "Move folder to Trash?".into(),
                message: "The folder and its contents can be restored together.".into(),
            });
        }
        ContextAction::DeleteFile { path } => {
            let name = path.rsplit('/').next().unwrap_or(&path).to_string();
            ctx.modal.set(ModalState::Delete {
                kind: DeleteKind::File { path },
                title: "Move file to Trash?".into(),
                message: format!(
                    "Notes that embed '{name}' will show a missing image until you restore it."
                ),
            });
        }
        ContextAction::InsertInNote { text } => {
            if ctx.active_slug.peek().is_some() {
                ctx.editor_insert.set(Some(text));
            } else {
                ctx.show_error("Open a note first");
            }
        }
        ContextAction::Copy { text } => {
            spawn(async move {
                if let Err(e) = copy_to_clipboard(&text).await {
                    ctx.show_error(e);
                }
            });
        }
    }
}

#[cfg(target_arch = "wasm32")]
async fn copy_to_clipboard(text: &str) -> Result<(), String> {
    let window = web_sys::window().ok_or_else(|| "No window".to_string())?;
    let promise = window.navigator().clipboard().write_text(text);
    wasm_bindgen_futures::JsFuture::from(promise)
        .await
        .map(|_| ())
        .map_err(|e| format!("{e:?}"))
}

#[cfg(not(target_arch = "wasm32"))]
async fn copy_to_clipboard(text: &str) -> Result<(), String> {
    #[cfg(feature = "desktop")]
    {
        let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
        clipboard
            .set_text(text.to_string())
            .map_err(|e| e.to_string())
    }
    #[cfg(not(feature = "desktop"))]
    {
        let _ = text;
        Err("Clipboard unavailable".into())
    }
}

pub fn note_menu_items(slug: &str) -> Vec<ContextMenuItem> {
    vec![
        ContextMenuItem {
            label: "Rename".into(),
            danger: false,
            action: ContextAction::RenameNote {
                slug: slug.to_string(),
            },
        },
        ContextMenuItem {
            label: "Copy path".into(),
            danger: false,
            action: ContextAction::Copy {
                text: slug.to_string(),
            },
        },
        ContextMenuItem {
            label: "Delete".into(),
            danger: true,
            action: ContextAction::DeleteNote {
                slug: slug.to_string(),
            },
        },
    ]
}

pub fn file_menu_items(path: &str) -> Vec<ContextMenuItem> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let embed = format!("![[{name}]]");
    vec![
        ContextMenuItem {
            label: "Insert into note".into(),
            danger: false,
            action: ContextAction::InsertInNote {
                text: embed.clone(),
            },
        },
        ContextMenuItem {
            label: "Copy embed link".into(),
            danger: false,
            action: ContextAction::Copy { text: embed },
        },
        ContextMenuItem {
            label: "Copy path".into(),
            danger: false,
            action: ContextAction::Copy {
                text: path.to_string(),
            },
        },
        ContextMenuItem {
            label: "Delete".into(),
            danger: true,
            action: ContextAction::DeleteFile {
                path: path.to_string(),
            },
        },
    ]
}

pub fn folder_menu_items(path: &str) -> Vec<ContextMenuItem> {
    vec![
        ContextMenuItem {
            label: "New note".into(),
            danger: false,
            action: ContextAction::NewNote {
                folder: Some(path.to_string()),
            },
        },
        ContextMenuItem {
            label: "New folder".into(),
            danger: false,
            action: ContextAction::NewFolder {
                parent: Some(path.to_string()),
            },
        },
        ContextMenuItem {
            label: "Rename".into(),
            danger: false,
            action: ContextAction::RenameFolder {
                path: path.to_string(),
            },
        },
        ContextMenuItem {
            label: "Copy path".into(),
            danger: false,
            action: ContextAction::Copy {
                text: path.to_string(),
            },
        },
        ContextMenuItem {
            label: "Delete".into(),
            danger: true,
            action: ContextAction::DeleteFolder {
                path: path.to_string(),
            },
        },
    ]
}

pub fn root_menu_items() -> Vec<ContextMenuItem> {
    vec![
        ContextMenuItem {
            label: "New note".into(),
            danger: false,
            action: ContextAction::NewNote { folder: None },
        },
        ContextMenuItem {
            label: "New folder".into(),
            danger: false,
            action: ContextAction::NewFolder { parent: None },
        },
    ]
}

pub fn toggle_theme(mut ctx: AppCtx) {
    let next = ctx.theme.peek().toggle();
    next.persist();
    ctx.theme.set(next);
}
