// SPDX-License-Identifier: MIT

use dioxus::prelude::*;

use super::commands::BuiltinCommand;
#[cfg(feature = "desktop")]
use crate::ops::AppOp;
use crate::ops::Ops;
use crate::state::{AppCtx, ModalState};

const CSS: Asset = asset!("/assets/command-palette.css");

#[derive(Clone, Debug, PartialEq)]
enum Command {
    Builtin(BuiltinCommand),
    #[cfg(feature = "desktop")]
    Plugin {
        id: String,
        name: String,
    },
}

impl Command {
    fn title(&self) -> &str {
        match self {
            Self::Builtin(command) => command.title(),
            #[cfg(feature = "desktop")]
            Self::Plugin { name, .. } => name,
        }
    }

    fn shortcut(&self) -> Option<&'static str> {
        match self {
            Self::Builtin(command) => command.shortcut(),
            #[cfg(feature = "desktop")]
            Self::Plugin { .. } => None,
        }
    }

    fn matches(&self, query: &str) -> bool {
        let detail = match self {
            Self::Builtin(command) => command.description(),
            #[cfg(feature = "desktop")]
            Self::Plugin { id, .. } => id,
        };
        let searchable = format!("{} {detail}", self.title()).to_lowercase();
        query
            .split_whitespace()
            .all(|word| searchable.contains(word))
    }

    fn run(&self, ctx: AppCtx, ops: Ops) {
        match self {
            Self::Builtin(command) => command.run(ctx, ops),
            #[cfg(feature = "desktop")]
            Self::Plugin { id, .. } => {
                let mut ctx = ctx;
                ctx.modal.set(ModalState::None);
                ops.send(AppOp::RunPluginCommand(id.clone()));
            }
        }
    }
}

fn move_selection(current: usize, count: usize, backwards: bool) -> usize {
    if count == 0 {
        return 0;
    }
    let current = current.min(count - 1);
    if backwards {
        (current + count - 1) % count
    } else {
        (current + 1) % count
    }
}

