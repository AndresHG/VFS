//! Search by meaning in the app (VFS-29 R1, R1a, R4, R7, R11–R16): the service from
//! `vfs-semantic` started next to the index, the HTTP fetcher its download uses, the
//! numbers the confirmation shows (download size, time for this archive, memory), its status
//! events, the commands the interface calls, and the ranker every content search and
//! question fuses with BM25. With the switch off it creates nothing and starts no thread.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::graphics::{self, Graphics};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Runtime, State};
use vfs_content::ai_scope::{AiScope, ScopeState};
use vfs_core::api::ApiError;
use vfs_core::Vfs;
use vfs_semantic::client::{WorkerConfig, DEFAULT_MEM_CAP};
use vfs_semantic::install::{self, Fetch};
use vfs_semantic::search::{MeaningConfig, IDLE_RELEASE, QUERY_TIMEOUT};
use vfs_semantic::service::{self, MeaningService, ModelSetup, ServiceConfig, Status};
use vfs_semantic::{ModelId, LOCAL_MODEL, MODELS};

/// Event carrying the service status.
pub const EVENT_MEANING_STATUS: &str = "meaning-status";

/// Where this version's release assets are (the worker, D21).
pub const RELEASES: &str = "https://github.com/AndresHG/VFS/releases/download";

/// Threads the background embedding uses (29b measured 2; the rest of the PC stays usable).
const EMBED_THREADS: usize = 2;
/// Wall clock per batch of the background run.
const BATCH_TIMEOUT: Duration = Duration::from_secs(300);

/// Time per chunk at two threads: measured on the development Mac (29c, D18), and the upper
/// estimate for the slow target PC (D16), for the range the confirmation shows.
const MS_PER_CHUNK_FAST: u64 = 90;
const MS_PER_CHUNK_SLOW: u64 = 230;
/// The same for the more precise model on a graphics card (116 ms measured on an M1 Pro; others
/// unknown). Over 3× as long as the slow one, it is given up (VFS-69 R4).
const MS_PER_CHUNK_GRAPHICS: (u64, u64) = (120, 150);
/// Memory the worker needs while embedding (87–94 MB measured at two threads, VFS-61 R3).
const WORKER_RAM_BYTES: u64 = 100 * 1024 * 1024;
/// Memory the query model needs while «Documentos» or a chat is in use (53–59 MB measured,
/// VFS-61 R3), released after [`IDLE_RELEASE`] without a search.
const SEARCH_RAM_BYTES: u64 = 60 * 1024 * 1024;
/// Both for the more precise model (450 and 145 MB measured, VFS-69).
const PRECISE_RAM_BYTES: (u64, u64) = (460 * 1024 * 1024, 150 * 1024 * 1024);

/// The app's HTTP client for the download (the reqwest already in the binary), built on the
/// first request: a blocking client starts a thread, which must not exist while search by
/// meaning is off (R15).
#[derive(Default)]
struct HttpFetch {
    client: std::sync::OnceLock<Result<reqwest::blocking::Client, String>>,
}

impl HttpFetch {
    fn client(&self) -> std::io::Result<&reqwest::blocking::Client> {
        self.client
            .get_or_init(|| {
                if rustls::crypto::CryptoProvider::get_default().is_none() {
                    let _ = rustls::crypto::ring::default_provider().install_default();
                }
                reqwest::blocking::Client::builder()
                    .connect_timeout(Duration::from_secs(20))
                    .timeout(None)
                    .build()
                    .map_err(|e| e.to_string())
            })
            .as_ref()
            .map_err(|e| std::io::Error::other(e.clone()))
    }
}

impl Fetch for HttpFetch {
    fn get(&self, url: &str) -> std::io::Result<Box<dyn Read + Send>> {
        let r = self
            .client()?
            .get(url)
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(std::io::Error::other)?;
        Ok(Box::new(r))
    }
}

/// Whether a content status means new text may have been read: a finished content run (R4).
pub fn content_status_reports_text(status: &vfs_content::service::Status) -> bool {
    status.phase == vfs_content::service::Phase::Finished
}

/// The app's search by meaning and the index it serves (managed Tauri state).
#[derive(Default)]
pub struct MeaningRuns(Mutex<Option<(Arc<MeaningService>, PathBuf)>>);

