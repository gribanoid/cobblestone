// SPDX-License-Identifier: MIT

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use cobblestone_core::Store;
use serde_json::{Value, json};

struct Server {
    child: Child,
    lines: Receiver<String>,
    id: u64,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn start(vault: &Path, write: bool) -> Self {
        Self::with_flags(vault, if write { &["--allow-write"] } else { &[] })
    }

    fn with_trash(vault: &Path) -> Self {
        Self::with_flags(vault, &["--allow-write", "--allow-delete"])
    }

    fn with_flags(vault: &Path, flags: &[&str]) -> Self {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_cb"));
        cmd.args(["mcp", "--vault"]).arg(vault).args(flags);
        let child = cmd
            .env("CB_DIR", vault.join("unused"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (tx, lines) = mpsc::channel();
        let mut server = Self {
            child,
            lines,
            id: 0,
        };
        let output = server.child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let init = server.request(
            "initialize",
            json!({
                "protocolVersion":"2025-11-25",
                "capabilities":{},
                "clientInfo":{"name":"cb-test","version":"1"}
            }),
        );
        assert!(
            init["result"]["capabilities"]["tools"].is_object(),
            "{init}"
        );
        server.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        server
    }

    fn send(&mut self, message: Value) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{message}").unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        self.send(json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params}));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let line = self
                .lines
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|e| panic!("No response to {method}: {e}"));
            let msg: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(msg["jsonrpc"], "2.0");
            if msg.get("id").is_some() {
                assert_eq!(msg["id"], self.id);
                return msg;
            }
            assert!(msg["method"].is_string(), "{msg}");
        }
    }

    fn tools(&mut self) -> Vec<String> {
        let list = self.request("tools/list", json!({}));
        let mut names: Vec<_> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect();
        names.sort();
        names
    }

    fn call(&mut self, name: &str, args: Value) -> Result<Value, Value> {
        let reply = self.request("tools/call", json!({"name":name,"arguments":args}));
        if reply.get("error").is_some() || reply["result"]["isError"] == true {
            return Err(reply);
        }
        let result = &reply["result"];
        Ok(result.get("structuredContent").cloned().unwrap_or_else(|| {
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
        }))
    }

    fn revision(&mut self, path: &str) -> String {
        self.call("read_note", json!({"path":path})).unwrap()["revision"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn delete(&mut self, path: &str) -> Value {
        let revision = self.revision(path);
        self.call(
            "delete_note",
            json!({"path":path,"expected_revision":revision}),
        )
        .unwrap()
    }
}

#[test]
fn read_only_tools_can_find_and_read_but_cannot_write() {
    let vault = tempfile::tempdir().unwrap();
    let file = vault.path().join("Plan.md");
    let content = "# План\n\nЗадача";
    fs::write(&file, content).unwrap();
    let mut cb = Server::start(vault.path(), false);
    assert_eq!(
        cb.tools(),
        [
            "get_note_links",
            "list_notes",
            "preview_note_change",
            "read_note",
            "search_notes"
        ]
    );
    let list = cb.call("list_notes", json!({})).unwrap();
    assert_eq!(list["notes"][0]["title"], "План");
    let hits = cb.call("search_notes", json!({"query":"задача"})).unwrap();
    assert_eq!(hits["notes"][0]["snippet"], "Задача");
    let path = hits["notes"][0]["path"].as_str().unwrap();
    let note = cb.call("read_note", json!({"path":path})).unwrap();
    assert_eq!(note["content"], content);
    let create = json!({"path":"New.md","content":"new"});
    let update = json!({"path":path,"expected_revision":note["revision"],"content":"replacement"});
    assert!(cb.call("create_note", create).is_err());
    let patch = json!({"path":path,"expected_revision":note["revision"],"old_text":"Задача","new_text":"Готово"});
    assert!(cb.call("patch_note", patch).is_err());
    assert!(cb.call("append_note", update.clone()).is_err());
    assert!(cb.call("update_note", update).is_err());
    assert!(!vault.path().join("New.md").exists());
    assert_eq!(fs::read_to_string(file).unwrap(), content);
}

#[test]
fn missing_vault_is_not_created_or_replaced_with_the_default_project() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing");
    let output = Command::new(env!("CARGO_BIN_EXE_cb"))
        .args(["mcp", "--vault"])
        .arg(&missing)
        .env("CB_DIR", dir.path().join("default"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn paging_is_stable_and_revisions_are_bound_to_the_note_path() {
    let vault = tempfile::tempdir().unwrap();
    for path in ["B.md", "A.md"] {
        fs::write(vault.path().join(path), "Same text").unwrap();
    }
    let mut cb = Server::start(vault.path(), true);
    let result = cb
        .call("list_notes", json!({"limit":1,"offset":1}))
        .unwrap();
    assert_eq!(result["total"], 2);
    assert_eq!(result["notes"][0]["path"], "B.md");
    let hits = cb
        .call("search_notes", json!({"query":"text","limit":1,"offset":1}))
        .unwrap();
    assert_eq!(hits["total"], 2);
    assert_eq!(
        hits["notes"],
        json!([{"path":"B.md","title":"B","snippet":"Same text"}])
    );
    assert!(cb.call("search_notes", json!({"query":"  "})).is_err());
    assert!(cb.call("list_notes", json!({"limit":101})).is_err());
    let note = cb.call("read_note", json!({"path":"A"})).unwrap();
    let args = json!({"path":"B.md","expected_revision":note["revision"],"content":"wrong file"});
    assert!(cb.call("update_note", args).is_err());
    assert_eq!(
        fs::read_to_string(vault.path().join("B.md")).unwrap(),
        "Same text"
    );
}

#[test]
fn writes_are_scoped_and_preserve_existing_and_concurrently_edited_notes() {
    let dir = tempfile::tempdir().unwrap();
    let vault = dir.path().join("vault");
    fs::create_dir_all(vault.join(".cobblestone")).unwrap();
    let mut cb = Server::start(&vault, true);
    assert_eq!(
        cb.tools(),
        [
            "append_note",
            "create_note",
            "get_note_links",
            "list_notes",
            "patch_note",
            "preview_note_change",
            "read_note",
            "search_notes",
            "update_note"
        ]
    );
    let path = "Работа/План.md";
    let create = |path: &str, content: &str| json!({"path":path,"content":content});
    let created = cb
        .call("create_note", create(path, "# План\n\nЧерновик"))
        .unwrap();
    assert!(cb.call("create_note", create(path, "duplicate")).is_err());
    let note = cb.call("read_note", json!({"path":path})).unwrap();
    assert_eq!(note["content"], "# План\n\nЧерновик");
    assert_eq!(note["revision"], created["revision"]);
    let update =
        |revision: &Value| json!({"path":path,"content":"Готово","expected_revision":revision});
    let saved = cb.call("update_note", update(&note["revision"])).unwrap();
    assert_ne!(saved["revision"], note["revision"]);
    assert_eq!(fs::read_to_string(vault.join(path)).unwrap(), "Готово");
    fs::write(vault.join(path), "Внешняя правка").unwrap();
    assert!(cb.call("update_note", update(&saved["revision"])).is_err());
    assert_eq!(
        fs::read_to_string(vault.join(path)).unwrap(),
        "Внешняя правка"
    );

    for rejected in ["../outside.md", ".cobblestone/hidden.md"] {
        let file = vault.join(rejected);
        assert!(
            cb.call("create_note", create(rejected, "forbidden"))
                .is_err()
        );
        assert!(!file.exists());
        fs::write(&file, "private").unwrap();
        assert!(cb.call("read_note", json!({"path":rejected})).is_err());
    }
    let private = cb.call("search_notes", json!({"query":"private"})).unwrap();
    assert_eq!(private["notes"], json!([]));
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(dir.path(), vault.join("linked")).unwrap();
        let link = "linked/outside.md";
        assert!(cb.call("read_note", json!({"path":link})).is_err());
        assert!(
            cb.call("create_note", create("linked/New.md", "no"))
                .is_err()
        );
        assert!(!dir.path().join("New.md").exists());
    }
}

#[test]
fn patch_requires_a_unique_match_and_append_preserves_exact_text() {
    let vault = tempfile::tempdir().unwrap();
    let path = "План.md";
    let file = vault.path().join(path);
    let initial = "# План\r\n\r\nзадача ааа\r\nзадача 2\r\n";
    fs::write(&file, initial).unwrap();
    let mut cb = Server::start(vault.path(), true);
    let initial_revision = cb.revision(path);
    let patch = |old: &str| {
        json!({
            "path":path, "expected_revision":initial_revision, "old_text":old, "new_text":"готово"
        })
    };
    for invalid in ["", "нет", "задача", "аа"] {
        assert!(
            cb.call("patch_note", patch(invalid)).is_err(),
            "{invalid:?}"
        );
    }
    assert_eq!(fs::read_to_string(&file).unwrap(), initial);
    let saved = cb.call("patch_note", patch("задача 2")).unwrap();
    assert_eq!(saved["path"], path);
    assert_ne!(saved["revision"], initial_revision);
    assert_eq!(saved["revision"], cb.revision(path));
    assert!(cb.call("patch_note", patch("задача ааа")).is_err());
    let append = |revision: &Value| {
        json!({
            "path":path, "expected_revision":revision, "content":"\n  + строка 🪨  "
        })
    };
    let appended = cb.call("append_note", append(&saved["revision"])).unwrap();
    assert_eq!(appended["path"], path);
    assert_ne!(appended["revision"], saved["revision"]);
    assert_eq!(appended["revision"], cb.revision(path));
    assert!(cb.call("append_note", append(&saved["revision"])).is_err());
    assert_eq!(
        fs::read_to_string(file).unwrap(),
        "# План\r\n\r\nзадача ааа\r\nготово\r\n\n  + строка 🪨  "
    );
}

#[test]
fn trash_requires_both_flags_even_for_direct_tool_calls() {
    let vault = tempfile::tempdir().unwrap();
    let store = Store::with_root(vault.path().to_owned()).unwrap();
    store.create("Active", "keep").unwrap();
    store.create("Old", "deleted").unwrap();
    let entry = store.trash_note("Old").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_cb"))
        .args(["mcp", "--vault"])
        .arg(vault.path())
        .arg("--allow-delete")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--allow-write"));
    for write in [false, true] {
        let mut cb = Server::start(vault.path(), write);
        let revision = cb.revision("Active.md");
        let args = json!({"path":"Active.md","expected_revision":revision});
        assert!(cb.call("delete_note", args).is_err());
        assert!(cb.call("list_trash", json!({})).is_err());
        assert!(
            cb.call("restore_note", json!({"trash_id":entry.id}))
                .is_err()
        );
        assert_eq!(store.read("Active").unwrap(), "keep");
        assert!(!store.exists("Old"));
    }
    assert_eq!(store.list_trash().unwrap(), [entry]);
}

#[test]
fn deleted_notes_survive_restart_and_restore_only_to_a_free_path() {
    let vault = tempfile::tempdir().unwrap();
    let store = Store::with_root(vault.path().to_owned()).unwrap();
    let path = "Задачи/План.md";
    let text = "# Проект\r\n\r\nЧерновик 🪨\r\n";
    store.create("Задачи/План", text).unwrap();
    let mut cb = Server::with_trash(vault.path());
    let tools = cb.tools();
    for name in ["delete_note", "list_trash", "restore_note"] {
        assert!(tools.iter().any(|tool| tool == name));
    }
    let first = cb.delete(path);
    assert_eq!(first["path"], path);
    assert!(first["deleted_at"].as_i64().unwrap() > 0);
    assert!(!first["trash_id"].as_str().unwrap().is_empty());
    assert!(!store.exists("Задачи/План"));
    assert!(cb.call("read_note", json!({"path":path})).is_err());
    assert_eq!(
        cb.call("search_notes", json!({"query":"Черновик"}))
            .unwrap()["total"],
        0
    );
    drop(cb);

    let mut cb = Server::with_trash(vault.path());
    let trash = cb.call("list_trash", json!({})).unwrap();
    assert_eq!(trash["notes"][0]["trash_id"], first["trash_id"]);
    assert_eq!(trash["notes"][0]["path"], path);
    assert_eq!(trash["notes"][0]["deleted_at"], first["deleted_at"]);
    assert_eq!(trash["total"], 1);
    let restore = json!({"trash_id":first["trash_id"]});
    store.create("Задачи/План", "new").unwrap();
    assert!(cb.call("restore_note", restore.clone()).is_err());
    assert_eq!(store.read("Задачи/План").unwrap(), "new");
    let second = cb.delete(path);
    assert_ne!(second["trash_id"], first["trash_id"]);
    assert!(cb.call("list_trash", json!({"limit":0})).is_err());
    let page = cb
        .call("list_trash", json!({"limit":1,"offset":1}))
        .unwrap();
    assert_eq!(page["total"], 2);
    assert_eq!(page["offset"], 1);
    assert_eq!(page["notes"].as_array().unwrap().len(), 1);
    let all = cb.call("list_trash", json!({})).unwrap();
    assert_eq!(page["notes"][0], all["notes"][1]);
    let restored = cb.call("restore_note", restore.clone()).unwrap();
    assert_eq!(restored["path"], path);
    assert_eq!(store.read("Задачи/План").unwrap(), text);
    assert!(cb.call("restore_note", restore).is_err());
    let remaining = store.list_trash().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, second["trash_id"]);
}

#[test]
fn trash_excludes_folders_and_attachments_even_with_known_ids() {
    let vault = tempfile::tempdir().unwrap();
    let store = Store::with_root(vault.path().to_owned()).unwrap();
    store.create("folder/note", "private").unwrap();
    let folder = store.trash_folder("folder").unwrap();
    let path = store.save_attachment(None, "scan.pdf", b"private").unwrap();
    let attachment = store.trash_file(&path).unwrap();
    let mut cb = Server::with_trash(vault.path());
    let trash = cb.call("list_trash", json!({})).unwrap();
    assert_eq!(trash["total"], 0);
    assert_eq!(trash["notes"], json!([]));
    for id in [folder.id.as_str(), attachment.id.as_str(), "../outside"] {
        assert!(cb.call("restore_note", json!({"trash_id":id})).is_err());
    }
    assert_eq!(store.list_trash().unwrap().len(), 2);
    assert!(!vault.path().join("folder").exists());
    assert!(!vault.path().join(path).exists());
}

#[test]
fn deletion_rejects_stale_missing_or_misdirected_revisions() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::with_root(root.path().join("vault")).unwrap();
    store.create("A", "same").unwrap();
    store.create("B", "same").unwrap();
    let mut cb = Server::with_trash(&store.root);
    let revision = cb.revision("A");
    let delete = |path: &str| json!({"path":path,"expected_revision":revision});
    assert!(cb.call("delete_note", json!({"path":"A.md"})).is_err());
    let mut permanent = delete("A.md");
    permanent["permanent"] = json!(true);
    assert!(cb.call("delete_note", permanent).is_err());
    assert_eq!(store.read("A").unwrap(), "same");
    assert!(cb.call("delete_note", delete("B.md")).is_err());
    store.write("A", "external edit").unwrap();
    assert!(cb.call("delete_note", delete("A.md")).is_err());
    assert_eq!(store.read("A").unwrap(), "external edit");
    assert_eq!(store.read("B").unwrap(), "same");

    let outside = root.path().join("outside.md");
    fs::write(&outside, "same").unwrap();
    for invalid in ["../outside.md", ".cobblestone/hidden.md", "/outside.md"] {
        assert!(cb.call("delete_note", delete(invalid)).is_err());
    }
    #[cfg(unix)]
    {
        let file = store.root.join("A.md");
        fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(&outside, &file).unwrap();
        assert!(cb.call("delete_note", delete("A.md")).is_err());
        assert!(file.is_symlink());
    }
    assert_eq!(fs::read_to_string(outside).unwrap(), "same");
    assert!(store.list_trash().unwrap().is_empty());
}

