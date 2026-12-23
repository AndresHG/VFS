//! The app's search by meaning service (VFS-29 R1, R1a, R4, R7, R15): the switch, the
//! download, the paced embedding, new documents, the pause; with the worker's fake model and
//! a fake download server.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use vfs_content::ai_scope::AiScope;
use vfs_content::pace::PaceConfig;
use vfs_content::service::{Probes, WaitKind};
use vfs_core::probes::CpuSample;
use vfs_semantic::client::WorkerConfig;
use vfs_semantic::install::{Check, Download, Fetch};
use vfs_semantic::search::MeaningConfig;
use vfs_semantic::service::{
    self, MeaningService, ModelSetup, Phase, Refusal, ServiceConfig, Status,
};
use vfs_semantic::{ModelId, LOCAL_MODEL};

struct FakeProbes {
    name_busy: Arc<AtomicBool>,
}

impl Probes for FakeProbes {
    fn name_busy(&self) -> bool {
        self.name_busy.load(Ordering::Relaxed)
    }
    fn idle(&self) -> Option<Duration> {
        Some(Duration::from_secs(3600))
    }
    fn free_bytes(&self) -> Option<u64> {
        None
    }
    fn disk_queue(&mut self, _path: &Path) -> Option<f64> {
        None
    }
    fn cpu(&mut self) -> Option<CpuSample> {
        None
    }
}

/// Serves the files; fails the first `fail_first` requests.
struct Server {
    files: HashMap<String, Vec<u8>>,
    fail_first: std::sync::atomic::AtomicUsize,
    endless: bool,
}

/// A download that never ends.
struct Endless;

impl Read for Endless {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        std::thread::sleep(Duration::from_millis(5));
        buf[0] = b'x';
        Ok(1)
    }
}

impl Fetch for Server {
    fn get(&self, url: &str) -> std::io::Result<Box<dyn Read + Send>> {
        if self.endless {
            return Ok(Box::new(Endless));
        }
        if self.fail_first.load(Ordering::SeqCst) > 0 {
            self.fail_first.fetch_sub(1, Ordering::SeqCst);
            return Err(std::io::Error::other("unreachable for now"));
        }
        match self.files.get(url) {
            Some(b) => Ok(Box::new(std::io::Cursor::new(b.clone()))),
            None => Err(std::io::Error::other(format!("404 {url}"))),
        }
    }
}

/// SHA-256 of b"model".
const MODEL_SHA: &str = "9372c470eeadd5ecd9c3c74c2b3cb633f8e2f2fad799250a0f70d652b6b825e4";

/// What a text may take in the trial of [`PRECISE`].
const TRIAL: Duration = Duration::from_millis(200);

/// A second model to choose (VFS-69).
const PRECISE: ModelId = ModelId {
    name: "precise",
    dim: 64,
    ..LOCAL_MODEL
};

struct App {
    _dir: tempfile::TempDir,
    db: PathBuf,
    data: PathBuf,
    busy: Arc<AtomicBool>,
    log: Arc<std::sync::Mutex<Vec<Status>>>,
    /// Requests the server fails before it answers.
    fail_first: usize,
    endless_download: bool,
    /// Raise `busy`, once, when this many texts are embedded (a pace wait part way through a
    /// run).
    busy_after: Option<u64>,
    /// Embed only what the AI may read, as the app does (VFS-55 R5a).
    follow_ai_scope: bool,
    change_quiet: Duration,
    /// More hooks for the worker that prepares documents with [`PRECISE`].
    precise_hooks: &'static [&'static str],
}

impl App {
    fn new(docs: usize) -> App {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().to_path_buf();
        let db = data.join("index.db");
        for i in 0..docs {
            let text = format!("Documento {i}. ").repeat(150) + &format!("Final {i}.");
            vfs_content::testing::write_doc(&db, i as i64 + 1, &text).unwrap();
        }
        App {
            _dir: dir,
            db,
            data,
            busy: Arc::new(AtomicBool::new(false)),
            log: Arc::default(),
            fail_first: 0,
            endless_download: false,
            busy_after: None,
            follow_ai_scope: false,
            change_quiet: Duration::from_millis(100),
            precise_hooks: &[],
        }
    }

