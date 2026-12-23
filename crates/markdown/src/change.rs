// SPDX-License-Identifier: MIT

use serde::{Deserialize, Serialize};

use crate::LinkEdit;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum NoteChange {
    Rename { title: String },
    Move { folder: Option<String> },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NoteChangePreview {
    pub from: String,
    pub to: String,
    pub change: NoteChange,
    pub revision: String,
    pub updates: Vec<NoteLinkUpdates>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NoteLinkUpdates {
    pub slug: String,
    pub edits: Vec<LinkEdit>,
}
