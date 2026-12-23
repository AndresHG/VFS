//! The app's search by meaning (VFS-29 R1, R1a, R4, R7, R15, R16): the switch and the pause,
//! kept in `meaning.json` in the app data folder; one thread that, while the switch is on,
//! downloads the local model on first use, then embeds the content chunks under the content
//! indexer's pace rules (VFS-27 R7), resumes after a restart, retries a failed run with
//! backoff, and embeds new documents when content indexing reads them; progress with time
//! left; and the ranker the app's searches use. With the switch off it starts no thread and
//! creates no file. Nothing here knows about Tauri.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use vfs_content::ai_scope::ScopeState;
use vfs_content::pace::{Decision, Pace, PaceConfig, Readings};
use vfs_content::service::{Probes, WaitKind};

use crate::client::{WorkerConfig, WorkerEmbedder};
use crate::install::{self, Download, Fetch};
use crate::search::{MeaningConfig, MeaningIndex, QUERY_TIMEOUT};
use crate::store::Store;
use crate::{EmbedError, Embedder, ModelId, RunOptions};

/// Settings file in the app data folder.
pub const SETTINGS_FILE: &str = "meaning.json";
/// Folder of the downloaded models in the app data folder.
pub const MODELS_DIR: &str = "models";

/// After content indexing reports new text, a run waits this long without a further report
/// (VFS-50: work after a change follows the change, not every document).
pub const CHANGE_QUIET: Duration = Duration::from_secs(120);
/// The first retry after a failed download or run, doubling up to [`RETRY_MAX`] (R7).
pub const RETRY_FIRST: Duration = Duration::from_secs(60);
const RETRY_MAX: Duration = Duration::from_secs(60 * 60);
/// A wait longer than this ends the worker, to give its memory back; the next batch starts
/// it again.
const KILL_WORKER_AFTER: Duration = Duration::from_secs(60);
/// Texts the time left is computed from.
const RATE_WINDOW: usize = 200;

/// The persisted switch and pause (R1).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// «Búsqueda por significado».
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub paused: bool,
    /// The name of the model chosen; absent, or one this version lacks, means the default
    /// (VFS-69 R1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Why the model chosen last was given up for the one before, until another choice
    /// (VFS-69 R4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<Refusal>,
}

/// What the trial of a model on this computer found (VFS-69 R4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Refusal {
    /// It did not work.
    Failed,
    /// It would take much longer than the user accepted.
    TooSlow,
}

/// What the service is doing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Phase {
    /// The switch is off.
    Off,
    /// Downloading the model and the worker (R1a).
    Downloading {
        done: u64,
        total: u64,
    },
    /// Content search is off or has stored no text yet: nothing to embed.
    NoContent,
    /// No folder is chosen in «Qué puede leer la IA», or the choice cannot be read: nothing to
    /// embed until the user chooses (VFS-63 R3).
    NoFolders,
    Embedding,
    /// Waiting between batches, with the reason (VFS-27 R7).
    Waiting {
        reason: WaitKind,
    },
    Paused,
    /// Every text has its vector; new ones are embedded when content indexing reads them.
    Finished,
    /// The download or the run failed; it is tried again later (R7).
    Failed {
        detail: String,
    },
}

/// The service as the settings panel shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub settings: Settings,
    pub phase: Phase,
    /// Texts embedded in the current run, and those it set out to embed.
    pub done: u64,
    pub total: u64,
    pub seconds_left: Option<u64>,
    /// A complete vector set exists: searches use meaning (R11).
    pub searchable: bool,
}

/// One model the user can choose (VFS-69 D7).
pub struct ModelSetup {
    /// Its files (`install::downloads` in the app).
    pub downloads: Vec<Download>,
    /// The worker that prepares documents with it; its `model_dir` is the model folder.
    pub worker: WorkerConfig,
    /// The most a text may take on this computer: a few are timed before any is prepared, and
    /// a slower model, or one that fails, is given up (VFS-69 R4). `None` skips the trial.
    pub trial: Option<Duration>,
}