    fn start(&self, model_url: &str) -> MeaningService {
        let precise = |m: &ModelId| *m == PRECISE;
        let hooks = |m: &ModelId| if precise(m) { self.precise_hooks } else { &[] };
        let setup = |&model: &ModelId| ModelSetup {
            trial: precise(&model).then_some(TRIAL),
            downloads: vec![Download {
                file: "model.onnx".into(),
                url: model_url.into(),
                check: Check::Sha256(MODEL_SHA),
                bytes: Some(5),
                executable: false,
                becomes: None,
            }],
            worker: WorkerConfig {
                program: PathBuf::from(env!("CARGO_BIN_EXE_vfs-embed")),
                args: std::iter::once(format!("--test-hook=fake:{}", model.dim))
                    .chain(hooks(&model).iter().map(|h| h.to_string()))
                    .collect(),
                model_dir: service::model_dir(&self.data, &model),
                model,
                threads: 1,
                foreground: false,
                mem_cap: 512 << 20,
                timeout: Duration::from_secs(30),
            },
        };
        let models: Vec<ModelSetup> = [LOCAL_MODEL, PRECISE].iter().map(setup).collect();
        let query = |m: &ModelSetup| WorkerConfig {
            args: m.worker.args[..1].to_vec(),
            foreground: true,
            ..m.worker.clone()
        };
        let query = MeaningConfig {
            workers: models.iter().map(query).collect(),
            idle: Duration::from_secs(600),
        };
        let cfg = ServiceConfig {
            index_db: self.db.clone(),
            data_dir: self.data.clone(),
            models,
            query,
            pace: PaceConfig {
                name_wait: Duration::from_millis(50),
                ..PaceConfig::default()
            },
            change_quiet: self.change_quiet,
            retry_first: Duration::from_millis(100),
            follow_ai_scope: self.follow_ai_scope,
        };
        let server = Server {
            files: HashMap::from([("https://h/model".to_string(), b"model".to_vec())]),
            fail_first: std::sync::atomic::AtomicUsize::new(self.fail_first),
            endless: self.endless_download,
        };
        let log = Arc::clone(&self.log);
        let busy = Arc::clone(&self.busy);
        let busy_after = self.busy_after;
        let armed = AtomicBool::new(true);
        MeaningService::start(
            cfg,
            Box::new(server),
            Box::new(FakeProbes {
                name_busy: Arc::clone(&self.busy),
            }),
            Box::new(move |st: &Status| {
                if busy_after.is_some_and(|n| st.done >= n && st.done < st.total)
                    && armed.swap(false, Ordering::SeqCst)
                {
                    busy.store(true, Ordering::Relaxed);
                }
                log.lock().unwrap().push(st.clone());
            }),
        )
    }
}

