//! What the AI may read (VFS-55), through the MCP server over a hand-built index: one root
//! `datos` with `privado` and `privado/publicable` inside, a document in each, and a Word
//! file at the top. The AI reads nothing until folders are chosen (R1).

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use vfs_content::ai_scope::{save, AiScope, ScopeState, SCOPE_FILE};
use vfs_core::db::{self, ingest};
use vfs_core::Vfs;
use vfs_mcp::Server;

fn call(server: &mut Server, tool: &str, args: Value) -> Result<Value, String> {
    let line = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": tool, "arguments": args}});
    let r = server.handle_line(&line.to_string()).unwrap();
    let text = r["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string();
    if r["result"]["isError"] == json!(true) {
        Err(text)
    } else {
        Ok(serde_json::from_str(&text).unwrap())
    }
}

/// `(temp, data folder, root)`. Files: 1 `x.pdf` (top), 2 `w.pdf` (privado), 3 `y.pdf`
/// (privado/publicable), 4 `z.docx` (top); each says «hipoteca».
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
    let privado = ingest::insert_dir(&tx, root_id, top, "privado", 1).unwrap();
    let publicable = ingest::insert_dir(&tx, root_id, privado, "privado/publicable", 1).unwrap();
    let files = [
        (top, "x.pdf"),
        (privado, "w.pdf"),
        (publicable, "y.pdf"),
        (top, "z.docx"),
    ];
    for (dir_id, name) in files {
        let f = ingest::NewFile {
            name,
            size: 10,
            mtime: 1_796_000_000,
            lossy: false,
        };
        ingest::insert_file(&tx, dir_id, &f).unwrap();
    }
    tx.commit().unwrap();
    drop(conn);
    for (id, (dir_id, name)) in files.iter().enumerate() {
        let text = format!("La hipoteca del piso, copia {name}.");
        vfs_content::testing::write_searchable_doc_at(&index, id as i64 + 1, *dir_id, name, &text)
            .unwrap();
    }
    // VFS-56 R10: tool calls answer only while other AI apps are allowed.
    vfs_mcp::save_settings(&data, &vfs_mcp::McpSettings { allowed: true }).unwrap();
    (dir, data, root)
}

