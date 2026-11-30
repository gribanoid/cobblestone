// SPDX-License-Identifier: MIT

use std::path::{Path, PathBuf};

use cobblestone_core::{ProjectEntry, ProjectsConfig, Store};
use cobblestone_plugin_host::SharedPluginHost;
use dioxus::prelude::*;

use crate::{App, SharedBackend, backend::DirectStore};

type Workspace = (SharedBackend, SharedPluginHost);

#[derive(Clone, PartialEq)]
struct VaultChoices {
    projects: Vec<ProjectEntry>,
    last_opened: Option<String>,
    default_root: Option<PathBuf>,
    error: Option<String>,
}

impl VaultChoices {
    fn load(startup_error: Option<String>) -> Self {
        let config = ProjectsConfig::load();
        let error = startup_error.or_else(|| config.as_ref().err().map(ToString::to_string));
        let ProjectsConfig {
            mut projects,
            last_opened,
        } = config.unwrap_or_default();
        projects.sort_by_key(|entry| Some(&entry.name) != last_opened.as_ref());
        Self {
            projects,
            last_opened,
            default_root: Store::default_vault_root().ok(),
            error,
        }
    }
}

enum Startup {
    Choose(VaultChoices),
    Open(Workspace),
}

#[component]
pub(crate) fn DesktopApp() -> Element {
    let mut workspace = use_signal(|| {
        let chosen = std::env::var_os("CB_DIR").map(|path| {
            let store = Store::with_root(path.into()).map_err(|e| e.to_string())?;
            DirectStore::shared_with_plugins(store)
        });
        match chosen {
            Some(Ok(workspace)) => Startup::Open(workspace),
            Some(Err(error)) => Startup::Choose(VaultChoices::load(Some(error))),
            None => Startup::Choose(VaultChoices::load(None)),
        }
    });
    match &*workspace.read() {
        Startup::Open((backend, host)) => {
            provide_context(backend.clone());
            provide_context(host.clone());
            rsx! { App {} }
        }
        Startup::Choose(choices) => rsx! {
            VaultChooser {
                choices: choices.clone(),
                on_select: move |choice| {
                    workspace.set(Startup::Open(open_vault(choice)?));
                    Ok(())
                },
            }
        },
    }
}

pub(crate) async fn pick_folder(initial: Option<&Path>) -> Option<PathBuf> {
    let window = dioxus::desktop::window();
    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title("Choose a vault folder")
        .set_parent(&*window.window);
    if let Some(path) = initial.filter(|path| path.is_dir()) {
        dialog = dialog.set_directory(path);
    }
    dialog
        .pick_folder()
        .await
        .map(|folder| folder.path().to_owned())
}

enum VaultChoice {
    Default(PathBuf),
    Folder(PathBuf),
}

fn open_vault(choice: VaultChoice) -> Result<Workspace, String> {
    let mut registry = ProjectsConfig::load().map_err(|e| e.to_string())?;
    let path = match choice {
        VaultChoice::Default(root) => Store::with_root(root).map_err(|e| e.to_string())?.root,
        VaultChoice::Folder(path) => path,
    };
    let root = registry.select_folder(&path).map_err(|e| e.to_string())?;
    let workspace = DirectStore::shared_with_plugins(Store { root })?;
    registry.save().map_err(|e| e.to_string())?;
    Ok(workspace)
}