fn wait_for(svc: &MeaningService, what: &str, f: impl Fn(&Status) -> bool) -> Status {
    let t = Instant::now();
    loop {
        let s = svc.status();
        if f(&s) {
            return s;
        }
        assert!(t.elapsed() < Duration::from_secs(60), "{what}: {s:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// VFS-29 AC-1, R15: with the switch off, the service starts nothing: no model folder, no
/// vector store, no ranker for the searches.
#[test]
fn off_creates_nothing() {
    let app = App::new(3);
    let svc = app.start("https://h/model");
    let s = svc.status();
    assert_eq!(s.phase, Phase::Off);
    assert!(!s.settings.enabled && !s.searchable);
    assert!(svc.ranker().is_none());
    std::thread::sleep(Duration::from_millis(200));
    assert!(!service::model_dir(&app.data, &LOCAL_MODEL).exists());
    assert!(!vfs_semantic::store::exists(&app.db));
    svc.set_paused(true);
    assert!(
        !app.data.join(service::SETTINGS_FILE).exists(),
        "nothing to pause while off"
    );
}

/// VFS-29 R1, R1a, R7, R11: switched on, the model is downloaded and checked, every chunk
/// is embedded, the switch is kept across a restart, and searches get the ranker.
#[test]
fn switched_on_it_downloads_embeds_and_serves() {
    let app = App::new(4);
    let svc = app.start("https://h/model");
    svc.set_enabled(true);
    let s = wait_for(&svc, "finished", |s| {
        s.phase == Phase::Finished && s.searchable
    });
    assert_eq!(s.done, s.total);
    assert!(service::model_dir(&app.data, &LOCAL_MODEL)
        .join("model.onnx")
        .is_file());
    let ranker = svc.ranker().expect("a ranker while on and complete");
    svc.warm();
    let t = Instant::now();
    let hits = loop {
        match ranker.rank("Documento 2.", 3) {
            Ok(h) => break h,
            Err(_) if t.elapsed() < Duration::from_secs(30) => {
                std::thread::sleep(Duration::from_millis(50))
            }
            Err(e) => panic!("{e:?}"),
        }
    };
    assert_eq!(hits.len(), 3);
    drop(svc);
    assert!(
        service::load_settings(&app.data).enabled,
        "kept in meaning.json"
    );
}

/// Adds the folder `name` to the index, with `docs` read documents in it, and gives its path.
fn index_folder(app: &App, name: &str, docs: usize) -> String {
    use vfs_core::db::{self, ingest};
    let root = app.data.join(name).to_string_lossy().into_owned();
    vfs_core::Vfs::open(&app.db).unwrap().shutdown();
    let mut conn = db::open_rw(&app.db).unwrap();
    let tx = conn.transaction().unwrap();
    let root_id = ingest::insert_root(&tx, name, &root).unwrap();
    let sql = "SELECT id FROM dirs WHERE root_id = ?1";
    let top: i64 = tx.query_row(sql, [root_id], |r| r.get(0)).unwrap();
    let mut files = Vec::new();
    for i in 0..docs {
        let file = format!("{i}.txt");
        let f = ingest::NewFile {
            name: &file,
            size: 1,
            mtime: 1,
            lossy: false,
        };
        ingest::insert_file(&tx, top, &f).unwrap();
        files.push((tx.last_insert_rowid(), file));
    }
    tx.commit().unwrap();
    for (id, file) in files {
        let text = format!("El texto {file} de {name}.");
        vfs_content::testing::write_doc_at(&app.db, id, top, &file, &text).unwrap();
    }
    root
}

/// Saves the folders the AI may read and tells the service, as the app does.
fn choose(app: &App, svc: &MeaningService, include: &[&String]) {
    let scope = AiScope {
        include: include.iter().map(|s| s.to_string()).collect(),
        ..AiScope::default()
    };
    vfs_content::ai_scope::save(&app.data, &scope).unwrap();
    svc.notify_scope_changed();
}

fn stored(app: &App) -> usize {
    let store = vfs_semantic::store::Store::open(&app.db).unwrap();
    let set = store.search_set().unwrap().expect("a complete set").0;
    store.hashes(set).unwrap().len()
}

/// VFS-55 AC-11 (R5a), VFS-63 AC-3 (R3), AC-4 (R4): following the AI scope, as the app does,
/// with no folder chosen nothing is downloaded, embedded or served and the status says why;
/// choosing one starts a run at once, without the wait for content indexing to settle.
#[test]
fn with_no_folder_chosen_it_waits_for_one() {
    let app = App {
        follow_ai_scope: true,
        change_quiet: Duration::from_secs(600),
        ..App::new(0)
    };
    let root = index_folder(&app, "datos", 1);
    let svc = app.start("https://h/model");
    svc.set_enabled(true);
    let s = wait_for(&svc, "no folders", |s| s.phase == Phase::NoFolders);
    assert_eq!((s.done, s.total, s.searchable), (0, 0, false), "{s:?}");
    assert!(svc.ranker().is_none());
    assert!(
        !service::model_dir(&app.data, &LOCAL_MODEL).exists(),
        "no download"
    );
    svc.notify_content_changed(); // new text reported too: it does not delay the choice
    choose(&app, &svc, &[&root]);
    wait_for(&svc, "finished", |s| s.phase == Phase::Finished);
    assert!(service::model_dir(&app.data, &LOCAL_MODEL)
        .join("model.onnx")
        .is_file());
    choose(&app, &svc, &[]);
    wait_for(&svc, "no folders again", |s| {
        s.phase == Phase::NoFolders && !s.searchable
    });
    let t = Instant::now();
    while stored(&app) > 0 {
        assert!(t.elapsed() < Duration::from_secs(60), "the vectors stay");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// VFS-63 AC-3 (R3): a choice that cannot be read, and one emptied while documents wait to be
/// read, stop serving at once, also after a restart, although the vectors are kept on disk;
/// they serve again with the choice.
#[test]
fn without_a_choice_the_kept_vectors_do_not_serve() {
    let app = App {
        follow_ai_scope: true,
        ..App::new(0)
    };
    let root = index_folder(&app, "datos", 2);
    let svc = app.start("https://h/model");
    choose(&app, &svc, &[&root]);
    svc.set_enabled(true);
    let ready = |s: &Status| s.phase == Phase::Finished && s.searchable;
    wait_for(&svc, "finished", ready);

    vfs_content::testing::set_queued(&app.db, 1, true).unwrap();
    choose(&app, &svc, &[]);
    assert!(svc.ranker().is_none(), "emptied");
    wait_for(&svc, "no folders", |s| s.phase == Phase::NoFolders);
    vfs_content::testing::set_queued(&app.db, 1, false).unwrap();

    choose(&app, &svc, &[&root]);
    wait_for(&svc, "finished again", ready);
    let file = app.data.join(vfs_content::ai_scope::SCOPE_FILE);
    std::fs::write(&file, "{").unwrap();
    svc.notify_scope_changed();
    assert!(svc.ranker().is_none(), "unreadable");
    wait_for(&svc, "unreadable", |s| s.phase == Phase::NoFolders);
    drop(svc);
    let svc = app.start("https://h/model");
    assert!(svc.ranker().is_none(), "unreadable after a restart");
    assert_eq!(stored(&app), 2, "the vectors are kept");
    choose(&app, &svc, &[&root]);
    assert!(svc.ranker().is_some(), "chosen again");
}

/// VFS-68 AC-2 (R3): search by meaning is ready once the chosen folders are read, although
/// documents of other folders still wait; not while one of the chosen folders waits.
#[test]
fn ready_once_the_chosen_folders_are_read() {
    let app = App {
        follow_ai_scope: true,
        ..App::new(0)
    };
    let chosen = index_folder(&app, "elegida", 2);
    index_folder(&app, "otra", 1);
    let queue = |id: i64| {
        let conn = vfs_core::db::open_rw(&app.db).unwrap();
        let (dir, name): (i64, String) = conn
            .query_row("SELECT dir_id, name FROM files WHERE id = ?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        vfs_content::testing::set_queued_at(&app.db, id, dir, &name).unwrap();
    };
    queue(2);
    queue(3);
    let svc = app.start("https://h/model");
    choose(&app, &svc, &[&chosen]);
    svc.set_enabled(true);
    let s = wait_for(&svc, "one waits", |s| s.phase == Phase::NoContent);
    assert!(!s.searchable, "{s:?}");
    vfs_content::testing::set_queued(&app.db, 2, false).unwrap();
    queue(3);
    svc.notify_content_changed();
    wait_for(&svc, "ready", |s| {
        s.phase == Phase::Finished && s.searchable
    });
}

/// VFS-63 AC-5 (R5): chosen folders with no read document finish without serving, which the
/// status line tells apart from being ready.
#[test]
fn chosen_folders_with_no_document_do_not_serve() {
    let app = App {
        follow_ai_scope: true,
        ..App::new(0)
    };
    index_folder(&app, "otros", 2);
    let empty = index_folder(&app, "vacia", 0);
    let svc = app.start("https://h/model");
    choose(&app, &svc, &[&empty]);
    svc.set_enabled(true);
    let s = wait_for(&svc, "finished", |s| s.phase == Phase::Finished);
    assert!(!s.searchable && svc.ranker().is_none(), "{s:?}");
}

/// VFS-63 AC-4 (R4): removing the folders ends a download in flight.
#[test]
fn removing_the_folders_ends_the_download() {
    let app = App {
        follow_ai_scope: true,
        endless_download: true,
        ..App::new(0)
    };
    let root = index_folder(&app, "datos", 1);
    let svc = app.start("https://h/model");
    choose(&app, &svc, &[&root]);
    svc.set_enabled(true);
    let downloading = |s: &Status| matches!(s.phase, Phase::Downloading { .. });
    wait_for(&svc, "downloading", downloading);
    choose(&app, &svc, &[]);
    wait_for(&svc, "no folders", |s| s.phase == Phase::NoFolders);
}

/// VFS-63 AC-4 (R4): another choice ends the run in flight; the next one embeds the folders
/// chosen now and not the rest of the old ones.
#[test]
fn another_choice_ends_the_run_in_flight() {
    let app = App {
        follow_ai_scope: true,
        busy_after: Some(1),
        ..App::new(0)
    };
    let many = index_folder(&app, "muchos", 100);
    let few = index_folder(&app, "pocos", 3);
    let svc = app.start("https://h/model");
    choose(&app, &svc, &[&many]);
    svc.set_enabled(true);
    wait_for(&svc, "part way", |s| {
        s.done > 0 && matches!(s.phase, Phase::Waiting { .. })
    });
    choose(&app, &svc, &[&few]);
    app.busy.store(false, Ordering::Relaxed);
    wait_for(&svc, "finished", |s| s.phase == Phase::Finished);
    assert_eq!(stored(&app), 3);
    let log = app.log.lock().unwrap();
    assert!(log.iter().all(|s| s.done < 100), "the old run went on");
}

/// VFS-29 AC-4 (R4): with the switch on, a document content indexing reads later is
/// embedded without asking again, once content indexing reports it; with no report, no run.
#[test]
fn new_documents_are_embedded_without_asking() {
    let app = App::new(2);
    let svc = app.start("https://h/model");
    svc.set_enabled(true);
    wait_for(&svc, "finished", |s| s.phase == Phase::Finished);
    let store = vfs_semantic::store::Store::open(&app.db).unwrap();
    let (set, _) = store.search_set().unwrap().unwrap();
    let before = store.count(set).unwrap();
    vfs_content::testing::write_doc(&app.db, 50, "Un documento nuevo, con otro texto.").unwrap();
    // Nothing runs on its own: only content indexing's report starts a run (VFS-50).
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(store.count(set).unwrap(), before, "no run without a report");
    assert_eq!(svc.status().phase, Phase::Finished);
    svc.notify_content_changed();
    let t = Instant::now();
    while store.count(set).unwrap() == before {
        assert!(
            t.elapsed() < Duration::from_secs(30),
            "the new text was not embedded"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(store.count(set).unwrap(), before + 1);
    // The ranker reloads its rows after the run, so the new document is found by meaning.
    let ranker = svc.ranker().unwrap();
    let t = Instant::now();
    loop {
        match ranker.rank("Un documento nuevo, con otro texto.", 1) {
            Ok(h) if h.first().map(|h| h.file_id) == Some(50) => break,
            _ if t.elapsed() < Duration::from_secs(30) => {
                std::thread::sleep(Duration::from_millis(50))
            }
            other => panic!("{other:?}"),
        }
    }
}

/// VFS-29 R7 (VFS-27 R7): the run waits while the name indexer is busy, holds while paused,
/// and finishes once resumed.
#[test]
fn the_run_follows_the_pace_and_the_pause() {
    let app = App::new(60);
    app.busy.store(true, Ordering::Relaxed);
    let svc = app.start("https://h/model");
    svc.set_enabled(true);
    wait_for(&svc, "waiting for the name indexer", |s| {
        s.phase
            == Phase::Waiting {
                reason: WaitKind::NameIndexing,
            }
    });
    svc.set_paused(true);
    wait_for(&svc, "paused", |s| s.phase == Phase::Paused);
    app.busy.store(false, Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(svc.status().phase, Phase::Paused, "holds while paused");
    svc.set_paused(false);
    wait_for(&svc, "finished", |s| {
        s.phase == Phase::Finished && s.searchable
    });
}

/// VFS-29 R7: a download that fails is reported and tried again later; nothing counts as
/// installed and nothing is embedded.
#[test]
fn a_failed_download_is_reported() {
    let app = App::new(2);
    let svc = app.start("https://h/missing");
    svc.set_enabled(true);
    let s = wait_for(&svc, "failed", |s| matches!(s.phase, Phase::Failed { .. }));
    assert!(!s.searchable);
    assert!(!vfs_semantic::store::exists(&app.db));
    svc.set_enabled(false);
    assert_eq!(svc.status().phase, Phase::Off);
}

/// VFS-29 R7: while embedding, the status gives the time left; it is cleared at the end.
#[test]
fn embedding_shows_the_time_left() {
    let app = App::new(60);
    let svc = app.start("https://h/model");
    svc.set_enabled(true);
    let end = wait_for(&svc, "finished", |s| s.phase == Phase::Finished);
    assert_eq!(end.seconds_left, None);
    let log = app.log.lock().unwrap();
    assert!(
        log.iter()
            .any(|s| s.phase == Phase::Embedding && s.done < s.total && s.seconds_left.is_some()),
        "no status with the time left"
    );
}

/// VFS-29 R7: a failed download is tried again with backoff, and succeeds once the server
/// answers, with no action from the user.
#[test]
fn a_failed_download_is_retried() {
    let mut app = App::new(2);
    app.fail_first = 2;
    let svc = app.start("https://h/model");
    svc.set_enabled(true);
    wait_for(&svc, "finished after retries", |s| {
        s.phase == Phase::Finished && s.searchable
    });
    let log = app.log.lock().unwrap();
    assert!(log.iter().any(|s| matches!(s.phase, Phase::Failed { .. })));
}

/// VFS-29 AC-4 (R4): content indexing's report arriving while the run waits on the pace is
/// not lost: the document it reports is embedded after the run.
#[test]
fn a_report_during_a_pace_wait_is_not_lost() {
    let mut app = App::new(60);
    app.busy_after = Some(16);
    let svc = app.start("https://h/model");
    svc.set_enabled(true);
    wait_for(&svc, "waiting part way", |s| {
        s.done > 0
            && s.phase
                == Phase::Waiting {
                    reason: WaitKind::NameIndexing,
                }
    });
    vfs_content::testing::write_doc(&app.db, 500, "Documento que llega durante la espera.")
        .unwrap();
    svc.notify_content_changed();
    app.busy.store(false, Ordering::Relaxed);
    let hash = vfs_semantic::store::text_hash("Documento que llega durante la espera.");
    let t = Instant::now();
    loop {
        let found = vfs_semantic::store::Store::open(&app.db)
            .ok()
            .and_then(|s| {
                let (set, _) = s.search_set().ok()??;
                Some(s.hashes(set).ok()?.contains(&hash))
            })
            .unwrap_or(false);
        if found {
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(60), "{:?}", svc.status());
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// VFS-29 R7: the time left appears only once a batch past the first has a rate: the first
/// batch's time includes the run's read of the archive.
#[test]
fn the_time_left_waits_for_a_rate() {
    let app = App::new(60);
    let svc = app.start("https://h/model");
    svc.set_enabled(true);
    wait_for(&svc, "finished", |s| s.phase == Phase::Finished);
    let log = app.log.lock().unwrap();
    let first = log
        .iter()
        .find(|s| s.phase == Phase::Embedding && s.done > 0)
        .expect("a progress status");
    assert_eq!(first.seconds_left, None, "{first:?}");
}

/// VFS-29 (VFS-21 R5): after an update that did not install, the service starts again and
/// embeds what arrived meanwhile.
#[test]
fn it_restarts_after_a_failed_update() {
    let app = App::new(2);
    let svc = app.start("https://h/model");
    svc.set_enabled(true);
    wait_for(&svc, "finished", |s| s.phase == Phase::Finished);
    assert!(svc.shutdown(Duration::from_secs(10)));
    vfs_content::testing::write_doc(&app.db, 70, "Texto que llega durante la actualización.")
        .unwrap();
    svc.restart_after_failed_update();
    let hash = vfs_semantic::store::text_hash("Texto que llega durante la actualización.");
    let t = Instant::now();
    loop {
        let s = vfs_semantic::store::Store::open(&app.db).unwrap();
        let (set, _) = s.search_set().unwrap().unwrap();
        if s.hashes(set).unwrap().contains(&hash) {
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(30), "{:?}", svc.status());
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The names of the model folders on disk.
fn model_folders(app: &App) -> Vec<String> {
    let dirs = std::fs::read_dir(app.data.join(service::MODELS_DIR)).unwrap();
    let mut names: Vec<String> = dirs
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// VFS-69 AC-5, AC-6 (R5, R6): half way through the change to another model, searches go on with
/// the vectors and the model of the one before, also after a restart; going back drops what was
/// prepared; and once the change ends, one set and one model are left and serve.
#[test]
fn another_model_replaces_the_one_in_use_only_when_ready() {
    let mut app = App::new(60);
    let svc = app.start("https://h/model");
    svc.set_enabled(true);
    wait_for(&svc, "finished", |s| s.phase == Phase::Finished);
    drop(svc);

    app.busy_after = Some(16);
    let svc = app.start("https://h/model");
    let finds = |svc: &MeaningService| {
        let ranker = svc.ranker().expect("a ranker");
        let text = "Documento 2. ".repeat(150) + "Final 2.";
        ranker.rank(&text, 3).unwrap().len()
    };
    let part_way = |svc: &MeaningService| {
        wait_for(svc, "waiting part way", |s| {
            s.done > 0 && matches!(s.phase, Phase::Waiting { .. })
        })
    };
    let store = || vfs_semantic::store::Store::open(&app.db).unwrap();
    let serves = |model: &ModelId| {
        let s = store();
        let (set, _) = s.search_set().unwrap().unwrap();
        s.is_of(set, model).unwrap()
    };
    svc.set_model(PRECISE.name);
    part_way(&svc);
    assert!(serves(&LOCAL_MODEL));
    assert_eq!(finds(&svc), 3);
    drop(svc);

    // Restarted, it goes on with the model chosen; going back leaves the first one alone.
    let svc = app.start("https://h/model");
    wait_for(&svc, "waiting", |s| {
        matches!(s.phase, Phase::Waiting { .. })
    });
    assert_eq!(svc.status().settings.model.as_deref(), Some(PRECISE.name));
    assert_eq!(finds(&svc), 3);
    svc.set_model(LOCAL_MODEL.name);
    app.busy.store(false, Ordering::Relaxed);
    let t = Instant::now();
    while model_folders(&app) != [LOCAL_MODEL.name] {
        assert!(t.elapsed() < Duration::from_secs(60), "{:?}", svc.status());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(store().count(store().set_id(&PRECISE).unwrap()).unwrap(), 0);
    assert!(serves(&LOCAL_MODEL));
    drop(svc);

    app.busy_after = None;
    let svc = app.start("https://h/model");
    svc.set_model(PRECISE.name);
    let t = Instant::now();
    while model_folders(&app) != [PRECISE.name] {
        assert!(t.elapsed() < Duration::from_secs(60), "{:?}", svc.status());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(serves(&PRECISE));
    assert_eq!(finds(&svc), 3);
}

/// VFS-69 AC-4 (R4): a model that fails, or is much slower than accepted, on this computer is given
/// up before it prepares anything: the one before stays chosen and serving, its files are the
/// only ones left, and the settings say why until the user chooses again.
#[test]
fn a_model_that_fails_its_trial_is_given_up() {
    let mut app = App::new(8);
    for (hook, why) in [
        ("--test-hook=slow:300", Refusal::TooSlow),
        ("--test-hook=none", Refusal::Failed),
    ] {
        app.precise_hooks = &[];
        let svc = app.start("https://h/model");
        svc.set_enabled(true);
        wait_for(&svc, "finished", |s| s.phase == Phase::Finished);
        drop(svc);
        app.precise_hooks = Box::leak(Box::new([hook]));
        let svc = app.start("https://h/model");
        svc.set_model(PRECISE.name);
        wait_for(&svc, "given up", |s| {
            s.settings.refused == Some(why) && s.phase == Phase::Finished
        });
        assert_eq!(
            svc.status().settings.model.as_deref(),
            Some(LOCAL_MODEL.name)
        );
        assert!(svc.status().searchable);
        assert_eq!(service::load_settings(&app.data), svc.status().settings);
        assert_eq!(model_folders(&app), [LOCAL_MODEL.name]);
        let store = vfs_semantic::store::Store::open(&app.db).unwrap();
        assert!(!store.has_vectors_of(&PRECISE).unwrap());
        svc.set_model(LOCAL_MODEL.name);
        assert_eq!(svc.status().settings.refused, None);
    }
}

/// VFS-69 AC-8 (R9): a graphics card that stops working once the documents are prepared stops
/// only the new ones: the run says it failed and is tried again, the model stays chosen, and
/// searches go on with the vectors there are.
#[test]
fn a_card_that_fails_later_leaves_searches_working() {
    let mut app = App::new(8);
    let svc = app.start("https://h/model");
    svc.set_enabled(true);
    svc.set_model(PRECISE.name);
    wait_for(&svc, "prepared", |s| {
        s.phase == Phase::Finished && svc.serves(PRECISE.name)
    });
    drop(svc);
    app.precise_hooks = &["--test-hook=none"];
    vfs_content::testing::write_doc(&app.db, 50, "Un documento nuevo.").unwrap();
    let svc = app.start("https://h/model");
    let st = wait_for(&svc, "failed", |s| matches!(s.phase, Phase::Failed { .. }));
    assert!(st.searchable);
    assert_eq!(st.settings.model.as_deref(), Some(PRECISE.name));
    assert_eq!(st.settings.refused, None);
    assert!(svc.serves(PRECISE.name));
    let hits = svc.ranker().unwrap().rank("Documento 3.", 5).unwrap();
    assert!(!hits.is_empty());
}