impl MeaningRuns {
    /// Starts the service next to the index; with the switch off it starts no thread.
    pub fn start<R: Runtime>(&self, app: &AppHandle<R>, vfs: Vfs, index_db: &Path) {
        let Some(data_dir) = index_db.parent().map(Path::to_path_buf) else {
            return;
        };
        let fetch = HttpFetch::default();
        let version = app.package_info().version.to_string();
        let base = format!("{RELEASES}/v{version}/");
        let pubkey = updater_pubkey(app);
        let setup = |&model: &ModelId| {
            let model_dir = service::model_dir(&data_dir, &model);
            ModelSetup {
                downloads: install::downloads(&model, &base, &pubkey),
                trial: model
                    .graphics
                    .then_some(Duration::from_millis(3 * MS_PER_CHUNK_GRAPHICS.1)),
                worker: WorkerConfig {
                    program: model_dir.join(install::worker_file()),
                    args: Vec::new(),
                    model_dir,
                    model,
                    threads: EMBED_THREADS,
                    foreground: false,
                    // 0.45 GB measured; some graphics drivers count their buffers as ours.
                    mem_cap: DEFAULT_MEM_CAP * if model.graphics { 2 } else { 1 },
                    timeout: BATCH_TIMEOUT,
                },
            }
        };
        let models: Vec<ModelSetup> = MODELS.iter().map(setup).collect();
        let query = |m: &ModelSetup| WorkerConfig {
            threads: 1,
            foreground: true,
            timeout: QUERY_TIMEOUT,
            ..m.worker.clone()
        };
        let query = MeaningConfig {
            workers: models.iter().map(query).collect(),
            idle: IDLE_RELEASE,
        };
        let cfg = ServiceConfig {
            index_db: index_db.to_path_buf(),
            data_dir: data_dir.clone(),
            models,
            query,
            pace: vfs_content::pace::PaceConfig::default(),
            change_quiet: service::CHANGE_QUIET,
            retry_first: service::RETRY_FIRST,
            follow_ai_scope: true,
        };
        let emitter = app.clone();
        let svc = MeaningService::start(
            cfg,
            Box::new(fetch),
            crate::content::app_probes(vfs, data_dir),
            Box::new(move |status: &Status| {
                if let Err(e) = emitter.emit(EVENT_MEANING_STATUS, status) {
                    log::warn!("emit {EVENT_MEANING_STATUS}: {e}");
                }
            }),
        );
        *self.lock() = Some((Arc::new(svc), index_db.to_path_buf()));
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<(Arc<MeaningService>, PathBuf)>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn service(&self) -> Option<Arc<MeaningService>> {
        self.lock().as_ref().map(|(s, _)| Arc::clone(s))
    }

    fn index_db(&self) -> Option<PathBuf> {
        self.lock().as_ref().map(|(_, db)| db.clone())
    }

    /// The ranker content searches and questions fuse with BM25 (R11), while the switch is on
    /// and a complete vector set exists.
    pub fn ranker(&self) -> Option<Arc<dyn vfs_content::Meaning>> {
        self.service()?.ranker()
    }

    /// Content indexing read new or changed documents (R4).
    pub fn notify_content_changed(&self) {
        if let Some(s) = self.service() {
            s.notify_content_changed();
        }
    }

    /// What the AI may read changed (VFS-55 R5a): the next run follows it.
    pub fn notify_scope_changed(&self) {
        if let Some(s) = self.service() {
            s.notify_scope_changed();
        }
    }

    /// Whether search by meaning is switched on.
    pub fn enabled(&self) -> bool {
        self.service().is_some_and(|s| s.status().settings.enabled)
    }

    /// The update did not install: search by meaning goes on.
    pub fn restart_after_failed_update(&self) {
        if let Some(s) = self.service() {
            s.restart_after_failed_update();
        }
    }

    /// Ends the thread and the workers before the app is replaced or closes.
    pub fn stop_for_update(&self) {
        if let Some(s) = self.service() {
            if !s.shutdown(crate::content::STOP_GRACE) {
                log::warn!("search by meaning still running after the stop");
            }
        }
    }
}

/// The searcher of `index_db` with the ranker attached when search by meaning serves (R11,
/// D15): every caller of `retrieve`, the «Documentos» tab and questions alike, uses this.
pub fn searcher<R: Runtime>(
    app: &AppHandle<R>,
    index_db: &Path,
) -> Result<vfs_content::Searcher, vfs_content::Error> {
    let s = vfs_content::Searcher::open(index_db)?;
    Ok(
        match app.try_state::<MeaningRuns>().and_then(|m| m.ranker()) {
            Some(r) => s.with_meaning(r),
            None => s,
        },
    )
}

/// The updater's public key from `tauri.conf.json`, which also signs the worker (D21).
fn updater_pubkey<R: Runtime>(app: &AppHandle<R>) -> String {
    app.config()
        .plugins
        .0
        .get("updater")
        .and_then(|u| u.get("pubkey"))
        .and_then(|k| k.as_str())
        .unwrap_or_default()
        .to_owned()
}

fn unavailable() -> ApiError {
    vfs_core::Error::Unavailable("search by meaning".into()).into()
}

/// What the confirmation shows before anything is downloaded (R1a).
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MeaningOffer {
    /// 0 when the model is already on this PC (VFS-63 R1).
    pub download_bytes: u64,
    /// Whether folders are chosen in «Qué puede leer la IA» (VFS-63 R1).
    pub folders_chosen: bool,
    /// Read documents it would prepare, those the AI may read, and all read documents.
    pub documents: u64,
    pub total_documents: u64,
    /// Chunks of the documents it would prepare.
    pub chunks: u64,
    /// Time to embed them, on a fast PC and on a slow one.
    pub seconds_fast: u64,
    pub seconds_slow: u64,
    pub ram_bytes: u64,
    /// Memory while searching, and the minutes without a search after which it is released.
    pub search_ram_bytes: u64,
    pub idle_minutes: u64,
    /// Whether searches use this model already, so there is nothing to prepare (VFS-69 R6).
    pub ready: bool,
    /// What the prepared documents take on disk, and what this computer has free (VFS-69 R3).
    pub disk_bytes: u64,
    pub free_disk_bytes: Option<u64>,
    pub free_ram_bytes: Option<u64>,
}

/// The offer of `model` for an archive of `chunks` chunks and a download of `download_bytes`.
pub fn offer_for(model: &ModelId, chunks: u64, download_bytes: u64) -> MeaningOffer {
    let (fast, slow) = if model.graphics {
        MS_PER_CHUNK_GRAPHICS
    } else {
        (MS_PER_CHUNK_FAST, MS_PER_CHUNK_SLOW)
    };
    let (ram_bytes, search_ram_bytes) = if model.graphics {
        PRECISE_RAM_BYTES
    } else {
        (WORKER_RAM_BYTES, SEARCH_RAM_BYTES)
    };
    MeaningOffer {
        download_bytes,
        folders_chosen: false,
        documents: 0,
        total_documents: 0,
        chunks,
        seconds_fast: chunks * fast / 1000,
        seconds_slow: chunks * slow / 1000,
        ram_bytes,
        search_ram_bytes,
        idle_minutes: IDLE_RELEASE.as_secs() / 60,
        ready: false,
        // A byte per dimension, and an eighth more for the tables around them (measured on
        // 334,000 chunks of the light model).
        disk_bytes: chunks * model.dim as u64 * 9 / 8,
        free_disk_bytes: None,
        free_ram_bytes: None,
    }
}

/// The offer for the documents the AI may read, which are the ones the service embeds
/// (VFS-55 R5a, VFS-63 R1).
pub fn offer(
    index_db: &Path,
    model: &ModelId,
    download_bytes: u64,
) -> Result<MeaningOffer, ApiError> {
    let data_dir = index_db.parent().unwrap_or(Path::new(""));
    let scope = match ScopeState::load(data_dir) {
        ScopeState::Chosen(s) => s,
        _ => AiScope::default(),
    };
    let (documents, total_documents) = crate::ai_scope::shown_docs(index_db, &scope)?;
    let chunks = crate::ai_scope::shown_chunks(index_db, documents, total_documents);
    Ok(MeaningOffer {
        folders_chosen: scope.chooses_any(),
        documents,
        total_documents,
        free_disk_bytes: vfs_core::probes::free_space(data_dir),
        free_ram_bytes: vfs_core::probes::free_memory(),
        ..offer_for(model, chunks, download_bytes)
    })
}

#[tauri::command(async)]
pub fn meaning_status(runs: State<'_, MeaningRuns>) -> Result<Status, ApiError> {
    Ok(runs.service().ok_or_else(unavailable)?.status())
}

/// The model the documents are prepared with.
pub fn chosen(data_dir: &Path) -> &'static ModelId {
    let name = service::load_settings(data_dir).model;
    let named = MODELS.iter().find(|m| name.as_deref() == Some(m.name));
    named.unwrap_or(&LOCAL_MODEL)
}

