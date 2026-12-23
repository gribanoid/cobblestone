// SPDX-License-Identifier: MIT

use super::*;
use cobblestone_core::{TrashEntry, TrashKind};

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Delete {
    path: String,
    expected_revision: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Restore {
    trash_id: String,
}

fn accessible_note(entry: &TrashEntry) -> bool {
    entry.kind == TrashKind::Note && note_id(&entry.original_path).is_ok()
}

fn summary(entry: TrashEntry) -> Value {
    json!({
        "path": entry.original_path,
        "trash_id": entry.id,
        "deleted_at": entry.deleted_at,
    })
}

#[tool_router(router = trash_tools, vis = "pub(super)")]
impl Notes {
    #[tool(
        description = "Move one Markdown note to the vault Trash. Pass expected_revision from read_note. Returns a trash_id for restore_note. Links in other notes are left intact.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            open_world_hint = false
        )
    )]
    async fn delete_note(&self, Parameters(args): Parameters<Delete>) -> CallToolResult {
        self.with_vault(move |store| {
            let id = existing_id(store, &args.path)?;
            let entry = store
                .trash_note_if(&id, |current| {
                    revision(&id, current) == args.expected_revision
                })
                .context("Cannot move the note to Trash. Check the note and vault permissions")?
                .context(CONFLICT)?;
            Ok(summary(entry))
        })
        .await
    }

    #[tool(
        description = "List deleted Markdown notes newest first, with original paths, trash_id and deleted_at in Unix milliseconds. Defaults to 30 results.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_trash(&self, Parameters(args): Parameters<Page>) -> CallToolResult {
        self.with_vault(move |store| {
            let mut entries = store.list_trash().context("Cannot read the vault Trash")?;
            entries.retain(accessible_note);
            args.render(entries, summary)
        })
        .await
    }

    #[tool(
        description = "Restore one Markdown note using the trash_id from delete_note or list_trash. Fails if the original path is occupied.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    async fn restore_note(&self, Parameters(args): Parameters<Restore>) -> CallToolResult {
        self.with_vault(move |store| {
            let entry = store
                .restore_trash_if(&args.trash_id, accessible_note)
                .context("Cannot restore the note. Check the trash_id and whether the original path is occupied")?;
            Ok(json!({"path": entry.original_path}))
        })
        .await
    }
}
