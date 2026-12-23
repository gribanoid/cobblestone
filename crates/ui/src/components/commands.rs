// SPDX-License-Identifier: MIT

use dioxus::prelude::*;

use crate::ops::{AppOp, Ops};
use crate::state::{AppCtx, ModalState};

pub(crate) fn apple_shortcuts() -> bool {
    #[cfg(target_arch = "wasm32")]
    let apple = web_sys::window()
        .and_then(|window| window.navigator().platform().ok())
        .is_some_and(|platform| platform.starts_with("Mac") || platform.starts_with("iP"));
    #[cfg(not(target_arch = "wasm32"))]
    let apple = cfg!(target_vendor = "apple");
    apple
}

pub(crate) fn primary_modifier() -> &'static str {
    if apple_shortcuts() { "⌘" } else { "Ctrl" }
}

pub(crate) fn is_primary_modifier(m: Modifiers) -> bool {
    if apple_shortcuts() {
        m.meta() && !m.ctrl()
    } else {
        m.ctrl() && !m.meta()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BuiltinCommand {
    CommandPalette,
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
    pub(crate) const ALL: [Self; 9] = [
        Self::CommandPalette,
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
            Self::CommandPalette => "Command palette",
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
            Self::CommandPalette => "Search application actions and available plugin commands.",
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

    pub(crate) const CAPTURED_KEYS: [(Code, bool, Self); 3] = [
        (Code::KeyN, false, Self::NewNote),
        (Code::KeyO, false, Self::OpenFile),
        (Code::KeyF, true, Self::FindNote),
    ];

    const BUBBLING_KEYS: [(Code, bool, Self); 4] = [
        (Code::KeyP, false, Self::CommandPalette),
        (Code::Comma, false, Self::Settings),
        (Code::KeyS, false, Self::Save),
        (Code::KeyE, false, Self::ToggleReading),
    ];

    pub(crate) fn shortcut(self) -> Option<String> {
        let &(code, shift, _) = Self::CAPTURED_KEYS
            .iter()
            .chain(&Self::BUBBLING_KEYS)
            .find(|(_, _, command)| *command == self)?;
        let name = code.to_string();
        let key = if code == Code::Comma {
            ","
        } else {
            name.strip_prefix("Key").unwrap_or(&name)
        };
        let shift = if shift { "Shift " } else { "" };
        Some(format!("{} {shift}{key}", primary_modifier()))
    }

    pub(crate) fn bubbling_shortcut(code: Code, shift: bool) -> Option<Self> {
        Self::BUBBLING_KEYS
            .iter()
            .find_map(|&(key, shifted, command)| {
                (code == key && shift == shifted).then_some(command)
            })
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
            Self::CommandPalette => ctx.modal.set(ModalState::CommandPalette),
            Self::OpenFile => ctx.modal.set(ModalState::FileSwitcher),
            Self::NewNote => ctx.modal.set(ModalState::NewNote {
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
    fn captured_and_bubbling_keys_are_disjoint_and_all_labels_match_the_platform() {
        let mut keys = std::collections::HashSet::new();
        for (code, shift, command) in BuiltinCommand::CAPTURED_KEYS {
            assert!(keys.insert((code, shift)));
            assert_eq!(BuiltinCommand::bubbling_shortcut(code, shift), None);
            assert!(command.shortcut().unwrap().starts_with(primary_modifier()));
        }
        for (code, shift, command) in BuiltinCommand::BUBBLING_KEYS {
            assert!(keys.insert((code, shift)));
            assert_eq!(
                BuiltinCommand::bubbling_shortcut(code, shift),
                Some(command)
            );
            assert!(command.shortcut().unwrap().starts_with(primary_modifier()));
        }
        assert!(!keys.contains(&(Code::KeyF, false)));
        assert!(!keys.contains(&(Code::KeyN, true)));
        assert!(keys.contains(&(Code::KeyF, true)));
    }
}
