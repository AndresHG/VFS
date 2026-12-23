//! The embedding run against a real `content.db` and `vectors.db` (VFS-29 R5–R7, R10, D10),
//! with an in-process fake embedder that records every text it is sent.

mod old_store;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use vfs_content::ai_scope::ScopeState;
use vfs_semantic::store::{self, Store};
use vfs_semantic::worker::fake_vector;
use vfs_semantic::{run, EmbedError, Embedder, ModelId, RunOptions, RunSummary, LOCAL_MODEL};

const DIM: usize = 16;

fn model(name: &'static str) -> ModelId {
    ModelId {
        name,
        dim: DIM,
        ..LOCAL_MODEL
    }
}

/// Records each text; refuses (as if killed) once `fail_after` texts have been embedded.
struct Fake {
    model: ModelId,
    sent: Vec<String>,
    fail_after: Option<usize>,
}

impl Fake {
    fn new(model: ModelId) -> Fake {
        Fake {
            model,
            sent: Vec::new(),
            fail_after: None,
        }
    }
}

impl Embedder for Fake {
    fn model(&self) -> ModelId {
        self.model
    }
    fn embed(
        &mut self,
        texts: &[String],
        _query: bool,
        _stop: &AtomicBool,
    ) -> Result<Vec<Vec<f32>>, EmbedError> {
        if let Some(n) = self.fail_after {
            if self.sent.len() + texts.len() > n {
                return Err(EmbedError::Stopped);
            }
        }
        self.sent.extend(texts.iter().cloned());
        Ok(texts.iter().map(|t| fake_vector(t, DIM)).collect())
    }
}

/// A content store with the given documents (name, text), as the content indexer writes it.
struct Archive {
    _dir: tempfile::TempDir,
    db: PathBuf,
}

impl Archive {
    fn new(docs: &[(i64, &str)]) -> Archive {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("index.db");
        write_content(&db, docs);
        Archive { _dir: dir, db }
    }
}

fn write_content(db: &Path, docs: &[(i64, &str)]) {
    for (id, text) in docs {
        vfs_content::testing::write_doc(db, *id, text).unwrap();
    }
}

/// A text of about `chunks` chunks, each different, built from `seed`.
fn long_text(seed: &str, chunks: usize) -> String {
    (0..chunks)
        .map(|i| format!("{seed} parte {i}. ").repeat(80) + "\n\n")
        .collect()
}

fn embed(db: &Path, e: &mut Fake) -> RunSummary {
    run(
        db,
        &ScopeState::All,
        e,
        &RunOptions { batch: 2 },
        &AtomicBool::new(false),
        &mut |_| true,
    )
    .unwrap()
}

fn chunk_count(db: &Path) -> usize {
    let c = vfs_content::ChunkReader::open(db).unwrap();
    c.doc_stamps()
        .unwrap()
        .into_iter()
        .map(|(id, _)| c.chunk_texts(id).unwrap().len())
        .sum()
}

/// VFS-29 AC-14 (R6, D10), store side: the same document in two folders sends each distinct
/// chunk text once, and the set holds a vector for every text (finding both copies by meaning
/// is the retrieval side).
#[test]
fn copies_send_each_text_once() {
    let text = long_text("Factura del dentista", 3);
    let a = Archive::new(&[(1, &text), (2, &text), (3, "Recibo del agua de julio.")]);
    let mut e = Fake::new(model("m"));
    let sum = embed(&a.db, &mut e);
    let distinct: HashSet<&String> = e.sent.iter().collect();
    assert_eq!(distinct.len(), e.sent.len(), "a text was sent twice");
    assert_eq!(sum.pending as usize, e.sent.len());
    assert_eq!(chunk_count(&a.db), 2 * (e.sent.len() - 1) + 1);
    assert!(sum.complete);
    let s = Store::open(&a.db).unwrap();
    let set = s.set_id(&model("m")).unwrap();
    for t in &e.sent {
        assert!(s.hashes(set).unwrap().contains(&store::text_hash(t)));
    }
}