#[test]
fn links_report_real_references_in_both_directions_and_page_by_path() {
    let dir = tempfile::tempdir().unwrap();
    let vault = dir.path();
    fs::create_dir(vault.join("Планы")).unwrap();
    fs::write(
        vault.join("Планы/Год.md"),
        "# Цели\n[[Лето#Июнь|план]] [[Лето]] [[Зима]]",
    )
    .unwrap();
    fs::write(vault.join("Входящие.md"), "[[Планы/Год.md#Сроки|дата]]").unwrap();
    fs::write(vault.join("Архив.md"), "[[Цели]]").unwrap();
    fs::write(vault.join("Лето.md"), "# Лето\n\n## Июнь").unwrap();
    fs::write(vault.join("Зима.md"), "# Зима").unwrap();
    fs::write(vault.join("Пример.md"), "`[[Цели]]`").unwrap();
    let mut cb = Server::start(vault, false);
    let links = cb
        .call(
            "get_note_links",
            json!({"path":"Планы/Год.md","offset":1,"limit":1}),
        )
        .unwrap();
    assert_eq!(
        links["backlinks"],
        json!({"notes":[{"path":"Входящие.md","title":"Входящие"}],"total":2,"offset":1})
    );
    assert_eq!(
        links["outgoing"],
        json!({"notes":[{"path":"Лето.md","title":"Лето"}],"total":2,"offset":1})
    );
    for path in ["../outside.md", ".hidden.md", "unknown.md"] {
        assert!(cb.call("get_note_links", json!({"path":path})).is_err());
    }
}