#[component]
fn VaultChooser(
    choices: VaultChoices,
    on_select: Callback<VaultChoice, Result<(), String>>,
) -> Element {
    let VaultChoices {
        projects,
        last_opened,
        default_root,
        error,
    } = choices;
    let mut error = use_signal(|| error);
    let mut picking = use_signal(|| false);
    let mut typed_path = use_signal(String::new);
    let open = use_callback(move |choice| {
        if let Err(message) = on_select.call(choice) {
            error.set(Some(message));
        }
    });
    let default_exists = use_hook(|| default_root.as_deref().is_some_and(Path::is_dir));
    let registered_default = use_hook(|| {
        default_root
            .as_deref()
            .and_then(|path| path.canonicalize().ok())
            .is_some_and(|default| {
                projects
                    .iter()
                    .any(|entry| Path::new(&entry.path) == default)
            })
    });
    let picker_start = default_root
        .as_deref()
        .and_then(Path::parent)
        .map(Path::to_owned);

    use_hook(|| {
        document::eval(
            r#"try {
            document.documentElement.dataset.theme = localStorage.getItem("cb-theme") || "dark";
        } catch (_) {}"#,
        );
    });

    rsx! {
        document::Stylesheet { href: asset!("/assets/main.css") }
        document::Stylesheet { href: asset!("/assets/vault-chooser.css") }
        document::Title { "Choose a vault · Cobblestone" }
        main { class: "vault-picker", aria_labelledby: "vault-picker-heading",
            section { class: "vault-picker-card",
                h1 { id: "vault-picker-heading", "Choose a vault" }
                if !projects.is_empty() {
                    h2 { "Saved vaults" }
                    div { class: "vault-picker-list",
                        for project in projects {
                            button {
                                key: "{project.path}",
                                class: "vault-picker-row",
                                disabled: picking(),
                                onclick: {
                                    let path = PathBuf::from(&project.path);
                                    move |_| open.call(VaultChoice::Folder(path.clone()))
                                },
                                span { class: "vault-picker-copy",
                                    strong { "{project.name}" }
                                    small { "{project.path}" }
                                }
                                if Some(&project.name) == last_opened.as_ref() {
                                    span { class: "vault-picker-last", "Last opened" }
                                }
                            }
                        }
                    }
                }
                div { class: "vault-picker-list",
                    if let Some(root) = default_root && !registered_default {
                        button {
                            class: "vault-picker-row",
                            disabled: picking(),
                            onclick: {
                                let path = root.clone();
                                move |_| open.call(VaultChoice::Default(path.clone()))
                            },
                            crate::icons::IconFolderPlus {}
                            span { class: "vault-picker-copy",
                                strong { if default_exists { "Open default vault" } else { "Create default vault" } }
                                small { "{root.display()}" }
                            }
                        }
                    }
                    button {
                        class: "vault-picker-row",
                        disabled: picking(),
                        onclick: move |_| {
                            if picking() { return; }
                            picking.set(true);
                            let initial = picker_start.clone();
                            spawn(async move {
                                let folder = pick_folder(initial.as_deref()).await;
                                picking.set(false);
                                if let Some(folder) = folder {
                                    open.call(VaultChoice::Folder(folder));
                                }
                            });
                        },
                        crate::icons::IconFolder {}
                        strong { "Choose folder…" }
                    }
                }
                details { class: "vault-picker-path",
                    summary { "Enter folder path" }
                    form {
                        onsubmit: move |e| {
                            e.prevent_default();
                            if !picking() {
                                open.call(VaultChoice::Folder(PathBuf::from(typed_path.peek().as_str())));
                            }
                        },
                        input {
                            aria_label: "Absolute folder path",
                            placeholder: "Absolute folder path",
                            spellcheck: false,
                            autocomplete: "off",
                            disabled: picking(),
                            value: "{typed_path}",
                            oninput: move |e| typed_path.set(e.value()),
                        }
                        button {
                            r#type: "submit", class: "tb-btn",
                            disabled: picking() || typed_path.read().is_empty(),
                            "Open"
                        }
                    }
                }
                if let Some(message) = error.read().as_deref() {
                    p { class: "vault-picker-error", role: "alert", "{message}" }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dioxus::dioxus_core::{ElementId, Mutation};
    use dioxus::html::{
        PlatformEventData, SerializedFormData, SerializedHtmlEventConverter, set_event_converter,
    };
    use std::any::Any;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn chooser_waits_for_selection_and_recovers_after_an_invalid_path() {
        set_event_converter(Box::new(SerializedHtmlEventConverter));
        let temp = tempfile::tempdir().unwrap();
        let default = temp.path().join("CobblestoneVault");
        let registry = Rc::new(RefCell::new(ProjectsConfig::default()));
        let mut dom = VirtualDom::new_with_props(
            |(default, registry): (PathBuf, Rc<RefCell<ProjectsConfig>>)| {
                rsx! {
                    VaultChooser {
                        choices: VaultChoices { projects: vec![], last_opened: None, default_root: Some(default), error: None },
                        on_select: move |choice| {
                            let VaultChoice::Folder(folder) = choice else { panic!("expected the typed folder") };
                            registry.borrow_mut().select_folder(&folder).map(|_| ()).map_err(|e| e.to_string())
                        },
                    }
                }
            },
            (default.clone(), registry.clone()),
        );
        let rendered = dom.rebuild_to_vec();
        let listeners = |event: &str| {
            rendered
                .edits
                .iter()
                .filter_map(|edit| match edit {
                    Mutation::NewEventListener { name, id } if name == event => Some(*id),
                    _ => None,
                })
                .collect::<Vec<ElementId>>()
        };
        assert_eq!(listeners("click").len(), 2);
        assert!(registry.borrow().projects.is_empty());
        assert!(!default.exists());
        let input = listeners("input")[0];
        let submit = listeners("submit")[0];
        let dispatch = |dom: &VirtualDom, name, id, value: &str| {
            let form = SerializedFormData::new(value.to_owned(), vec![]);
            let data = Rc::new(PlatformEventData::new(Box::new(form))) as Rc<dyn Any>;
            dom.runtime().handle_event(name, Event::new(data, true), id);
        };
        dispatch(&dom, "input", input, "relative");
        dispatch(&dom, "submit", submit, "");
        let update = dom.render_immediate_to_vec();
        assert!(update.edits.iter().any(|edit| matches!(edit, Mutation::CreateTextNode { value, .. } if value == "Enter an absolute folder path")));
        dispatch(&dom, "input", input, temp.path().to_str().unwrap());
        dispatch(&dom, "submit", submit, "");
        assert_eq!(registry.borrow().projects.len(), 1);
        assert!(!default.exists());
    }
}
