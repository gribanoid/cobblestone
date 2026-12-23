// SPDX-License-Identifier: MIT

use super::*;
use cobblestone_core::{NoteChange, NoteChangePreview};

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Preview {
    path: String,
    title: Option<String>,
    folder: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Apply {
    path: String,
    title: Option<String>,
    folder: Option<String>,
    expected_revision: String,
    update_links: bool,
}

fn plan(
    store: &Store,
    path: &str,
    title: Option<String>,
    folder: Option<String>,
) -> Result<NoteChangePreview> {
    let change = match (title, folder) {
        (Some(title), None) => {
            ensure!(!title.contains('/'), "A title must be a single name");
            NoteChange::Rename {
                title: visible_id(&title)?,
            }
        }
        (None, Some(folder)) => NoteChange::Move {
            folder: if folder.is_empty() {
                None
            } else {
                Some(visible_id(&folder)?)
            },
        },
        _ => anyhow::bail!("Supply exactly one of title or folder"),
    };
    let id = existing_id(store, path)?;
    let preview = store
        .preview_note_change(&id, &change)
        .context("Cannot preview this change. Check the note and destination")?;
    visible_id(&preview.to)?;
    for update in &preview.updates {
        visible_id(&update.slug).context("A linked note is outside the permitted paths")?;
    }
    Ok(preview)
}

#[tool_router(router = preview_tools, vis = "pub(super)")]
impl Notes {
    #[tool(
        description = "Preview a note rename or move without writing. Supply exactly one of title (new name and heading) or folder (vault-relative, empty for root). Review the link edits and use this preview's revision for apply_note_change.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn preview_note_change(&self, Parameters(args): Parameters<Preview>) -> CallToolResult {
        self.with_vault(move |store| {
            let preview = plan(store, &args.path, args.title, args.folder)?;
            let updates: Vec<_> = preview
                .updates
                .into_iter()
                .map(|update| json!({"path": format!("{}.md", update.slug), "edits": update.edits}))
                .collect();
            Ok(json!({
                "path": format!("{}.md", preview.from),
                "new_path": format!("{}.md", preview.to),
                "revision": preview.revision,
                "updates": updates,
            }))
        })
        .await
    }
}

#[tool_router(router = move_tools, vis = "pub(super)")]
impl Notes {
    #[tool(
        description = "Apply a reviewed rename or move. Repeat path and title or folder from preview_note_change. Use its plan revision as expected_revision. Set update_links explicitly to apply the proposed link edits or leave references unchanged. Returns the new note path and content revision.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            open_world_hint = false
        )
    )]
    async fn apply_note_change(&self, Parameters(args): Parameters<Apply>) -> CallToolResult {
        self.with_vault(move |store| {
            let preview = plan(store, &args.path, args.title, args.folder)?;
            ensure!(
                preview.revision == args.expected_revision,
                "Change plan is stale. Run preview_note_change again and review the new plan"
            );
            let slug = store
                .apply_note_change(&preview, args.update_links)
                .context("Could not apply the change. Inspect the note before retrying")?;
            let id = existing_id(store, &format!("{slug}.md"))
                .context("Change applied but the new path could not be verified")?;
            let content = store
                .read(&id)
                .context("Change applied but the note could not be read")?;
            Ok(json!({"path": format!("{id}.md"), "revision": revision(&id, &content)}))
        })
        .await
    }
}
