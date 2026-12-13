//! The MCP server end to end through `Server::handle_line` (VFS-54), over an index and a
//! content store built by hand in a temporary data folder.

use std::path::PathBuf;

use serde_json::{json, Value};
use vfs_core::db::{self, ingest};
use vfs_core::Vfs;
use vfs_mcp::Server;

fn request(server: &mut Server, id: i64, method: &str, params: Value) -> Value {
    let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
    server
        .handle_line(&line.to_string())
        .expect("a request is answered")
}

/// A tool's answer: its JSON, or `Err` with its error text.
fn call(server: &mut Server, tool: &str, args: Value) -> Result<Value, String> {
    let r = request(
        server,
        7,
        "tools/call",
        json!({"name": tool, "arguments": args}),
    );
    let result = &r["result"];
    let text = result["content"][0]["text"].as_str().unwrap().to_string();
    if result["isError"] == json!(true) {
        Err(text)
    } else {
        Ok(serde_json::from_str(&text).unwrap())
    }
}

/// A data folder whose index holds `factura-dentista.pdf` and `doc2.txt` in one root, and
/// whose content store holds the text of `doc2.txt`.
fn archive() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let root = dir.path().join("datos");
    let index = data.join("index.db");
    Vfs::open(&index).unwrap().shutdown();
    let mut conn = db::open_rw(&index).unwrap();
    let tx = conn.transaction().unwrap();
    let root_id = ingest::insert_root(&tx, "test", &root.to_string_lossy()).unwrap();
    let top: i64 = tx
        .query_row("SELECT id FROM dirs WHERE root_id = ?1", [root_id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(top, 1, "write_doc stores documents in folder 1");
    for (name, want) in [("factura-dentista.pdf", 1), ("doc2.txt", 2)] {
        let f = ingest::NewFile {
            name,
            size: 10,
            mtime: 1_796_000_000,
            lossy: false,
        };
        assert_eq!(ingest::insert_file(&tx, top, &f).unwrap(), want);
    }
    tx.commit().unwrap();
    drop(conn);
    vfs_content::testing::write_searchable_doc(
        &index,
        2,
        "Presupuesto de la ortodoncia: tres revisiones al año con el dentista de Segovia.",
    )
    .unwrap();
    // VFS-55 R1: the AI reads nothing until folders are chosen; these tests let it read all.
    let all = vfs_content::ai_scope::AiScope {
        include: vec![root.to_string_lossy().into_owned()],
        ..Default::default()
    };
    vfs_content::ai_scope::save(&data, &all).unwrap();
    // VFS-56 R10: tool calls answer only while other AI apps are allowed.
    vfs_mcp::save_settings(&data, &vfs_mcp::McpSettings { allowed: true }).unwrap();
    (dir, data, root)
}

/// VFS-54 AC-1: the handshake, the tool list, a notification and an unknown method.
#[test]
fn speaks_the_protocol() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = Server::new(dir.path());
    let init = request(
        &mut server,
        1,
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}),
    );
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init["result"]["serverInfo"]["name"], "vfs");
    assert_eq!(
        init["result"]["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    assert!(server.handle_line(&note.to_string()).is_none());
    let list = request(&mut server, 2, "tools/list", json!({}));
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "search",
            "retrieve",
            "search_files",
            "search_documents",
            "read_passage",
            "related_documents",
            "index_status",
            "read_document",
            "list_folder",
            "file_info"
        ]
    );
    let unknown = request(&mut server, 3, "resources/list", json!({}));
    assert_eq!(unknown["error"]["code"], -32601);
}

/// VFS-54 AC-3: a name search cites the absolute path; with no index the call is a tool
/// error and the server keeps answering.
#[test]
fn searches_files_by_name() {
    let empty = tempfile::tempdir().unwrap();
    vfs_mcp::save_settings(empty.path(), &vfs_mcp::McpSettings { allowed: true }).unwrap();
    let mut lost = Server::new(empty.path());
    let err = call(&mut lost, "search_files", json!({"query": "factura"})).unwrap_err();
    assert!(err.contains("no index"), "{err}");
    assert!(request(&mut lost, 9, "ping", json!({}))["result"].is_object());

    let (_dir, data, root) = archive();
    let mut server = Server::new(&data);
    let r = call(
        &mut server,
        "search_files",
        json!({"query": "factura dentista"}),
    )
    .unwrap();
    let path = root.join("factura-dentista.pdf");
    assert_eq!(r["hits"][0]["path"], json!(path.to_string_lossy()));
    assert_eq!(r["hits"][0]["type"], "file");
}

