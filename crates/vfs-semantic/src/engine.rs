//! The embedding run (VFS-29 R5–R7, R10, D10): embeds every distinct chunk text of the
//! documents the AI may read (VFS-55 R5a) that the current vector set lacks, in batches
//! stored one transaction each, so a run stopped at any point resumes where it was and sends no
//! text twice. Once the content indexer has nothing queued that the AI may read (VFS-68 R3),
//! texts no chunk has any more are dropped, the set is complete and it replaces any older one.
//! A run reads the text of the documents changed since they were last read, not of the archive
//! (VFS-65 R1).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use serde::Serialize;

use vfs_content::ai_scope::ScopeState;
use vfs_content::reader::DocStamp;
use vfs_content::ChunkReader;

use crate::store::{text_hash, Changes, DocRead, Store, TextHash};
use crate::{ModelId, Result};

/// Documents and chunks read before what they hold is recorded in one transaction.
const READ_DOCS: usize = 512;
const READ_CHUNKS: usize = 4_096;

/// Why an embedder returned no vectors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmbedError {
    /// The stop flag was raised; the batch in flight was abandoned.
    Stopped,
    /// The worker failed, hung or could not start; the message is for the log.
    Failed(String),
}

/// Something that turns texts into unit-length vectors: the local worker, or a fake in tests.
pub trait Embedder {
    fn model(&self) -> ModelId;
    /// One vector per text, in order. `query` marks a search query (VFS-29 R11).
    fn embed(
        &mut self,
        texts: &[String],
        query: bool,
        stop: &AtomicBool,
    ) -> std::result::Result<Vec<Vec<f32>>, EmbedError>;
}

/// How a run works.
#[derive(Debug, Clone)]
pub struct RunOptions {
    /// Texts per batch, stored in one transaction.
    pub batch: usize,
}

impl Default for RunOptions {
    fn default() -> RunOptions {
        RunOptions { batch: 16 }
    }
}

/// Where a run is, for the progress line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    /// Texts embedded so far in this run.
    pub done: u64,
    /// Texts this run had to embed when it started.
    pub total: u64,
}

/// What a run did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSummary {
    /// Documents whose text was read because it may have changed (VFS-65 R1).
    pub docs_read: u64,
    /// Texts without a vector when the run started.
    pub pending: u64,
    pub embedded: u64,
    /// Vectors dropped because no chunk has their text any more.
    pub dropped: u64,
    /// Document vectors computed again (VFS-53 R2).
    pub docs_written: u64,
    /// Every chunk text the AI may read (none of its documents queued) has a vector in the set.
    pub complete: bool,
    pub stopped: bool,
    /// The worker's failure, when the run ended on one.
    pub error: Option<String>,
    pub elapsed_ms: u64,
}

/// One number for a document's stamp.
fn stamp_of(s: &DocStamp) -> i64 {
    let mut h = blake3::Hasher::new();
    for v in [s.store, s.dir_id, s.size, s.mtime, s.attempts] {
        h.update(&v.to_le_bytes());
    }
    h.update(s.name.as_bytes());
    let first = h.finalize().as_bytes()[..8].try_into().expect("8 bytes");
    i64::from_le_bytes(first)
}

/// Whether every document the runs may embed has been read (VFS-68 R3): none of the chosen
/// folders' waits in the content queue, or none at all without a choice.
fn all_read(index_db: &Path, ai: &ScopeState, content: &ChunkReader) -> Result<bool> {
    Ok(match ai {
        ScopeState::Chosen(s) => !vfs_content::Searcher::open(index_db)?.ai_waiting(s)?,
        _ => content.queue_empty()?,
    })
}

