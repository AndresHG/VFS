//! Folders for «Qué puede leer la IA» (VFS-55 R7a, R9): subfolders, the breadcrumb, the folder
//! search and the folders of one name, over a hand-built index.

use vfs_core::browse;
use vfs_core::db::{self, ingest};
use vfs_core::Vfs;

/// `(temp, index)` with root `archivo` holding `Facturas`, `Facturas/2024`,
/// `viejo/facturas`, `Facturas antiguas`, `mis facturas` and `fa`.
fn tree() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let index = dir.path().join("index.db");
    Vfs::open(&index).unwrap().shutdown();
    let mut conn = db::open_rw(&index).unwrap();
    let tx = conn.transaction().unwrap();
    let root = dir.path().join("archivo");
    let root_id = ingest::insert_root(&tx, "test", &root.to_string_lossy()).unwrap();
    let top: i64 = tx
        .query_row("SELECT id FROM dirs WHERE root_id = ?1", [root_id], |r| {
            r.get(0)
        })
        .unwrap();
    let f = ingest::insert_dir(&tx, root_id, top, "Facturas", 1).unwrap();
    ingest::insert_dir(&tx, root_id, f, "Facturas/2024", 1).unwrap();
    let v = ingest::insert_dir(&tx, root_id, top, "viejo", 1).unwrap();
    ingest::insert_dir(&tx, root_id, v, "viejo/facturas", 1).unwrap();
    ingest::insert_dir(&tx, root_id, top, "Facturas antiguas", 1).unwrap();
    ingest::insert_dir(&tx, root_id, top, "mis facturas", 1).unwrap();
    ingest::insert_dir(&tx, root_id, top, "fa", 1).unwrap();
    tx.commit().unwrap();
    (dir, index)
}

fn names(v: &[browse::Entry]) -> Vec<&str> {
    v.iter().map(|e| e.name.as_str()).collect()
}

/// VFS-55 AC-5 (R7a): exploring a folder lists only its direct subfolders, by name, and the
/// breadcrumb runs from the root down.
#[test]
fn exploring_lists_direct_subfolders_only() {
    let (_d, index) = tree();
    let conn = db::open_ro(&index).unwrap();
    let roots = browse::subfolders(&conn, None).unwrap();
    assert_eq!(names(&roots), ["archivo"]);
    let top = browse::subfolders(&conn, Some(roots[0].id)).unwrap();
    assert_eq!(
        names(&top),
        [
            "fa",
            "Facturas",
            "Facturas antiguas",
            "mis facturas",
            "viejo"
        ]
    );
    let viejo = top.iter().find(|e| e.name == "viejo").unwrap();
    let inside = browse::subfolders(&conn, Some(viejo.id)).unwrap();
    assert_eq!(names(&inside), ["facturas"]);
    let crumbs = browse::ancestors(&conn, inside[0].id).unwrap();
    assert_eq!(names(&crumbs), ["archivo", "viejo", "facturas"]);
}

/// VFS-55 R7a: a folder search ranks the exact name first, then names that start with it, then
/// the rest, each by shorter path, at most `limit`; one or two letters scan names, as do three or
/// more through the index, folded alike.
#[test]
fn folder_search_ranks_exact_then_prefix_then_rest() {
    let (_d, index) = tree();
    let conn = db::open_ro(&index).unwrap();
    let hits = browse::search_dirs(&conn, "FACTURAS", 10).unwrap();
    assert_eq!(
        names(&hits),
        ["Facturas", "facturas", "Facturas antiguas", "mis facturas"]
    );
    assert_eq!(browse::search_dirs(&conn, "facturas", 2).unwrap().len(), 2);
    let short = browse::search_dirs(&conn, "fa", 10).unwrap();
    assert_eq!(names(&short)[0], "fa");
    assert_eq!(short.len(), 5);
    assert!(browse::search_dirs(&conn, "  ", 10).unwrap().is_empty());
}

/// VFS-55 R1 `names`, D12: the folders of one name match the whole folded name only.
#[test]
fn folders_of_one_name_match_the_exact_name() {
    let (_d, index) = tree();
    let conn = db::open_ro(&index).unwrap();
    let mut rels: Vec<String> = browse::dirs_named(&conn, "Facturas", 100)
        .unwrap()
        .into_iter()
        .map(|(_, rel, _)| rel)
        .collect();
    rels.sort();
    assert_eq!(rels, ["Facturas", "viejo/facturas"]);
    assert!(browse::dirs_named(&conn, "factura", 100)
        .unwrap()
        .is_empty());
}
