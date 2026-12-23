//! The ranker by meaning that `retrieve` fuses with BM25 (VFS-29 R11, R13, R15): it embeds
//! the query once in a foreground worker, scans the set's 1-bit rows in memory, rescores the
//! closest with their int8 rows from `vectors.db`, and maps each text to its chunks (copies
//! included). The rows and the worker are loaded on first use and released after a while
//! unused; nothing exists before the first use.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use vfs_content::{Meaning, MeaningHit, MeaningUnavailable};

use crate::client::{WorkerConfig, WorkerEmbedder};
use crate::engine::{EmbedError, Embedder};
use crate::quant;
use crate::store::{Store, TextHash};

/// How the ranker works.
#[derive(Debug, Clone)]
pub struct MeaningConfig {
    /// The query worker of each model that may have made the vectors, of which the one that
    /// made those in use runs (VFS-69 R5): foreground, one thread, its timeout the query limit
    /// (R13: 2 s), the same for all.
    pub workers: Vec<WorkerConfig>,
    /// Unused this long, the rows and the worker are released (R15: 5 minutes).
    pub idle: Duration,
}

/// The query limit of R13.
pub const QUERY_TIMEOUT: Duration = Duration::from_secs(2);
/// The idle release of R15.
pub const IDLE_RELEASE: Duration = Duration::from_secs(5 * 60);

struct Rows {
    /// The query worker of the model that made them.
    worker: WorkerConfig,
    set: i64,
    dim: usize,
    mean: Vec<f32>,
    hashes: Vec<TextHash>,
    bits: Vec<u8>,
    /// `(hash, file_id, ordinal)` sorted by hash.
    locations: Vec<(TextHash, i64, u32)>,
    store: Store,
}

enum Worker {
    None,
    Starting,
    Ready(Box<WorkerEmbedder>),
}

struct State {
    rows: Option<Rows>,
    worker: Worker,
    last_used: Instant,
    reaper: bool,
    /// A [`MeaningIndex::warm`] load is under way (rows, worker or both).
    loading: bool,
    /// Counts [`MeaningIndex::reload`]s: a load that one overtakes starts again.
    reloads: u64,
}

struct Inner {
    index_db: PathBuf,
    cfg: MeaningConfig,
    state: Mutex<State>,
    /// Signalled when the worker becomes ready or fails to start.
    ready: Condvar,
}

impl State {
    /// The worker is running and is that of the loaded rows' model.
    fn ready(&self) -> bool {
        match (&self.rows, &self.worker) {
            (Some(r), Worker::Ready(w)) => w.model() == r.worker.model,
            _ => false,
        }
    }

    /// Drops rows of a set that another one replaced (VFS-69 R5).
    fn drop_replaced(&mut self) {
        let current = |r: &Rows| r.store.search_set().ok().flatten().map(|s| s.0) == Some(r.set);
        if self.rows.as_ref().is_some_and(|r| !current(r)) {
            self.rows = None;
        }
    }
}

/// The app's ranker by meaning for one index. Cheap to create: it opens nothing until used.
#[derive(Clone)]
pub struct MeaningIndex {
    inner: Arc<Inner>,
}