/// Embeds what the vector set of `embedder`'s model lacks among the documents `ai` shows (see
/// the module docs); an unreadable scope runs nothing and drops nothing (VFS-55 R5a).
/// `progress` is called after every stored batch, and with zeros while changed documents are
/// read; it may wait (the pace, VFS-27 R7) and returns whether to go on.
pub fn run(
    index_db: &Path,
    ai: &ScopeState,
    embedder: &mut dyn Embedder,
    opts: &RunOptions,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(Progress) -> bool,
) -> Result<RunSummary> {
    let started = Instant::now();
    if matches!(ai, ScopeState::Unreadable) {
        return Ok(RunSummary {
            elapsed_ms: started.elapsed().as_millis() as u64,
            ..RunSummary::default()
        });
    }
    let content = ChunkReader::open(index_db)?;
    // Asked before the documents are listed too: one read while the run goes on is not in its
    // list, and the next run embeds it.
    let read_before = all_read(index_db, ai, &content)?;
    let visible: Option<HashSet<i64>> = match ai {
        ScopeState::All => None,
        ScopeState::Chosen(s) => Some(vfs_content::Searcher::open(index_db)?.ai_doc_ids(s)?),
        ScopeState::Empty | ScopeState::Unreadable => Some(HashSet::new()),
    };
    let mut store = Store::open(index_db)?;
    let set = store.set_id(&embedder.model())?;
    let mut sum = RunSummary::default();

    // Pass 1: read again the documents whose stamp changed, and record their chunk texts.
    let was_current = store.is_current(set)?;
    let mut known = store.read_stamps()?;
    let docs = content.doc_stamps()?;
    let mut todo: Vec<(i64, Option<i64>)> = Vec::new();
    for (file_id, stamp) in &docs {
        if visible.as_ref().is_some_and(|v| !v.contains(file_id)) {
            continue;
        }
        let stamp = stamp_of(stamp);
        if known.remove(file_id) != Some(Some(stamp)) {
            todo.push((*file_id, Some(stamp)));
        }
    }
    // What is left is gone, or the AI may no longer read it.
    todo.extend(known.into_keys().map(|file_id| (file_id, None)));
    let mut changes = Changes::default();
    let mut fresh: Vec<(i64, u32, TextHash)> = Vec::new();
    let mut reads: Vec<DocRead> = Vec::new();
    let mut chunks_read = 0;
    for (i, &(file_id, stamp)) in todo.iter().enumerate() {
        let mut chunks = Vec::new();
        if stamp.is_some() {
            sum.docs_read += 1;
            for (ordinal, text) in content.chunk_texts(file_id)? {
                chunks.push((ordinal, text_hash(&text)));
            }
        }
        chunks_read += chunks.len();
        if was_current {
            fresh.extend(chunks.iter().map(|&(ordinal, h)| (file_id, ordinal, h)));
        }
        reads.push(DocRead {
            file_id,
            stamp,
            chunks,
        });
        let last = i + 1 == todo.len();
        if last || chunks_read >= READ_CHUNKS || reads.len() >= READ_DOCS {
            store.put_reads(&reads, &mut changes)?;
            reads.clear();
            chunks_read = 0;
            let go_on = last || progress(Progress { done: 0, total: 0 });
            if !go_on || stop.load(Ordering::Relaxed) {
                sum.stopped = true;
                sum.elapsed_ms = started.elapsed().as_millis() as u64;
                return Ok(sum);
            }
        }
    }

    // The first chunk of each text the set lacks. A set with nothing left to do can only lack
    // texts just read; otherwise the whole set is compared.
    let (pending, unused) = if was_current {
        let mut seen: HashSet<TextHash> = HashSet::new();
        let mut missing = Vec::new();
        for c in fresh {
            if seen.insert(c.2) && !store.contains(set, &c.2)? {
                missing.push(c);
            }
        }
        (missing, None)
    } else {
        let gaps = store.gaps(set)?;
        (gaps.missing, Some(gaps.unused))
    };
    sum.pending = pending.len() as u64;
    // A new set's first batch fixes its mean (store::MEAN_SAMPLE).
    let mut batch_size = if store.mean(set)?.is_none() {
        opts.batch.max(crate::store::MEAN_SAMPLE)
    } else {
        opts.batch.max(1)
    };
    // A set that once covered the archive keeps serving searches while new texts are
    // embedded (D20): until then those documents are found by their words alone.

    // Pass 2: embed the pending texts, one document's text read at a time.
    let mut batch: Vec<(TextHash, String)> = Vec::new();
    let mut flush = |batch: &mut Vec<(TextHash, String)>,
                     store: &mut Store,
                     sum: &mut RunSummary|
     -> Result<bool> {
        if batch.is_empty() {
            return Ok(true);
        }
        let texts: Vec<String> = batch.iter().map(|(_, t)| t.clone()).collect();
        match embedder.embed(&texts, false, stop) {
            Ok(vectors) if vectors.len() == texts.len() => {
                let rows: Vec<(TextHash, Vec<f32>)> =
                    batch.drain(..).map(|(h, _)| h).zip(vectors).collect();
                store.insert(set, &rows)?;
                sum.embedded += rows.len() as u64;
                let go_on = progress(Progress {
                    done: sum.embedded,
                    total: sum.pending,
                });
                if !go_on {
                    sum.stopped = true;
                }
                Ok(go_on)
            }
            Ok(_) => {
                sum.error = Some("the worker returned a wrong number of vectors".into());
                Ok(false)
            }
            Err(EmbedError::Stopped) => {
                sum.stopped = true;
                Ok(false)
            }
            Err(EmbedError::Failed(e)) => {
                sum.error = Some(e);
                Ok(false)
            }
        }
    };
    let mut going = true;
    // A document no longer as pass 1 read it: another may hold the text it lost, still without
    // a vector, so the next run compares the whole set.
    let mut edited_meanwhile = false;
    let mut i = 0;
    while going && i < pending.len() {
        let file_id = pending[i].0;
        let mut wanted: HashMap<u32, TextHash> = HashMap::new();
        while i < pending.len() && pending[i].0 == file_id {
            wanted.insert(pending[i].1, pending[i].2);
            i += 1;
        }
        for (ordinal, text) in content.chunk_texts(file_id)? {
            let Some(expected) = wanted.remove(&ordinal) else {
                continue;
            };
            // The document may have changed since pass 1: key on the text as it is now.
            let h = text_hash(&text);
            if h != expected {
                edited_meanwhile = true;
                if store.contains(set, &h)? {
                    continue;
                }
            }
            batch.push((h, text));
            if batch.len() >= batch_size {
                batch_size = opts.batch.max(1);
                if stop.load(Ordering::Relaxed) {
                    sum.stopped = true;
                    going = false;
                    break;
                }
                going = flush(&mut batch, &mut store, &mut sum)?;
                if !going {
                    break;
                }
            }
        }
        edited_meanwhile |= !wanted.is_empty();
    }
    if going && !stop.load(Ordering::Relaxed) {
        going = flush(&mut batch, &mut store, &mut sum)?;
    } else if going {
        sum.stopped = true;
        going = false;
    }

    // The set covers what the AI may read only when none of it waits to be read and the store
    // holds text: while the store is rebuilt or still filling, missing texts are just not there yet.
    // Only then are vectors of vanished texts dropped, those of documents the AI scope no
    // longer shows too, and an older set replaced (R6, R10; VFS-55 R5a).
    let caught_up = going && read_before && !docs.is_empty() && all_read(index_db, ai, &content)?;
    if caught_up {
        let unused = match unused {
            Some(u) => u,
            None => store.without_chunk(std::mem::take(&mut changes.dropped))?,
        };
        store.delete(set, &unused)?;
        sum.dropped = unused.len() as u64;
        sum.complete = true;
        store.set_complete(set, true)?;
        store.drop_other_sets(set)?;
    }
    // VFS-53 R1, R2: the document vectors follow a complete set, changed documents only (a
    // set complete before this run, and new texts now embedded, count too).
    if going && store.search_set()?.is_some_and(|(s, _)| s == set) {
        let only = was_current.then_some(&changes.docs[..]);
        let docs = crate::related::update_docs(&mut store, set, only, stop)?;
        sum.docs_written = docs.written;
    }
    if caught_up && !edited_meanwhile && !stop.load(Ordering::Relaxed) {
        store.set_current(set)?;
    }
    sum.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(sum)
}
