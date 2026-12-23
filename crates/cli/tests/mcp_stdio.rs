// SPDX-License-Identifier: MIT

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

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
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_cb"));
        cmd.args(["mcp", "--vault"]).arg(vault);
        if write {
            cmd.arg("--allow-write");
        }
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
}

#[test]
fn read_only_tools_can_find_and_read_but_cannot_write() {
    let vault = tempfile::tempdir().unwrap();
    let file = vault.path().join("Plan.md");
    let content = "# План\n\nЗадача";
    fs::write(&file, content).unwrap();
    let mut cb = Server::start(vault.path(), false);
    assert_eq!(cb.tools(), ["list_notes", "read_note", "search_notes"]);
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
            "create_note",
            "list_notes",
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
