// SPDX-License-Identifier: MIT

use super::*;
use tempfile::TempDir;

fn vault() -> (TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::with_root(dir.path().join("vault")).unwrap();
    (dir, store)
}

fn rename(title: &str) -> NoteChange {
    NoteChange::Rename {
        title: title.into(),
    }
}

fn move_to(folder: &str) -> NoteChange {
    NoteChange::Move {
        folder: Some(folder.into()),
    }
}

#[test]
fn rename_preserves_aliases_line_endings_and_self_references() {
    let (_dir, store) = vault();
    let source = "# Планы\r\n\r\n[[Планы#^шаг|сюда]] и [[#Даты]]\r\n";
    let incoming = "🪨 [[Work/Old.md#Даты|Сроки]]\r\n[[Планы]] и [[Планы]]\r\n";
    store.create("Work/Old", source).unwrap();
    store.create("Index", incoming).unwrap();
    let preview = store
        .preview_note_change("Work/Old", &rename("Новый"))
        .unwrap();
    assert_eq!(preview.to, "Work/Новый");
    assert_eq!(preview.updates.len(), 2);
    let links = preview
        .updates
        .iter()
        .find(|note| note.slug == "Index")
        .unwrap();
    assert_eq!(links.edits.len(), 2);
    assert_eq!(links.edits[1].count, 2);
    assert_eq!(store.read("Work/Old").unwrap(), source);
    assert_eq!(store.read("Index").unwrap(), incoming);
    assert!(!store.exists("Work/Новый"));

    let slug = store.apply_note_change(&preview, true).unwrap();
    assert_eq!(slug, "Work/Новый");
    assert!(!store.exists("Work/Old"));
    assert_eq!(
        store.read(&slug).unwrap(),
        "# Новый\r\n\r\n[[Новый#^шаг|сюда]] и [[#Даты]]\r\n"
    );
    assert_eq!(
        store.read("Index").unwrap(),
        "🪨 [[Work/Новый.md#Даты|Сроки]]\r\n[[Новый]] и [[Новый]]\r\n"
    );
}

#[test]
fn renaming_a_heading_without_changing_the_filename_keeps_the_same_note() {
    let (_dir, store) = vault();
    store.create("Plan", "# Old title\r\nBody").unwrap();
    store.create("Index", "[[Old title]] [[Plan]]").unwrap();
    let preview = store.preview_note_change("Plan", &rename("Plan")).unwrap();
    assert_eq!(preview.from, preview.to);
    assert_eq!(store.apply_note_change(&preview, true).unwrap(), "Plan");
    assert_eq!(store.read("Plan").unwrap(), "# Plan\r\nBody");
    assert_eq!(store.read("Index").unwrap(), "[[Plan]] [[Plan]]");
}

#[test]
fn a_link_delimiter_cannot_split_a_rewritten_target_into_a_heading() {
    let (_dir, store) = vault();
    store.create("Plan", "# Plan").unwrap();
    store.create("Index", "[[Plan#Dates]]").unwrap();
    let preview = store
        .preview_note_change("Plan", &rename("Plan #2"))
        .unwrap();
    assert!(store.apply_note_change(&preview, true).is_err());
    assert_eq!(store.read("Plan").unwrap(), "# Plan");
    assert_eq!(store.read("Index").unwrap(), "[[Plan#Dates]]");
    assert!(!store.exists("Plan #2"));
    store.apply_note_change(&preview, false).unwrap();
    assert_eq!(store.read("Plan #2").unwrap(), "# Plan #2");
    assert_eq!(store.read("Index").unwrap(), "[[Plan#Dates]]");
}