#[test]
fn excerpts_preserve_line_endings_and_track_the_whole_note_revision() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Log.md");
    let original = "# Дневник\r\n\r\nПлан 🪨\nИтог";
    fs::write(&file, original).unwrap();
    let mut cb = Server::start(dir.path(), true);
    let full = cb.call("read_note", json!({"path":"Log.md"})).unwrap();
    assert_eq!(full["content"], original);
    let first = cb
        .call("read_note", json!({"path":"Log.md","limit":1}))
        .unwrap();
    assert_eq!(first["content"], "# Дневник\r\n");
    assert_eq!(first["start_line"], 1);
    assert_eq!(first["total_lines"], 4);
    let middle = cb
        .call(
            "read_note",
            json!({"path":"Log.md","start_line":first["next_line"],"limit":2}),
        )
        .unwrap();
    assert_eq!(middle["content"], "\r\nПлан 🪨\n");
    assert_eq!(middle["revision"], full["revision"]);
    let last = cb
        .call(
            "read_note",
            json!({"path":"Log.md","start_line":middle["next_line"]}),
        )
        .unwrap();
    assert_eq!(last["content"], "Итог");
    assert_eq!(last.get("next_line"), Some(&Value::Null));

    for (line, limit) in [(0, 1), (5, 1), (1, 0), (1, 501)] {
        assert!(
            cb.call(
                "read_note",
                json!({"path":"Log.md","start_line":line,"limit":limit})
            )
            .is_err()
        );
    }
    let changed = format!("{original}!");
    fs::write(&file, &changed).unwrap();
    let patch = json!({"path":"Log.md","expected_revision":middle["revision"],"old_text":"План","new_text":"Цели"});
    assert!(cb.call("patch_note", patch).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), changed);

    fs::write(&file, "").unwrap();
    let empty = cb
        .call("read_note", json!({"path":"Log.md","start_line":1}))
        .unwrap();
    assert_eq!(empty["content"], "");
    assert_eq!(empty["total_lines"], 0);
    assert_eq!(empty.get("next_line"), Some(&Value::Null));
}