/// Paths, model files and limits.
pub struct ServiceConfig {
    pub index_db: PathBuf,
    /// The app data folder: settings and models live here.
    pub data_dir: PathBuf,
    /// The models to choose from, the default first; at least one.
    pub models: Vec<ModelSetup>,
    /// The query workers the searches use, one per model.
    pub query: MeaningConfig,
    pub pace: PaceConfig,
    /// [`CHANGE_QUIET`] in the app.
    pub change_quiet: Duration,
    /// [`RETRY_FIRST`] in the app.
    pub retry_first: Duration,
    /// True in the app: embed only what the AI may read, from the scope file in `data_dir`
    /// (VFS-55 R5a). False embeds every read document.
    pub follow_ai_scope: bool,
}

impl ServiceConfig {
    /// The model `name`, or the default.
    fn model(&self, name: Option<&str>) -> &ModelSetup {
        let named = |m: &&ModelSetup| Some(m.worker.model.name) == name;
        self.models.iter().find(named).unwrap_or(&self.models[0])
    }
}

/// The folder of `model` for a data folder.
pub fn model_dir(data_dir: &Path, model: &ModelId) -> PathBuf {
    data_dir.join(MODELS_DIR).join(model.name)
}

/// Reads `meaning.json`; missing or unreadable means off.
pub fn load_settings(data_dir: &Path) -> Settings {
    std::fs::read_to_string(data_dir.join(SETTINGS_FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_settings(data_dir: &Path, s: &Settings) {
    let tmp = data_dir.join(format!("{SETTINGS_FILE}.tmp"));
    let ok = std::fs::write(&tmp, serde_json::to_vec(s).expect("json")).is_ok()
        && std::fs::rename(&tmp, data_dir.join(SETTINGS_FILE)).is_ok();
    if !ok {
        log::warn!("could not save {SETTINGS_FILE}");
    }
}

struct State {
    status: Status,
    poked: bool,
    changed_at: Option<Instant>,
    /// The user changed what the AI may read: the next run starts at once.
    scope_changed: bool,
    /// The run in flight has no folder to embed: its status stays `NoFolders` (VFS-63 R3).
    unchosen: bool,
    shutdown: bool,
}

struct Shared {
    cfg: ServiceConfig,
    fetch: Box<dyn Fetch + Send + Sync>,
    on_status: Box<dyn Fn(&Status) + Send + Sync>,
    state: Mutex<State>,
    wake: Condvar,
    /// Paused, switched off or shutting down.
    stop: AtomicBool,
    /// Ends the download or run in flight: raised after `stop`, and alone when the folder
    /// choice changes (VFS-63 R4). Only the thread lowers it, in [`Shared::rearm`].
    interrupt: AtomicBool,
    index: MeaningIndex,
}

/// The app's search by meaning for one index.
pub struct MeaningService {
    shared: Arc<Shared>,
    probes: Mutex<Option<Box<dyn Probes>>>,
    thread: Mutex<Option<JoinHandle<Box<dyn Probes>>>>,
}

impl MeaningService {
    /// Loads the settings; with the switch on, starts the thread. With it off, nothing is
    /// created and no worker runs (R15).
    pub fn start(
        cfg: ServiceConfig,
        fetch: Box<dyn Fetch + Send + Sync>,
        probes: Box<dyn Probes>,
        on_status: Box<dyn Fn(&Status) + Send + Sync>,
    ) -> MeaningService {
        let settings = load_settings(&cfg.data_dir);
        let searchable = searchable(&cfg);
        let index = MeaningIndex::new(cfg.index_db.clone(), cfg.query.clone());
        let svc = MeaningService {
            shared: Arc::new(Shared {
                cfg,
                fetch,
                on_status,
                state: Mutex::new(State {
                    status: Status {
                        settings: settings.clone(),
                        phase: Phase::Off,
                        done: 0,
                        total: 0,
                        seconds_left: None,
                        searchable,
                    },
                    poked: true,
                    changed_at: None,
                    scope_changed: false,
                    unchosen: false,
                    shutdown: false,
                }),
                wake: Condvar::new(),
                stop: AtomicBool::new(false),
                interrupt: AtomicBool::new(false),
                index,
            }),
            probes: Mutex::new(Some(probes)),
            thread: Mutex::new(None),
        };
        if settings.enabled {
            svc.spawn();
        }
        svc
    }

    pub fn status(&self) -> Status {
        self.shared.lock().status.clone()
    }

    /// The ranker the app's searches fuse with BM25, while the switch is on and a complete
    /// vector set exists (R11).
    pub fn ranker(&self) -> Option<Arc<dyn vfs_content::Meaning>> {
        let st = self.shared.lock();
        let s = &st.status;
        (s.settings.enabled && s.searchable)
            .then(|| Arc::new(self.shared.index.clone()) as Arc<dyn vfs_content::Meaning>)
    }

    /// Loads the rows and starts the query worker ahead of a search (the «Documentos» tab
    /// opened). Returns at once.
    pub fn warm(&self) {
        if self.ranker().is_some() {
            self.shared.index.warm();
        }
    }

    /// «Búsqueda por significado» (R1). On: the download and the embedding start (R1a);
    /// off: they stop, and the rows and workers are released.
    pub fn set_enabled(&self, on: bool) {
        self.shared.set_stop(!on);
        self.change(|st| {
            st.status.settings.enabled = on;
            if on {
                st.status.settings.paused = false;
            } else {
                st.status.phase = Phase::Off;
            }
        });
        if on {
            self.spawn();
        } else {
            self.join(Duration::from_secs(10));
            self.shared.index.release();
        }
    }

    /// The model to prepare the documents with (VFS-69 R1, R5, R6): the run in flight ends and
    /// one with that model starts, while searches go on with the vectors of the one before.
    /// Choosing that one again drops what the other prepared, once everything the AI may read is
    /// read (VFS-68 R3).
    pub fn set_model(&self, name: &str) {
        let model = self.shared.cfg.model(Some(name)).worker.model.name;
        self.change(|st| {
            st.status.settings.model = Some(model.into());
            st.status.settings.refused = None;
            // Not a change of folders, but the user waits for it the same way.
            st.scope_changed = true;
        });
        self.shared.interrupt.store(true, Ordering::SeqCst);
        self.shared.wake.notify_all();
    }

    /// Whether searches use `name`'s vectors now: choosing it prepares nothing (VFS-69 R6).
    pub fn serves(&self, name: &str) -> bool {
        serving(&self.shared.cfg).is_some_and(|m| m.worker.model.name == name)
    }

    /// «Pausar» / «Reanudar» while the switch is on; with it off there is nothing to pause
    /// and no file is written (R15).
    pub fn set_paused(&self, paused: bool) {
        if !self.shared.lock().status.settings.enabled {
            return;
        }
        // The stop flag is raised here and lowered only here or on switching on, never by
        // the thread, so a pause or switch-off cannot slip past a run that is starting.
        self.shared.set_stop(paused);
        self.change(|st| st.status.settings.paused = paused);
    }

    /// Content indexing read new or changed documents: they are embedded once it has been
    /// quiet for a while (R4).
    pub fn notify_content_changed(&self) {
        let mut st = self.shared.lock();
        st.changed_at = Some(Instant::now());
        st.poked = true;
        drop(st);
        self.shared.wake.notify_all();
    }

    /// What the AI may read changed (VFS-55 R5a): a run embeds what the scope now shows and
    /// drops what it no longer shows. The user is waiting for it, so it ends the download or
    /// run in flight, whose stored batches are kept, and does not wait for content indexing to
    /// settle (VFS-63 R4). With no folder left, searches stop using it now (R3).
    pub fn notify_scope_changed(&self) {
        let searchable = searchable(&self.shared.cfg);
        self.shared.set(|s| s.searchable = searchable);
        if !searchable {
            self.shared.index.release();
        }
        let mut st = self.shared.lock();
        st.scope_changed = true;
        st.poked = true;
        drop(st);
        self.shared.interrupt.store(true, Ordering::SeqCst);
        self.shared.wake.notify_all();
    }

    /// After an update that failed to install: undoes [`MeaningService::shutdown`] and starts
    /// the thread again if the switch is on.
    pub fn restart_after_failed_update(&self) {
        self.shared.lock().shutdown = false;
        if self.shared.lock().status.settings.enabled {
            self.spawn();
        }
    }

    /// Ends the thread and the worker; true when it ended within `wait`.
    pub fn shutdown(&self, wait: Duration) -> bool {
        self.shared.set_stop(true);
        {
            let mut st = self.shared.lock();
            st.shutdown = true;
            st.poked = true;
        }
        self.shared.wake.notify_all();
        let ended = self.join(wait);
        self.shared.index.release();
        ended
    }

    fn change(&self, f: impl FnOnce(&mut State)) {
        let status = {
            let mut st = self.shared.lock();
            f(&mut st);
            st.poked = true;
            save_settings(&self.shared.cfg.data_dir, &st.status.settings);
            st.status.clone()
        };
        self.shared.wake.notify_all();
        (self.shared.on_status)(&status);
    }

    fn spawn(&self) {
        let mut guard = self.thread.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_ref().is_some_and(|t| !t.is_finished()) {
            return;
        }
        if let Some(t) = guard.take() {
            if let Ok(p) = t.join() {
                *self.probes.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);
            }
        }
        let Some(probes) = self.probes.lock().unwrap_or_else(|e| e.into_inner()).take() else {
            return;
        };
        self.shared.set_stop(false);
        self.shared.lock().shutdown = false;
        let shared = Arc::clone(&self.shared);
        *guard = Some(std::thread::spawn(move || run_loop(&shared, probes)));
    }

    fn join(&self, wait: Duration) -> bool {
        let mut guard = self.thread.lock().unwrap_or_else(|e| e.into_inner());
        let Some(t) = guard.as_ref() else {
            return true;
        };
        let deadline = Instant::now() + wait;
        while !t.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        if !t.is_finished() {
            return false;
        }
        if let Some(Ok(p)) = guard.take().map(JoinHandle::join) {
            *self.probes.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);
        }
        true
    }
}

impl Drop for MeaningService {
    fn drop(&mut self) {
        self.shutdown(Duration::from_secs(5));
    }
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set(&self, f: impl FnOnce(&mut Status)) {
        let status = {
            let mut st = self.lock();
            f(&mut st.status);
            // A run that checked the switch just before it went off may still report a phase;
            // switched off, the status stays Off (R1).
            if !st.status.settings.enabled {
                st.status.phase = Phase::Off;
            } else if st.unchosen
                && !matches!(st.status.phase, Phase::Paused | Phase::Failed { .. })
            {
                st.status.phase = Phase::NoFolders;
            }
            st.status.clone()
        };
        (self.on_status)(&status);
    }

    fn set_stop(&self, on: bool) {
        self.stop.store(on, Ordering::SeqCst);
        if on {
            self.interrupt.store(true, Ordering::SeqCst);
        }
    }

    /// Lowers the interruption before new work. `stop` is read after, and [`Shared::set_stop`]
    /// raises it before, so a pause meanwhile still interrupts.
    fn rearm(&self) {
        self.interrupt.store(false, Ordering::SeqCst);
        if self.stop.load(Ordering::SeqCst) {
            self.interrupt.store(true, Ordering::SeqCst);
        }
    }

    /// Whether the thread should end or hold (switch off, pause, shutdown).
    fn holding(&self) -> bool {
        let st = self.lock();
        st.shutdown || !st.status.settings.enabled || st.status.settings.paused
    }

    /// Sleeps up to `d`, ending early when poked or interrupted; true when it should go on.
    fn sleep(&self, d: Duration) -> bool {
        let st = self.lock();
        let (st, _) = self
            .wake
            .wait_timeout_while(st, d, |s| {
                !s.poked && !self.interrupt.load(Ordering::Relaxed)
            })
            .unwrap_or_else(|e| e.into_inner());
        drop(st);
        !self.interrupt.load(Ordering::Relaxed)
    }
}

/// Folders are chosen and there is a complete vector set with something in it: an empty one
/// would load the query model for nothing (VFS-63 R3). Vectors kept for a choice that cannot be
/// read (VFS-55 R5a) serve again once it can.
fn searchable(cfg: &ServiceConfig) -> bool {
    if nothing_chosen(&ai_scope(cfg)) {
        return false;
    }
    let Ok(Some(store)) = Store::open_ro(&cfg.index_db) else {
        return false;
    };
    serving_set(cfg, &store).is_some_and(|(set, _)| store.has_vectors(set).unwrap_or(false))
}

/// The model whose complete set serves searches; `None` with no set, or one of a model this
/// version lacks.
fn serving(cfg: &ServiceConfig) -> Option<&ModelSetup> {
    let store = Store::open_ro(&cfg.index_db).ok()??;
    serving_set(cfg, &store).map(|(_, m)| m)
}

fn serving_set<'a>(cfg: &'a ServiceConfig, store: &Store) -> Option<(i64, &'a ModelSetup)> {
    let (set, _) = store.search_set().ok()??;
    let made = |m: &&ModelSetup| store.is_of(set, &m.worker.model).unwrap_or(false);
    Some((set, cfg.models.iter().find(made)?))
}