/// VFS-29 AC-6 (R7): a run killed at 40 % resumes from the last stored batch, and no chunk
/// text is sent twice across the two runs.
#[test]
fn a_killed_run_resumes_without_resending() {
    let docs: Vec<String> = (0..50).map(|i| long_text(&format!("Doc {i}"), 4)).collect();
    let refs: Vec<(i64, &str)> = docs
        .iter()
        .enumerate()
        .map(|(i, t)| (i as i64 + 1, t.as_str()))
        .collect();
    let a = Archive::new(&refs);
    let total = chunk_count(&a.db);
    let mut first = Fake::new(model("m"));
    first.fail_after = Some(total * 4 / 10);
    let sum = embed(&a.db, &mut first);
    assert!(sum.stopped && !sum.complete);
    assert!(!first.sent.is_empty() && first.sent.len() < total);
    let mut second = Fake::new(model("m"));
    let sum = embed(&a.db, &mut second);
    assert!(sum.complete);
    let all: Vec<&String> = first.sent.iter().chain(&second.sent).collect();
    let distinct: HashSet<&&String> = all.iter().collect();
    assert_eq!(all.len(), total, "every text once");
    assert_eq!(distinct.len(), total);
}

/// VFS-29 AC-5 (R6): with a complete set, deleting and rebuilding `content.db` with one
/// document changed sends only that document's changed chunks; `vectors.db` survives and the
/// old text's vector is dropped.
#[test]
fn a_rebuilt_content_store_sends_only_changed_chunks() {
    let one = long_text("Contrato de alquiler", 3);
    let two = long_text("Póliza del hogar", 3);
    let a = Archive::new(&[(1, &one), (2, &two)]);
    let mut e = Fake::new(model("m"));
    assert!(embed(&a.db, &mut e).complete);

    vfs_content::testing::delete_store(&a.db).unwrap();
    assert!(store::exists(&a.db), "vectors survive the content store");
    let changed = one.replacen("parte 1.", "parte uno.", 1);
    write_content(&a.db, &[(1, &changed), (2, &two)]);
    let mut again = Fake::new(model("m"));
    let sum = embed(&a.db, &mut again);
    assert_eq!(again.sent.len(), 1, "only the changed chunk");
    assert!(again.sent[0].contains("parte uno."));
    assert_eq!(sum.dropped, 1);
    let s = Store::open(&a.db).unwrap();
    let set = s.set_id(&model("m")).unwrap();
    assert_eq!(s.count(set).unwrap() as usize, chunk_count(&a.db));
}

/// VFS-29 R6: while documents wait in the content queue, vectors of texts not seen yet are
/// kept: they may be those documents' texts.
#[test]
fn nothing_is_dropped_while_documents_wait() {
    let a = Archive::new(&[(1, "Primer documento."), (2, "Segundo documento.")]);
    let mut e = Fake::new(model("m"));
    embed(&a.db, &mut e);
    vfs_content::testing::remove_doc(&a.db, 2).unwrap();
    vfs_content::testing::set_queued(&a.db, 2, true).unwrap();
    let sum = embed(&a.db, &mut Fake::new(model("m")));
    assert_eq!(sum.dropped, 0);
    vfs_content::testing::set_queued(&a.db, 2, false).unwrap();
    let sum = embed(&a.db, &mut Fake::new(model("m")));
    assert_eq!(sum.dropped, 1);
}

/// VFS-29 AC-9 (R10): with set A complete, a new model's set B is built beside it; searches
/// use A until B is complete, then B, and A's rows are gone.
#[test]
fn a_new_model_replaces_the_old_set_when_complete() {
    let docs: Vec<String> = (0..4).map(|i| long_text(&format!("Doc {i}"), 2)).collect();
    let refs: Vec<(i64, &str)> = docs
        .iter()
        .enumerate()
        .map(|(i, t)| (i as i64 + 1, t.as_str()))
        .collect();
    let a = Archive::new(&refs);
    embed(&a.db, &mut Fake::new(model("a")));
    let s = Store::open(&a.db).unwrap();
    let set_a = s.set_id(&model("a")).unwrap();
    assert_eq!(s.search_set().unwrap(), Some((set_a, DIM)));

    let mut b = Fake::new(model("b"));
    b.fail_after = Some(3);
    embed(&a.db, &mut b);
    assert_eq!(
        s.search_set().unwrap(),
        Some((set_a, DIM)),
        "A until B is complete"
    );
    assert!(s.count(set_a).unwrap() > 0);

    embed(&a.db, &mut Fake::new(model("b")));
    let set_b = s.set_id(&model("b")).unwrap();
    assert_eq!(s.search_set().unwrap(), Some((set_b, DIM)));
    assert_eq!(s.count(set_a).unwrap(), 0, "A's rows are gone");
}

