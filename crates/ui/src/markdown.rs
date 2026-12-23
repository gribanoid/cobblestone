// SPDX-License-Identifier: MIT

use std::collections::HashSet;

use cobblestone_markdown::Wikilink;
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd, html};

use crate::util::body_for_preview;

/// Render note body to sanitized HTML.
///
/// `image_src` maps an embed target (`Pasted image….png` or `attachments/…`)
/// to a browser-usable `src` (data URL or `/api/attachments/…`).
///
/// `resolve_wikilink` maps a wikilink target (title or note id) to a note slug
/// for clickable Reading-view links. Pass `|_| None` to leave `[[…]]` as text.
pub fn render_markdown_preview(
    content: &str,
    title: &str,
    image_src: &dyn Fn(&str) -> Option<String>,
) -> String {
    render_markdown_preview_with_links(content, title, image_src, &|_| None)
}

/// Like [`render_markdown_preview`], with wikilink resolution.
pub fn render_markdown_preview_with_links(
    content: &str,
    title: &str,
    image_src: &dyn Fn(&str) -> Option<String>,
    resolve_wikilink: &dyn Fn(&str) -> Option<String>,
) -> String {
    let body = body_for_preview(content, title);
    render_note_body(&body, image_src, resolve_wikilink)
}

pub(crate) fn render_note_body(
    body: &str,
    image_src: &dyn Fn(&str) -> Option<String>,
    resolve_wikilink: &dyn Fn(&str) -> Option<String>,
) -> String {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_WIKILINKS;
    let mut parser = Parser::new_ext(body, options).into_offset_iter();
    let mut in_code = false;
    let events = std::iter::from_fn(|| {
        let (event, range) = parser.next()?;
        let raw = &body[range.clone()];
        match &event {
            Event::Start(Tag::CodeBlock(_)) => in_code = true,
            Event::End(TagEnd::CodeBlock) => in_code = false,
            Event::Text(text) if !in_code && raw.contains('^') => {
                if let Some(marker) = render_block_marker(body, range, text) {
                    return Some(Event::InlineHtml(marker.into()));
                }
            }
            _ => {}
        }
        let (end, replacement) = match event {
            Event::Start(Tag::Link {
                link_type: LinkType::WikiLink { .. },
                ..
            }) => {
                let replacement = Wikilink::parse(raw).and_then(|link| {
                    let slug = resolve_wikilink(link.note)?;
                    let fragment = link.fragment.map_or_else(String::new, |fragment| {
                        format!(r#" data-fragment="{}""#, html_escape_attr(fragment))
                    });
                    Some(format!(
                        r##"<a class="cb-wikilink" href="#" data-slug="{}"{}>{}</a>"##,
                        html_escape_attr(&slug),
                        fragment,
                        html_escape_text(link.label),
                    ))
                });
                (TagEnd::Link, replacement)
            }
            Event::Start(Tag::Image {
                link_type: LinkType::WikiLink { .. },
                ..
            }) => {
                let replacement = raw
                    .strip_prefix("![[")
                    .and_then(|text| text.strip_suffix("]]"))
                    .and_then(|text| render_image_embed(text, image_src));
                (TagEnd::Image, replacement)
            }
            _ => return Some(event),
        };
        for (next, _) in parser.by_ref() {
            if next == Event::End(end) {
                break;
            }
        }
        Some(match replacement {
            Some(html) => Event::InlineHtml(html.into()),
            None => Event::Text(raw.into()),
        })
    });
    let mut html_out = String::new();
    html::push_html(&mut html_out, events);
    clean_html(&html_out)
}

fn render_block_marker(body: &str, range: std::ops::Range<usize>, text: &str) -> Option<String> {
    let (prefix, id) = text.trim_end().rsplit_once('^')?;
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
    {
        return None;
    }
    let raw = body[range.clone()].trim_end();
    let marker = raw.strip_suffix(id)?.strip_suffix('^')?;
    let before = &body[..range.start + marker.len()];
    let after = body[range.end..].split('\n').next().unwrap_or_default();
    if before
        .chars()
        .next_back()
        .is_some_and(|c| !c.is_whitespace())
        || !after.trim().is_empty()
    {
        return None;
    }
    Some(format!(
        r#"{}<span data-cb-block="{id}"></span>"#,
        html_escape_text(prefix.trim_end())
    ))
}

fn html_escape_text(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn render_image_embed(inner: &str, image_src: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let (name, width) = split_embed_target(inner);
    let name = name.strip_prefix("attachments/").unwrap_or(name);
    if !is_image_name(name) {
        return None;
    }
    let src = image_src(name)?;
    let width = width.map_or_else(String::new, |width| format!(r#" width="{width}""#));
    Some(format!(
        r#"<img src="{}" alt="{}"{} class="cb-embed-image" />"#,
        html_escape_attr(&src),
        html_escape_attr(name),
        width,
    ))
}

fn split_embed_target(inner: &str) -> (&str, Option<&str>) {
    let inner = inner.trim();
    if let Some((name, width)) = inner.rsplit_once('|') {
        let width = width.trim();
        if !width.is_empty() && width.chars().all(|c| c.is_ascii_digit()) {
            return (name.trim(), Some(width));
        }
    }
    (inner, None)
}

fn is_image_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".gif")
        || lower.ends_with(".webp")
        || lower.ends_with(".svg")
        || lower.ends_with(".avif")
}

fn html_escape_attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn clean_html(html: &str) -> String {
    use std::sync::LazyLock;
    static SCHEMES: LazyLock<HashSet<&'static str>> =
        LazyLock::new(|| ["http", "https", "data", "mailto"].into_iter().collect());
    ammonia::Builder::default()
        .add_tags(["img", "input"])
        // Preserve task state without allowing editable controls in note HTML.
        .add_tag_attributes("input", ["checked"])
        .set_tag_attribute_value("input", "type", "checkbox")
        .set_tag_attribute_value("input", "disabled", "")
        .add_tag_attributes("img", ["src", "alt", "width", "height", "class"])
        .add_tag_attributes(
            "a",
            ["href", "class", "data-slug", "data-fragment", "title"],
        )
        .add_tag_attributes("span", ["data-cb-block"])
        .add_allowed_classes("code", ["language-tasks"])
        .url_schemes(SCHEMES.clone())
        .clean(html)
        .to_string()
}

/// Collect bare attachment filenames referenced by `![[…]]` embeds.
pub fn embed_image_names(content: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = content;
    while let Some(start) = rest.find("![[") {
        let after = &rest[start + 3..];
        let Some(end) = after.find("]]") else { break };
        let inner = &after[..end];
        if let Some(nl) = inner.find('\n') {
            rest = &after[nl..];
            continue;
        }
        let (name, _) = split_embed_target(inner);
        let resolved = name.strip_prefix("attachments/").unwrap_or(name);
        if is_image_name(resolved) {
            names.push(resolved.to_string());
        }
        rest = &after[end + 2..];
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_preserves_the_first_body_heading() {
        let html = render_note_body("# Section\n\n## Details\n", &|_| None, &|_| None);
        assert!(html.contains("<h1>Section</h1>"));
        assert!(html.contains("<h2>Details</h2>"));
    }

    #[test]
    fn reading_preserves_checked_and_unchecked_tasks() {
        let html = render_note_body("- [ ] Pending\n- [x] Done\n", &|_| None, &|_| None);
        assert_eq!(html.matches("type=\"checkbox\"").count(), 2);
        assert_eq!(html.matches("disabled=\"\"").count(), 2);
        assert_eq!(html.matches("checked=\"\"").count(), 1);
    }

    #[test]
    fn raw_html_cannot_create_editable_or_executable_controls() {
        let html = render_note_body(
            r#"<input type="password" value="secret" autofocus onfocus="alert(1)"><script>alert(2)</script>"#,
            &|_| None,
            &|_| None,
        );
        assert!(html.contains("type=\"checkbox\""));
        assert!(html.contains("disabled=\"\""));
        assert!(!html.contains("password"));
        assert!(!html.contains("secret"));
        assert!(!html.contains("autofocus"));
        assert!(!html.contains("onfocus"));
        assert!(!html.contains("script"));
    }

    #[test]
    fn expands_wikilink_image() {
        let html = render_markdown_preview("![[Photo.png|400]]\n", "T", &|n| {
            assert_eq!(n, "Photo.png");
            Some("/api/attachments/Photo.png".into())
        });
        assert!(html.contains("<img"));
        assert!(html.contains("Photo.png"));
        assert!(html.contains("width=\"400\""));
    }

    #[test]
    fn fragments_survive_rendering_without_becoming_html() {
        let html = render_note_body(
            r#"[[#Тема]] [[Plan#^шаг-1|В начало]] [[Plan#" onclick="bad|<img>]]"#,
            &|_| None,
            &|note| Some(if note.is_empty() { "Here" } else { note }.into()),
        );
        assert!(html.contains("data-slug=\"Here\""));
        assert!(html.contains("data-fragment=\"Тема\""));
        assert!(html.contains(">#Тема</a>"));
        assert!(html.contains("data-fragment=\"^шаг-1\""));
        assert!(html.contains(">В начало</a>"));
        assert!(html.contains("&lt;img&gt;"));
        assert!(!html.contains(" onclick=\""));
    }

    #[test]
    fn only_trailing_markers_outside_code_are_anchors() {
        let html = render_note_body(
            "План **на сегодня** ^шаг-1\r\n\r\n- Item ^todo\n\n> Quote\n\n^quote\n\n\
             x^2 and ^middle words\n\n\\^escaped\n\n`^inline`\n\n```\nText ^example\n```\n",
            &|_| None,
            &|_| None,
        );
        assert_eq!(html.matches("data-cb-block=").count(), 3, "{html}");
        for id in ["шаг-1", "todo", "quote"] {
            assert!(html.contains(&format!("data-cb-block=\"{id}\"")));
        }
        for literal in ["x^2", "^middle", "^escaped", "^inline", "^example"] {
            assert!(html.contains(literal));
        }
    }

    #[test]
    fn expands_clickable_wikilink() {
        let html = render_markdown_preview_with_links(
            "See [[Hello World|hi]] and [[Missing]]. Code: `[[Hello World]]`.\n\n```tasks\nnot done\n```\n",
            "T",
            &|_| None,
            &|t| {
                if t.eq_ignore_ascii_case("Hello World") {
                    Some("hello-world".into())
                } else {
                    None
                }
            },
        );
        assert!(html.contains("data-slug=\"hello-world\""));
        assert!(html.contains(">hi</a>"));
        assert!(html.contains("[[Missing]]"));
        assert!(html.contains("<code>[[Hello World]]</code>"));
        assert!(html.contains(r#"<pre><code class="language-tasks">"#));
    }
}