#[test]
fn aliases_on_case_insensitive_volumes_preserve_the_real_path_and_backlinks() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::with_root(dir.path().to_owned()).unwrap();
    store.create("Work/Plan", "Draft").unwrap();
    store.create("Index", "[[Work/Plan]]").unwrap();
    let mut cb = Server::with_trash(dir.path());
    let path = "Work/Plan.md";
    let alias = "work/plan.md";
    if !dir.path().join(alias).exists() {
        assert!(cb.call("read_note", json!({"path":alias})).is_err());
        return;
    }
    let note = cb.call("read_note", json!({"path":alias})).unwrap();
    assert_eq!(note["path"], path);
    assert_eq!(note["revision"], cb.revision(path));
    let graph = cb.call("get_note_links", json!({"path":alias})).unwrap();
    assert_eq!(graph["backlinks"]["notes"][0]["path"], "Index.md");
    let change = json!({"path":alias,"expected_revision":note["revision"],"content":"!"});
    let saved = cb.call("append_note", change).unwrap();
    assert_eq!(saved["path"], path);
    let deleted = cb.delete(alias);
    assert_eq!(deleted["path"], path);
    cb.call("restore_note", json!({"trash_id":deleted["trash_id"]}))
        .unwrap();
    assert_eq!(store.read("Work/Plan").unwrap(), "Draft!");
    assert!(
        store
            .list_notes()
            .unwrap()
            .iter()
            .any(|note| note.name == "Work/Plan")
    );
    let created = cb
        .call("create_note", json!({"path":"work/New.md","content":"New"}))
        .unwrap();
    assert_eq!(created["path"], "Work/New.md");
    assert_eq!(created["revision"], cb.revision("Work/New"));
}

