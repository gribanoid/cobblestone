// SPDX-License-Identifier: MIT

use super::*;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Create {
    path: String,
    content: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Update {
    path: String,
    content: String,
    expected_revision: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Patch {
    path: String,
    old_text: String,
    new_text: String,
    expected_revision: String,
}

fn saved(id: &str, content: &str) -> Value {
    json!({"path": format!("{id}.md"), "revision": revision(id, content)})
}

fn replace(store: &Store, id: &str, expected: &str, content: &str) -> Result<Value> {
    let written = store
        .replace_if(id, content, |current| revision(id, current) == expected)
        .context("Cannot update the note. Check that it exists and is writable")?;
    ensure!(written, CONFLICT);
    Ok(saved(id, content))
}

fn edit(
    store: &Store,
    path: &str,
    expected: &str,
    change: impl FnOnce(&mut String) -> Result<()>,
) -> Result<Value> {
    let id = existing_id(store, path)?;
    let mut content = store.read(&id).context("Note not found or inaccessible")?;
    ensure!(revision(&id, &content) == expected, CONFLICT);
    change(&mut content)?;
    replace(store, &id, expected, &content)
}

#[tool_router(router = write_tools, vis = "pub(super)")]
impl Notes {
    #[tool(
        description = "Create a new Markdown note at a vault-relative path. Creates parent folders and never replaces an existing note.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    async fn create_note(&self, Parameters(args): Parameters<Create>) -> CallToolResult {
        self.with_vault(move |store| {
            let id = note_id(&args.path)?;
            store.create(&id, &args.content).context(
                "Cannot create note. Check the path and whether the note already exists",
            )?;
            let id = existing_id(store, &args.path)
                .context("Note created but its path could not be verified. Read before retrying")?;
            Ok(saved(&id, &args.content))
        })
        .await
    }

    #[tool(
        description = "Replace the full Markdown of an existing note. Pass expected_revision from read_note. On conflict, read again and reconcile the changes.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            open_world_hint = false
        )
    )]
    async fn update_note(&self, Parameters(args): Parameters<Update>) -> CallToolResult {
        self.with_vault(move |store| {
            let id = existing_id(store, &args.path)?;
            replace(store, &id, &args.expected_revision, &args.content)
        })
        .await
    }

    #[tool(
        description = "Replace one exact, case-sensitive occurrence of old_text. Include enough context to match just once. Use expected_revision from read_note.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            open_world_hint = false
        )
    )]
    async fn patch_note(&self, Parameters(args): Parameters<Patch>) -> CallToolResult {
        self.with_vault(move |store| {
            ensure!(!args.old_text.is_empty(), "old_text cannot be empty");
            edit(store, &args.path, &args.expected_revision, |text| {
                let start = text
                    .find(&args.old_text)
                    .context("old_text was not found")?;
                ensure!(
                    text.rfind(&args.old_text) == Some(start),
                    "old_text matches more than once. Include more context"
                );
                text.replace_range(start..start + args.old_text.len(), &args.new_text);
                Ok(())
            })
        })
        .await
    }

    #[tool(
        description = "Append content exactly as supplied to an existing note, including any needed newlines. Use expected_revision from read_note.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    async fn append_note(&self, Parameters(args): Parameters<Update>) -> CallToolResult {
        self.with_vault(move |store| {
            ensure!(
                !args.content.is_empty(),
                "Content to append cannot be empty"
            );
            edit(store, &args.path, &args.expected_revision, |text| {
                text.push_str(&args.content);
                Ok(())
            })
        })
        .await
    }
}