/// VFS-29 R10: while documents wait in the content queue, a new model's set is not complete
/// even with every stored text embedded, and the old complete set keeps serving searches.
#[test]
fn a_new_set_is_not_complete_while_documents_wait() {
    let a = Archive::new(&[(1, "Primer documento."), (2, "Segundo documento.")]);
    embed(&a.db, &mut Fake::new(model("a")));
    vfs_content::testing::set_queued(&a.db, 3, true).unwrap();
    let sum = embed(&a.db, &mut Fake::new(model("b")));
    assert!(!sum.complete && sum.error.is_none() && !sum.stopped);
    let s = Store::open(&a.db).unwrap();
    let set_a = s.set_id(&model("a")).unwrap();
    assert_eq!(s.search_set().unwrap(), Some((set_a, DIM)));
    assert_eq!(s.count(set_a).unwrap(), 2);
    vfs_content::testing::set_queued(&a.db, 3, false).unwrap();
    assert!(embed(&a.db, &mut Fake::new(model("b"))).complete);
    assert_eq!(s.count(set_a).unwrap(), 0);
}

/// VFS-68 AC-2 (R3): a document read while the run goes on is not in the run's list, so that run
/// is not complete although nothing waits when it ends; the next one is.
#[test]
fn a_document_read_meanwhile_leaves_the_set_incomplete() {
    let a = Archive::new(&[(1, "Primer documento.")]);
    vfs_content::testing::set_queued(&a.db, 2, true).unwrap();
    let mut read = false;
    let sum = run(
        &a.db,
        &ScopeState::All,
        &mut Fake::new(model("a")),
        &RunOptions { batch: 2 },
        &AtomicBool::new(false),
        &mut |_| {
            if !std::mem::replace(&mut read, true) {
                write_content(&a.db, &[(2, "Segundo documento.")]);
                vfs_content::testing::set_queued(&a.db, 2, false).unwrap();
            }
            true
        },
    )
    .unwrap();
    assert!(read && !sum.complete, "{sum:?}");
    assert!(embed(&a.db, &mut Fake::new(model("a"))).complete);
}

/// VFS-29 R6, R11: stored vectors read back as written: the sign bits around the set's mean,
/// the int8 row and its scale, which rescore close to the float dot product; a read-only open
/// sees them.
#[test]
fn stored_rows_read_back_for_the_rescore() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    assert!(Store::open_ro(&db).unwrap().is_none());
    let mut s = Store::open(&db).unwrap();
    let set = s.set_id(&model("m")).unwrap();
    let texts = ["factura del dentista", "recibo del agua"];
    let batch: Vec<_> = texts
        .iter()
        .map(|t| (store::text_hash(t), fake_vector(t, DIM)))
        .collect();
    s.insert(set, &batch).unwrap();
    let ro = Store::open_ro(&db).unwrap().unwrap();
    let rows = ro.rows(set).unwrap();
    assert_eq!(rows.len(), 2);
    // The first batch fixes the set's mean: the mean of its vectors.
    let mean = ro.mean(set).unwrap().unwrap();
    for (d, m) in mean.iter().enumerate() {
        let want = batch.iter().map(|(_, v)| v[d]).sum::<f32>() / 2.0;
        assert!((m - want).abs() < 1e-6);
    }
    let q = fake_vector("factura del dentista", DIM);
    for (hash, v) in &batch {
        let row = rows.iter().find(|r| &r.hash == hash).unwrap();
        let (q8, scale) = vfs_semantic::quant::int8(v);
        assert_eq!(row.bits, vfs_semantic::quant::centred_bits(v, &mean));
        assert_eq!(row.q8, q8);
        assert!((row.scale - scale).abs() < 1e-7);
        let exact: f32 = q.iter().zip(v).map(|(a, b)| a * b).sum();
        let approx = vfs_semantic::quant::dot_int8(&q, &row.q8, row.scale);
        assert!((approx - exact).abs() < 0.02, "{approx} vs {exact}");
    }
}

/// VFS-29 R11: every run records where each text occurs, copies included, so a search maps a
/// vector to all its chunks.
#[test]
fn runs_record_where_each_text_occurs() {
    let text = long_text("Factura del dentista", 2);
    let a = Archive::new(&[(1, &text), (2, &text), (3, "Recibo del agua.")]);
    embed(&a.db, &mut Fake::new(model("m")));
    let s = Store::open(&a.db).unwrap();
    let loc = s.locations().unwrap();
    assert!(loc.windows(2).all(|w| w[0] <= w[1]), "sorted by hash");
    let c = vfs_content::ChunkReader::open(&a.db).unwrap();
    for (ordinal, t) in c.chunk_texts(1).unwrap() {
        let h = store::text_hash(&t);
        let at: Vec<(i64, u32)> = loc
            .iter()
            .filter(|l| l.0 == h)
            .map(|l| (l.1, l.2))
            .collect();
        assert_eq!(at, vec![(1, ordinal), (2, ordinal)]);
    }
    assert_eq!(loc.len(), chunk_count(&a.db));
}

