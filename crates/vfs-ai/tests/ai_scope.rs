//! The Chat's corpus honours what the AI may read (VFS-55 R3, R6a): `LocalCorpus` over a
//! hand-built index with one root and a hidden folder `privado`.

use vfs_ai::ask::{Corpus, LocalCorpus};
use vfs_content::ai_scope::{AiScope, ScopeState};
use vfs_content::{Query, Searcher};
use vfs_core::db::{self, ingest};
use vfs_core::{SearchFilters, Vfs};

/// VFS-55 AC-2, AC-9: hidden documents never reach the Chat, and an empty or unreadable scope
/// is an error, not everything.
#[test]
fn the_chat_corpus_hides_what_the_scope_hides() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("datos");
    let index = dir.path().join("index.db");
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
    for (dir_id, name) in [(top, "a.txt"), (privado, "b.txt")] {
        let f = ingest::NewFile {
            name,
            size: 1,
            mtime: 1,
            lossy: false,
        };
        ingest::insert_file(&tx, dir_id, &f).unwrap();
    }
    tx.commit().unwrap();
    drop(conn);
    for (id, dir_id, name) in [(1, top, "a.txt"), (2, privado, "b.txt")] {
        let text = format!("La hipoteca, {name}.");
        vfs_content::testing::write_searchable_doc_at(&index, id, dir_id, name, &text).unwrap();
    }

    let vfs = Vfs::open_read_only(&index, Default::default()).unwrap();
    let searcher = Searcher::open(&index).unwrap();
    let narrowed = ScopeState::Chosen(AiScope {
        include: vec![root.to_string_lossy().into_owned()],
        exclude: vec![root.join("privado").to_string_lossy().into_owned()],
        ..AiScope::default()
    });
    let corpus = LocalCorpus {
        searcher: &searcher,
        vfs: &vfs,
        ai: &narrowed,
    };
    let q = Query::Text("hipoteca".into());
    let hits = corpus.retrieve(&q, &SearchFilters::default(), 10).unwrap();
    assert_eq!(
        hits.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(),
        ["a.txt"]
    );
    assert!(corpus.passage_text(2, 0, 0, 0).unwrap().is_none());
    assert!(corpus.document(2, 1).unwrap().is_none());
    assert!(corpus.passage_text(1, 0, 0, 0).unwrap().is_some());

    for (state, want) in [
        (ScopeState::Unreadable, "cannot be read"),
        (ScopeState::Empty, "no folder"),
    ] {
        let corpus = LocalCorpus {
            searcher: &searcher,
            vfs: &vfs,
            ai: &state,
        };
        let err = corpus
            .retrieve(&q, &SearchFilters::default(), 10)
            .unwrap_err();
        assert!(err.to_string().contains(want), "{err}");
    }
}