#[test]
fn preview_is_read_only_and_applying_requires_explicit_move_access() {
    let dir = tempfile::tempdir().unwrap();
    let vault = dir.path();
    fs::write(vault.join("Plan.md"), "Draft").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_cb"))
        .args(["mcp", "--vault"])
        .arg(vault)
        .arg("--allow-move")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--allow-write"));

    for flags in [
        &[][..],
        &["--allow-write"],
        &["--allow-write", "--allow-delete"],
    ] {
        let mut cb = Server::with_flags(vault, flags);
        assert!(!cb.tools().iter().any(|name| name == "apply_note_change"));
        let mut args = json!({"path":"Plan.md","folder":"Archive/2026"});
        let preview = cb.call("preview_note_change", args.clone()).unwrap();
        assert_eq!(preview["path"], "Plan.md");
        assert_eq!(preview["new_path"], "Archive/2026/Plan.md");
        assert_eq!(preview["updates"], json!([]));
        args["expected_revision"] = preview["revision"].clone();
        args["update_links"] = json!(false);
        assert!(cb.call("apply_note_change", args).is_err());
    }
    assert_eq!(fs::read_to_string(vault.join("Plan.md")).unwrap(), "Draft");
    assert!(!vault.join("Archive").exists());
}

#[test]
fn rename_rejects_stale_or_forged_plans_and_rewrites_reviewed_links() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::with_root(dir.path().to_owned()).unwrap();
    store
        .create("Работа/План", "# План\n\n## Сроки\nСегодня")
        .unwrap();
    let link = "[[Работа/План.md#Сроки|дата]]";
    store.create("Index", link).unwrap();
    let mut cb = Server::with_flags(dir.path(), &["--allow-write", "--allow-move"]);
    assert!(!cb.tools().iter().any(|name| name == "delete_note"));
    let request = json!({"path":"Работа/План.md","title":"Проект"});
    let preview = cb.call("preview_note_change", request.clone()).unwrap();
    let rewritten = "[[Работа/Проект.md#Сроки|дата]]";
    assert_eq!(
        preview["updates"],
        json!([{
            "path":"Index.md", "edits":[{"before":link, "after":rewritten, "count":1}]
        }])
    );
    let mut args = request.clone();
    args["expected_revision"] = preview["revision"].clone();
    assert!(cb.call("apply_note_change", args.clone()).is_err());
    args["update_links"] = json!(true);
    for (field, value) in [
        ("expected_revision", json!(cb.revision("Работа/План.md"))),
        ("title", json!("Другой")),
        ("updates", json!([])),
    ] {
        let mut invalid = args.clone();
        invalid[field] = value;
        assert!(cb.call("apply_note_change", invalid).is_err(), "{field}");
    }
    let external = format!("New text\r\n{link}");
    store.write("Index", &external).unwrap();
    assert!(cb.call("apply_note_change", args.clone()).is_err());
    assert_eq!(store.read("Index").unwrap(), external);
    assert!(store.exists("Работа/План"));
    assert!(!store.exists("Работа/Проект"));
    args["expected_revision"] =
        cb.call("preview_note_change", request).unwrap()["revision"].clone();
    let applied = cb.call("apply_note_change", args).unwrap();
    assert_eq!(applied["path"], "Работа/Проект.md");
    assert_eq!(applied["revision"], cb.revision("Работа/Проект.md"));
    assert!(!store.exists("Работа/План"));
    assert_eq!(
        store.read("Работа/Проект").unwrap(),
        "# Проект\n\n## Сроки\nСегодня"
    );
    assert_eq!(
        store.read("Index").unwrap(),
        format!("New text\r\n{rewritten}")
    );
}

