// SPDX-License-Identifier: MIT

use async_trait::async_trait;
use cobblestone_markdown::{NoteChange, NoteChangePreview};
use gloo_net::http::Request;
use serde::Deserialize;

use super::VaultBackend;
use crate::models::{NoteContent, NoteGraph, NoteInfo, TrashEntry, VaultNode};

#[derive(Clone, Default)]
pub struct HttpApi;

impl HttpApi {
    pub fn shared() -> super::SharedBackend {
        std::sync::Arc::new(Self)
    }
}

async fn api_json<T: for<'de> Deserialize<'de>>(
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
) -> Result<T, String> {
    let text = api_text(method, path, body).await?;
    if text.is_empty() {
        return Err("Empty response".into());
    }
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

async fn api_empty(
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
) -> Result<(), String> {
    let _ = api_text(method, path, body).await?;
    Ok(())
}

async fn api_text(
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
) -> Result<String, String> {
    let builder = match method {
        "GET" => Request::get(path),
        "POST" => Request::post(path),
        "PUT" => Request::put(path),
        "DELETE" => Request::delete(path),
        _ => return Err(format!("Unsupported method {method}")),
    };

    let resp = if let Some(b) = body {
        builder
            .header("Content-Type", "application/json")
            .json(&b)
            .map_err(|e| e.to_string())?
            .send()
            .await
    } else {
        builder.send().await
    }
    .map_err(|e| e.to_string())?;

    let text = resp.text().await.map_err(|e| e.to_string())?;
    if !resp.ok() {
        return Err(if text.is_empty() {
            format!("HTTP {}", resp.status())
        } else {
            text
        });
    }
    Ok(text)
}

#[derive(Deserialize)]
struct SlugResp {
    slug: String,
}

#[derive(Deserialize)]
struct PathResp {
    path: String,
}

#[async_trait(?Send)]
impl VaultBackend for HttpApi {
    async fn list_trash(&self) -> Result<Vec<TrashEntry>, String> {
        api_json("GET", "/api/trash", None).await
    }

    async fn restore_trash(&self, id: &str) -> Result<(), String> {
        let path = format!("/api/trash/{}/restore", urlencoding(id));
        api_empty("POST", &path, None).await
    }
    async fn list_tree(&self) -> Result<Vec<VaultNode>, String> {
        api_json("GET", "/api/tree", None).await
    }

    async fn get_note_if_exists(&self, slug: &str) -> Result<Option<NoteContent>, String> {
        let path = format!("/api/notes/{}", urlencoding(slug));
        let response = Request::get(&path)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if response.status() == 404 {
            return Ok(None);
        }
        if !response.ok() {
            return Err(response.text().await.map_err(|e| e.to_string())?);
        }
        response.json().await.map(Some).map_err(|e| e.to_string())
    }

    async fn save_note(&self, slug: &str, content: &str) -> Result<(), String> {
        let path = format!("/api/notes/{}", urlencoding(slug));
        api_empty(
            "POST",
            &path,
            Some(serde_json::json!({ "content": content })),
        )
        .await
    }

    async fn create_note_with_content(
        &self,
        title: &str,
        folder: Option<&str>,
        content: &str,
    ) -> Result<String, String> {
        let resp: SlugResp = api_json(
            "PUT",
            "/api/notes",
            Some(serde_json::json!({ "title": title, "folder": folder, "content": content })),
        )
        .await?;
        Ok(resp.slug)
    }

    async fn create_folder(&self, path: &str) -> Result<(), String> {
        api_empty(
            "POST",
            "/api/folders",
            Some(serde_json::json!({ "path": path })),
        )
        .await
    }

    async fn preview_note_change(
        &self,
        from: &str,
        change: &NoteChange,
    ) -> Result<NoteChangePreview, String> {
        api_json(
            "POST",
            "/api/note-changes/preview",
            Some(serde_json::json!({ "from": from, "change": change })),
        )
        .await
    }

    async fn apply_note_change(
        &self,
        preview: &NoteChangePreview,
        update_links: bool,
    ) -> Result<String, String> {
        let resp: SlugResp = api_json(
            "POST",
            "/api/note-changes/apply",
            Some(serde_json::json!({ "preview": preview, "update_links": update_links })),
        )
        .await?;
        Ok(resp.slug)
    }

    async fn move_note(&self, slug: &str, folder: Option<&str>) -> Result<String, String> {
        let resp: SlugResp = api_json(
            "POST",
            "/api/notes/move",
            Some(serde_json::json!({ "slug": slug, "folder": folder })),
        )
        .await?;
        Ok(resp.slug)
    }

    async fn move_folder(&self, path: &str, dest_parent: Option<&str>) -> Result<String, String> {
        let resp: PathResp = api_json(
            "POST",
            "/api/folders/move",
            Some(serde_json::json!({ "path": path, "dest_parent": dest_parent })),
        )
        .await?;
        Ok(resp.path)
    }

    async fn delete_note(&self, slug: &str) -> Result<(), String> {
        let path = format!("/api/notes/{}", urlencoding(slug));
        api_empty("DELETE", &path, None).await
    }

    async fn rename_note(&self, slug: &str, title: &str) -> Result<String, String> {
        let resp: SlugResp = api_json(
            "POST",
            "/api/notes/rename",
            Some(serde_json::json!({ "slug": slug, "title": title })),
        )
        .await?;
        Ok(resp.slug)
    }

    async fn rename_folder(&self, path: &str, name: &str) -> Result<String, String> {
        let resp: PathResp = api_json(
            "POST",
            "/api/folders/rename",
            Some(serde_json::json!({ "path": path, "name": name })),
        )
        .await?;
        Ok(resp.path)
    }

    async fn delete_folder(&self, path: &str) -> Result<(), String> {
        api_empty(
            "POST",
            "/api/folders/delete",
            Some(serde_json::json!({ "path": path })),
        )
        .await
    }

    async fn search_notes(&self, query: &str) -> Result<Vec<NoteInfo>, String> {
        let path = format!("/api/search?query={}", urlencoding(query));
        api_json("GET", &path, None).await
    }

    async fn note_graph(&self, slug: &str) -> Result<NoteGraph, String> {
        let path = format!("/api/notes/{}/graph", urlencoding(slug));
        api_json("GET", &path, None).await
    }

    async fn save_attachment(
        &self,
        folder: Option<&str>,
        filename: &str,
        bytes: &[u8],
    ) -> Result<String, String> {
        #[derive(Deserialize)]
        struct AttachResp {
            name: String,
        }
        let resp: AttachResp = api_json(
            "POST",
            "/api/attachments",
            Some(serde_json::json!({
                "folder": folder,
                "filename": filename,
                "data_base64": base64_encode(bytes),
            })),
        )
        .await?;
        Ok(resp.name)
    }

    async fn attachment_src(&self, name: &str) -> Result<String, String> {
        Ok(format!("/api/attachments/{}", urlencoding(name)))
    }

    async fn delete_file(&self, path: &str) -> Result<(), String> {
        api_empty(
            "POST",
            "/api/files/delete",
            Some(serde_json::json!({ "path": path })),
        )
        .await
    }
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk[0] as u32;
        let b = chunk.get(1).copied().unwrap_or(0) as u32;
        let c = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (a << 16) | (b << 8) | c;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn urlencoding(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b'/' => out.push_str("%2F"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}
