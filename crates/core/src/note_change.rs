// SPDX-License-Identifier: MIT

use anyhow::{Context, Result, bail, ensure};
use cobblestone_markdown::{LinkIndex, rewrite_wikilinks};
use sha2::{Digest, Sha256};
use std::fs;

use crate::{
    NoteChange, NoteChangePreview, NoteLinkUpdates, Store, collect_md_paths_recursive,
    filename_from_title, normalize_folder_path, note_title, relative_note_id, resolve_note_id,
    set_content_title, stage_write,
};

struct Document {
    slug: String,
    title: String,
    body: Option<String>,
}

struct Edit {
    slug: String,
    original: String,
    updated: String,
}

struct Plan {
    preview: NoteChangePreview,
    source: Edit,
    references: Vec<Edit>,
}

fn fingerprint(hash: &mut Sha256, text: &str) {
    hash.update((text.len() as u64).to_le_bytes());
    hash.update(text.as_bytes());
}

fn visible(slug: &str) -> bool {
    !slug.chars().any(char::is_control) && !slug.split('/').any(|part| part.starts_with('.'))
}

fn destination(from: &str, change: &NoteChange) -> Result<String> {
    let (parent, name) = from.rsplit_once('/').unwrap_or(("", from));
    let to = match change {
        NoteChange::Rename { title } => {
            let name = filename_from_title(title)?;
            if parent.is_empty() {
                name
            } else {
                format!("{parent}/{name}")
            }
        }
        NoteChange::Move { folder } => match folder.as_deref() {
            Some(folder) if !folder.trim().is_empty() => {
                format!("{}/{name}", normalize_folder_path(folder)?)
            }
            _ => name.to_owned(),
        },
    };
    ensure!(visible(&to), "Choose a visible note path");
    Ok(to)
}

impl Store {
    pub fn preview_note_change(
        &self,
        from: &str,
        change: &NoteChange,
    ) -> Result<NoteChangePreview> {
        Ok(self.plan_note_change(from, change)?.preview)
    }

    fn plan_note_change(&self, from: &str, change: &NoteChange) -> Result<Plan> {
        let from = self.canonical_note_id(from)?;
        ensure!(visible(&from), "Choose a visible note path");
        let to = destination(&from, change)?;
        let target = self.note_file_path(&to)?;
        ensure!(
            from == to || !target.try_exists()?,
            "Note '{to}' already exists"
        );

        let mut paths = Vec::new();
        collect_md_paths_recursive(&self.root, &mut paths)?;
        paths.sort_unstable();
        let mut docs = Vec::with_capacity(paths.len());
        for path in paths {
            let slug = relative_note_id(&self.root, &path)?;
            let body = match fs::read_to_string(&path) {
                Ok(content) => content,
                Err(err) if err.kind() == std::io::ErrorKind::InvalidData && slug != from => {
                    continue;
                }
                Err(err) => return Err(err).with_context(|| format!("Cannot inspect '{slug}'")),
            };
            let title = note_title(&slug, &body);
            let keep = slug == from || body.contains("[[");
            docs.push(Document {
                slug,
                title,
                body: keep.then_some(body),
            });
        }

        let before = LinkIndex::new(docs.iter().map(|d| (d.slug.as_str(), d.title.as_str())));
        let after = LinkIndex::new(docs.iter().map(|doc| {
            if doc.slug != from {
                return (doc.slug.as_str(), doc.title.as_str());
            }
            let title = match change {
                NoteChange::Rename { title } => title.trim(),
                NoteChange::Move { .. } => &doc.title,
            };
            (to.as_str(), title)
        }));
        let mut hash = Sha256::new();
        fingerprint(&mut hash, &from);
        fingerprint(&mut hash, &to);
        fingerprint(
            &mut hash,
            match change {
                NoteChange::Rename { .. } => "rename",
                NoteChange::Move { .. } => "move",
            },
        );
        let mut updates = Vec::new();
        let mut source = None;
        let mut references = Vec::new();
        for doc in &docs {
            let Some(original) = &doc.body else { continue };
            let renamed = match change {
                NoteChange::Rename { title } if doc.slug == from => {
                    Some(set_content_title(original, title.trim()))
                }
                _ => None,
            };
            let body = renamed.as_deref().unwrap_or(original);
            let (updated, edits) = rewrite_wikilinks(body, &before, &after, &from, &to);
            if !edits.is_empty() {
                ensure!(
                    resolve_note_id(&doc.slug)? == doc.slug
                        && self.canonical_note_id(&doc.slug)? == doc.slug,
                    "Cannot safely edit the path '{}'",
                    doc.slug
                );
                updates.push(NoteLinkUpdates {
                    slug: doc.slug.clone(),
                    edits,
                });
            } else if doc.slug != from {
                continue;
            }
            fingerprint(&mut hash, &doc.slug);
            fingerprint(&mut hash, original);
            fingerprint(&mut hash, &updated);
            let edit = Edit {
                slug: doc.slug.clone(),
                original: original.clone(),
                updated,
            };
            if doc.slug == from {
                source = Some(edit);
            } else {
                references.push(edit);
            }
        }
        Ok(Plan {
            preview: NoteChangePreview {
                from,
                to,
                change: change.clone(),
                revision: format!("{:x}", hash.finalize()),
                updates,
            },
            source: source.context("Source note is no longer available")?,
            references,
        })
    }

