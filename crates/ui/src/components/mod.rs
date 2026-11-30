// SPDX-License-Identifier: MIT

pub(crate) mod attachment;
mod brand;
mod codemirror;
mod command_palette;
pub(crate) mod commands;
mod context_menu;
mod drag_preview;
mod editor;
mod file_switcher;
mod md_editor;
mod modals;
mod panel;
mod settings;
mod sidebar;
mod trash;
pub mod tree;
pub(crate) mod workspace;

pub use context_menu::ContextMenu;
pub use drag_preview::DragPreview;
pub use editor::EditorArea;
pub use modals::Modals;
pub use panel::RightPanel;
pub use sidebar::Sidebar;