/// The model called `name`, which the graphics card must serve if it needs one (VFS-69 R2).
fn model_named(name: &str) -> Result<&'static ModelId, ApiError> {
    MODELS
        .iter()
        .find(|m| m.name == name && (!m.graphics || graphics::detect() == Graphics::Usable))
        .ok_or_else(unavailable)
}

/// Whether «Más preciso» can be offered here, asked when «Avanzado» opens (VFS-69 R2, R8).
#[tauri::command(async)]
pub fn meaning_graphics() -> Graphics {
    graphics::detect()
}

/// The model to prepare the documents with, after its question (VFS-69 R1, R3, R6).
#[tauri::command(async)]
pub fn meaning_set_model(runs: State<'_, MeaningRuns>, model: String) -> Result<Status, ApiError> {
    let s = runs.service().ok_or_else(unavailable)?;
    let model = model_named(&model)?;
    if !s.status().settings.enabled {
        return Err(unavailable());
    }
    s.set_model(model.name);
    Ok(s.status())
}

/// The numbers of the confirmation (R1a), for `model`, or the one chosen (VFS-69 R3).
#[tauri::command(async)]
pub fn meaning_offer<R: Runtime>(
    app: AppHandle<R>,
    runs: State<'_, MeaningRuns>,
    model: Option<String>,
) -> Result<MeaningOffer, ApiError> {
    let service = runs.service().ok_or_else(unavailable)?;
    let db = runs.index_db().ok_or_else(unavailable)?;
    let data_dir = db.parent().unwrap_or(Path::new(""));
    let model = match model {
        Some(name) => model_named(&name)?,
        None => chosen(data_dir),
    };
    let version = app.package_info().version.to_string();
    let downloads = install::downloads(model, &format!("{RELEASES}/v{version}/"), "");
    let model_dir = service::model_dir(data_dir, model);
    let left = if install::installed(&model_dir, &downloads) {
        0
    } else {
        install::download_bytes(&downloads)
    };
    Ok(MeaningOffer {
        ready: service.serves(model.name),
        ..offer(&db, model, left)?
    })
}