/// The service thread: download, then embed, then wait for new text; until switched off.
fn run_loop(shared: &Shared, mut probes: Box<dyn Probes>) -> Box<dyn Probes> {
    let mut retry = shared.cfg.retry_first;
    loop {
        shared.rearm(); // before the choice is read below
        {
            let mut st = shared.lock();
            st.poked = false;
            st.scope_changed = false;
            st.unchosen = false;
            if st.shutdown || !st.status.settings.enabled {
                return probes;
            }
        }
        if shared.lock().status.settings.paused {
            shared.set(|s| s.phase = Phase::Paused);
            wait_poke(shared, None);
            continue;
        }
        let started = Instant::now();
        let outcome = step(shared, &mut *probes);
        match outcome {
            Step::Done => {
                retry = shared.cfg.retry_first;
                // Nothing runs until content indexing reports new text or the user acts; a
                // report that came while the run went on (its pace waits clear the poke) is
                // acted on now, since the run read the archive before it.
                let reported_meanwhile = {
                    let st = shared.lock();
                    st.scope_changed || st.changed_at.is_some_and(|t| t >= started)
                };
                if !reported_meanwhile {
                    wait_poke(shared, None);
                }
                // New text reported: let content indexing settle first (VFS-50). The poke is
                // cleared before each sleep, which it would otherwise end at once, over and
                // over.
                loop {
                    let (quiet_for, scope_changed) = {
                        let mut st = shared.lock();
                        st.poked = false;
                        (st.changed_at.map(|t| t.elapsed()), st.scope_changed)
                    };
                    match quiet_for {
                        Some(e)
                            if e < shared.cfg.change_quiet
                                && !scope_changed
                                && !shared.holding() =>
                        {
                            if !shared.sleep(shared.cfg.change_quiet - e) {
                                break;
                            }
                        }
                        _ => break,
                    }
                }
                shared.lock().changed_at = None;
            }
            Step::Held => {}
            Step::Failed(detail) => {
                log::warn!("search by meaning: {detail}");
                shared.set(|s| s.phase = Phase::Failed { detail });
                wait_poke(shared, Some(retry));
                retry = (retry * 2).min(RETRY_MAX);
            }
        }
    }
}