#[test]
fn moving_only_rewrites_explicit_targets_when_names_and_titles_are_ambiguous() {
    let (_dir, store) = vault();
    store.create("A/Plan", "# Shared").unwrap();
    store.create("B/Plan", "# Shared").unwrap();
    store
        .create("Index", "[[Shared]] [[Plan]] [[A/Plan]] [[B/Plan]]")
        .unwrap();
    let preview = store
        .preview_note_change("A/Plan", &move_to("Archive/2026"))
        .unwrap();
    assert_eq!(preview.updates.len(), 1);
    assert_eq!(preview.updates[0].edits.len(), 1);
    assert!(!store.root.join("Archive").exists());

    store.apply_note_change(&preview, true).unwrap();
    assert_eq!(store.read("Archive/2026/Plan").unwrap(), "# Shared");
    assert_eq!(store.read("B/Plan").unwrap(), "# Shared");
    assert_eq!(
        store.read("Index").unwrap(),
        "[[Shared]] [[Plan]] [[Archive/2026/Plan]] [[B/Plan]]"
    );
}

#[test]
fn opting_out_keeps_all_links_during_rename_and_move() {
    let (_dir, store) = vault();
    store.create("Old", "# Old\n\n[[Old]]").unwrap();
    let index = "[[Old]] [[New]]";
    store.create("Index", index).unwrap();
    let preview = store.preview_note_change("Old", &rename("New")).unwrap();
    assert!(!preview.updates.is_empty());
    store.apply_note_change(&preview, false).unwrap();
    let renamed = "# New\n\n[[Old]]";
    assert_eq!(store.read("New").unwrap(), renamed);
    assert_eq!(store.read("Index").unwrap(), index);
    store.create("Folder/Copy", "[[Folder/Copy#Top]]").unwrap();
    let preview = store
        .preview_note_change("Folder/Copy", &NoteChange::Move { folder: None })
        .unwrap();
    assert!(!preview.updates.is_empty());
    store.apply_note_change(&preview, false).unwrap();
    assert_eq!(store.read("Copy").unwrap(), "[[Folder/Copy#Top]]");
}

#[test]
fn stale_source_or_backlink_prevents_any_edits() {
    let (_dir, store) = vault();
    store.create("Plan", "# Plan").unwrap();
    store.create("Index", "[[Plan]]").unwrap();
    let preview = store.preview_note_change("Plan", &rename("Next")).unwrap();
    store.write("Plan", "# Plan\nNew draft").unwrap();
    assert!(store.apply_note_change(&preview, true).is_err());
    assert_eq!(store.read("Index").unwrap(), "[[Plan]]");
    assert_eq!(store.read("Plan").unwrap(), "# Plan\nNew draft");
    assert!(!store.exists("Next"));

    let preview = store.preview_note_change("Plan", &rename("Next")).unwrap();
    store.write("Index", "[[Plan]]\nExternal edit").unwrap();
    assert!(store.apply_note_change(&preview, true).is_err());
    assert_eq!(store.read("Plan").unwrap(), "# Plan\nNew draft");
    assert_eq!(store.read("Index").unwrap(), "[[Plan]]\nExternal edit");
    assert!(!store.exists("Next"));

    let preview = store.preview_note_change("Plan", &rename("Next")).unwrap();
    store.create("New link", "[[Plan]]").unwrap();
    assert!(store.apply_note_change(&preview, true).is_err());
    assert_eq!(store.read("New link").unwrap(), "[[Plan]]");
    assert!(!store.exists("Next"));
}

#[test]
fn forged_edit_or_destination_cannot_redirect_a_preview() {
    let (_dir, store) = vault();
    store.create("Plan", "# Plan").unwrap();
    store.create("Index", "[[Plan]]").unwrap();
    store.create("Other", "untouched").unwrap();
    let preview = store.preview_note_change("Plan", &rename("New")).unwrap();
    let mut changed = preview.clone();
    changed.updates[0].edits[0].after = "Injected text".into();
    assert!(store.apply_note_change(&changed, true).is_err());
    let mut redirected = preview.clone();
    redirected.updates[0].slug = "Other".into();
    assert!(store.apply_note_change(&redirected, true).is_err());
    let mut wrong_target = preview;
    wrong_target.to = "../outside".into();
    assert!(store.apply_note_change(&wrong_target, false).is_err());
    assert_eq!(store.read("Plan").unwrap(), "# Plan");
    assert_eq!(store.read("Index").unwrap(), "[[Plan]]");
    assert_eq!(store.read("Other").unwrap(), "untouched");
    assert!(!store.exists("New"));
}

