// SPDX-License-Identifier: MIT

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    routing::{delete, get, post, put},
};
use cobblestone_core::{Note, NoteChange, NoteChangePreview, Store, attachment_mime_type};
use cobblestone_plugin_omnisearch::search_snippet;
use serde::{Deserialize, Serialize};
use tower_http::services::{ServeDir, ServeFile};

type AppState = Arc<Store>;

pub async fn run(store: Store, port: u16) -> Result<()> {
    let state = Arc::new(store);
    let ui_dist = ui_dist_dir();
    let app = Router::new()
        .nest("/api", api_router())
        .fallback_service(
            ServeDir::new(&ui_dist).fallback(ServeFile::new(ui_dist.join("index.html"))),
        )
        .with_state(state);

    let addr = format!("127.0.0.1:{port}");
    let url = format!("http://{addr}");

    if !ui_dist.join("index.html").exists() {
        eprintln!(
            "Web UI not built — run `make web-build` from the repo root first.\n\
             API is available at {url}/api/…"
        );
    } else {
        println!("Cobblestone web  →  {url}");
    }
    println!("Press Ctrl+C to stop.");

    let listener = tokio::net::TcpListener::bind(&addr).await?;
    let _ = open::that(&url);
    axum::serve(listener, app).await?;
    Ok(())
}

fn api_router() -> Router<AppState> {
    Router::new()
        .route("/notes", put(api_create))
        .route("/notes/{slug}", get(api_get))
        .route("/notes/{slug}", post(api_update))
        .route("/notes/{slug}", delete(api_delete))
        .route("/notes/{slug}/graph", get(api_graph))
        .route("/note-changes/preview", post(api_preview_note_change))
        .route("/note-changes/apply", post(api_apply_note_change))
        .route("/tree", get(api_tree))
        .route("/folders", post(api_create_folder))
        .route("/folders/move", post(api_move_folder))
        .route("/folders/rename", post(api_rename_folder))
        .route("/folders/delete", post(api_delete_folder))
        .route("/files/delete", post(api_delete_file))
        .route("/trash", get(api_list_trash))
        .route("/trash/{id}/restore", post(api_restore_trash))
        .route("/search", get(api_search))
        .route("/attachments", post(api_upload_attachment))
        .route("/attachments/{*name}", get(api_get_attachment))
}

fn ui_dist_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../crates/ui/dist-web")
}

// ---------------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct NoteInfo {
    slug: String,
    title: String,
    created: String,
    modified: String,
    size: u64,
    preview: String,
    tags: Vec<String>,
}

impl From<&Note> for NoteInfo {
    fn from(n: &Note) -> Self {
        Self {
            slug: n.name.clone(),
            title: n.title.clone(),
            created: n.created.clone(),
            modified: n.modified.clone(),
            size: n.size,
            preview: n.preview.clone(),
            tags: n.tags.clone(),
        }
    }
}