/// Waits for a poke (a change of settings, new text, shutdown), at most `d` when given.
fn wait_poke(shared: &Shared, d: Option<Duration>) {
    let st = shared.lock();
    match d {
        Some(d) => drop(
            shared
                .wake
                .wait_timeout_while(st, d, |s| !s.poked)
                .unwrap_or_else(|e| e.into_inner()),
        ),
        None => drop(
            shared
                .wake
                .wait_while(st, |s| !s.poked)
                .unwrap_or_else(|e| e.into_inner()),
        ),
    }
}

enum Step {
    /// Everything there is embedded (or nothing to embed).
    Done,
    /// Paused, switched off, shut down or given another choice of folders part way.
    Held,
    Failed(String),
}

/// What the runs may embed now (VFS-55 R5a).
fn ai_scope(cfg: &ServiceConfig) -> ScopeState {
    if cfg.follow_ai_scope {
        ScopeState::load(&cfg.data_dir)
    } else {
        ScopeState::All
    }
}

fn nothing_chosen(ai: &ScopeState) -> bool {
    matches!(ai, ScopeState::Empty | ScopeState::Unreadable)
}

/// One pass: the download if needed, then an embedding run.
fn step(shared: &Shared, probes: &mut dyn Probes) -> Step {
    let cfg = &shared.cfg;
    let chosen = {
        let st = shared.lock();
        cfg.model(st.status.settings.model.as_deref())
    };
    let served = serving(cfg).map(|m| m.worker.model);
    // VFS-63 R3: with nothing to embed the model is not downloaded; a run only drops the
    // vectors an earlier choice left.
    let ai = ai_scope(cfg);
    let unchosen = nothing_chosen(&ai);
    if unchosen {
        shared.lock().unchosen = true;
        shared.set(|s| s.phase = Phase::NoFolders);
        if !crate::store::exists(&cfg.index_db) {
            return Step::Done;
        }
    }
    // The one that serves too: a new version of the app needs its worker again (VFS-69 R5).
    let needed = |m: &&ModelSetup| {
        let id = m.worker.model;
        !unchosen && (served == Some(id) || chosen.worker.model == id)
    };
    for m in cfg.models.iter().filter(needed) {
        let dir = &m.worker.model_dir;
        if install::installed(dir, &m.downloads) {
            continue;
        }
        let total = install::download_bytes(&m.downloads);
        shared.set(|s| s.phase = Phase::Downloading { done: 0, total });
        let mut last = Instant::now();
        let r = install::install(
            dir,
            &m.downloads,
            &*shared.fetch,
            &shared.interrupt,
            &mut |done, total| {
                if last.elapsed() > Duration::from_millis(500) {
                    last = Instant::now();
                    shared.set(|s| s.phase = Phase::Downloading { done, total });
                }
            },
        );
        match r {
            Ok(()) => {}
            Err(install::InstallError::Stopped) => return Step::Held,
            Err(e) => return Step::Failed(e.to_string()),
        }
    }
    if vfs_content::ChunkReader::open(&cfg.index_db).is_err() {
        shared.set(|s| s.phase = Phase::NoContent);
        return Step::Done;
    }
    let worker = std::rc::Rc::new(std::cell::RefCell::new(WorkerEmbedder::new(
        chosen.worker.clone(),
    )));
    let mut embedder = SharedWorker {
        worker: std::rc::Rc::clone(&worker),
        trial: chosen.trial.filter(|_| !started(cfg, &chosen.worker.model)),
        refused: None,
    };
    let mut pace = Pace::new(cfg.pace.clone());
    let data_dir = cfg.data_dir.clone();
    let mut times: VecDeque<Duration> = VecDeque::new();
    let mut batch_started = Instant::now();
    let mut prev_done = 0u64;
    // The pace applies before the run reads the archive too, not only between batches.
    if !pace_wait(shared, &mut pace, probes, &data_dir, &mut || {}) {
        return Step::Held;
    }
    shared.set(|s| {
        s.phase = Phase::Embedding;
        s.done = 0;
        s.total = 0;
        s.seconds_left = None;
    });
    let result = crate::run(
        &cfg.index_db,
        &ai,
        &mut embedder,
        &RunOptions::default(),
        &shared.interrupt,
        &mut |p| {
            let took = batch_started.elapsed();
            pace.finished(Instant::now(), took);
            let texts = p.done.saturating_sub(prev_done).max(1);
            // The first batch's time includes the run's read of the archive: not a rate.
            if prev_done > 0 {
                for _ in 0..texts {
                    times.push_back(took / texts as u32);
                }
            }
            prev_done = p.done;
            while times.len() > RATE_WINDOW {
                times.pop_front();
            }
            let per_text = times.iter().sum::<Duration>() / times.len().max(1) as u32;
            let left = per_text * p.total.saturating_sub(p.done) as u32;
            let left = (!times.is_empty()).then_some(left);
            shared.set(|s| {
                s.phase = Phase::Embedding;
                s.done = p.done;
                s.total = p.total;
                s.seconds_left = left.map(|l| l.as_secs());
            });
            // The pace rules before the next batch (VFS-27 R7).
            let mut on_long_wait = || worker.borrow_mut().kill();
            if !pace_wait(shared, &mut pace, probes, &data_dir, &mut on_long_wait) {
                return false;
            }
            shared.set(|s| s.phase = Phase::Embedding);
            batch_started = Instant::now();
            true
        },
    );
    let refused = embedder.refused;
    drop(embedder);
    drop(worker);
    // A run ended part way stored batches too, and the next one may have none left to store.
    let switched = serving(cfg).map(|m| m.worker.model) != served;
    if switched || matches!(&result, Ok(sum) if sum.embedded > 0 || sum.dropped > 0) {
        shared.index.reload();
    }
    if switched {
        // Windows does not delete the files of a worker still running.
        shared.index.wait_ready(QUERY_TIMEOUT);
    }
    if let Some(why) = refused {
        log::warn!("{} given up: {why:?}, {result:?}", chosen.worker.model.name);
        give_up(shared, chosen, served, why);
        return Step::Held;
    }
    match result {
        Err(e) => Step::Failed(e.to_string()),
        Ok(sum) if sum.error.is_some() => Step::Failed(sum.error.unwrap_or_default()),
        Ok(sum) if sum.stopped => Step::Held,
        Ok(sum) => {
            if sum.complete {
                remove_unused_models(cfg, chosen);
            }
            let searchable = searchable(cfg);
            shared.set(|s| {
                s.phase = if sum.complete {
                    Phase::Finished
                } else {
                    Phase::NoContent
                };
                s.seconds_left = None;
                s.searchable = searchable;
            });
            Step::Done
        }
    }
}