impl MeaningIndex {
    pub fn new(index_db: PathBuf, cfg: MeaningConfig) -> MeaningIndex {
        MeaningIndex {
            inner: Arc::new(Inner {
                index_db,
                cfg,
                state: Mutex::new(State {
                    rows: None,
                    worker: Worker::None,
                    last_used: Instant::now(),
                    reaper: false,
                    loading: false,
                    reloads: 0,
                }),
                ready: Condvar::new(),
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.inner.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Loads the rows and starts the query worker in the background: the «Documentos» tab
    /// calls this when it opens, so the first search finds them loaded; a search that finds
    /// them missing calls it too and waits for it up to the query limit (R13). With no
    /// complete vector set, nothing is started.
    pub fn warm(&self) {
        let mut st = self.lock();
        st.last_used = Instant::now();
        self.ensure_reaper(&mut st);
        if st.loading {
            return;
        }
        st.drop_replaced();
        if st.ready() {
            return;
        }
        st.loading = true;
        if !matches!(st.worker, Worker::Ready(_)) {
            st.worker = Worker::Starting;
        }
        drop(st);
        let me = self.clone();
        std::thread::spawn(move || {
            let mut st = me.lock();
            loop {
                let reloads = st.reloads;
                if st.rows.is_none() {
                    drop(st);
                    let rows = me.load_rows().ok().flatten();
                    st = me.lock();
                    if st.reloads != reloads {
                        continue;
                    }
                    st.rows = rows;
                }
                if !st.ready() {
                    // Another model's worker ends before this one starts.
                    st.worker = Worker::Starting;
                    let cfg = st.rows.as_ref().map(|r| r.worker.clone());
                    drop(st);
                    let worker = cfg.and_then(|cfg| {
                        let mut w = WorkerEmbedder::new(cfg);
                        let started = w.start_now(&AtomicBool::new(false)).is_ok();
                        started.then(|| Box::new(w))
                    });
                    st = me.lock();
                    st.worker = worker.map_or(Worker::None, Worker::Ready);
                }
                if st.reloads == reloads {
                    break;
                }
            }
            st.loading = false;
            me.inner.ready.notify_all();
        });
    }

    /// Drops the loaded rows, so new vectors are found (an embedding run stored some), and
    /// loads them again in the background when the ranker is in use.
    pub fn reload(&self) {
        let in_use = {
            let mut st = self.lock();
            let in_use = st.rows.is_some() || st.loading;
            st.rows = None;
            st.reloads += 1;
            if !in_use {
                st.worker = Worker::None;
            }
            in_use
        };
        if in_use {
            self.warm();
        }
    }

    /// Releases the rows and the query worker now (meaning search switched off).
    pub fn release(&self) {
        let mut st = self.lock();
        st.rows = None;
        if !matches!(st.worker, Worker::Starting) {
            st.worker = Worker::None;
        }
    }

    /// Waits up to `timeout` for [`MeaningIndex::warm`] to finish; true when the rows are
    /// loaded and the worker is ready.
    pub fn wait_ready(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut st = self.lock();
        loop {
            if !st.loading {
                return st.ready();
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            st = self
                .inner
                .ready
                .wait_timeout(st, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// Whether the rows or the worker are held in memory (R15).
    pub fn is_loaded(&self) -> bool {
        let st = self.lock();
        st.rows.is_some() || !matches!(st.worker, Worker::None)
    }

    /// One thread per loaded index releases the rows and the worker once unused for the idle
    /// time, then ends (R15); none runs before the first use.
    fn ensure_reaper(&self, st: &mut State) {
        if st.reaper {
            return;
        }
        st.reaper = true;
        let me = self.clone();
        let idle = self.inner.cfg.idle;
        std::thread::spawn(move || loop {
            std::thread::sleep(
                (idle / 10).clamp(Duration::from_millis(20), Duration::from_secs(30)),
            );
            let mut st = me.lock();
            if st.last_used.elapsed() >= idle && !st.loading {
                st.rows = None;
                st.worker = Worker::None;
                st.reaper = false;
                return;
            }
        });
    }

    fn load_rows(&self) -> Result<Option<Rows>, String> {
        let Some(store) = Store::open_ro(&self.inner.index_db).map_err(|e| e.to_string())? else {
            return Ok(None);
        };
        let Some((set, dim)) = store.search_set().map_err(|e| e.to_string())? else {
            return Ok(None);
        };
        let mut worker = None;
        for w in &self.inner.cfg.workers {
            if store.is_of(set, &w.model).map_err(|e| e.to_string())? {
                worker = Some(w.clone());
            }
        }
        let Some(worker) = worker else {
            return Ok(None);
        };
        let mean = store
            .mean(set)
            .map_err(|e| e.to_string())?
            .unwrap_or_else(|| vec![0.0; dim]);
        let (hashes, bits) = store.bit_rows(set).map_err(|e| e.to_string())?;
        let locations = store.locations().map_err(|e| e.to_string())?;
        Ok(Some(Rows {
            worker,
            set,
            dim,
            mean,
            hashes,
            bits,
            locations,
            store,
        }))
    }
}

impl Meaning for MeaningIndex {
    fn rank(&self, query: &str, n: usize) -> Result<Vec<MeaningHit>, MeaningUnavailable> {
        let mut st = self.lock();
        st.last_used = Instant::now();
        self.ensure_reaper(&mut st);
        st.drop_replaced();
        // R13: a search may take the query limit, so one that finds the rows or the worker
        // missing (after the idle release of R15, or new vectors dropped the rows) waits that
        // long for `warm`'s load instead of falling back to words at once.
        if !st.ready() {
            drop(st);
            self.warm();
            let limit = self.inner.cfg.workers.first().map(|w| w.timeout);
            if !self.wait_ready(limit.unwrap_or(QUERY_TIMEOUT)) {
                return Err(MeaningUnavailable::NotReady);
            }
            st = self.lock();
        }
        // The reaper may have released them between the wait and the lock.
        if !st.ready() {
            return Err(MeaningUnavailable::NotReady);
        }
        let Worker::Ready(w) = &mut st.worker else {
            return Err(MeaningUnavailable::NotReady);
        };
        let q = w.embed(&[query.to_string()], true, &AtomicBool::new(false));
        let q = match q {
            Ok(mut v) if v.len() == 1 => v.remove(0),
            Ok(_) => return Err(MeaningUnavailable::Failed("no query vector".into())),
            Err(e) => {
                // A worker past the time limit was killed: start a new one for next time.
                st.worker = Worker::None;
                let msg = match e {
                    EmbedError::Failed(m) => m,
                    EmbedError::Stopped => "stopped".into(),
                };
                return Err(MeaningUnavailable::Failed(msg));
            }
        };
        let rows = st.rows.as_ref().expect("loaded");
        rank_rows(rows, &q, n).map_err(MeaningUnavailable::Failed)
    }
}

/// The scan, the rescore and the mapping to chunks.
fn rank_rows(rows: &Rows, q: &[f32], n: usize) -> Result<Vec<MeaningHit>, String> {
    if q.len() != rows.dim || rows.hashes.is_empty() {
        return Ok(Vec::new());
    }
    let width = rows.dim.div_ceil(8);
    let qbits = quant::centred_bits(q, &rows.mean);
    let mut by_distance: Vec<(u32, usize)> = rows
        .bits
        .chunks_exact(width)
        .enumerate()
        .map(|(i, b)| (quant::hamming(b, &qbits), i))
        .collect();
    // R11: the caller asks for 4× the documents it wants, and that many candidates are
    // rescored (80 for 20 documents, as measured in D19).
    let take = n.min(by_distance.len());
    if take < by_distance.len() {
        by_distance.select_nth_unstable(take);
        by_distance.truncate(take);
    }
    // Read in the order they are stored, which a spinning disk answers with shorter seeks.
    by_distance.sort_unstable_by_key(|&(_, i)| i);
    let mut scored: Vec<(f32, usize)> = Vec::with_capacity(take);
    for (_, i) in by_distance {
        if let Some((q8, scale)) = rows
            .store
            .q8(rows.set, &rows.hashes[i])
            .map_err(|e| e.to_string())?
        {
            scored.push((quant::dot_int8(q, &q8, scale), i));
        }
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut out = Vec::new();
    for (score, i) in scored {
        let h = &rows.hashes[i];
        let from = rows.locations.partition_point(|l| &l.0 < h);
        for &(_, file_id, ordinal) in rows.locations[from..].iter().take_while(|l| &l.0 == h) {
            out.push(MeaningHit {
                file_id,
                ordinal,
                score,
            });
        }
        if out.len() >= n {
            break;
        }
    }
    out.truncate(n);
    Ok(out)
}