#[derive(Serialize)]
struct NoteContent {
    slug: String,
    title: String,
    content: String,
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

async fn api_tree(State(store): State<AppState>) -> impl IntoResponse {
    match store.list_tree() {
        Ok(tree) => (StatusCode::OK, Json(tree)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_get(State(store): State<AppState>, Path(slug): Path<String>) -> impl IntoResponse {
    match store.read(&slug) {
        Ok(content) => {
            let title = title_from_content(&content, &slug);
            Json(NoteContent {
                slug,
                title,
                content,
            })
            .into_response()
        }
        Err(e)
            if e.downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            (StatusCode::NOT_FOUND, "Note not found").into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct UpdateBody {
    content: String,
}

// The two action URLs also match valid note slugs. Keep the action payloads
// working on POST while leaving ordinary note CRUD available at those paths.
#[derive(Deserialize)]
#[serde(untagged)]
enum NotePost {
    Update(UpdateBody),
    Rename(RenameNoteBody),
    Move(MoveNoteBody),
}

async fn api_update(
    State(store): State<AppState>,
    Path(slug): Path<String>,
    Json(request): Json<NotePost>,
) -> impl IntoResponse {
    let body = match request {
        NotePost::Update(body) => body,
        NotePost::Rename(body) if slug == "rename" => {
            return api_rename_note(State(store), Json(body))
                .await
                .into_response();
        }
        NotePost::Move(body) if slug == "move" => {
            return api_move_note(State(store), Json(body))
                .await
                .into_response();
        }
        _ => return (StatusCode::UNPROCESSABLE_ENTITY, "Expected note content").into_response(),
    };
    match store.write(&slug, &body.content) {
        Ok(_) => StatusCode::OK.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct CreateBody {
    title: String,
    folder: Option<String>,
    content: Option<String>,
}

async fn api_create(
    State(store): State<AppState>,
    Json(body): Json<CreateBody>,
) -> impl IntoResponse {
    let slug = match store.note_id_from_title(body.folder.as_deref(), &body.title) {
        Ok(s) => s,
        Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    };
    if store.exists(&slug) {
        return (StatusCode::CONFLICT, "Note already exists").into_response();
    }
    let content = body
        .content
        .unwrap_or_else(|| format!("# {}\n\n", body.title));
    match store.create(&slug, &content) {
        Ok(_) => Json(serde_json::json!({ "slug": slug })).into_response(),
        Err(_) if store.exists(&slug) => {
            (StatusCode::CONFLICT, "Note already exists").into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_delete(State(store): State<AppState>, Path(slug): Path<String>) -> impl IntoResponse {
    match store.trash_note(&slug) {
        Ok(_) => StatusCode::OK.into_response(),
        Err(e)
            if e.downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            (StatusCode::NOT_FOUND, "Note not found").into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct FolderBody {
    path: String,
}

async fn api_create_folder(
    State(store): State<AppState>,
    Json(body): Json<FolderBody>,
) -> impl IntoResponse {
    match store.create_folder(&body.path) {
        Ok(_) => StatusCode::OK.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewNoteChange {
    from: String,
    change: NoteChange,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplyNoteChange {
    preview: NoteChangePreview,
    update_links: bool,
}

async fn run_note_change<T: Send + 'static>(
    error_status: StatusCode,
    operation: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<Json<T>, (StatusCode, String)> {
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map(Json)
        .map_err(|e| (error_status, e.to_string()))
}

async fn api_preview_note_change(
    State(store): State<AppState>,
    Json(body): Json<PreviewNoteChange>,
) -> impl IntoResponse {
    run_note_change(StatusCode::BAD_REQUEST, move || {
        store.preview_note_change(&body.from, &body.change)
    })
    .await
}

async fn api_apply_note_change(
    State(store): State<AppState>,
    Json(body): Json<ApplyNoteChange>,
) -> impl IntoResponse {
    run_note_change(StatusCode::CONFLICT, move || {
        let slug = store.apply_note_change(&body.preview, body.update_links)?;
        Ok(serde_json::json!({ "slug": slug }))
    })
    .await
}

#[derive(Deserialize)]
struct MoveNoteBody {
    slug: String,
    folder: Option<String>,
}

async fn api_move_note(
    State(store): State<AppState>,
    Json(body): Json<MoveNoteBody>,
) -> impl IntoResponse {
    match store.move_note(&body.slug, body.folder.as_deref()) {
        Ok(slug) => Json(serde_json::json!({ "slug": slug })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct MoveFolderBody {
    path: String,
    dest_parent: Option<String>,
}

async fn api_move_folder(
    State(store): State<AppState>,
    Json(body): Json<MoveFolderBody>,
) -> impl IntoResponse {
    match store.move_folder(&body.path, body.dest_parent.as_deref()) {
        Ok(path) => Json(serde_json::json!({ "path": path })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct RenameNoteBody {
    slug: String,
    title: String,
}

async fn api_rename_note(
    State(store): State<AppState>,
    Json(body): Json<RenameNoteBody>,
) -> impl IntoResponse {
    match store.rename_note(&body.slug, &body.title) {
        Ok(slug) => Json(serde_json::json!({ "slug": slug })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct RenameFolderBody {
    path: String,
    name: String,
}

async fn api_rename_folder(
    State(store): State<AppState>,
    Json(body): Json<RenameFolderBody>,
) -> impl IntoResponse {
    match store.rename_folder(&body.path, &body.name) {
        Ok(path) => Json(serde_json::json!({ "path": path })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct DeleteFolderBody {
    path: String,
}

async fn api_delete_folder(
    State(store): State<AppState>,
    Json(body): Json<DeleteFolderBody>,
) -> impl IntoResponse {
    match store.trash_folder(&body.path) {
        Ok(_) => StatusCode::OK.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

async fn api_delete_file(
    State(store): State<AppState>,
    Json(body): Json<DeleteFolderBody>,
) -> impl IntoResponse {
    match store.trash_file(&body.path) {
        Ok(_) => StatusCode::OK.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

async fn api_list_trash(State(store): State<AppState>) -> impl IntoResponse {
    match store.list_trash() {
        Ok(entries) => Json(entries).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_restore_trash(
    State(store): State<AppState>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match store.restore_trash(&id) {
        Ok(_) => StatusCode::OK.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct SearchQuery {
    query: String,
}

async fn api_search(
    State(store): State<AppState>,
    Query(q): Query<SearchQuery>,
) -> impl IntoResponse {
    match store.search(&q.query) {
        Ok(results) => {
            let terms = [q.query.to_lowercase()];
            let list: Vec<_> = results
                .into_iter()
                .map(|(mut note, lines)| {
                    note.preview = lines
                        .first()
                        .map(|s| search_snippet(s, &terms))
                        .unwrap_or_default();
                    NoteInfo::from(&note)
                })
                .collect();
            (StatusCode::OK, Json(list)).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_graph(State(store): State<AppState>, Path(slug): Path<String>) -> impl IntoResponse {
    match store.note_graph(&slug) {
        Ok(graph) => Json(graph).into_response(),
        Err(e) => (StatusCode::NOT_FOUND, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct UploadAttachmentBody {
    #[serde(default)]
    folder: Option<String>,
    filename: String,
    data_base64: String,
}

async fn api_upload_attachment(
    State(store): State<AppState>,
    Json(body): Json<UploadAttachmentBody>,
) -> impl IntoResponse {
    let bytes = match decode_base64(&body.data_base64) {
        Ok(b) => b,
        Err(e) => return (StatusCode::BAD_REQUEST, e).into_response(),
    };
    match store.save_attachment(body.folder.as_deref(), &body.filename, &bytes) {
        Ok(rel) => Json(serde_json::json!({ "name": rel })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

async fn api_get_attachment(
    State(store): State<AppState>,
    Path(name): Path<String>,
) -> impl IntoResponse {
    match store.read_attachment(&name) {
        Ok(bytes) => {
            let mime = attachment_mime_type(&name);
            (
                StatusCode::OK,
                [(axum::http::header::CONTENT_TYPE, mime)],
                bytes,
            )
                .into_response()
        }
        Err(_) => (StatusCode::NOT_FOUND, "Attachment not found").into_response(),
    }
}

fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    fn val(b: u8) -> Result<u32, String> {
        Ok(match b {
            b'A'..=b'Z' => (b - b'A') as u32,
            b'a'..=b'z' => (b - b'a' + 26) as u32,
            b'0'..=b'9' => (b - b'0' + 52) as u32,
            b'+' => 62,
            b'/' => 63,
            _ => return Err("Invalid base64 character".into()),
        })
    }
    let cleaned: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !cleaned.len().is_multiple_of(4) {
        return Err("Invalid base64 length".into());
    }
    let mut out = Vec::with_capacity(cleaned.len() / 4 * 3);
    for chunk in cleaned.chunks(4) {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        let pad2 = chunk[2] == b'=';
        let pad3 = chunk[3] == b'=';
        let c = if pad2 { 0 } else { val(chunk[2])? };
        let d = if pad3 { 0 } else { val(chunk[3])? };
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push((n >> 16) as u8);
        if !pad2 {
            out.push((n >> 8) as u8);
        }
        if !pad3 {
            out.push(n as u8);
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn title_from_content(content: &str, fallback: &str) -> String {
    content
        .lines()
        .find(|l| l.starts_with("# "))
        .map(|l| l.trim_start_matches("# ").to_string())
        .unwrap_or_else(|| fallback.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use serde_json::{Value, json};
    use tower::ServiceExt;

    async fn post_change(app: &Router, action: &str, body: Value, expected: StatusCode) -> Value {
        let request = Request::post(format!("/note-changes/{action}"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), 8192)
            .await
            .unwrap();
        assert_eq!(status, expected, "{}", String::from_utf8_lossy(&body));
        if status.is_success() {
            serde_json::from_slice(&body).unwrap()
        } else {
            Value::Null
        }
    }

    #[tokio::test]
    async fn http_preview_is_read_only_and_apply_rejects_stale_links() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::with_root(dir.path().to_owned()).unwrap());
        store.create("Work/Plan", "# Plan\n\n## Даты").unwrap();
        store.create("Index", "[[Work/Plan#Даты|Сроки]]").unwrap();
        let app = api_router().with_state(store.clone());
        let request = json!({"from":"Work/Plan","change":{"kind":"rename","title":"Roadmap"}});
        let preview = post_change(&app, "preview", request.clone(), StatusCode::OK).await;
        assert_eq!(preview["to"], "Work/Roadmap");
        assert_eq!(preview["updates"][0]["slug"], "Index");
        assert_eq!(
            preview["updates"][0]["edits"][0]["after"],
            "[[Work/Roadmap#Даты|Сроки]]"
        );
        assert_eq!(store.read("Index").unwrap(), "[[Work/Plan#Даты|Сроки]]");
        assert!(!store.exists("Work/Roadmap"));

        let external = "[[Work/Plan.md#Даты|Проверить]]";
        store.write("Index", external).unwrap();
        post_change(
            &app,
            "apply",
            json!({"preview":preview,"update_links":true}),
            StatusCode::CONFLICT,
        )
        .await;
        assert!(store.exists("Work/Plan"));
        assert!(!store.exists("Work/Roadmap"));
        assert_eq!(store.read("Index").unwrap(), external);

        let fresh = post_change(&app, "preview", request, StatusCode::OK).await;
        let result = post_change(
            &app,
            "apply",
            json!({"preview":fresh,"update_links":true}),
            StatusCode::OK,
        )
        .await;
        assert_eq!(result["slug"], "Work/Roadmap");
        assert!(!store.exists("Work/Plan"));
        assert!(store.exists("Work/Roadmap"));
        assert_eq!(
            store.read("Index").unwrap(),
            "[[Work/Roadmap.md#Даты|Проверить]]"
        );
    }

    #[tokio::test]
    async fn search_preview_contains_the_actual_match_beyond_the_note_intro() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::with_root(dir.path().to_path_buf()).unwrap());
        let content = format!(
            "# Plan\nIntro\nDetails\n{}Needle & <html>",
            "🪨".repeat(150)
        );
        store.write("Plan", &content).unwrap();
        let response = api_router()
            .with_state(store)
            .oneshot(
                Request::get("/search?query=NEEDLE")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let results: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(results[0]["slug"], "Plan");
        assert!(
            results[0]["preview"]
                .as_str()
                .unwrap()
                .ends_with("Needle & <html>")
        );
    }

    #[tokio::test]
    async fn http_trash_restores_a_note_to_its_original_path() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::with_root(dir.path().to_path_buf()).unwrap());
        store.write("Folder/Note", "Original content").unwrap();
        let app = api_router().with_state(store.clone());
        let response = app
            .clone()
            .oneshot(
                Request::delete("/notes/Folder%2FNote")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(!store.exists("Folder/Note"));
        let response = app
            .clone()
            .oneshot(Request::get("/trash").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let entries: Vec<cobblestone_core::TrashEntry> = serde_json::from_slice(&body).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].original_path, "Folder/Note.md");
        let response = app
            .oneshot(
                Request::post(format!("/trash/{}/restore", entries[0].id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(store.read("Folder/Note").unwrap(), "Original content");
    }

    #[tokio::test]
    async fn creating_an_existing_note_preserves_its_contents() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::with_root(dir.path().to_path_buf()).unwrap());
        store.write("Note", "Existing work").unwrap();
        let request = Request::put("/notes")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"title":"Note"}"#))
            .unwrap();
        let response = api_router()
            .with_state(store.clone())
            .oneshot(request)
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert_eq!(store.read("Note").unwrap(), "Existing work");
    }

    #[tokio::test]
    async fn nested_note_paths_work_through_the_http_api() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::with_root(dir.path().to_path_buf()).unwrap());
        let app = api_router().with_state(store.clone());
        for (method, uri, body) in [
            ("PUT", "/notes", r#"{"title":"Note","folder":"Nested"}"#),
            (
                "POST",
                "/notes/Nested%2FNote",
                r#"{"content":"Saved nested content"}"#,
            ),
            ("GET", "/notes/Nested%2FNote", ""),
            ("GET", "/notes/Nested%2FNote/graph", ""),
        ] {
            let request = Request::builder()
                .method(method)
                .uri(uri)
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap();
            assert_eq!(
                app.clone().oneshot(request).await.unwrap().status(),
                StatusCode::OK
            );
        }
        assert_eq!(store.read("Nested/Note").unwrap(), "Saved nested content");
        let request = Request::delete("/notes/Nested%2FNote")
            .body(Body::empty())
            .unwrap();
        assert_eq!(app.oneshot(request).await.unwrap().status(), StatusCode::OK);
        assert!(!store.exists("Nested/Note"));
    }

    #[tokio::test]
    async fn action_names_are_also_valid_note_slugs() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::with_root(dir.path().to_path_buf()).unwrap());
        let app = api_router().with_state(Arc::clone(&store));

        for slug in ["move", "rename"] {
            store.write(slug, "Original").unwrap();
            for (method, body) in [("GET", ""), ("POST", r#"{"content":"Edited"}"#)] {
                let request = Request::builder()
                    .method(method)
                    .uri(format!("/notes/{slug}"))
                    .header("content-type", "application/json")
                    .body(Body::from(body))
                    .unwrap();
                assert_eq!(
                    app.clone().oneshot(request).await.unwrap().status(),
                    StatusCode::OK
                );
            }
            assert_eq!(store.read(slug).unwrap(), "Edited");
            let request = Request::delete(format!("/notes/{slug}"))
                .body(Body::empty())
                .unwrap();
            assert_eq!(
                app.clone().oneshot(request).await.unwrap().status(),
                StatusCode::OK
            );
            assert!(!store.exists(slug));
            store.write(slug, "Edited").unwrap();
        }

        for (slug, body) in [
            ("rename", r#"{"slug":"rename","title":"Renamed"}"#),
            ("move", r#"{"slug":"move","folder":"Folder"}"#),
        ] {
            let request = Request::post(format!("/notes/{slug}"))
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap();
            assert_eq!(
                app.clone().oneshot(request).await.unwrap().status(),
                StatusCode::OK
            );
            assert!(!store.exists(slug));
        }
        assert!(store.exists("Renamed"));
        assert!(store.exists("Folder/move"));
    }
}