/// Whether some text already has its vector from `model`.
fn started(cfg: &ServiceConfig, model: &ModelId) -> bool {
    let Ok(Some(store)) = Store::open_ro(&cfg.index_db) else {
        return false;
    };
    store.has_vectors_of(model).unwrap_or(false)
}

/// Goes back to the model that serves, or the default, unless the user chose again meanwhile
/// (VFS-69 R4). The next step drops what was downloaded.
fn give_up(shared: &Shared, tried: &ModelSetup, served: Option<ModelId>, why: Refusal) {
    let cfg = &shared.cfg;
    shared.set(|s| {
        if cfg.model(s.settings.model.as_deref()).worker.model != tried.worker.model {
            return;
        }
        let back = served.filter(|m| *m != tried.worker.model);
        s.settings.model = back.map(|m| m.name.into());
        s.settings.refused = Some(why);
        save_settings(&cfg.data_dir, &s.settings);
    });
}

/// Deletes the files of the models but `keep`, whose set is the only one left (VFS-69 R5). Files
/// still in use, by the last search on Windows, go after a later run.
fn remove_unused_models(cfg: &ServiceConfig, keep: &ModelSetup) {
    for m in &cfg.models {
        let dir = &m.worker.model_dir;
        if m.worker.model != keep.worker.model && dir.exists() {
            if let Err(e) = std::fs::remove_dir_all(dir) {
                log::warn!("could not delete {}: {e}", dir.display());
            }
        }
    }
}