/// VFS-54 AC-4: a content search cites the document's path and a passage, meaning is off,
/// and the passage reads back with its path; with content off, both tools say so.
#[test]
fn searches_and_reads_documents() {
    let (_dir, data, root) = archive();
    let mut server = Server::new(&data);
    let r = call(
        &mut server,
        "search_documents",
        json!({"query": "ortodoncia"}),
    )
    .unwrap();
    assert_eq!(r["meaning"], "off");
    let doc = &r["documents"][0];
    let path = root.join("doc2.txt").to_string_lossy().into_owned();
    assert_eq!(doc["path"], json!(path));
    let ordinal = doc["passages"][0]["ordinal"].clone();
    let p = call(
        &mut server,
        "read_passage",
        json!({"file_id": doc["file_id"], "ordinal": ordinal}),
    )
    .unwrap();
    assert_eq!(p["path"], json!(path));
    assert!(p["text"].as_str().unwrap().contains("dentista de Segovia"));

    vfs_content::testing::delete_store(&data.join("index.db")).unwrap();
    for (tool, args) in [
        ("search_documents", json!({"query": "ortodoncia"})),
        ("read_passage", json!({"file_id": 2, "ordinal": 0})),
    ] {
        let err = call(&mut server, tool, args).unwrap_err();
        assert!(err.contains("off"), "{tool}: {err}");
    }
}

/// VFS-54 R10, R9, R11: the status names the root, the files and which sources are on; with
/// search by meaning off, related documents is a tool error and the server keeps answering.
#[test]
fn reports_status_and_refuses_related_without_meaning() {
    let (_dir, data, root) = archive();
    let mut server = Server::new(&data);
    let s = call(&mut server, "index_status", json!({})).unwrap();
    assert_eq!(s["roots"][0]["path"], json!(root.to_string_lossy()));
    assert_eq!(s["files"], 2);
    assert_eq!(
        (&s["content"], &s["meaning"], &s["bookmarks"]),
        (&json!(true), &json!(false), &json!(false))
    );
    let err = call(&mut server, "related_documents", json!({"file_id": 2})).unwrap_err();
    assert!(err.contains("meaning is off"), "{err}");
    assert!(request(&mut server, 9, "ping", json!({}))["result"].is_object());
}

/// VFS-56 AC-6: with «Permitir que otras aplicaciones de IA consulten VFS» off a tool call is
/// an error that says where to turn it on and lists nothing; once on, the same server answers
/// without a restart.
#[test]
fn answers_only_while_allowed() {
    let (_dir, data, _root) = archive();
    vfs_mcp::save_settings(&data, &vfs_mcp::McpSettings::default()).unwrap();
    let mut server = Server::new(&data);
    assert!(request(&mut server, 1, "tools/list", json!({}))["result"]["tools"].is_array());
    let r = request(
        &mut server,
        2,
        "tools/call",
        json!({"name": "search_files", "arguments": {"query": "factura"}}),
    );
    assert_eq!(r["result"]["isError"], true);
    assert_eq!(r["result"]["content"].as_array().unwrap().len(), 1);
    let err = r["result"]["content"][0]["text"].as_str().unwrap();
    assert!(err.contains("Ajustes › Avanzado"), "{err}");
    assert!(r["result"]["structuredContent"].is_null());

    vfs_mcp::save_settings(&data, &vfs_mcp::McpSettings { allowed: true }).unwrap();
    let hits = call(&mut server, "search_files", json!({"query": "factura"})).unwrap();
    assert!(hits.to_string().contains("factura-dentista.pdf"), "{hits}");
}

/// VFS-56 AC-7: the snippet to copy parses as JSON and its command is the executable's path
/// as given, a Windows path's backslashes included.
#[test]
fn the_client_config_names_the_executable() {
    for exe in [
        "/Applications/VFS.app/Contents/MacOS/vfs-desktop",
        r"C:\Users\Ana María\AppData\Local\VFS\vfs-desktop.exe",
    ] {
        let config: Value = serde_json::from_str(&vfs_mcp::client_config(exe)).unwrap();
        assert_eq!(config["mcpServers"]["vfs"]["command"], exe);
        assert_eq!(config["mcpServers"]["vfs"]["args"], json!(["--mcp"]));
    }
}
