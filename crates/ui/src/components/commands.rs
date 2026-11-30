// SPDX-License-Identifier: MIT

use dioxus::prelude::*;

use crate::ops::{AppOp, Ops};
use crate::state::{AppCtx, ModalState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BuiltinCommand {
    NewNote,
    FindNote,
    OpenFile,
    Projects,
    Trash,
    Settings,
    Save,
    ToggleReading,
}

impl BuiltinCommand {
    pub(crate) const ALL: [Self; 8] = [
        Self::NewNote,
        Self::FindNote,
        Self::OpenFile,
        Self::Projects,
        Self::Trash,
        Self::Settings,
        Self::Save,
        Self::ToggleReading,
    ];

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::NewNote => "New note",
            Self::FindNote => "Search vault",
            Self::OpenFile => "Go to file",
            Self::Projects => "Switch project",
            Self::Trash => "Open trash",
            Self::Settings => "Open settings",
            Self::Save => "Save note",
            Self::ToggleReading => "Toggle reading view",
        }
    }

    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::NewNote => "Create a Markdown note in the current project.",
            Self::OpenFile => "Open a file by name or path.",
            Self::FindNote => "Search notes and folders in the sidebar.",
            Self::Projects => "Open a different vault or add a project folder.",
            Self::Trash => "Restore recently deleted notes and files.",
            Self::Settings => "Change appearance and editor preferences.",
            Self::Save => "Write the current changes to disk.",
            Self::ToggleReading => "Switch between editing and reading the current note.",
        }
    }

    pub(crate) fn shortcut(self) -> Option<&'static str> {
        match self {
            Self::OpenFile => Some("Cmd/Ctrl + O"),
            Self::NewNote => Some("Cmd/Ctrl + N"),
            Self::FindNote => Some("Cmd/Ctrl + Shift + F"),
            Self::Projects | Self::Trash => None,
            Self::Settings => Some("Cmd/Ctrl + ,"),
            Self::Save => Some("Cmd/Ctrl + S"),
            Self::ToggleReading => Some("Cmd/Ctrl + E"),
        }
    }

    pub(crate) fn from_shortcut(code: Code, shift: bool) -> Option<Self> {
        match (code, shift) {
            (Code::KeyO, false) => Some(Self::OpenFile),
            (Code::KeyN, false) => Some(Self::NewNote),
            (Code::KeyF, true) => Some(Self::FindNote),
            (Code::Comma, false) => Some(Self::Settings),
            (Code::KeyS, false) => Some(Self::Save),
            (Code::KeyE, false) => Some(Self::ToggleReading),
            _ => None,
        }
    }

    pub(crate) fn available(self, has_note: bool) -> bool {
        has_note || !matches!(self, Self::Save | Self::ToggleReading)
    }

    pub(crate) fn run(self, mut ctx: AppCtx, ops: Ops) {
        if !self.available(ctx.active_slug.peek().is_some()) {
            return;
        }
        if matches!(*ctx.modal.peek(), ModalState::CommandPalette) {
            ctx.modal.set(ModalState::None);
        }
        match self {
            Self::OpenFile => ctx.modal.set(ModalState::FileSwitcher),
            Self::NewNote => ops.send(AppOp::CreateNote {
                folder: None,
                title: String::new(),
            }),
            Self::FindNote => {
                ctx.modal.set(ModalState::None);
                *ctx.focus_search_gen.write() += 1;
            }
            Self::Projects => ctx.modal.set(ModalState::Projects),
            Self::Trash => ctx.modal.set(ModalState::Trash),
            Self::Settings => ctx.modal.set(ModalState::Settings),
            Self::Save => ops.send(AppOp::Save),
            Self::ToggleReading => ops.send(AppOp::ToggleReading),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_search_does_not_capture_editor_find_or_shifted_shortcuts() {
        assert_eq!(BuiltinCommand::from_shortcut(Code::KeyF, false), None);
        assert_eq!(
            BuiltinCommand::from_shortcut(Code::KeyF, true),
            Some(BuiltinCommand::FindNote)
        );
        assert_eq!(BuiltinCommand::from_shortcut(Code::KeyN, true), None);
    }
}