/// Waits until the pace rules let the next batch run (VFS-27 R7), showing why it waits;
/// `on_long_wait` runs once a wait has lasted [`KILL_WORKER_AFTER`]. False when the service
/// is paused, switched off, stopped or interrupted meanwhile.
fn pace_wait(
    shared: &Shared,
    pace: &mut Pace,
    probes: &mut dyn Probes,
    data_dir: &Path,
    on_long_wait: &mut dyn FnMut(),
) -> bool {
    let mut waited = Duration::ZERO;
    loop {
        if shared.holding() || shared.interrupt.load(Ordering::Relaxed) {
            return false;
        }
        // Embedding reads the app data drive (content.db, vectors.db).
        let mut disk = probes.disk_queue(data_dir);
        let mut cpu = probes.cpu();
        let decision = pace.decide(
            Instant::now(),
            Readings {
                name_busy: probes.name_busy(),
                idle: probes.idle(),
                free_bytes: probes.free_bytes(),
                disk: &mut || disk.take(),
                cpu: &mut || cpu.take(),
            },
        );
        match decision {
            Decision::Read => return true,
            Decision::Wait(d, reason) => {
                shared.set(|s| {
                    s.phase = Phase::Waiting {
                        reason: reason.into(),
                    }
                });
                waited += d;
                if waited > KILL_WORKER_AFTER {
                    on_long_wait();
                }
                if !shared.sleep(d) {
                    return false;
                }
                shared.lock().poked = false;
            }
        }
    }
}