/// «Búsqueda por significado» (R1): on, after the confirmation, downloads and embeds; off,
/// stops and releases (it may wait a few seconds for the run, so never on the main thread).
#[tauri::command(async)]
pub fn meaning_set_enabled(
    runs: State<'_, MeaningRuns>,
    content: State<'_, crate::content::ContentRuns>,
    on: bool,
) -> Result<Status, ApiError> {
    let s = runs.service().ok_or_else(unavailable)?;
    // R1: available only while content search is on.
    if on && !content.enabled() {
        return Err(vfs_core::Error::Unavailable("content search is off".into()).into());
    }
    s.set_enabled(on);
    Ok(s.status())
}

/// Content search was switched off: search by meaning, which needs it, goes off too (R1).
pub fn content_switched_off<R: Runtime>(app: &AppHandle<R>) {
    if let Some(s) = app.try_state::<MeaningRuns>().and_then(|m| m.service()) {
        if s.status().settings.enabled {
            s.set_enabled(false);
        }
    }
}

#[tauri::command(async)]
pub fn meaning_set_paused(runs: State<'_, MeaningRuns>, paused: bool) -> Result<Status, ApiError> {
    let s = runs.service().ok_or_else(unavailable)?;
    s.set_paused(paused);
    Ok(s.status())
}