#[test]
fn destination_created_after_preview_is_never_overwritten() {
    let (_dir, store) = vault();
    store.create("Plan", "draft").unwrap();
    store.create("Index", "[[Plan]]").unwrap();
    let change = move_to("Done");
    let preview = store.preview_note_change("Plan", &change).unwrap();
    store.create("Done/Plan", "other note").unwrap();
    assert!(store.preview_note_change("Plan", &change).is_err());
    assert!(store.apply_note_change(&preview, true).is_err());
    assert_eq!(store.read("Plan").unwrap(), "draft");
    assert_eq!(store.read("Index").unwrap(), "[[Plan]]");
    assert_eq!(store.read("Done/Plan").unwrap(), "other note");
}

#[test]
fn read_only_reference_aborts_before_moving_or_publishing_changes() {
    let (_dir, store) = vault();
    store.create("Plan", "# Plan").unwrap();
    store.create("A", "[[Plan]]").unwrap();
    store.create("Z", "[[Plan]]").unwrap();
    let preview = store.preview_note_change("Plan", &rename("New")).unwrap();
    let path = store.root.join("Z.md");
    let original = fs::metadata(&path).unwrap().permissions();
    let mut locked = original.clone();
    locked.set_readonly(true);
    fs::set_permissions(&path, locked).unwrap();
    let result = store.apply_note_change(&preview, true);
    fs::set_permissions(&path, original).unwrap();
    assert!(result.is_err());
    assert_eq!(store.read("Plan").unwrap(), "# Plan");
    assert!(!store.exists("New"));
    for slug in ["A", "Z"] {
        assert_eq!(store.read(slug).unwrap(), "[[Plan]]");
    }
    assert_eq!(fs::read_dir(&store.root).unwrap().count(), 3);
}

#[test]
fn hidden_and_unsafe_paths_are_rejected() {
    let (dir, store) = vault();
    store.create("Note", "draft").unwrap();
    store.create(".hidden/Secret", "private").unwrap();
    fs::write(dir.path().join("Outside.md"), "outside").unwrap();
    for slug in ["../Outside", ".hidden/Secret", "/absolute", "missing"] {
        assert!(store.preview_note_change(slug, &rename("New")).is_err());
    }
    for change in [
        rename(""),
        rename(".hidden"),
        rename("a/b"),
        move_to("../outside"),
        move_to(".hidden"),
        move_to("/absolute"),
    ] {
        assert!(store.preview_note_change("Note", &change).is_err());
    }
    assert_eq!(store.read("Note").unwrap(), "draft");
    assert_eq!(store.read(".hidden/Secret").unwrap(), "private");
    assert_eq!(
        fs::read_to_string(dir.path().join("Outside.md")).unwrap(),
        "outside"
    );
}

#[cfg(unix)]
#[test]
fn linked_files_and_redirected_destinations_never_touch_external_notes() {
    use std::os::unix::fs::symlink;

    let (dir, store) = vault();
    let outside = dir.path().join("Outside.md");
    fs::write(&outside, "[[Note]]").unwrap();
    symlink(&outside, store.root.join("Linked.md")).unwrap();
    store.create("Note", "draft").unwrap();
    assert!(store.preview_note_change("Linked", &rename("New")).is_err());
    let preview = store
        .preview_note_change("Note", &move_to("Archive"))
        .unwrap();
    assert!(preview.updates.is_empty());
    symlink(dir.path(), store.root.join("Archive")).unwrap();
    assert!(
        store
            .preview_note_change("Note", &move_to("Archive"))
            .is_err()
    );
    assert!(store.apply_note_change(&preview, true).is_err());
    assert_eq!(store.read("Note").unwrap(), "draft");
    assert!(!dir.path().join("Note.md").exists());
    assert_eq!(fs::read_to_string(&outside).unwrap(), "[[Note]]");
}