#[component]
pub(super) fn CommandPaletteModal() -> Element {
    let mut ctx = use_context::<AppCtx>();
    let ops = use_context::<Ops>();
    let mut filter = use_signal(String::new);
    let mut selected = use_signal(|| 0usize);
    let plugins = use_signal(Vec::<Command>::new);

    // Keep keyboard shortcuts working after the focused input is unmounted.
    // Another command may focus a new dialog or search; do not steal that focus.
    let return_focus = use_hook(|| {
        document::eval(
            r#"
            const previous = document.activeElement;
            await dioxus.recv();
            requestAnimationFrame(() => {
                if (document.querySelector('.modal-backdrop')) return;
                if (document.activeElement !== document.body && document.activeElement !== document.documentElement) return;
                (previous?.isConnected ? previous : document.querySelector('.app'))?.focus();
            });
            "#,
        )
    });
    use_drop(move || {
        let _ = return_focus.send(true);
    });

    #[cfg(feature = "desktop")]
    {
        use cobblestone_plugin_host::SharedPluginHost;
        let mut plugins = plugins;
        let host = try_use_context::<SharedPluginHost>();
        use_hook(move || {
            if let Some(host) = host
                && let Ok(host) = host.lock()
            {
                let mut commands = host.list_commands();
                commands.sort_by(|a, b| a.1.cmp(&b.1));
                plugins.set(
                    commands
                        .into_iter()
                        .map(|(id, name)| Command::Plugin { id, name })
                        .collect(),
                );
            }
        });
    }

    let query = filter.read().trim().to_lowercase();
    let has_note = ctx.active_slug.read().is_some();
    let shown: Vec<_> = BuiltinCommand::ALL
        .into_iter()
        .filter(|command| command.available(has_note))
        .map(Command::Builtin)
        .chain(plugins.read().iter().cloned())
        .filter(|command| command.matches(&query))
        .collect();
    let count = shown.len();
    let active = (*selected.read()).min(count.saturating_sub(1));
    let active_id = (count > 0).then(|| format!("command-option-{active}"));
    let keyboard_commands = shown.clone();

    use_effect(move || {
        let _selection = *selected.read();
        let _query = filter.read().clone();
        document::eval(
            "requestAnimationFrame(() => document.querySelector('#command-results [aria-selected=\"true\"]')?.scrollIntoView({block:'nearest'}));",
        );
    });

    rsx! {
        document::Stylesheet { href: CSS }
        div { class: "modal-backdrop", id: "command-palette",
            div {
                class: "command-dialog",
                role: "dialog",
                aria_modal: "true",
                aria_labelledby: "command-title",
                onkeydown: move |event| {
                    if event.is_composing() { return; }
                    match event.key() {
                        Key::Escape => {
                            event.prevent_default();
                            event.stop_propagation();
                            ctx.modal.set(ModalState::None);
                        }
                        Key::Tab => {
                            event.prevent_default();
                            document::eval("const input = document.getElementById('command-query'); const close = document.getElementById('command-close'); (document.activeElement === input ? close : input)?.focus();");
                        }
                        _ => {}
                    }
                },
                header { class: "command-header",
                    h2 { id: "command-title", "Commands" }
                    button {
                        id: "command-close", class: "tb-btn", r#type: "button",
                        onclick: move |_| ctx.modal.set(ModalState::None),
                        "Close"
                    }
                }
                input {
                    id: "command-query", class: "modal-input", r#type: "text",
                    role: "combobox", aria_label: "Find a command",
                    aria_controls: "command-results", aria_expanded: "true",
                    aria_autocomplete: "list", aria_activedescendant: active_id,
                    autocomplete: "off", placeholder: "Find a command…", value: "{filter}",
                    onmounted: move |event| {
                        spawn(async move { let _ = event.data().set_focus(true).await; });
                    },
                    oninput: move |event| { selected.set(0); filter.set(event.value()); },
                    onkeydown: move |event| {
                        if event.is_composing() { return; }
                        match event.key() {
                            Key::ArrowDown | Key::ArrowUp => {
                                event.prevent_default();
                                event.stop_propagation();
                                selected.set(move_selection(active, count, event.key() == Key::ArrowUp));
                            }
                            Key::Enter => {
                                event.prevent_default();
                                event.stop_propagation();
                                if let Some(command) = keyboard_commands.get(active) {
                                    command.run(ctx, ops);
                                }
                            }
                            _ => {}
                        }
                    },
                }
                div { id: "command-results", class: "command-results", role: "listbox", aria_label: "Commands",
                    for (index, command) in shown.into_iter().enumerate() {
                        div {
                            id: "command-option-{index}", class: "command-option",
                            role: "option", aria_selected: index == active,
                            onmouseenter: move |_| selected.set(index),
                            onclick: {
                                let command = command.clone();
                                move |_| command.run(ctx, ops)
                            },
                            span { class: "command-name", "{command.title()}" }
                            if let Some(shortcut) = command.shortcut() {
                                kbd { "{shortcut}" }
                            }
                        }
                    }
                }
                if count == 0 {
                    p { class: "command-empty", role: "status", "No matching commands" }
                }
                footer { class: "command-footer",
                    span { kbd { "↑ ↓" } " to navigate" }
                    span { kbd { "Enter" } " to run" }
                    span { kbd { "Esc" } " to close" }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_wraps_and_handles_empty_or_shortened_results() {
        assert_eq!(move_selection(0, 4, true), 3);
        assert_eq!(move_selection(3, 4, false), 0);
        assert_eq!(move_selection(7, 0, false), 0);
        assert_eq!(move_selection(7, 2, true), 0);
    }

    #[test]
    fn search_finds_builtin_synonyms_and_plugin_ids() {
        assert!(Command::Builtin(BuiltinCommand::NewNote).matches("create note"));
        assert!(Command::Builtin(BuiltinCommand::Projects).matches("vault"));
        #[cfg(feature = "desktop")]
        {
            let plugin = Command::Plugin {
                id: "periodic:today".into(),
                name: "Daily note".into(),
            };
            assert!(plugin.matches("periodic"));
            assert!(!plugin.matches("missing"));
        }
    }
}