/// VFS-29 D20: a complete set keeps serving searches while new documents are embedded.
#[test]
fn a_complete_set_keeps_serving_while_new_texts_wait() {
    let a = Archive::new(&[(1, "Primer documento."), (2, "Segundo documento.")]);
    embed(&a.db, &mut Fake::new(model("m")));
    vfs_content::testing::write_doc(&a.db, 3, "Tercer documento.").unwrap();
    let mut stopped = Fake::new(model("m"));
    stopped.fail_after = Some(0);
    let sum = embed(&a.db, &mut stopped);
    assert!(sum.stopped && sum.pending == 1);
    let s = Store::open(&a.db).unwrap();
    let set = s.set_id(&model("m")).unwrap();
    assert_eq!(s.search_set().unwrap(), Some((set, DIM)));
}

/// VFS-29 R6 (VFS-50): a run over an unchanged archive writes nothing to the vector store;
/// a changed chunk is written.
#[test]
fn an_unchanged_archive_writes_nothing() {
    let a = Archive::new(&[(1, "Primer documento."), (2, "Segundo documento.")]);
    embed(&a.db, &mut Fake::new(model("m")));
    let watch = rusqlite::Connection::open(store::store_path(&a.db)).unwrap();
    let version = || -> i64 {
        watch
            .query_row("PRAGMA data_version", [], |r| r.get(0))
            .unwrap()
    };
    let before = version();
    let sum = embed(&a.db, &mut Fake::new(model("m")));
    assert!(sum.complete && sum.embedded == 0);
    assert_eq!(version(), before, "nothing written");
    vfs_content::testing::write_doc(&a.db, 2, "Segundo documento, cambiado.").unwrap();
    embed(&a.db, &mut Fake::new(model("m")));
    assert_ne!(version(), before, "a changed chunk is written");
}

