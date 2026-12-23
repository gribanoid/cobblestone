// SPDX-License-Identifier: MIT

use super::*;
use cobblestone_core::LinkedNote;
use cobblestone_plugin_omnisearch::search_snippet;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Search {
    query: String,
    #[schemars(range(min = 1, max = 100))]
    limit: Option<usize>,
    offset: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Read {
    path: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Links {
    path: String,
    #[schemars(range(min = 1, max = 100))]
    limit: Option<usize>,
    offset: Option<usize>,
}

fn summary(id: &str, title: &str) -> Value {
    json!({"path": format!("{id}.md"), "title": title})
}

fn links_page(mut links: Vec<LinkedNote>, page: &Page) -> Result<Value> {
    links.sort_unstable_by(|a, b| a.slug.cmp(&b.slug));
    page.render(links, |note| summary(&note.slug, &note.title))
}

#[tool_router(router = read_tools, vis = "pub(super)")]
impl Notes {
    #[tool(
        description = "List Markdown notes in path order. Defaults to 30 results. Use offset to page through the vault.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_notes(&self, Parameters(args): Parameters<Page>) -> CallToolResult {
        self.with_vault(move |store| {
            let mut notes = store.list_notes().context("Unable to list notes")?;
            notes.sort_unstable_by(|a, b| a.name.cmp(&b.name));
            args.render(notes, |note| summary(&note.name, &note.title))
        })
        .await
    }

    #[tool(
        description = "Find a case-insensitive substring in note paths, titles and Markdown. Returns matching excerpts.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn search_notes(&self, Parameters(args): Parameters<Search>) -> CallToolResult {
        self.with_vault(move |store| {
            let query = args.query.trim();
            ensure!(!query.is_empty(), "Search query cannot be empty");
            let mut notes = store.search(query).context("Unable to search notes")?;
            notes.sort_unstable_by(|a, b| a.0.name.cmp(&b.0.name));
            let terms = [query.to_lowercase()];
            let page = Page {
                limit: args.limit,
                offset: args.offset,
            };
            page.render(notes, |(note, lines)| {
                let mut item = summary(&note.name, &note.title);
                if let Some(line) = lines.first() {
                    item["snippet"] = search_snippet(line, &terms).into();
                }
                item
            })
        })
        .await
    }

    #[tool(
        description = "Read a note by vault-relative path, including its full Markdown and current revision for editing or deletion.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn read_note(&self, Parameters(args): Parameters<Read>) -> CallToolResult {
        self.with_vault(move |store| {
            let id = note_id(&args.path)?;
            let content = store.read(&id).context("Note not found or inaccessible")?;
            Ok(json!({
                "path": format!("{id}.md"),
                "revision": revision(&id, &content),
                "content": content,
            }))
        })
        .await
    }

    #[tool(
        description = "Inspect resolved outgoing links and backlinks before editing or deleting a note. Each list uses the same offset and limit, sorted by path.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_note_links(&self, Parameters(args): Parameters<Links>) -> CallToolResult {
        self.with_vault(move |store| {
            let id = note_id(&args.path)?;
            let graph = store
                .note_graph(&id)
                .context("Cannot read links for this note")?;
            let page = Page {
                limit: args.limit,
                offset: args.offset,
            };
            Ok(json!({
                "path": format!("{id}.md"),
                "backlinks": links_page(graph.backlinks, &page)?,
                "outgoing": links_page(graph.outgoing, &page)?,
            }))
        })
        .await
    }
}