fn names(r: &Value) -> Vec<String> {
    let mut v: Vec<String> = r["documents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            Path::new(d["path"].as_str().unwrap())
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    v.sort();
    v
}

/// Chooses the root without `privado`, but with `privado/publicable`, and `types`.
fn narrow(data: &Path, root: &Path, types: &[&str]) {
    let p = |rel: &str| root.join(rel).to_string_lossy().into_owned();
    save(
        data,
        &AiScope {
            include: vec![root.to_string_lossy().into_owned(), p("privado/publicable")],
            exclude: vec![p("privado")],
            types: types.iter().map(|t| t.to_string()).collect(),
            ..AiScope::default()
        },
    )
    .unwrap();
}

/// VFS-55 AC-1, AC-1b, AC-2, AC-4: nothing until chosen (the error says no folder is chosen),
/// the deepest folder wins, types narrow further, a hidden passage is the same error as an
/// unknown one, and a running server honours a change on its next call.
#[test]
fn shows_only_what_the_scope_allows() {
    let (_dir, data, root) = archive();
    let mut server = Server::new(&data);
    let none = call(
        &mut server,
        "search_documents",
        json!({"query": "hipoteca"}),
    )
    .unwrap_err();
    assert!(none.contains("No folder is chosen"), "{none}");
    save(
        &data,
        &AiScope {
            include: vec![root.to_string_lossy().into_owned()],
            ..AiScope::default()
        },
    )
    .unwrap();
    let all = call(
        &mut server,
        "search_documents",
        json!({"query": "hipoteca"}),
    )
    .unwrap();
    assert_eq!(names(&all), ["w.pdf", "x.pdf", "y.pdf", "z.docx"]);

    // Every database of the data folder (the index and the stores); a read touches their
    // shared-memory files, never the databases or their logs.
    let stores = || {
        let mut v: Vec<_> = std::fs::read_dir(&data)
            .unwrap()
            .flatten()
            .filter(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                n.ends_with(".db") || n.ends_with(".db-wal")
            })
            .map(|e| {
                let m = e.metadata().unwrap();
                (e.file_name(), m.len(), m.modified().unwrap())
            })
            .collect();
        v.sort();
        v
    };
    let before = stores();
    narrow(&data, &root, &[]);
    let r = call(
        &mut server,
        "search_documents",
        json!({"query": "hipoteca"}),
    )
    .unwrap();
    assert_eq!(names(&r), ["x.pdf", "y.pdf", "z.docx"]);
    assert_eq!(stores(), before, "a scope change writes no store");
    // VFS-55 AC-12 with R3: retrieve leaves hidden documents out, asked by id too.
    let ids = |r: &Value| -> Vec<i64> {
        let mut v: Vec<i64> = r["passages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["file_id"].as_i64().unwrap())
            .collect();
        v.sort();
        v
    };
    let r = call(&mut server, "retrieve", json!({"query": "hipoteca"})).unwrap();
    assert_eq!(ids(&r), [1, 3, 4]);
    let r = call(
        &mut server,
        "retrieve",
        json!({"query": "hipoteca", "file_ids": [2, 3]}),
    )
    .unwrap();
    assert_eq!(ids(&r), [3]);
    let r = call(
        &mut server,
        "retrieve",
        json!({"query": "hipoteca", "file_ids": [2]}),
    )
    .unwrap();
    assert_eq!(
        ids(&r),
        Vec::<i64>::new(),
        "only hidden ids: nothing, not the archive"
    );
    let hidden = call(
        &mut server,
        "read_passage",
        json!({"file_id": 2, "ordinal": 0}),
    )
    .unwrap_err();
    let unknown = call(
        &mut server,
        "read_passage",
        json!({"file_id": 2, "ordinal": 9}),
    )
    .unwrap_err();
    assert_eq!(hidden.replace(" 0 ", " 9 "), unknown);
    // VFS-55 AC-13: read_document answers a hidden document as an unknown one.
    let hidden = call(&mut server, "read_document", json!({"file_id": 2})).unwrap_err();
    let unknown = call(&mut server, "read_document", json!({"file_id": 99})).unwrap_err();
    assert_eq!(hidden.replace(" 2", " 99"), unknown);
    assert!(call(
        &mut server,
        "read_passage",
        json!({"file_id": 3, "ordinal": 0})
    )
    .is_ok());

    narrow(&data, &root, &["pdf"]);
    let r = call(
        &mut server,
        "search_documents",
        json!({"query": "hipoteca"}),
    )
    .unwrap();
    assert_eq!(names(&r), ["x.pdf", "y.pdf"]);
}

/// VFS-55 AC-3: names and folders stay searchable whatever the scope, and so does the
/// window's own content search.
#[test]
fn names_stay_searchable() {
    let (_dir, data, root) = archive();
    narrow(&data, &root, &["pdf"]);
    let mut server = Server::new(&data);
    let r = call(&mut server, "search_files", json!({"query": "w.pdf"})).unwrap();
    // The VFS window's own content search ignores the AI scope.
    let window = vfs_content::Searcher::open(&data.join("index.db"))
        .unwrap()
        .retrieve(
            &vfs_content::Query::Text("hipoteca".into()),
            &vfs_core::SearchFilters::default(),
            10,
            0,
        )
        .unwrap();
    assert!(window.hits.iter().any(|h| h.name == "w.pdf"));
    assert_eq!(
        r["hits"][0]["path"],
        json!(root.join("privado").join("w.pdf").to_string_lossy())
    );
}

/// VFS-55 AC-9, AC-10: a corrupt scope file hides all content and the status says so; the
/// status reports how many read documents the AI cannot read.
#[test]
fn fails_closed_and_reports_the_scope() {
    let (_dir, data, root) = archive();
    let mut server = Server::new(&data);
    let s = call(&mut server, "index_status", json!({})).unwrap();
    assert_eq!(
        (&s["ai_scope"], &s["ai_hidden_documents"]),
        (&json!("empty"), &json!(4))
    );

    narrow(&data, &root, &[]);
    let s = call(&mut server, "index_status", json!({})).unwrap();
    assert_eq!(
        (&s["ai_scope"], &s["ai_hidden_documents"]),
        (&json!("chosen"), &json!(1))
    );

    std::fs::write(data.join(SCOPE_FILE), b"{\"exclude\": [").unwrap();
    for (tool, args) in [
        ("search_documents", json!({"query": "hipoteca"})),
        ("read_passage", json!({"file_id": 1, "ordinal": 0})),
        ("retrieve", json!({"query": "hipoteca"})),
    ] {
        let err = call(&mut server, tool, args).unwrap_err();
        assert!(err.contains("cannot read the setting"), "{tool}: {err}");
    }
    let s = call(&mut server, "index_status", json!({})).unwrap();
    assert_eq!(s["ai_scope"], "unreadable");
    assert!(call(&mut server, "search_files", json!({"query": "x.pdf"})).is_ok());
}

/// Vectors on one axis for PDFs and another for the Word file, so the PDFs are related.
struct ByType;

impl vfs_semantic::Embedder for ByType {
    fn model(&self) -> vfs_semantic::ModelId {
        vfs_semantic::ModelId {
            name: "by-type",
            dim: 16,
            ..vfs_semantic::LOCAL_MODEL
        }
    }
    fn embed(
        &mut self,
        texts: &[String],
        _query: bool,
        _stop: &std::sync::atomic::AtomicBool,
    ) -> Result<Vec<Vec<f32>>, vfs_semantic::EmbedError> {
        Ok(texts
            .iter()
            .map(|t| {
                let noise = vfs_semantic::worker::fake_vector(t, 16);
                let mut v: Vec<f32> = noise.iter().map(|n| 0.5 + 0.1 * n).collect();
                v[usize::from(t.contains(".docx"))] += 1.0;
                vfs_semantic::quant::normalise(&mut v);
                v
            })
            .collect())
    }
}

/// VFS-55 AC-2 (R3): related documents leave hidden documents out, and a hidden document has
/// no related list, as an unknown one.
#[test]
fn related_documents_hide_what_the_scope_hides() {
    let (_dir, data, root) = archive();
    let index = data.join("index.db");
    // Every document gets vectors; the scope applies when the MCP server answers.
    let sum = vfs_semantic::run(
        &index,
        &ScopeState::All,
        &mut ByType,
        &vfs_semantic::RunOptions::default(),
        &std::sync::atomic::AtomicBool::new(false),
        &mut |_| true,
    )
    .unwrap();
    assert!(sum.complete, "{sum:?}");
    std::fs::write(
        data.join(vfs_semantic::service::SETTINGS_FILE),
        br#"{"enabled": true}"#,
    )
    .unwrap();
    save(
        &data,
        &AiScope {
            include: vec![root.to_string_lossy().into_owned()],
            ..AiScope::default()
        },
    )
    .unwrap();
    let mut server = Server::new(&data);
    let related = |server: &mut Server, id: i64| {
        names(&call(server, "related_documents", json!({"file_id": id})).unwrap())
    };
    assert_eq!(related(&mut server, 1), ["w.pdf", "y.pdf"]);

    narrow(&data, &root, &[]);
    assert_eq!(related(&mut server, 1), ["y.pdf"]);
    assert!(related(&mut server, 2).is_empty());
}

/// VFS-55 AC-16 (R1, R2, D12): «Todas las carpetas llamadas Facturas» shows every folder of that
/// name, one created after the rule too; excluding one of them hides it again, and the deepest
/// rule wins both ways: a named folder inside an excluded one shows, an excluded folder inside a
/// named one does not.
#[test]
fn a_name_rule_includes_every_folder_of_that_name() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let root = dir.path().join("archivo");
    // VFS-56 R10: tool calls answer only while other AI apps are allowed.
    vfs_mcp::save_settings(&data, &vfs_mcp::McpSettings { allowed: true }).unwrap();
    let index = data.join("index.db");
    Vfs::open(&index).unwrap().shutdown();
    let add = |dirs: &[(&str, &str)], first_id: i64| {
        let mut conn = db::open_rw(&index).unwrap();
        let tx = conn.transaction().unwrap();
        let root_id = match tx.query_row("SELECT id FROM roots", [], |r| r.get(0)) {
            Ok(id) => id,
            Err(_) => ingest::insert_root(&tx, "test", &root.to_string_lossy()).unwrap(),
        };
        let top: i64 = tx
            .query_row(
                "SELECT id FROM dirs WHERE root_id = ?1 AND rel_path = ''",
                [root_id],
                |r| r.get(0),
            )
            .unwrap();
        let mut made = Vec::new();
        for (rel, file) in dirs {
            let mut parent = top;
            let mut path = String::new();
            for part in rel.split('/') {
                path = if path.is_empty() {
                    part.to_owned()
                } else {
                    format!("{path}/{part}")
                };
                parent = match tx.query_row(
                    "SELECT id FROM dirs WHERE root_id = ?1 AND rel_path = ?2",
                    (root_id, &path),
                    |r| r.get(0),
                ) {
                    Ok(id) => id,
                    Err(_) => ingest::insert_dir(&tx, root_id, parent, &path, 1).unwrap(),
                };
            }
            let f = ingest::NewFile {
                name: file,
                size: 10,
                mtime: 1_796_000_000,
                lossy: false,
            };
            ingest::insert_file(&tx, parent, &f).unwrap();
            made.push((parent, *file));
        }
        tx.commit().unwrap();
        drop(conn);
        for (i, (dir_id, name)) in made.iter().enumerate() {
            let text = format!("Factura del gas, copia {name}.");
            vfs_content::testing::write_searchable_doc_at(
                &index,
                first_id + i as i64,
                *dir_id,
                name,
                &text,
            )
            .unwrap();
        }
    };
    add(
        &[
            ("a/Facturas", "a.pdf"),
            ("b/2024/facturas", "b.pdf"),
            ("Facturas", "c.pdf"),
            ("otros", "d.pdf"),
            ("b/2024/facturas/viejo", "v.pdf"),
        ],
        1,
    );
    let mut server = Server::new(&data);
    let found = |server: &mut Server| {
        let r = call(server, "search_documents", json!({"query": "factura gas"})).unwrap();
        names(&r)
    };
    let mut scope = AiScope {
        names: vec!["facturas".into()],
        ..AiScope::default()
    };
    save(&data, &scope).unwrap();
    assert_eq!(found(&mut server), ["a.pdf", "b.pdf", "c.pdf", "v.pdf"]);
    add(&[("e/Facturas", "e.pdf")], 6);
    assert_eq!(
        found(&mut server),
        ["a.pdf", "b.pdf", "c.pdf", "e.pdf", "v.pdf"]
    );
    let p = |rel: &str| root.join(rel).to_string_lossy().into_owned();
    scope.exclude = vec![p("a/Facturas"), p("b"), p("b/2024/facturas/viejo")];
    save(&data, &scope).unwrap();
    assert_eq!(found(&mut server), ["b.pdf", "c.pdf", "e.pdf"]);
    // The indexed folder's own name counts too, as Ajustes shows it.
    let whole = AiScope {
        names: vec!["archivo".into()],
        ..AiScope::default()
    };
    save(&data, &whole).unwrap();
    assert_eq!(found(&mut server).len(), 6);
}
