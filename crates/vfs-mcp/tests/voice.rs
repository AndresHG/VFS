//! The MCP additions for voice copilots and AI apps (VFS-55 R10–R12): date filters and order,
//! the combined `search`, and the answering prompt, over a hand-built index.

use std::path::PathBuf;

use serde_json::{json, Value};
use vfs_core::db::{self, ingest};
use vfs_core::Vfs;
use vfs_mcp::Server;

/// 2024-06-01, 2025-06-01 and 2025-09-01, UTC.
const IN_2024: i64 = 1_717_200_000;
const IN_2025: i64 = 1_748_736_000;
const LATE_2025: i64 = 1_756_684_800;

fn request(server: &mut Server, method: &str, params: Value) -> Value {
    let line = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    server.handle_line(&line.to_string()).unwrap()
}

fn call(server: &mut Server, tool: &str, args: Value) -> Value {
    let r = request(
        server,
        "tools/call",
        json!({"name": tool, "arguments": args}),
    );
    assert_ne!(r["result"]["isError"], json!(true), "{r}");
    serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

/// `(temp, data folder, root)`: a folder `Proyecto Faro`, and files 1 `presupuesto-2024.txt`
/// and 2 `presupuesto-2025.txt` in the root, modified in 2024 and 2025, whose texts say
/// «presupuesto»; the 2025 one mentions «proyecto faro». File 3 `presupuesto-final.txt`,
/// modified late in 2025, has no text.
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
    ingest::insert_dir(&tx, root_id, top, "Proyecto Faro", IN_2025).unwrap();
    for (name, mtime) in [
        ("presupuesto-2024.txt", IN_2024),
        ("presupuesto-2025.txt", IN_2025),
        ("presupuesto-final.txt", LATE_2025),
    ] {
        let f = ingest::NewFile {
            name,
            size: 10,
            mtime,
            lossy: false,
        };
        ingest::insert_file(&tx, top, &f).unwrap();
    }
    tx.commit().unwrap();
    drop(conn);
    let texts = [
        (
            1,
            "presupuesto-2024.txt",
            "Presupuesto de la reforma del baño.",
        ),
        (
            2,
            "presupuesto-2025.txt",
            "Presupuesto del proyecto Faro: fase uno.",
        ),
    ];
    for (id, name, text) in texts {
        vfs_content::testing::write_searchable_doc_at(&index, id, top, name, text).unwrap();
    }
    // VFS-55 R1: the AI reads nothing until folders are chosen; these tests let it read all.
    let all = vfs_content::ai_scope::AiScope {
        include: vec![root.to_string_lossy().into_owned()],
        ..Default::default()
    };
    vfs_content::ai_scope::save(&data, &all).unwrap();
    (dir, data, root)
}

fn file_names(hits: &Value) -> Vec<String> {
    hits.as_array()
        .unwrap()
        .iter()
        .map(|h| {
            let p = h["path"].as_str().unwrap();
            p.rsplit(['/', '\\']).next().unwrap().to_owned()
        })
        .collect()
}

/// VFS-55 AC-6: a date filter and newest-first order on names, in one call.
#[test]
fn files_filter_and_sort_by_date() {
    let (_dir, data, _root) = archive();
    let mut server = Server::new(&data);
    let names =
        |server: &mut Server, args: Value| file_names(&call(server, "search_files", args)["hits"]);
    assert_eq!(
        names(
            &mut server,
            json!({"query": "presupuesto", "modified_from": "2025-01-01", "sort": "newest"})
        ),
        ["presupuesto-final.txt", "presupuesto-2025.txt"]
    );
    assert_eq!(
        names(
            &mut server,
            json!({"query": "presupuesto", "modified_to": "2025-01-01"})
        ),
        ["presupuesto-2024.txt"]
    );
    assert_eq!(
        names(
            &mut server,
            json!({"query": "presupuesto", "sort": "oldest"})
        ),
        [
            "presupuesto-2024.txt",
            "presupuesto-2025.txt",
            "presupuesto-final.txt"
        ]
    );
}

