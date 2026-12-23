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
    #[schemars(range(min = 1))]
    start_line: Option<usize>,
    #[schemars(range(min = 1, max = 500))]
    limit: Option<usize>,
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

fn read_markdown(store: &Store, args: Read) -> Result<Value> {
    let id = existing_id(store, &args.path)?;
    let start = args.start_line.unwrap_or(1);
    let limit = args.limit.unwrap_or(100);
    ensure!(start > 0, "Line numbers start at 1");
    ensure!(
        (1..=500).contains(&limit),
        "Line limit must be between 1 and 500"
    );
    let content = store.read(&id).context("Note not found or inaccessible")?;
    let mut result = json!({"path": format!("{id}.md"), "revision": revision(&id, &content)});
    if args.start_line.is_none() && args.limit.is_none() {
        result["content"] = content.into();
        return Ok(result);
    }

    let total = content.lines().count();
    ensure!(
        start <= total.max(1),
        "start_line is past the end of the note"
    );
    let excerpt: String = content
        .split_inclusive('\n')
        .skip(start - 1)
        .take(limit)
        .collect();
    result["content"] = excerpt.into();
    result["start_line"] = start.into();
    result["total_lines"] = total.into();
    result["next_line"] = json!((start + limit <= total).then_some(start + limit));
    Ok(result)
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
        description = "Read Markdown and the whole-note revision. Omit start_line and limit for the full note. For excerpts, lines start at 1, limit defaults to 100 (max 500), and next_line is null at the end. Use patch_note for local edits.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn read_note(&self, Parameters(args): Parameters<Read>) -> CallToolResult {
        self.with_vault(move |store| read_markdown(store, args))
            .await
    }

    #[tool(
        description = "Inspect resolved outgoing links and backlinks before editing or deleting a note. Each list uses the same offset and limit, sorted by path.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_note_links(&self, Parameters(args): Parameters<Links>) -> CallToolResult {
        self.with_vault(move |store| {
            let id = existing_id(store, &args.path)?;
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