#[test]
fn moving_to_root_can_leave_links_untouched_and_rejects_invalid_paths() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::with_root(dir.path().join("vault")).unwrap();
    store.create("Work/Plan", "Original").unwrap();
    store.create("Index", "[[Work/Plan]]").unwrap();
    store.create(".hidden/Plan", "Secret").unwrap();
    let mut cb = Server::with_flags(&store.root, &["--allow-write", "--allow-move"]);
    for invalid in [
        json!({"path":"Work/Plan"}),
        json!({"path":"Work/Plan","title":"New","folder":"Archive"}),
        json!({"path":"Work/Plan","title":"Folder/New"}),
        json!({"path":"Work/Plan","title":".private"}),
        json!({"path":"Work/Plan","folder":".hidden"}),
        json!({"path":"Work/Plan","folder":"../escape"}),
        json!({"path":"Work/Plan","folder":"/outside"}),
        json!({"path":"Work/Plan","folder":"a\\b"}),
        json!({"path":".hidden/Plan","folder":""}),
    ] {
        assert!(
            cb.call("preview_note_change", invalid.clone()).is_err(),
            "{invalid}"
        );
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(dir.path(), store.root.join("linked")).unwrap();
        assert!(
            cb.call(
                "preview_note_change",
                json!({"path":"Work/Plan","folder":"linked"})
            )
            .is_err()
        );
    }
    let mut args = json!({"path":"Work/Plan.md","folder":""});
    let preview = cb.call("preview_note_change", args.clone()).unwrap();
    assert_eq!(preview["new_path"], "Plan.md");
    assert_eq!(preview["updates"][0]["path"], "Index.md");
    args["expected_revision"] = preview["revision"].clone();
    args["update_links"] = json!(false);
    let moved = cb.call("apply_note_change", args).unwrap();
    assert_eq!(moved["path"], "Plan.md");
    assert_eq!(moved["revision"], cb.revision("Plan.md"));
    assert_eq!(store.read("Plan").unwrap(), "Original");
    assert_eq!(store.read("Index").unwrap(), "[[Work/Plan]]");
    assert_eq!(store.read(".hidden/Plan").unwrap(), "Secret");
}

#[cfg(unix)]
#[test]
fn plan_excludes_updates_to_paths_inaccessible_to_the_client() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("Plan.md"), "# Plan").unwrap();
    fs::write(dir.path().join("private:note.md"), "[[Plan]]").unwrap();
    let mut cb = Server::with_flags(dir.path(), &["--allow-write", "--allow-move"]);
    let mut args = json!({"path":"Plan.md","title":"New"});
    assert!(cb.call("preview_note_change", args.clone()).is_err());
    args["expected_revision"] = json!("invalid");
    args["update_links"] = json!(true);
    assert!(cb.call("apply_note_change", args).is_err());
    assert_eq!(
        fs::read_to_string(dir.path().join("private:note.md")).unwrap(),
        "[[Plan]]"
    );
    assert!(dir.path().join("Plan.md").exists());
}