/// VFS-55 AC-6b: date filters on content.
#[test]
fn documents_filter_by_date() {
    let (_dir, data, _root) = archive();
    let mut server = Server::new(&data);
    let mut names = |dates: Value| {
        let mut args = json!({"query": "presupuesto"});
        args.as_object_mut()
            .unwrap()
            .extend(dates.as_object().unwrap().clone());
        file_names(&call(&mut server, "search_documents", args)["documents"])
    };
    assert_eq!(
        names(json!({"modified_from": "2025-01-01"})),
        ["presupuesto-2025.txt"]
    );
    assert_eq!(
        names(json!({"modified_to": "2025-01-01"})),
        ["presupuesto-2024.txt"]
    );
}

/// VFS-55 AC-7: one call returns the folder by name and the document by content.
#[test]
fn search_returns_names_and_content() {
    let (_dir, data, root) = archive();
    let mut server = Server::new(&data);
    let r = call(&mut server, "search", json!({"query": "proyecto faro"}));
    let folder = root.join("Proyecto Faro").to_string_lossy().into_owned();
    assert!(
        r["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["path"] == json!(folder) && h["type"] == "folder"),
        "{r}"
    );
    let doc = &r["documents"][0];
    assert!(
        doc["path"]
            .as_str()
            .unwrap()
            .ends_with("presupuesto-2025.txt"),
        "{r}"
    );
    assert_eq!(doc["passages"].as_array().unwrap().len(), 1);
    assert_eq!(r["documents_note"], Value::Null);

    vfs_content::testing::delete_store(&data.join("index.db")).unwrap();
    let r = call(&mut server, "search", json!({"query": "proyecto faro"}));
    assert!(!r["files"].as_array().unwrap().is_empty());
    assert_eq!(r["documents"], json!([]));
    assert!(r["documents_note"].as_str().unwrap().contains("off"));
}

/// VFS-55 AC-8: the prompt is listed and returned, with the question, and calls no model.
#[test]
fn offers_the_answering_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = Server::new(dir.path());
    let init = request(
        &mut server,
        "initialize",
        json!({"protocolVersion": "2025-06-18"}),
    );
    assert!(init["result"]["capabilities"]["prompts"].is_object());
    let list = request(&mut server, "prompts/list", json!({}));
    assert_eq!(
        list["result"]["prompts"][0]["name"],
        "answer_from_my_documents"
    );
    let got = request(
        &mut server,
        "prompts/get",
        json!({"name": "answer_from_my_documents", "arguments": {"question": "¿Dónde está el contrato?"}}),
    );
    let text = got["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap();
    assert!(
        text.contains("search") && text.ends_with("¿Dónde está el contrato?"),
        "{text}"
    );
    let unknown = request(&mut server, "prompts/get", json!({"name": "otro"}));
    assert_eq!(unknown["error"]["code"], -32602);
}

/// VFS-55 AC-12 (R14, R15): passages for several phrasings come once each, best first; within
/// given documents only; and within a budget of characters.
#[test]
fn retrieve_fuses_phrasings_within_documents_and_budget() {
    let (_dir, data, _root) = archive();
    let mut server = Server::new(&data);
    let r = call(
        &mut server,
        "retrieve",
        json!({"queries": ["presupuesto", "reforma del baño"]}),
    );
    let ps = r["passages"].as_array().unwrap();
    let keys: Vec<(i64, i64)> = ps
        .iter()
        .map(|p| {
            (
                p["file_id"].as_i64().unwrap(),
                p["ordinal"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(keys, [(1, 0), (2, 0)], "{r}");
    assert!(ps[0]["path"]
        .as_str()
        .unwrap()
        .ends_with("presupuesto-2024.txt"));
    assert!(ps[0]["text"].as_str().unwrap().contains("reforma"));

    let r = call(
        &mut server,
        "retrieve",
        json!({"query": "presupuesto", "file_ids": [2]}),
    );
    let ids: Vec<i64> = r["passages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["file_id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids, [2]);

    let r = call(
        &mut server,
        "retrieve",
        json!({"query": "presupuesto", "max_chars": 20}),
    );
    assert!(r["chars"].as_u64().unwrap() <= 20, "{r}");
    assert_eq!(r["truncated"], true);
}