/// Texts of the trial, after one that also starts the worker and prepares the graphics card.
const TRIAL_TEXTS: usize = 4;

/// The worker shared by the run and the pace, which ends it during a long wait. The run's first
/// batch begins with the trial, when there is one.
struct SharedWorker {
    worker: std::rc::Rc<std::cell::RefCell<WorkerEmbedder>>,
    trial: Option<Duration>,
    refused: Option<Refusal>,
}

impl SharedWorker {
    fn try_out(
        &mut self,
        limit: Duration,
        texts: &[String],
        stop: &AtomicBool,
    ) -> Result<(), EmbedError> {
        let mut worker = self.worker.borrow_mut();
        let some = &texts[..texts.len().min(TRIAL_TEXTS)];
        let timed = worker.embed(&some[..1], false, stop).and_then(|_| {
            let t = Instant::now();
            worker.embed(some, false, stop).map(|_| t.elapsed())
        });
        match timed {
            Ok(took) if took > limit * some.len() as u32 => {
                self.refused = Some(Refusal::TooSlow);
                Err(EmbedError::Failed(format!(
                    "{took:?} for {} texts",
                    some.len()
                )))
            }
            Ok(_) => Ok(()),
            Err(e) => {
                if matches!(e, EmbedError::Failed(_)) {
                    self.refused = Some(Refusal::Failed);
                }
                Err(e)
            }
        }
    }
}

impl Embedder for SharedWorker {
    fn model(&self) -> ModelId {
        self.worker.borrow().model()
    }

    fn embed(
        &mut self,
        texts: &[String],
        query: bool,
        stop: &AtomicBool,
    ) -> Result<Vec<Vec<f32>>, EmbedError> {
        if let Some(limit) = self.trial.take() {
            self.try_out(limit, texts, stop)?;
        }
        self.worker.borrow_mut().embed(texts, query, stop)
    }
}