    /// Recompute the plan from disk, stage edits and reject changed files before publishing.
    pub fn apply_note_change(
        &self,
        preview: &NoteChangePreview,
        update_links: bool,
    ) -> Result<String> {
        let mut plan = self.plan_note_change(&preview.from, &preview.change)?;
        ensure!(
            &plan.preview == preview,
            "Notes changed since the preview. Review the changes again"
        );
        let from = &preview.from;
        let to = &preview.to;
        if !update_links {
            plan.references.clear();
            plan.source.updated = match &preview.change {
                NoteChange::Rename { title } => {
                    set_content_title(&plan.source.original, title.trim())
                }
                NoteChange::Move { .. } => plan.source.original.clone(),
            };
        } else if !preview.updates.is_empty() && to.contains(['#', '^', '|', '[', ']']) {
            bail!(
                "The new path contains a link delimiter. Choose another name or leave links unchanged"
            );
        }

        let mut staged = Vec::new();
        for edit in plan.references.iter().chain([&plan.source]) {
            if edit.original == edit.updated {
                continue;
            }
            let path = self.note_file_path(&edit.slug)?;
            let file = stage_write(&path, edit.updated.as_bytes(), true)
                .with_context(|| format!("Cannot prepare changes to '{}'", edit.slug))?;
            staged.push((edit, file));
        }

        ensure!(
            self.read(from)? == plan.source.original,
            "Source changed since the preview"
        );
        self.move_note_to(from, to)?;
        let mut applied = Vec::new();
        let publish = (|| -> Result<()> {
            for (edit, file) in staged {
                let slug = if &edit.slug == from { to } else { &edit.slug };
                ensure!(
                    self.read(slug)? == edit.original,
                    "'{slug}' changed during the operation"
                );
                file.persist(self.note_file_path(slug)?)
                    .with_context(|| format!("Cannot save '{slug}'"))?;
                applied.push(edit);
            }
            Ok(())
        })();
        if let Err(error) = publish {
            let mut failed = Vec::new();
            for edit in applied.into_iter().rev() {
                if !matches!(
                    self.replace_if(&edit.slug, &edit.original, |text| text == edit.updated),
                    Ok(true)
                ) {
                    failed.push(edit.slug.as_str());
                }
            }
            if from != to
                && (self.read(to).ok().as_ref() != Some(&plan.source.original)
                    || self.move_note_to(to, from).is_err())
            {
                failed.push(to);
            }
            if !failed.is_empty() {
                bail!(
                    "{error}. Could not roll back changes to {}",
                    failed.join(", ")
                );
            }
            return Err(error);
        }
        Ok(to.clone())
    }
}

#[cfg(test)]
mod tests;