/// The «Documentos» tab opened: the vectors and the query model load ahead of the first
/// search, which otherwise waits for them up to the query limit (R13).
#[tauri::command(async)]
pub fn meaning_warm(runs: State<'_, MeaningRuns>) -> Result<(), ApiError> {
    if let Some(s) = runs.service() {
        s.warm();
    }
    Ok(())
}

/// «Relacionados» (VFS-53 R4–R7): the documents closest to `file_id` by meaning, as
/// document hits with their closest passage; computed now, nothing kept. Unavailable while
/// search by meaning does not serve (R4, R9: then `vectors.db` is not even opened).
#[tauri::command(async)]
pub fn related_documents(
    runs: State<'_, MeaningRuns>,
    file_id: i64,
) -> Result<Vec<vfs_content::ContentHit>, ApiError> {
    if runs.ranker().is_none() {
        return Err(unavailable());
    }
    let db = runs.index_db().ok_or_else(unavailable)?;
    let io = |e: String| ApiError::from(vfs_core::Error::Io(std::io::Error::other(e)));
    let related = vfs_semantic::related::related(&db, file_id, vfs_semantic::related::MAX_RELATED)
        .map_err(|e| io(e.to_string()))?;
    let triples: Vec<(i64, u32, f32)> = related
        .iter()
        .map(|r| (r.file_id, r.ordinal, r.score))
        .collect();
    vfs_content::Searcher::open(&db)
        .and_then(|s| s.related_hits(&triples))
        .map_err(|e| io(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vfs_semantic::PRECISE_MODEL;

    /// VFS-29 AC-1 (R15): the download's HTTP client, and the thread it starts, exist only
    /// after the first request.
    #[test]
    fn the_http_client_waits_for_the_first_request() {
        let f = HttpFetch::default();
        assert!(f.client.get().is_none());
    }

    /// VFS-29 AC-4 (R4): a finished content run reports new text; a run in progress does not.
    #[test]
    fn a_finished_content_run_reports_text() {
        use vfs_content::service::{Phase, Settings, Status as C};
        let st = |phase| C {
            settings: Settings::default(),
            phase,
            done: 1,
            total: 1,
            per_hour: None,
            seconds_left: None,
        };
        assert!(content_status_reports_text(&st(Phase::Finished)));
        assert!(!content_status_reports_text(&st(Phase::Reading)));
        assert!(!content_status_reports_text(&st(Phase::Off)));
    }

    /// VFS-29 R1a: the confirmation gives the download size, the time for this archive on a
    /// fast and a slow PC, the memory needed while preparing and while searching, and when the
    /// search memory is released (R15).
    #[test]
    fn the_offer_scales_with_the_archive() {
        let o = offer_for(&LOCAL_MODEL, 540_000, 158_000_000);
        assert_eq!(o.download_bytes, 158_000_000);
        assert!(o.seconds_fast < o.seconds_slow);
        // 540,000 chunks: between about 13 h and 35 h (D16, D18).
        assert!((12 * 3600..15 * 3600).contains(&o.seconds_fast), "{o:?}");
        assert!((30 * 3600..36 * 3600).contains(&o.seconds_slow), "{o:?}");
        // The memory while searching (VFS-61 AC-4) and when it is released (VFS-29 R15).
        assert!(0 < o.search_ram_bytes && o.search_ram_bytes < o.ram_bytes);
        assert_eq!(o.idle_minutes, IDLE_RELEASE.as_secs() / 60);
        assert_eq!(offer_for(&LOCAL_MODEL, 0, 1).seconds_slow, 0);
    }

    /// VFS-69 AC-3 (R3): the more precise model's offer has its own figures: more memory, and
    /// twice the disk.
    #[test]
    fn the_precise_model_has_its_own_figures() {
        let light = offer_for(&LOCAL_MODEL, 334_000, 0);
        let precise = offer_for(&PRECISE_MODEL, 334_000, 0);
        assert_eq!(precise.disk_bytes, 2 * light.disk_bytes);
        assert!((280_000_000..300_000_000).contains(&precise.disk_bytes));
        assert!(precise.ram_bytes > 4 * light.ram_bytes);
        assert!((10 * 3600..12 * 3600).contains(&precise.seconds_fast));
    }
}