/// VFS-55 AC-11 (R5a): a run embeds only the folders the AI may read, and a scope change drops
/// what it no longer shows and embeds what it now shows; an unreadable scope changes nothing.
#[test]
fn embeds_only_what_the_ai_may_read() {
    use vfs_content::ai_scope::AiScope;
    use vfs_core::db::{self, ingest};

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    let root = dir.path().join("datos");
    vfs_core::Vfs::open(&db).unwrap().shutdown();
    let mut conn = db::open_rw(&db).unwrap();
    let tx = conn.transaction().unwrap();
    let root_id = ingest::insert_root(&tx, "test", &root.to_string_lossy()).unwrap();
    let top: i64 = tx
        .query_row("SELECT id FROM dirs WHERE root_id = ?1", [root_id], |r| {
            r.get(0)
        })
        .unwrap();
    let a = ingest::insert_dir(&tx, root_id, top, "A", 1).unwrap();
    let b = ingest::insert_dir(&tx, root_id, top, "B", 1).unwrap();
    for (dir_id, name) in [(a, "a.txt"), (b, "b.txt")] {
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
    for (id, dir_id, name) in [(1, a, "a.txt"), (2, b, "b.txt")] {
        let text = format!("El texto de {name}.");
        vfs_content::testing::write_searchable_doc_at(&db, id, dir_id, name, &text).unwrap();
    }
    let only = |rel: &str| {
        ScopeState::Chosen(AiScope {
            include: vec![root.join(rel).to_string_lossy().into_owned()],
            ..AiScope::default()
        })
    };
    let embed = |ai: &ScopeState, e: &mut Fake| {
        run(
            &db,
            ai,
            e,
            &RunOptions::default(),
            &AtomicBool::new(false),
            &mut |_| true,
        )
        .unwrap()
    };
    let has_vectors = |file_id: i64| {
        !Store::open(&db)
            .unwrap()
            .chunk_hashes(file_id)
            .unwrap()
            .is_empty()
    };

    let mut e = Fake::new(model("m"));
    assert!(embed(&only("A"), &mut e).complete);
    assert_eq!(e.sent, ["El texto de a.txt."]);
    assert!(has_vectors(1) && !has_vectors(2));

    let mut e = Fake::new(model("m"));
    let sum = embed(&only("B"), &mut e);
    assert!(sum.complete && sum.dropped == 1, "{sum:?}");
    assert_eq!(e.sent, ["El texto de b.txt."]);
    assert!(!has_vectors(1) && has_vectors(2));

    let mut e = Fake::new(model("m"));
    let sum = embed(&ScopeState::Unreadable, &mut e);
    assert!(e.sent.is_empty() && sum.dropped == 0 && has_vectors(2));

    // No folder chosen (also an upgrade with no scope file yet): nothing is embedded and the
    // stored vectors are dropped, a complete empty set.
    let mut e = Fake::new(model("m"));
    let sum = embed(&ScopeState::Empty, &mut e);
    assert!(
        e.sent.is_empty() && sum.complete && sum.dropped == 1,
        "{sum:?}"
    );
    assert!(Store::open(&db).unwrap().locations().unwrap().is_empty());
}

/// VFS-65 AC-1 (R1): a run reads only the documents changed since they were last read, copies
/// and removed documents included, and leaves the store as a run over the whole archive would.
#[test]
fn a_run_reads_only_changed_documents() {
    let docs: Vec<String> = (0..6).map(|i| long_text(&format!("Doc {i}"), 2)).collect();
    let refs: Vec<(i64, &str)> = (1..).zip(docs.iter().map(|t| t.as_str())).collect();
    let a = Archive::new(&refs);
    // Document 7 is a copy of document 1.
    write_content(&a.db, &[(7, &docs[0])]);
    assert_eq!(embed(&a.db, &mut Fake::new(model("m"))).docs_read, 7);
    let sum = embed(&a.db, &mut Fake::new(model("m")));
    assert_eq!((sum.docs_read, sum.pending), (0, 0));

    let changed = docs[1].replacen("parte 1.", "parte uno.", 1);
    write_content(&a.db, &[(1, "Otro texto."), (2, &changed)]);
    vfs_content::testing::remove_doc(&a.db, 6).unwrap();
    let mut e = Fake::new(model("m"));
    let sum = embed(&a.db, &mut e);
    assert_eq!((sum.docs_read, e.sent.len(), sum.docs_written), (2, 2, 2));
    // One text of document 2 and both of document 6; the copy keeps those of document 1.
    assert_eq!(sum.dropped, 3);

    let whole = Archive::new(&[]);
    for (id, t) in [(1, "Otro texto."), (2, &changed), (7, &docs[0])] {
        write_content(&whole.db, &[(id, t)]);
    }
    write_content(&whole.db, &refs[2..5]);
    embed(&whole.db, &mut Fake::new(model("m")));
    let (s, w) = (Store::open(&a.db).unwrap(), Store::open(&whole.db).unwrap());
    let set = |s: &Store| s.set_id(&model("m")).unwrap();
    assert_eq!(s.locations().unwrap(), w.locations().unwrap());
    assert_eq!(s.hashes(set(&s)).unwrap(), w.hashes(set(&w)).unwrap());
    assert_eq!(s.doc_sigs(set(&s)).unwrap(), w.doc_sigs(set(&w)).unwrap());
}

/// VFS-65 AC-2 (R2): a run stopped after it read the changed documents, before it embedded
/// them, leaves them for the next one, which does not read them again.
#[test]
fn a_run_cut_short_is_taken_up_whole() {
    let a = Archive::new(&[(1, "Primer documento."), (2, "Segundo documento.")]);
    embed(&a.db, &mut Fake::new(model("m")));
    write_content(&a.db, &[(2, "Segundo documento, cambiado.")]);
    let mut e = Fake::new(model("m"));
    e.fail_after = Some(0);
    let sum = embed(&a.db, &mut e);
    assert!(sum.stopped && sum.docs_read == 1);
    let mut e = Fake::new(model("m"));
    let sum = embed(&a.db, &mut e);
    assert_eq!((sum.docs_read, sum.dropped, sum.docs_written), (0, 1, 1));
    assert_eq!(e.sent, ["Segundo documento, cambiado."]);
}

/// VFS-65 AC-3 (R3): a version-3 store keeps its vectors: a search before the first run reads
/// them where they were, and that run reads every document once and embeds none.
#[test]
fn a_version_3_store_is_brought_up_to_date() {
    let a = Archive::new(&[(1, "Primer documento."), (2, "Segundo documento.")]);
    embed(&a.db, &mut Fake::new(model("m")));
    let set = Store::open(&a.db).unwrap().set_id(&model("m")).unwrap();
    let rows = Store::open(&a.db).unwrap().rows(set).unwrap();
    drop(old_store::as_version_3(&a.db));
    let old = Store::open_ro(&a.db).unwrap().unwrap();
    assert_eq!(old.bit_rows(set).unwrap().0.len(), 2);
    drop(old);
    vfs_content::testing::remove_doc(&a.db, 1).unwrap();
    let sum = embed(&a.db, &mut Fake::new(model("m")));
    assert_eq!((sum.docs_read, sum.embedded, sum.dropped), (1, 0, 1));
    let s = Store::open(&a.db).unwrap();
    let kept = s.rows(set).unwrap();
    assert!(kept.len() == 1 && rows.contains(&kept[0]));
}

/// VFS-65 AC-5 (R4): the pace is asked between groups of documents read; told to stop, the run
/// keeps what it read, and the next one reads only the rest.
#[test]
fn reading_yields_between_groups() {
    let docs: Vec<String> = (0..520).map(|i| format!("Nota {i}.")).collect();
    let refs: Vec<(i64, &str)> = (1..).zip(docs.iter().map(|t| t.as_str())).collect();
    let a = Archive::new(&refs);
    let mut e = Fake::new(model("m"));
    let mut asked = Vec::new();
    let sum = run(
        &a.db,
        &ScopeState::All,
        &mut e,
        &RunOptions { batch: 64 },
        &AtomicBool::new(false),
        &mut |p| {
            asked.push(p.total);
            false
        },
    )
    .unwrap();
    assert!(sum.stopped && e.sent.is_empty());
    let first = sum.docs_read;
    assert!(first <= 512 && asked == [0]);
    let sum = embed(&a.db, &mut e);
    assert_eq!(
        (first + sum.docs_read, sum.embedded, sum.complete),
        (520, 520, true)
    );
}

/// VFS-65 AC-6 (R2): a document removed, shortened or edited between being read and embedded
/// does not leave its text without a vector for the copy that still holds it.
#[test]
fn a_copy_keeps_its_vector_when_the_first_document_changes_meanwhile() {
    let shared = long_text("Compartido", 2);
    let fill: Vec<String> = (0..store::MEAN_SAMPLE)
        .map(|i| format!("Nota {i}."))
        .collect();
    let removed = |db: &Path| vfs_content::testing::remove_doc(db, 1000).unwrap();
    let shortened = |db: &Path| write_content(db, &[(1000, "Breve.")]);
    let edited = |db: &Path| write_content(db, &[(1000, &long_text("Otro", 2))]);
    let changes: [&dyn Fn(&Path); 3] = [&removed, &shortened, &edited];
    for change in changes {
        let a = Archive::new(&[(1000, &shared), (1001, &shared)]);
        let refs: Vec<(i64, &str)> = (1..).zip(fill.iter().map(|t| t.as_str())).collect();
        write_content(&a.db, &refs);
        // The first batch holds only the notes; the change lands right after it.
        let mut e = Fake::new(model("m"));
        let mut done = false;
        run(
            &a.db,
            &ScopeState::All,
            &mut e,
            &RunOptions { batch: 1 },
            &AtomicBool::new(false),
            &mut |p| {
                if p.done > 0 && !std::mem::replace(&mut done, true) {
                    change(&a.db);
                }
                true
            },
        )
        .unwrap();
        assert!(done);
        embed(&a.db, &mut e);
        let s = Store::open(&a.db).unwrap();
        let have = s.hashes(s.set_id(&model("m")).unwrap()).unwrap();
        for (h, _, _) in s.locations().unwrap() {
            assert!(have.contains(&h), "a text has no vector");
        }
    }
}

/// VFS-65 AC-1 (R1): a file that takes the id of a removed one is read even when its size, date
/// and number of extractions are the same: its name or its folder tells them apart.
#[test]
fn a_reused_file_id_is_read_again() {
    use vfs_content::testing::{remove_doc, write_doc_at};
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    let places = [
        (1, "a.txt", "uno"),
        (1, "b.txt", "dos"),
        (2, "b.txt", "tres"),
    ];
    for (dir_id, name, text) in places {
        remove_doc(&db, 1).unwrap();
        write_doc_at(&db, 1, dir_id, name, text).unwrap();
        let mut e = Fake::new(model("m"));
        assert_eq!(embed(&db, &mut e).docs_read, 1);
        assert_eq!(e.sent, [text]);
    }
}
