//! Unit tests of the scheduler internals: re-walk requests, retries, renames (VFS-1 AC-7).

use std::cell::Cell;
use std::fs;

use super::*;

/// A tree with one `archivo.txt` in each of `dirs`, registered as a root.
struct Fx {
    _db_dir: tempfile::TempDir,
    tree: tempfile::TempDir,
    db_path: PathBuf,
    conn: Connection,
    root_id: i64,
}

fn fixture(dirs: &[&str]) -> Fx {
    let db_dir = tempfile::tempdir().unwrap();
    let tree = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("index.db");
    let mut conn = db::open_rw(&db_path).unwrap();
    let root = dunce::canonicalize(tree.path()).unwrap();
    for d in dirs {
        fs::create_dir_all(root.join(d)).unwrap();
        fs::write(root.join(d).join("archivo.txt"), b"x").unwrap();
    }
    let tx = conn.transaction().unwrap();
    let root_id = ingest::insert_root(&tx, "test", root.to_str().unwrap()).unwrap();
    tx.commit().unwrap();
    Fx {
        _db_dir: db_dir,
        tree,
        db_path,
        conn,
        root_id,
    }
}

impl Fx {
    fn root(&self) -> PathBuf {
        dunce::canonicalize(self.tree.path()).unwrap()
    }

    fn scan(&mut self) -> ScanSummary {
        scan_to_completion(&mut self.conn, &AtomicBool::new(false)).unwrap()
    }

    fn status_of(&self, id: i64) -> RootStatus {
        let code = self
            .conn
            .query_row("SELECT status FROM roots WHERE id = ?1", [id], |r| r.get(0))
            .unwrap();
        RootStatus::from_code(code)
    }

    fn status(&self) -> RootStatus {
        self.status_of(self.root_id)
    }

    /// Directories still waiting to be listed, read on their own connection.
    fn pending_dirs(&self) -> i64 {
        db::open_ro(&self.db_path)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM dirs WHERE scan_state <> 0", [], |r| {
                r.get(0)
            })
            .unwrap()
    }

    fn last_scan(&self) -> Option<i64> {
        self.conn
            .query_row(
                "SELECT last_full_scan_at FROM roots WHERE id = ?1",
                [self.root_id],
                |r| r.get(0),
            )
            .unwrap()
    }

    fn set_last_scan(&self, secs: i64) {
        self.conn
            .execute(
                "UPDATE roots SET last_full_scan_at = ?2 WHERE id = ?1",
                params![self.root_id, secs],
            )
            .unwrap();
    }

    /// Id and `scan_state` of the directory at `rel`.
    fn dir(&self, rel: &str) -> Option<(i64, i64)> {
        self.conn
            .query_row(
                "SELECT id, scan_state FROM dirs WHERE rel_path = ?1",
                [rel],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .unwrap()
    }

    fn files(&self) -> Vec<(i64, i64)> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, dir_id FROM files ORDER BY id")
            .unwrap();
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        rows.collect::<rusqlite::Result<_>>().unwrap()
    }

    /// One `run` with nothing to stop it, keeping `retries` across calls.
    fn run_once(&mut self, retries: &mut Retries) -> ScanSummary {
        let mut pass = Pass::default();
        run(
            &mut self.conn,
            &OsHistory,
            &mut pass,
            retries,
            &|| false,
            false,
            &mut Sched::inert(),
            &mut |_: &Connection, _: &Pass, _: bool| {},
        )
        .unwrap();
        pass.summary
    }
}

struct NullSink;
impl ProgressSink for NullSink {
    fn on_progress(&self, _: &IndexProgress) {}
}

const CLEAN: i64 = ScanState::Clean as i64;

/// VFS-1 AC-7, I10: asking for a full re-walk of a root that is already being walked
/// changes nothing (the root directory, already listed, is not marked again), one more
/// pass is owed, and the walk lists each directory once and writes `last_full_scan_at`.
#[test]
fn rewalk_request_never_restarts_a_walk() {
    let mut fx = fixture(&["A/D", "B", "C"]);
    fx.scan();
    fx.set_last_scan(1000);
    assert!(queue_rewalk(&fx.conn, &OsHistory, fx.root_id).unwrap());

    // List only the root directory, as if an overflow arrived right after it.
    let calls = Cell::new(0);
    let stop = || {
        calls.set(calls.get() + 1);
        calls.get() > 1
    };
    let mut pass = Pass::default();
    let outcome = run(
        &mut fx.conn,
        &OsHistory,
        &mut pass,
        &mut Retries::new(),
        &stop,
        false,
        &mut Sched::inert(),
        &mut |_: &Connection, _: &Pass, _: bool| {},
    )
    .unwrap();
    assert!(matches!(outcome, Outcome::Yielded));
    assert_eq!(fx.dir("").unwrap().1, CLEAN);

    assert!(!queue_rewalk(&fx.conn, &OsHistory, fx.root_id).unwrap());
    assert_eq!(fx.dir("").unwrap().1, CLEAN, "root directory marked again");
    let mut owed = Owed::new();
    request_rewalk(&fx.conn, &mut owed, &[fx.root_id], false).unwrap();
    assert_eq!(owed.get(&fx.root_id), Some(&true), "one more pass is owed");

    let summary = fx.scan();
    assert_eq!(summary.dirs_listed, 4, "A, A/D, B and C, once each");
    assert_eq!(fx.status(), RootStatus::Ready);
    assert!(fx.last_scan().unwrap() > 1000);
}

/// VFS-1 AC-7, I10: under a storm of watcher overflows the running indexer still finishes
/// its re-walk, writes `last_full_scan_at`, and does not start another walk right after.
#[test]
fn overflow_storm_does_not_keep_a_root_walking() {
    let dirs: Vec<String> = (0..300).map(|i| format!("d{i:03}/e")).collect();
    let dirs: Vec<&str> = dirs.iter().map(String::as_str).collect();
    let mut fx = fixture(&dirs);
    fx.scan();
    fx.set_last_scan(1000);
    let h = IndexerHandle::spawn(
        fx.db_path.clone(),
        Arc::new(NullSink),
        IndexerOptions::default(),
    )
    .unwrap();
    let reader = db::open_ro(&fx.db_path).unwrap();
    let read = || -> (RootStatus, Option<i64>) {
        reader
            .query_row("SELECT status, last_full_scan_at FROM roots", [], |r| {
                Ok((RootStatus::from_code(r.get(0)?), r.get(1)?))
            })
            .unwrap()
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    let finished = loop {
        // Overflows sent with the wake flag land between directories, as they land between
        // the batches of a walk that takes hours.
        h.send(Cmd::Watch(watch::WatchEvent::Failed(fx.root_id)));
        let (status, last) = read();
        if status == RootStatus::Ready && last.is_some_and(|t| t > 1000) {
            break last;
        }
        assert!(Instant::now() < deadline, "the re-walk never finished");
        std::thread::sleep(Duration::from_millis(1));
    };
    let quiet = Instant::now() + Duration::from_secs(1);
    while Instant::now() < quiet {
        assert_eq!(
            read(),
            (RootStatus::Ready, finished),
            "a walk started again right after"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(h);
}

/// VFS-1 AC-7, I10: owed re-walks start one at a time and never while a root is walked; a
/// pass owed for lost events, or by a root that was being walked, waits for the cool-down
/// after that root's last walk, unless the stored time is in the future; a manual request
/// does not wait; a root being removed is dropped.
#[test]
fn owed_rewalks_start_one_at_a_time_after_cooldown() {
    let mut fx = fixture(&["A"]);
    let other_tree = tempfile::tempdir().unwrap();
    let other_path = dunce::canonicalize(other_tree.path()).unwrap();
    let other = {
        let tx = fx.conn.transaction().unwrap();
        let id = ingest::insert_root(&tx, "test", other_path.to_str().unwrap()).unwrap();
        tx.commit().unwrap();
        id
    };
    fx.scan();

    let mut owed = Owed::new();
    request_rewalk(&fx.conn, &mut owed, &[fx.root_id, other], false).unwrap();
    assert!(owed.values().all(|deferred| !deferred));
    start_owed(&fx.conn, &OsHistory, &mut owed).unwrap();
    assert_eq!(fx.status(), RootStatus::Scanning);
    assert_eq!(fx.status_of(other), RootStatus::Ready, "one at a time");
    start_owed(&fx.conn, &OsHistory, &mut owed).unwrap();
    assert_eq!(fx.status_of(other), RootStatus::Ready, "waits for the walk");

    // A manual request while the first root is walked: one more pass, deferred.
    request_rewalk(&fx.conn, &mut owed, &[fx.root_id], false).unwrap();
    assert_eq!(owed.get(&fx.root_id), Some(&true));
    fx.scan();
    start_owed(&fx.conn, &OsHistory, &mut owed).unwrap();
    assert_eq!(fx.status_of(other), RootStatus::Scanning);
    fx.scan();
    start_owed(&fx.conn, &OsHistory, &mut owed).unwrap();
    assert_eq!(fx.status(), RootStatus::Ready, "cool-down not over");
    assert!(owed.contains_key(&fx.root_id));

    fx.set_last_scan(now_secs() + 86_400);
    start_owed(&fx.conn, &OsHistory, &mut owed).unwrap();
    assert_eq!(
        fx.status(),
        RootStatus::Scanning,
        "a future time is no cool-down"
    );
    assert!(owed.is_empty());
    fx.scan();

    // An overflow right after a walk waits; a manual request then does not.
    request_rewalk(&fx.conn, &mut owed, &[fx.root_id], true).unwrap();
    start_owed(&fx.conn, &OsHistory, &mut owed).unwrap();
    assert_eq!(
        fx.status(),
        RootStatus::Ready,
        "overflow waits for the cool-down"
    );
    request_rewalk(&fx.conn, &mut owed, &[fx.root_id], false).unwrap();
    start_owed(&fx.conn, &OsHistory, &mut owed).unwrap();
    assert_eq!(
        fx.status(),
        RootStatus::Scanning,
        "a manual request does not wait"
    );
    fx.scan();

    request_rewalk(&fx.conn, &mut owed, &[fx.root_id], false).unwrap();
    fx.conn
        .execute(
            "UPDATE roots SET status = ?2 WHERE id = ?1",
            params![fx.root_id, RootStatus::Removing.code()],
        )
        .unwrap();
    start_owed(&fx.conn, &OsHistory, &mut owed).unwrap();
    assert!(owed.is_empty(), "a root being removed is dropped");
}

/// VFS-1 AC-7, I4: a last full scan stored in the future (clock set forward, then
/// corrected) counts as stale; a recent one does not.
#[test]
fn future_last_scan_is_stale() {
    let mut fx = fixture(&["A"]);
    fx.scan();
    fx.set_last_scan(now_secs());
    assert!(stale_roots(&fx.conn, PERIODIC_REWALK_SECS)
        .unwrap()
        .is_empty());
    fx.set_last_scan(now_secs() + 3 * 86_400);
    assert_eq!(
        stale_roots(&fx.conn, PERIODIC_REWALK_SECS).unwrap(),
        vec![fx.root_id]
    );
}

/// Makes a directory unreadable until dropped, so the temp dir can still be deleted.
#[cfg(unix)]
struct Locked(PathBuf);

#[cfg(unix)]
impl Locked {
    fn new(path: PathBuf) -> Locked {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        Locked(path)
    }
}

#[cfg(unix)]
impl Drop for Locked {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
    }
}

/// VFS-1 AC-7, AC-8, I11; VFS-33 AC-3: a directory that fails to list with an error other
/// than "no permission" (here a file now stands where it was) keeps its indexed contents,
/// stays pending, counts as an error and is retried only when due, each delay longer than
/// the last; after `RETRY_ATTEMPTS` failures it is left for the next full walk. Once it can
/// be read again, a due retry lists it.
#[test]
fn failed_listing_is_retried_with_growing_delay() {
    let mut fx = fixture(&["Abierta", "Rota"]);
    fx.scan();
    let files: Vec<(i64, i64)> = fx.files();
    let rota_path = fx.root().join("Rota");
    let (rota, _) = fx.dir("Rota").unwrap();
    // The folder's listing fails; the walk keeps its rows because the parent is not listed.
    let break_it = |fx: &mut Fx| {
        fs::remove_dir_all(&rota_path).unwrap();
        fs::write(&rota_path, b"x").unwrap();
        let tx = fx.conn.transaction().unwrap();
        ingest::set_dir_state(&tx, rota, ingest::ScanState::PendingShallow).unwrap();
        tx.commit().unwrap();
    };
    break_it(&mut fx);
    let mut retries = Retries::new();
    let mut last_delay = Duration::ZERO;
    for attempt in 1..=RETRY_ATTEMPTS {
        let before = Instant::now();
        let summary = fx.run_once(&mut retries);
        assert_eq!(summary.errors, 1, "attempt {attempt}");
        assert_eq!(fx.files(), files, "stale contents are kept");
        if attempt == RETRY_ATTEMPTS {
            assert_eq!(fx.dir("Rota").unwrap().1, CLEAN, "gave up");
            assert!(retries.is_empty());
            break;
        }
        assert_ne!(fx.dir("Rota").unwrap().1, CLEAN, "left pending");
        let retry = &retries[&rota];
        assert_eq!(retry.attempts, attempt);
        let delay = retry.next_at.duration_since(before);
        assert!(delay > last_delay, "delay grows");
        last_delay = delay;
        assert_eq!(fx.run_once(&mut retries).errors, 0, "not due yet");
        retries.get_mut(&rota).unwrap().next_at = Instant::now();
    }

    // Queued again and failing; readable again, the next due retry lists it.
    let tx = fx.conn.transaction().unwrap();
    ingest::set_dir_state(&tx, rota, ingest::ScanState::PendingShallow).unwrap();
    tx.commit().unwrap();
    assert_eq!(fx.run_once(&mut retries).errors, 1);
    fs::remove_file(&rota_path).unwrap();
    fs::create_dir(&rota_path).unwrap();
    retries.get_mut(&rota).unwrap().next_at = Instant::now();
    let summary = fx.run_once(&mut retries);
    assert_eq!((summary.errors, summary.dirs_listed), (0, 1));
    assert_eq!(fx.dir("Rota").unwrap().1, CLEAN);
    assert!(retries.is_empty());
}

/// Ids of the `dirs_fts` rows matching an FTS5 expression.
fn dirs_fts(conn: &Connection, query: &str) -> Vec<i64> {
    let mut stmt = conn
        .prepare("SELECT rowid FROM dirs_fts WHERE dirs_fts MATCH ?1 ORDER BY rowid")
        .unwrap();
    let rows = stmt.query_map([query], |r| r.get(0)).unwrap();
    rows.collect::<rusqlite::Result<_>>().unwrap()
}

/// VFS-4 AC-4, VFS-1 AC-7, I9: a folder moved and renamed inside a root is applied as a
/// path update:
/// directory ids and file rows are kept, paths and folder search entries follow the new
/// place, and re-listing both parents afterwards adds or removes nothing. While the source
/// still exists on disk nothing changes.
#[test]
fn directory_rename_updates_paths_in_place() {
    let mut fx = fixture(&["Viejo/Sub", "Destino"]);
    fx.scan();
    let root = fx.root();
    let (from, to) = (root.join("Viejo"), root.join("Destino/Nuevo"));
    let (viejo, _) = fx.dir("Viejo").unwrap();
    let (sub, _) = fx.dir("Viejo/Sub").unwrap();
    let (destino, _) = fx.dir("Destino").unwrap();
    let files = fx.files();
    assert!(!rename_dir(&mut fx.conn, &from, &to).unwrap());

    fs::rename(&from, &to).unwrap();
    assert!(rename_dir(&mut fx.conn, &from, &to).unwrap());
    assert_eq!(fx.dir("Destino/Nuevo").map(|d| d.0), Some(viejo));
    assert_eq!(fx.dir("Destino/Nuevo/Sub").map(|d| d.0), Some(sub));
    assert!(fx.dir("Viejo").is_none());
    let parent: i64 = fx
        .conn
        .query_row("SELECT parent_id FROM dirs WHERE id = ?1", [viejo], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(parent, destino);
    assert_eq!(dirs_fts(&fx.conn, "name_key : \"nuevo\""), vec![viejo]);
    assert_eq!(
        dirs_fts(&fx.conn, "path_key : \"destino/nuevo/sub\""),
        vec![sub]
    );
    assert!(dirs_fts(&fx.conn, "\"viejo\"").is_empty());
    let file_paths = |query: &str| -> Vec<i64> {
        let mut stmt = fx
            .conn
            .prepare("SELECT rowid FROM file_paths_fts WHERE file_paths_fts MATCH ?1")
            .unwrap();
        let rows = stmt.query_map([query], |r| r.get(0)).unwrap();
        rows.collect::<rusqlite::Result<_>>().unwrap()
    };
    let sub_file: i64 = fx
        .conn
        .query_row("SELECT id FROM files WHERE dir_id = ?1", [sub], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(
        file_paths("\"nue\" AND \"sub\" AND \"arc\""),
        vec![sub_file]
    );
    assert!(file_paths("\"vie\"").is_empty());

    mark_dirty(&mut fx.conn, &[from, to]).unwrap();
    let summary = fx.scan();
    assert_eq!((summary.files_added, summary.files_removed), (0, 0));
    assert_eq!(fx.files(), files);
}

/// VFS-1 AC-4, I13: a directory that was indexed and is
/// later replaced by a symbolic link to a folder outside the root is treated as removed when
/// it or a directory below it is listed again; nothing outside the root is indexed.
#[cfg(unix)]
#[test]
fn directory_replaced_by_a_link_is_not_followed() {
    let mut fx = fixture(&["Dentro/Sub", "Queda"]);
    fx.scan();
    let outside = tempfile::tempdir().unwrap();
    fs::create_dir_all(outside.path().join("Sub")).unwrap();
    fs::write(outside.path().join("Sub").join("fuera.txt"), b"x").unwrap();
    fs::write(outside.path().join("fuera.txt"), b"x").unwrap();
    let root = fx.root();
    fs::remove_dir_all(root.join("Dentro")).unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("Dentro")).unwrap();

    // A directory below the link is due for a re-list (a watcher hint or a retry) and is
    // listed before its parent notices the change.
    fx.conn
        .execute(
            "UPDATE dirs SET scan_state = ?1 WHERE rel_path = 'Dentro/Sub'",
            [ScanState::PendingShallow as i64],
        )
        .unwrap();
    let outside_rows = |fx: &Fx| -> i64 {
        fx.conn
            .query_row(
                "SELECT COUNT(*) FROM files WHERE name = 'fuera.txt'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    fx.scan();
    assert_eq!(outside_rows(&fx), 0);
    assert!(fx.dir("Dentro/Sub").is_none());
    mark_dirty(&mut fx.conn, &[root.join("Dentro")]).unwrap();
    fx.scan();
    assert_eq!(outside_rows(&fx), 0);
    assert!(fx.dir("Dentro").is_none());
    assert!(fx.dir("Dentro/Sub").is_none());
    assert!(fx.dir("Queda").is_some());
}

/// VFS-1 AC-6, C5: the unreadable copy a recovery leaves as `index.db.bad` (with `-wal` and
/// `-shm`) is kept while the rebuild is incomplete, a root that cannot be reached included,
/// and deleted once every root has finished a full scan.
#[test]
fn recovered_copy_is_deleted_once_the_rebuild_completes() {
    let mut fx = fixture(&["Fotos"]);
    let bad = db::bad_path(&fx.db_path);
    let companions: Vec<PathBuf> = ["", "-wal", "-shm"]
        .iter()
        .map(|s| PathBuf::from(format!("{}{s}", bad.display())))
        .collect();
    for p in &companions {
        fs::write(p, b"old").unwrap();
    }
    let tx = fx.conn.transaction().unwrap();
    let missing = fx.tree.path().join("no-existe");
    let gone = ingest::insert_root(&tx, "test", missing.to_str().unwrap()).unwrap();
    tx.commit().unwrap();
    fx.scan();
    assert_eq!(fx.status_of(gone), RootStatus::Unavailable);
    assert!(companions.iter().all(|p| p.exists()), "rebuild incomplete");

    let tx = fx.conn.transaction().unwrap();
    ingest::delete_root(&tx, gone).unwrap();
    tx.commit().unwrap();
    fx.scan();
    assert!(companions.iter().all(|p| !p.exists()));
}

/// Ordered log shared by a recording priority backend, the commit hook and fake probes.
type Log = Arc<Mutex<Vec<String>>>;

fn push(log: &Log, s: &str) {
    log.lock().unwrap().push(s.to_owned());
}

/// A schedule recording priority calls into `log`, with `load` as the disk probe.
fn recording_sched(
    log: &Log,
    cfg: SchedConfig,
    load: Option<Box<dyn platform::DiskLoad>>,
) -> Sched {
    Sched::new(
        cfg,
        Box::new(sched::tests::Recorder(Arc::clone(log))),
        load,
        Box::new(|_| {}),
    )
}

impl Fx {
    /// Records every commit of the fixture's connection into `log`.
    fn log_commits(&mut self, log: &Log) {
        let l = Arc::clone(log);
        self.conn
            .commit_hook(Some(move || {
                push(&l, "commit");
                false
            }))
            .unwrap();
    }

    fn run_with(&mut self, sched: &mut Sched) -> ScanSummary {
        let mut pass = Pass::default();
        run(
            &mut self.conn,
            &OsHistory,
            &mut pass,
            &mut Retries::new(),
            &|| false,
            false,
            sched,
            &mut |_: &Connection, _: &Pass, _: bool| {},
        )
        .unwrap();
        pass.summary
    }

    fn mark(&mut self, rels: &[&str]) {
        let root = self.root();
        let paths: Vec<PathBuf> = rels.iter().map(|r| root.join(r).join("x")).collect();
        mark_dirty(&mut self.conn, &paths).unwrap();
    }
}

/// VFS-5 AC-1: a first index runs entirely in the walk profile: no listing enters background
/// mode.
#[test]
fn first_index_never_enters_background_mode() {
    let mut fx = fixture(&["A/B", "C", "D/E/F"]);
    let log: Log = Arc::default();
    let mut s = recording_sched(&log, SchedConfig::default(), None);
    let summary = fx.run_with(&mut s);
    assert_eq!(summary.dirs_listed, 7);
    assert_eq!(s.mode, Mode::Walk);
    assert!(log.lock().unwrap().is_empty(), "{:?}", log.lock().unwrap());
}

/// VFS-5 AC-2, AC-3: a few watcher-marked directories are listed one by one in background
/// mode, and every commit happens after the matching background-end, never inside; more
/// than `incremental_max_dirs` pending directories use the walk profile.
#[test]
fn incremental_work_lists_in_background_and_commits_outside() {
    let mut fx = fixture(&["A", "B", "C"]);
    fx.scan();
    let log: Log = Arc::default();
    fx.log_commits(&log);
    fx.mark(&["A", "B", "C"]);
    log.lock().unwrap().clear();

    let mut s = recording_sched(&log, SchedConfig::default(), None);
    let summary = fx.run_with(&mut s);
    assert_eq!(summary.dirs_listed, 3);
    assert_eq!(s.mode, Mode::Incremental);
    let calls = log.lock().unwrap().clone();
    assert_eq!(
        calls.iter().filter(|c| *c == "bg_begin").count(),
        3,
        "{calls:?}"
    );
    let mut background = false;
    for c in &calls {
        match c.as_str() {
            "bg_begin" => {
                assert!(!background, "nested background: {calls:?}");
                background = true;
            }
            "bg_end" => background = false,
            "commit" => assert!(!background, "commit in background mode: {calls:?}"),
            _ => {}
        }
    }
    assert!(!background);
    // VFS-66 AC-1: the three listings come first, then one commit writes them.
    let last_listing = calls.iter().rposition(|c| c == "bg_end").unwrap();
    let writes = |c: &[String]| c.iter().filter(|c| *c == "commit").count();
    assert_eq!(writes(&calls[..last_listing]), 0, "{calls:?}");
    let folders = writes(&calls[last_listing..]);
    fx.mark(&["A"]);
    log.lock().unwrap().clear();
    fx.run_with(&mut s);
    let one = writes(&log.lock().unwrap());
    assert_eq!(folders, one, "three folders cost the commits of one");

    fx.mark(&["A", "B", "C"]);
    log.lock().unwrap().clear();
    let cfg = SchedConfig {
        incremental_max_dirs: 2,
        ..SchedConfig::default()
    };
    let mut s = recording_sched(&log, cfg, None);
    assert_eq!(fx.run_with(&mut s).dirs_listed, 3);
    assert_eq!(s.mode, Mode::Walk);
    assert!(!log.lock().unwrap().iter().any(|c| c == "bg_begin"));
}

/// A probe reporting a full disk queue, which also records whether another connection
/// could take the write lock at that moment.
struct BusyProbe {
    log: Log,
    other: Connection,
}

impl platform::DiskLoad for BusyProbe {
    fn sample(&mut self) -> Option<Vec<(String, f64)>> {
        let free = self
            .other
            .execute_batch("BEGIN IMMEDIATE; ROLLBACK;")
            .is_ok();
        push(
            &self.log,
            if free { "sample_free" } else { "sample_locked" },
        );
        Some(vec![("_Total".into(), 100.0)])
    }
}

/// VFS-5 AC-5, AC-6: on a permanently busy disk a walk still finishes, pausing between
/// directories, and it commits before each pause, so another writer can take the lock while
/// it waits.
#[test]
fn busy_disk_walk_commits_before_pausing_and_still_finishes() {
    let dirs: Vec<String> = (0..40).map(|i| format!("d{i:02}")).collect();
    let dirs: Vec<&str> = dirs.iter().map(String::as_str).collect();
    let mut fx = fixture(&dirs);
    let log: Log = Arc::default();
    fx.log_commits(&log);
    let other = Connection::open(&fx.db_path).unwrap();
    other.busy_timeout(Duration::ZERO).unwrap();
    let cfg = SchedConfig {
        sample_every: Duration::from_millis(2),
        max_backoff: Duration::from_millis(20),
        min_work: Duration::from_millis(5),
        ..SchedConfig::default()
    };
    let probe = BusyProbe {
        log: Arc::clone(&log),
        other,
    };
    let mut s = recording_sched(&log, cfg, Some(Box::new(probe)));
    let started = Instant::now();
    let summary = fx.run_with(&mut s);
    assert_eq!(
        summary.dirs_listed, 41,
        "the walk finished despite the busy disk"
    );
    assert!(started.elapsed() >= Duration::from_millis(20), "it paused");
    let calls = log.lock().unwrap().clone();
    let commits = calls.iter().filter(|c| *c == "commit").count();
    // Without back-off the 41 directories fit in one batch: a single commit.
    assert!(commits >= 2, "no commit before a pause: {calls:?}");
    assert!(
        calls.iter().any(|c| c == "sample_free"),
        "another writer never got the lock while paused: {calls:?}"
    );
    assert_eq!(fx.status(), RootStatus::Ready);
}

/// A diagnostic sink collecting records.
fn capture() -> (Log, sched::DiagSink) {
    let log: Log = Arc::default();
    let l = Arc::clone(&log);
    (log, Box::new(move |s: &str| push(&l, s)))
}

fn wait_until(what: &str, timeout: Duration, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// VFS-5 AC-7: started 2 "minutes" after boot (scaled down), the catch-up re-walk waits
/// until uptime reaches the boot grace, while a manual re-walk of another root starts at
/// once.
#[test]
fn catchup_waits_for_boot_grace_but_manual_rewalk_does_not() {
    let mut fx = fixture(&["A"]);
    let tree2 = tempfile::tempdir().unwrap();
    let root2 = dunce::canonicalize(tree2.path()).unwrap();
    fs::create_dir(root2.join("B")).unwrap();
    let tx = fx.conn.transaction().unwrap();
    let id2 = ingest::insert_root(&tx, "dos", root2.to_str().unwrap()).unwrap();
    tx.commit().unwrap();
    fx.scan();
    fx.set_last_scan(1000);
    fx.conn
        .execute("UPDATE roots SET last_full_scan_at = 1000", [])
        .unwrap();
    // No change cursors: both roots owe a catch-up walk (VFS-9 R3).
    fx.conn
        .execute("DELETE FROM meta WHERE key LIKE 'cursor/%'", [])
        .unwrap();

    let grace = Duration::from_millis(1500);
    let cfg = SchedConfig {
        boot_grace: grace,
        ..SchedConfig::default()
    };
    let (records, sink) = capture();
    let sched = Sched::new(
        cfg,
        Box::new(platform::OsThreadPriority::default()),
        None,
        sink,
    );
    let started = Instant::now();
    let h = IndexerHandle::spawn_with(
        fx.db_path.clone(),
        Arc::new(NullSink),
        sched,
        Some(Duration::from_millis(200)),
    )
    .unwrap();
    h.rescan(Some(id2));
    let reader = db::open_ro(&fx.db_path).unwrap();
    let last = |id: i64| -> i64 {
        reader
            .query_row(
                "SELECT last_full_scan_at FROM roots WHERE id = ?1",
                [id],
                |r| r.get::<_, Option<i64>>(0),
            )
            .unwrap()
            .unwrap_or(0)
    };
    wait_until("the manual re-walk", Duration::from_secs(10), || {
        last(id2) > 1000
    });
    assert!(
        started.elapsed() < grace - Duration::from_millis(400),
        "the manual re-walk waited for the boot grace"
    );
    assert_eq!(
        last(fx.root_id),
        1000,
        "the catch-up started during the grace"
    );
    wait_until("the catch-up", Duration::from_secs(10), || {
        last(fx.root_id) > 1000
    });
    assert!(started.elapsed() >= grace - Duration::from_millis(250));
    drop(h);
    let records = records.lock().unwrap();
    assert!(
        records[0].starts_with("start uptime_s=0 catchup_deferred_s=1 probe=none"),
        "{records:?}"
    );
}

/// VFS-5 AC-8, AC-9: a running indexer writes `start`, `pass_end` and `watch_overflow`
/// records, and none of them names a file or folder, even when a listing fails.
#[test]
fn diagnostic_records_never_name_files() {
    let fx = fixture(&["Zorropálido_secreto/Quokka_privado"]);
    fs::write(fx.root().join("Ornitorrinco_carta.txt"), b"x").unwrap();
    let locked = fx.root().join("Pangolín_cerrado");
    fs::create_dir(&locked).unwrap();
    fs::write(locked.join("Lémur_nota.txt"), b"x").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    }
    let (records, sink) = capture();
    let sched = Sched::new(
        SchedConfig::default(),
        Box::new(platform::OsThreadPriority::default()),
        None,
        sink,
    );
    let h = IndexerHandle::spawn_with(fx.db_path.clone(), Arc::new(NullSink), sched, None).unwrap();
    wait_until("the first pass", Duration::from_secs(20), || {
        records
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.starts_with("pass_end "))
    });
    h.send(Cmd::Watch(watch::WatchEvent::Failed(fx.root_id)));
    wait_until("the overflow record", Duration::from_secs(10), || {
        records
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.starts_with("watch_overflow root="))
    });
    drop(h);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let records = records.lock().unwrap();
    assert!(records[0].starts_with("start "), "{records:?}");
    let end = records.iter().find(|r| r.starts_with("pass_end ")).unwrap();
    assert!(end.contains("mode=walk"), "{end}");
    if cfg!(unix) {
        assert!(end.contains("errors=1"), "{end}");
    }
    let root = fx.root().to_string_lossy().into_owned();
    for r in records.iter() {
        for name in [
            "Zorro",
            "Quokka",
            "Ornitorrinco",
            "Pangol",
            "Lémur",
            "secreto",
            root.as_str(),
        ] {
            assert!(!r.contains(name), "{name} in diagnostic record {r}");
        }
    }
}

/// A change history that hands out `fake:<n>` cursors and one scripted replay.
#[derive(Default)]
struct FakeHistory {
    next: std::sync::atomic::AtomicU64,
    replay: Mutex<Option<cursor::Replayed>>,
    /// Replays asked for so far.
    replays: std::sync::atomic::AtomicUsize,
    /// What `records_late` answers.
    late: AtomicBool,
}

/// A fake history the test keeps a handle on, to script replays while the indexer runs.
impl History for Arc<FakeHistory> {
    fn current(&self, root: &Path) -> Option<String> {
        (**self).current(root)
    }

    fn replay(&self, root: &Path, cursor: &str) -> cursor::Replayed {
        (**self).replay(root, cursor)
    }

    fn records_late(&self) -> bool {
        (**self).records_late()
    }
}

impl History for FakeHistory {
    fn current(&self, _root: &Path) -> Option<String> {
        Some(format!("fake:{}", self.next.fetch_add(1, Ordering::SeqCst)))
    }

    fn replay(&self, _root: &Path, _cursor: &str) -> cursor::Replayed {
        self.replays.fetch_add(1, Ordering::SeqCst);
        self.replay
            .lock()
            .unwrap()
            .take()
            .unwrap_or_else(|| Err("no replay scripted".into()))
    }

    fn records_late(&self) -> bool {
        self.late.load(Ordering::SeqCst)
    }
}

impl Fx {
    fn cursor(&self) -> Option<String> {
        cursor::load(&self.conn, self.root_id).unwrap()
    }
}

/// VFS-9 AC-4, AC-6 (R2, R7): a replay marks pending shallow exactly the folders it names (an
/// unindexed one marks its nearest indexed ancestor, never the parent of an indexed one),
/// drops paths outside the root, excluded names and the data directory, stores the new
/// cursor, and owes no full walk.
#[test]
fn replay_marks_named_folders_and_stores_the_cursor() {
    let mut fx = fixture(&["A/B", "C", "D"]);
    fx.scan();
    cursor::store(&fx.conn, fx.root_id, Some("fake:old")).unwrap();
    let root = fx.root();
    let data = root.join("D");
    let history = FakeHistory::default();
    *history.replay.lock().unwrap() = Some(Ok((
        vec![
            root.join("A/B"),
            root.join("C/nueva/sub"),
            root.join("@eaDir"),
            data.clone(),
            PathBuf::from("/fuera/de/la/raiz"),
        ],
        "fake:new".into(),
    )));
    let owed = catch_up(&mut fx.conn, &history, &watch::Filter::new(data)).unwrap();
    assert!(owed.is_empty());
    let shallow = ScanState::PendingShallow as i64;
    assert_eq!(fx.dir("A/B").unwrap().1, shallow);
    assert_eq!(fx.dir("C").unwrap().1, shallow, "nearest indexed ancestor");
    for clean in ["", "A", "D"] {
        assert_eq!(fx.dir(clean).unwrap().1, CLEAN, "{clean:?}");
    }
    assert_eq!(fx.cursor().as_deref(), Some("fake:new"));
}

/// VFS-9 AC-4 (R3): a lost history, or no cursor at all, owes the root a full walk and keeps
/// the old cursor until that walk starts, which stores the cursor taken just before it.
#[test]
fn lost_history_owes_a_walk_that_stores_a_new_cursor() {
    let mut fx = fixture(&["A"]);
    fx.scan();
    cursor::store(&fx.conn, fx.root_id, None).unwrap();
    let history = FakeHistory::default();
    let filter = watch::Filter::new(PathBuf::new());
    assert_eq!(
        catch_up(&mut fx.conn, &history, &filter).unwrap(),
        vec![fx.root_id]
    );

    cursor::store(&fx.conn, fx.root_id, Some("fake:old")).unwrap();
    *history.replay.lock().unwrap() = Some(Err("journal trimmed past the cursor".into()));
    assert_eq!(
        catch_up(&mut fx.conn, &history, &filter).unwrap(),
        vec![fx.root_id]
    );
    assert_eq!(fx.cursor().as_deref(), Some("fake:old"));
    assert_eq!(fx.dir("A").unwrap().1, CLEAN, "nothing marked");

    assert!(queue_rewalk(&fx.conn, &history, fx.root_id).unwrap());
    assert_eq!(fx.cursor().as_deref(), Some("fake:0"));
    assert_eq!(fx.dir("").unwrap().1, ScanState::PendingDeep as i64);
}

/// VFS-9 AC-4 (R1, R8): a first scan stores the cursor taken when it starts, and removing
/// the root deletes it with the rows.
#[test]
fn first_scan_stores_a_cursor_and_removal_deletes_it() {
    let mut fx = fixture(&["A"]);
    let history = FakeHistory::default();
    let mut pass = Pass::default();
    run(
        &mut fx.conn,
        &history,
        &mut pass,
        &mut Retries::new(),
        &|| false,
        false,
        &mut Sched::inert(),
        &mut |_: &Connection, _: &Pass, _: bool| {},
    )
    .unwrap();
    assert_eq!(fx.status(), RootStatus::Ready);
    assert_eq!(fx.cursor().as_deref(), Some("fake:0"));

    crate::roots::remove_root(&mut fx.conn, fx.root_id).unwrap();
    assert!(finish_removing(&fx.conn, &|| false).unwrap());
    assert_eq!(fx.cursor(), None);
}

/// VFS-9 AC-4 (R8): a folder added again while its old root is still being removed deletes
/// the old root's cursor with its rows, so a root that reuses the id starts without it.
#[test]
fn readding_a_removing_root_deletes_its_cursor() {
    let mut fx = fixture(&["A"]);
    cursor::store(&fx.conn, fx.root_id, Some("fake:old")).unwrap();
    crate::roots::remove_root(&mut fx.conn, fx.root_id).unwrap();
    let root = fx.root();
    crate::roots::add_root(&mut fx.conn, &root).unwrap();
    assert_eq!(cursor::load(&fx.conn, fx.root_id).unwrap(), None);
}

/// The stored cursor of `root_id`, read on its own connection.
fn stored_cursor(db_path: &Path, root_id: i64) -> Option<String> {
    cursor::load(&db::open_ro(db_path).unwrap(), root_id).unwrap()
}

/// VFS-9 AC-4 (R6): while watched, a root's cursor advances at each check to the one taken
/// at the previous check; after a single lost-events report it stays put, check after check,
/// until a full walk stores a new one; then it advances again.
#[test]
fn cursor_holds_after_lost_events_until_a_walk() {
    let mut fx = fixture(&["A"]);
    fx.scan();
    cursor::store(&fx.conn, fx.root_id, Some("fake:start")).unwrap();
    // The start-up replay is lost, so an undeferred walk is owed and runs at once.
    let h = IndexerHandle::spawn_with_history(
        fx.db_path.clone(),
        Arc::new(NullSink),
        Sched::inert(),
        None,
        Box::new(FakeHistory::default()),
        Timing {
            cursor_every: Duration::from_millis(50),
            ..Timing::default()
        },
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let cursor = || stored_cursor(&fx.db_path, fx.root_id);
    let wait_change = |from: Option<String>, what: &str| {
        while cursor() == from {
            assert!(Instant::now() < deadline, "{what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    wait_change(
        Some("fake:start".into()),
        "the start-up walk stored no cursor",
    );
    while fx.status() != RootStatus::Ready {
        assert!(
            Instant::now() < deadline,
            "the start-up walk never finished"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    wait_change(cursor(), "the cursor never advanced");

    h.send(Cmd::Watch(watch::WatchEvent::Failed(fx.root_id)));
    std::thread::sleep(Duration::from_millis(150));
    let held = cursor();
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(cursor(), held, "the cursor advanced after lost events");
    assert_eq!(
        fx.status(),
        RootStatus::Ready,
        "the owed walk waits for its cooldown"
    );

    // A manual re-walk starts at once and stores its cursor; events lost right after it
    // hold that new cursor too.
    h.rescan(Some(fx.root_id));
    wait_change(held, "the walk stored no cursor");
    let walked = cursor();
    h.send(Cmd::Watch(watch::WatchEvent::Failed(fx.root_id)));
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(
        cursor(),
        walked,
        "the cursor advanced after events lost after the walk"
    );

    // The next walk releases the hold; advancing resumes after it.
    h.rescan(Some(fx.root_id));
    wait_change(walked, "the second walk stored no cursor");
    while fx.status() != RootStatus::Ready {
        assert!(Instant::now() < deadline, "the walk never finished");
        std::thread::sleep(Duration::from_millis(10));
    }
    wait_change(cursor(), "the cursor never advanced after the walk");
    drop(h);
}

/// VFS-9 AC-4 (R3, R6): a root owed a walk at start keeps its cursor through every check
/// while the walk waits (here for the boot grace), and the walk stores a new one.
#[test]
fn owed_walk_holds_the_cursor_until_it_starts() {
    let mut fx = fixture(&["A"]);
    fx.scan();
    cursor::store(&fx.conn, fx.root_id, Some("fake:start")).unwrap();
    let cfg = SchedConfig {
        boot_grace: Duration::from_millis(1500),
        ..SchedConfig::default()
    };
    let sched = Sched::new(
        cfg,
        Box::new(platform::OsThreadPriority::default()),
        None,
        Box::new(|_| {}),
    );
    // The scripted replay is lost; booted just now, so the walk waits for the grace.
    let h = IndexerHandle::spawn_with_history(
        fx.db_path.clone(),
        Arc::new(NullSink),
        sched,
        Some(Duration::ZERO),
        Box::new(FakeHistory::default()),
        Timing {
            cursor_every: Duration::from_millis(50),
            ..Timing::default()
        },
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(
        stored_cursor(&fx.db_path, fx.root_id).as_deref(),
        Some("fake:start"),
        "the cursor advanced before the owed walk"
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    while stored_cursor(&fx.db_path, fx.root_id).as_deref() == Some("fake:start") {
        assert!(Instant::now() < deadline, "the owed walk stored no cursor");
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(h);
}

/// VFS-9 AC-5 (R6): on the real change history, a running indexer moves a watched root's
/// cursor forward. The cursor is put back three times: a start replays at most twice (VFS-70
/// R2), so a periodic check must have moved it at least once.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn os_cursor_advances_while_running() {
    let mut fx = fixture(&["A"]);
    fx.scan();
    let first = fx.cursor().expect("the first scan stores a cursor");
    let (volume, position) = first.rsplit_once(':').unwrap();
    let position: i128 = position.parse().unwrap();
    // On macOS a check stores a position over a minute old (VFS-71), which may still be the
    // first one: one before it is put back instead.
    let back = position - i128::from(cfg!(target_os = "macos"));
    let h = IndexerHandle::spawn_with_history(
        fx.db_path.clone(),
        Arc::new(NullSink),
        Sched::inert(),
        None,
        Box::new(OsHistory),
        Timing {
            cursor_every: Duration::from_millis(200),
            replay_quiet: Duration::from_millis(200),
            ..Timing::default()
        },
    )
    .unwrap();
    for n in 0..3 {
        cursor::store(&fx.conn, fx.root_id, Some(&format!("{volume}:{back}"))).unwrap();
        // Every change moves the history forward.
        fs::write(fx.root().join(format!("A/nuevo {n}.txt")), b"x").unwrap();
        wait_for("the cursor to advance", || {
            let now = stored_cursor(&fx.db_path, fx.root_id).unwrap();
            now.rsplit_once(':').unwrap().1.parse::<i128>().unwrap() > back
        });
    }
    drop(h);
}

/// VFS-18 R9: a link file that could not be read is read again after the next full walk,
/// not before.
#[test]
fn unreadable_link_is_retried_after_a_full_walk() {
    let mut fx = fixture(&["A"]);
    fs::write(
        fx.root().join("A").join("Banco.url"),
        "[InternetShortcut]\r\nURL=https://example.com/\r\n",
    )
    .unwrap();
    fx.scan();
    let id: i64 = fx
        .conn
        .query_row("SELECT file_id FROM links", [], |r| r.get(0))
        .unwrap();
    let state = |conn: &Connection| -> i64 {
        conn.query_row("SELECT state FROM links WHERE file_id = ?1", [id], |r| {
            r.get(0)
        })
        .unwrap()
    };
    // The deferred pass found it locked.
    let tx = fx.conn.transaction().unwrap();
    ingest::set_link_target(&tx, id, Err(())).unwrap();
    tx.commit().unwrap();
    assert_eq!(
        crate::link::read_pending(&mut fx.conn, &|| false).unwrap(),
        0
    );
    assert_eq!(state(&fx.conn), ingest::LinkState::Unreadable as i64);

    assert!(queue_rewalk(&fx.conn, &OsHistory, fx.root_id).unwrap());
    fx.scan();
    assert_eq!(state(&fx.conn), ingest::LinkState::Pending as i64);
    assert_eq!(
        crate::link::read_pending(&mut fx.conn, &|| false).unwrap(),
        1
    );
    assert_eq!(state(&fx.conn), ingest::LinkState::Read as i64);
}

/// VFS-18 R9: a pending link whose path cannot be built (its file row is gone) is marked
/// unreadable; the pass goes on and reads the other links instead of failing every time.
#[test]
fn a_broken_link_row_does_not_stall_the_link_pass() {
    let mut fx = fixture(&["A"]);
    fs::write(
        fx.root().join("A").join("Banco.url"),
        "[InternetShortcut]\r\nURL=https://example.com/\r\n",
    )
    .unwrap();
    fx.scan();
    fx.conn
        .execute(
            "INSERT INTO links(file_id, kind) VALUES (0, ?1)",
            [crate::types::LinkKind::Shortcut.code()],
        )
        .unwrap();
    assert_eq!(
        crate::link::read_pending(&mut fx.conn, &|| false).unwrap(),
        2
    );
    let states: Vec<(i64, i64)> = fx
        .conn
        .prepare("SELECT file_id, state FROM links ORDER BY file_id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(states[0], (0, ingest::LinkState::Unreadable as i64));
    assert_eq!(states[1].1, ingest::LinkState::Read as i64);
}

/// The unreadable reason stored on the directory `rel`, if any (VFS-10).
fn reason_of(conn: &Connection, rel: &str) -> Option<UnreadableReason> {
    conn.query_row("SELECT error FROM dirs WHERE rel_path = ?1", [rel], |r| {
        r.get::<_, Option<i64>>(0)
    })
    .unwrap()
    .map(UnreadableReason::from_code)
}

/// The root's unreadable count as the folders panel reads it (VFS-10 R4).
fn unreadable_count(conn: &Connection) -> u64 {
    crate::roots::list_roots(conn).unwrap()[0].unreadable
}

/// VFS-10 AC-1, AC-2; VFS-33 AC-1: a folder the user cannot read is recorded "no permission"
/// at its first failure and counts at once; it is retried once, then settled with no retry
/// left; a re-walk that fails again keeps it; once readable, the next full walk lists it
/// and forgets it; a deleted folder takes its reason along.
#[cfg(unix)]
#[test]
fn unreadable_folder_is_recorded_kept_and_forgotten() {
    let mut fx = fixture(&["Abierta", "Cerrada", "Borrada"]);
    fx.scan();
    let locked = Locked::new(fx.root().join("Cerrada"));
    if fs::read_dir(&locked.0).is_ok() {
        return; // running as root: permissions do not apply
    }
    let (cerrada, _) = fx.dir("Cerrada").unwrap();
    let mut retries = Retries::new();
    assert!(queue_rewalk(&fx.conn, &OsHistory, fx.root_id).unwrap());
    fx.run_once(&mut retries);
    assert_eq!(
        reason_of(&fx.conn, "Cerrada"),
        Some(UnreadableReason::NoPermission)
    );
    assert_eq!(unreadable_count(&fx.conn), 1);
    assert_ne!(fx.dir("Cerrada").unwrap().1, CLEAN, "retried once");
    assert_eq!(retries[&cerrada].attempts, 1);
    assert_eq!(fx.run_once(&mut retries).errors, 0, "not due yet");
    retries.get_mut(&cerrada).unwrap().next_at = Instant::now();
    assert_eq!(fx.run_once(&mut retries).errors, 1);
    assert_eq!(fx.dir("Cerrada").unwrap().1, CLEAN, "settled");
    assert!(retries.is_empty(), "no retry left");
    let again = fx.run_once(&mut retries);
    assert_eq!(
        (again.errors, again.dirs_listed),
        (0, 0),
        "nothing left to list"
    );
    let list = crate::roots::unreadable_dirs(&fx.conn, fx.root_id).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, cerrada);
    assert_eq!(Path::new(&list[0].path), fx.root().join("Cerrada"));
    assert_eq!(list[0].reason, UnreadableReason::NoPermission);
    assert_eq!(reason_of(&fx.conn, "Abierta"), None);

    // A later full walk queues it again; failing again keeps it counted.
    assert!(queue_rewalk(&fx.conn, &OsHistory, fx.root_id).unwrap());
    assert_eq!(fx.run_once(&mut retries).errors, 1);
    assert_eq!(unreadable_count(&fx.conn), 1);

    // Readable again: the next full walk lists it and forgets it.
    drop(locked);
    // The failed re-walk left a retry waiting; a walk within that minute skips the folder
    // until the retry is due (in-memory retries, VFS-1 I11). Start after it has run out.
    retries.clear();
    assert!(queue_rewalk(&fx.conn, &OsHistory, fx.root_id).unwrap());
    fx.run_once(&mut retries);
    assert_eq!(reason_of(&fx.conn, "Cerrada"), None);
    assert_eq!(unreadable_count(&fx.conn), 0);

    // A recorded folder deleted from disk goes with its reason.
    let (borrada, _) = fx.dir("Borrada").unwrap();
    let tx = fx.conn.transaction().unwrap();
    ingest::record_unreadable(&tx, borrada, UnreadableReason::DiskError, true).unwrap();
    tx.commit().unwrap();
    assert_eq!(unreadable_count(&fx.conn), 1);
    fs::remove_dir_all(fx.root().join("Borrada")).unwrap();
    assert!(queue_rewalk(&fx.conn, &OsHistory, fx.root_id).unwrap());
    fx.scan();
    assert_eq!(unreadable_count(&fx.conn), 0);
}

/// VFS-10 AC-6: a folder whose listing fails with an error other than "no permission" (here
/// a file now stands where the folder was) gets no reason while it is retried, and "disk
/// error" once its retries are exhausted; a re-walk that fails again keeps it.
#[test]
fn other_failures_count_only_after_the_retries() {
    let mut fx = fixture(&["Abierta", "Rota"]);
    fx.scan();
    fs::remove_dir_all(fx.root().join("Rota")).unwrap();
    fs::write(fx.root().join("Rota"), b"x").unwrap();
    let (rota, _) = fx.dir("Rota").unwrap();
    let tx = fx.conn.transaction().unwrap();
    ingest::set_dir_state(&tx, rota, ingest::ScanState::PendingShallow).unwrap();
    tx.commit().unwrap();
    let mut retries = Retries::new();
    for attempt in 1..=RETRY_ATTEMPTS {
        assert_eq!(fx.run_once(&mut retries).errors, 1, "attempt {attempt}");
        if attempt < RETRY_ATTEMPTS {
            assert_eq!(reason_of(&fx.conn, "Rota"), None, "attempt {attempt}");
            assert_eq!(unreadable_count(&fx.conn), 0);
            retries.get_mut(&rota).unwrap().next_at = Instant::now();
        }
    }
    assert_eq!(
        reason_of(&fx.conn, "Rota"),
        Some(UnreadableReason::DiskError)
    );
    assert_eq!(unreadable_count(&fx.conn), 1);

    // Queued again and failing once more: still counted (VFS-10 AC-2).
    let tx = fx.conn.transaction().unwrap();
    ingest::set_dir_state(&tx, rota, ingest::ScanState::PendingShallow).unwrap();
    tx.commit().unwrap();
    fx.run_once(&mut retries);
    assert_eq!(unreadable_count(&fx.conn), 1);
}

/// VFS-10 AC-2: removing a root takes the reasons of its folders along.
#[test]
fn removing_a_root_forgets_its_unreadable_folders() {
    let mut fx = fixture(&["A"]);
    fx.scan();
    let (a, _) = fx.dir("A").unwrap();
    let tx = fx.conn.transaction().unwrap();
    ingest::record_unreadable(&tx, a, UnreadableReason::CloudOnly, true).unwrap();
    tx.commit().unwrap();
    crate::roots::remove_root(&mut fx.conn, fx.root_id).unwrap();
    assert!(finish_removing(&fx.conn, &|| false).unwrap());
    let left: i64 = fx
        .conn
        .query_row(
            "SELECT COUNT(*) FROM dirs WHERE error IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, 0);
}

/// The file `name` in the folder `dir` (`/`-separated, below the root) as (id, cloud-only
/// bit).
fn cloud_bit(conn: &Connection, dir: &str, name: &str) -> (i64, bool) {
    conn.query_row(
        "SELECT f.id, f.flags & ?3 FROM files f JOIN dirs d ON d.id = f.dir_id \
         WHERE d.rel_path = ?1 AND f.name = ?2",
        rusqlite::params![dir, name, ingest::FLAG_CLOUD_ONLY],
        |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0)),
    )
    .unwrap()
}

/// VFS-25 AC-3: a cloud-only `.url` is never opened by the link pass (it would get its
/// address as target if it were): no target, unreadable; once a listing finds it local, its
/// link row is pending again and the next pass reads the address.
#[test]
fn cloud_only_link_is_never_opened() {
    let mut fx = fixture(&["A"]);
    fs::write(
        fx.root().join("A").join("Banco.url"),
        "[InternetShortcut]\r\nURL=https://example.com/\r\n",
    )
    .unwrap();
    fx.scan();
    let (id, _) = cloud_bit(&fx.conn, "A", "Banco.url");
    let tx = fx.conn.transaction().unwrap();
    ingest::set_cloud_only(&tx, id, true).unwrap();
    tx.commit().unwrap();
    let link = |conn: &Connection| -> (i64, Option<String>) {
        conn.query_row(
            "SELECT state, target FROM links WHERE file_id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    };
    assert_eq!(
        crate::link::read_pending(&mut fx.conn, &|| false).unwrap(),
        1
    );
    assert_eq!(link(&fx.conn), (ingest::LinkState::Unreadable as i64, None));

    // The folder is listed again and the file is local (no placeholder bit here).
    let hint = fx.root().join("A").join("Banco.url");
    mark_dirty(&mut fx.conn, &[hint]).unwrap();
    fx.run_once(&mut Retries::new());
    assert_eq!(cloud_bit(&fx.conn, "A", "Banco.url"), (id, false));
    assert_eq!(link(&fx.conn).0, ingest::LinkState::Pending as i64);
    crate::link::read_pending(&mut fx.conn, &|| false).unwrap();
    assert_eq!(
        link(&fx.conn),
        (
            ingest::LinkState::Read as i64,
            Some("https://example.com/".into())
        )
    );
}

/// VFS-25 AC-2 (Windows): a file marked `FILE_ATTRIBUTE_OFFLINE` is indexed cloud-only and its
/// hit says so, an ordinary file's does not; clearing the attribute with size and time
/// unchanged clears the flag at the next listing; setting it with a size change sets it again.
#[cfg(windows)]
#[test]
fn offline_attribute_marks_a_file_cloud_only() {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        SetFileAttributesW, FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_OFFLINE,
    };
    let set = |path: &Path, attrs: u32| {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: `wide` is a NUL-terminated path that outlives the call.
        assert_ne!(unsafe { SetFileAttributesW(wide.as_ptr(), attrs) }, 0);
    };
    let mut fx = fixture(&["A"]);
    let nube = fx.root().join("A").join("boda.mp4");
    fs::write(&nube, b"xx").unwrap();
    set(&nube, FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_ARCHIVE);
    fx.scan();
    assert!(cloud_bit(&fx.conn, "A", "boda.mp4").1);
    assert!(!cloud_bit(&fx.conn, "A", "archivo.txt").1);
    let vfs = crate::Vfs::open(&fx.db_path).unwrap();
    let hits = vfs
        .search(&crate::SearchQuery {
            text: String::new(),
            filters: crate::SearchFilters {
                folder: Some(fx.root().join("A").to_string_lossy().into_owned()),
                ..Default::default()
            },
            limit: 10,
            offset: 0,
            sort: Default::default(),
            scope: Default::default(),
        })
        .unwrap()
        .hits;
    let by_name = |n: &str| hits.iter().find(|h| h.name == n).unwrap().cloud_only;
    assert!(by_name("boda.mp4"));
    assert!(!by_name("archivo.txt"));

    set(&nube, FILE_ATTRIBUTE_ARCHIVE);
    mark_dirty(&mut fx.conn, std::slice::from_ref(&nube)).unwrap();
    fx.run_once(&mut Retries::new());
    assert!(!cloud_bit(&fx.conn, "A", "boda.mp4").1);

    fs::write(&nube, b"xxxx").unwrap();
    set(&nube, FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_ARCHIVE);
    mark_dirty(&mut fx.conn, &[nube]).unwrap();
    fx.run_once(&mut Retries::new());
    assert!(cloud_bit(&fx.conn, "A", "boda.mp4").1);
}

/// An indexer on `fx` with a shared fake history and short clocks: cursor checks every
/// 50 ms, replays 300 ms after the last overflow and at most 1.5 s after the first. The root
/// is scanned first and starts with a cursor whose start-up replay is empty, so no walk runs
/// while a test watches its rows. Returns once that replay is done.
fn overflow_indexer(fx: &mut Fx) -> (IndexerHandle, Arc<FakeHistory>) {
    overflow_indexer_with(fx, Sched::inert())
}

/// `overflow_indexer` with a given schedule (a recording one for diagnostics).
fn overflow_indexer_with(fx: &mut Fx, sched: Sched) -> (IndexerHandle, Arc<FakeHistory>) {
    let timing = Timing {
        cursor_every: Duration::from_millis(50),
        replay_quiet: Duration::from_millis(300),
        replay_max: Duration::from_millis(1500),
        ..Timing::default()
    };
    overflow_indexer_timed(fx, sched, timing)
}

/// `overflow_indexer_with` and given clocks.
fn overflow_indexer_timed(
    fx: &mut Fx,
    sched: Sched,
    timing: Timing,
) -> (IndexerHandle, Arc<FakeHistory>) {
    fx.scan();
    cursor::store(&fx.conn, fx.root_id, Some("fake:boot")).unwrap();
    let history = Arc::new(FakeHistory::default());
    *history.replay.lock().unwrap() = Some(Ok((Vec::new(), "fake:started".into())));
    let h = IndexerHandle::spawn_with_history(
        fx.db_path.clone(),
        Arc::new(NullSink),
        sched,
        None,
        Box::new(Arc::clone(&history)),
        timing,
    )
    .unwrap();
    wait_for("the start-up replay", || {
        history.replays.load(Ordering::SeqCst) == 1
            && stored_cursor(&fx.db_path, fx.root_id).as_deref() != Some("fake:boot")
    });
    (h, history)
}

/// The stored cursor once it stops changing: unchanged for six cursor checks (50 ms each in
/// `overflow_indexer`), which happens only once the indexer has frozen or held it. Waiting on
/// that condition, not a fixed sleep, keeps a slow indexer thread from storing one more
/// cursor after the test has read the held one (VFS-26 AC-2, AC-3, AC-4).
fn settled_cursor(fx: &Fx) -> Option<String> {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut last = stored_cursor(&fx.db_path, fx.root_id);
    let mut since = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(25));
        let now = stored_cursor(&fx.db_path, fx.root_id);
        if now != last {
            last = now;
            since = Instant::now();
        } else if since.elapsed() >= Duration::from_millis(300) {
            return last;
        }
        assert!(Instant::now() < deadline, "the cursor never settled");
    }
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    // A busy Mac reports a change minutes late (VFS-71); only a failing test waits this long.
    let limit = if cfg!(target_os = "macos") { 300 } else { 30 };
    let deadline = Instant::now() + Duration::from_secs(limit);
    while !done() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Deletes the row of `name` from the index only (the disk is untouched, so no watcher
/// event): it comes back only if its folder is listed again.
fn drop_row(fx: &Fx, name: &str) {
    db::open_rw(&fx.db_path)
        .unwrap()
        .execute("DELETE FROM files WHERE name = ?1", [name])
        .unwrap();
}

fn has_row(fx: &Fx, name: &str) -> bool {
    db::open_ro(&fx.db_path)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM files WHERE name = ?1", [name], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
        > 0
}

/// Returns once the changes made before the call have been reported to every live watcher.
///
/// FSEvents reports changes in order, some time after they are made: usually within a second,
/// but over a minute was measured on a busy Mac (VFS-71). So on macOS this makes one more
/// change, in a folder of its own, and waits until the system reports it.
pub(super) fn settle() {
    #[cfg(target_os = "macos")]
    {
        use notify::Watcher;

        const LIMIT: Duration = Duration::from_secs(300);
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut watcher = notify::recommended_watcher(move |event| {
            let _ = tx.send(event);
        })
        .unwrap();
        watcher
            .watch(dir.path(), notify::RecursiveMode::Recursive)
            .unwrap();
        // The folder's own creation may be reported too: only the mark counts.
        std::fs::write(dir.path().join("mark"), b"x").unwrap();
        let start = std::time::Instant::now();
        loop {
            let left = LIMIT.saturating_sub(start.elapsed());
            let event: notify::Result<notify::Event> = rx
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("the system recorded no change in {LIMIT:?}"));
            if event.is_ok_and(|e| e.paths.iter().any(|p| p.ends_with("mark"))) {
                break;
            }
        }
    }
    std::thread::sleep(Duration::from_millis(1100));
}

/// VFS-26 AC-1 (R2, R3): three overflows within the quiet delay give one replay; a cursor
/// check before it leaves the stored cursor alone; the replay re-lists exactly the two
/// folders it names (the third keeps a dropped row), stores its cursor and owes no walk; cursor checks advance it again afterwards.
/// Overflows that keep coming still get their replay by the maximum delay.
#[test]
fn overflow_burst_gives_one_replay() {
    let mut fx = fixture(&["A", "B", "C"]);
    for (d, f) in [("A", "a.txt"), ("B", "b.txt"), ("C", "c.txt")] {
        fs::write(fx.root().join(d).join(f), b"x").unwrap();
    }
    // Events of these writes could reach the live watcher after it is armed and list C again.
    settle();
    // A quiet delay far longer than the checks below take, even on a slow runner, so the
    // replay cannot land inside them.
    let timing = Timing {
        cursor_every: Duration::from_millis(50),
        replay_quiet: Duration::from_secs(2),
        replay_max: Duration::from_secs(4),
        ..Timing::default()
    };
    let (h, history) = overflow_indexer_timed(&mut fx, Sched::inert(), timing);
    let checked = fx.last_scan();
    wait_for("the cursor advanced", || {
        stored_cursor(&fx.db_path, fx.root_id).is_some_and(|c| c != "fake:started")
    });
    for f in ["a.txt", "b.txt", "c.txt"] {
        drop_row(&fx, f);
    }
    let named = vec![fx.root().join("A"), fx.root().join("B")];
    *history.replay.lock().unwrap() = Some(Ok((named, "fake:replayed".into())));
    let before = history.replays.load(Ordering::SeqCst);
    for _ in 0..3 {
        h.send(Cmd::Watch(watch::WatchEvent::Overflow(fx.root_id)));
        std::thread::sleep(Duration::from_millis(50));
    }
    // Read once the overflows froze the cursor (unchanged for six checks), then three more.
    let frozen = settled_cursor(&fx);
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(
        stored_cursor(&fx.db_path, fx.root_id),
        frozen,
        "a check moved the cursor"
    );
    wait_for("the replay", || {
        has_row(&fx, "a.txt") && has_row(&fx, "b.txt")
    });
    assert_eq!(history.replays.load(Ordering::SeqCst) - before, 1);
    std::thread::sleep(Duration::from_millis(300));
    assert!(!has_row(&fx, "c.txt"), "C was listed: a walk ran");
    assert_eq!(fx.last_scan(), checked, "a full walk ran");
    wait_for("the cursor advanced after the replay", || {
        stored_cursor(&fx.db_path, fx.root_id)
            .is_some_and(|c| c != "fake:replayed" && Some(&c) != frozen.as_ref())
    });

    // A burst that never pauses is replayed by the maximum delay.
    *history.replay.lock().unwrap() = Some(Ok((vec![fx.root().join("C")], "fake:second".into())));
    let started = Instant::now();
    while !has_row(&fx, "c.txt") {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "never replayed"
        );
        h.send(Cmd::Watch(watch::WatchEvent::Overflow(fx.root_id)));
        std::thread::sleep(Duration::from_millis(100));
    }
    drop(h);
}

/// VFS-70 AC-2 (R2): where the history records changes late, a start replays it once more after
/// the quiet delay, and a change only the second replay names is indexed without a walk.
#[test]
fn a_late_history_is_replayed_again_after_the_start() {
    let mut fx = fixture(&["A"]);
    fs::write(fx.root().join("A").join("tarde.txt"), b"x").unwrap();
    fx.scan();
    let checked = fx.last_scan();
    drop_row(&fx, "tarde.txt");
    cursor::store(&fx.conn, fx.root_id, Some("fake:boot")).unwrap();
    let history = Arc::new(FakeHistory::default());
    history.late.store(true, Ordering::SeqCst);
    *history.replay.lock().unwrap() = Some(Ok((Vec::new(), "fake:first".into())));
    let h = IndexerHandle::spawn_with_history(
        fx.db_path.clone(),
        Arc::new(NullSink),
        Sched::inert(),
        None,
        Box::new(Arc::clone(&history)),
        Timing {
            replay_quiet: Duration::from_secs(1),
            ..Timing::default()
        },
    )
    .unwrap();
    wait_for("the start-up replay", || {
        stored_cursor(&fx.db_path, fx.root_id).as_deref() == Some("fake:first")
    });
    *history.replay.lock().unwrap() = Some(Ok((vec![fx.root().join("A")], "fake:second".into())));
    wait_for("the late change", || has_row(&fx, "tarde.txt"));
    assert_eq!(
        stored_cursor(&fx.db_path, fx.root_id).as_deref(),
        Some("fake:second")
    );
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(history.replays.load(Ordering::SeqCst), 2, "once is enough");
    assert_eq!(fx.last_scan(), checked, "a full walk ran");
    drop(h);
}

/// VFS-26 AC-2 (R3): a root held after a failed watch, with a walk owed for it, overflows
/// once its watch is armed again: the replay stores its cursor and releases the hold, and the
/// earlier walk is still owed (it runs once its cooldown has passed).
#[test]
fn replay_on_a_held_root_keeps_the_owed_walk() {
    let mut fx = fixture(&["A"]);
    let (h, history) = overflow_indexer(&mut fx);
    let checked = fx.last_scan();
    h.send(Cmd::Watch(watch::WatchEvent::Failed(fx.root_id)));
    let held = settled_cursor(&fx);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(stored_cursor(&fx.db_path, fx.root_id), held, "not held");
    *history.replay.lock().unwrap() = Some(Ok((Vec::new(), "fake:replayed".into())));
    h.send(Cmd::Watch(watch::WatchEvent::Overflow(fx.root_id)));
    wait_for("the replay", || {
        history.replays.load(Ordering::SeqCst) == 2
            && stored_cursor(&fx.db_path, fx.root_id).is_some()
    });
    wait_for("the hold released", || {
        stored_cursor(&fx.db_path, fx.root_id)
            .is_some_and(|c| c != "fake:replayed" && Some(&c) != held.as_ref())
    });
    assert_eq!(
        fx.last_scan(),
        checked,
        "the owed walk waits for its cooldown"
    );
    // Two hours ago: the cooldown is over, not yet the weekly re-walk.
    fx.set_last_scan(now_secs() - 7200);
    wait_for("the owed walk", || {
        fx.last_scan() != Some(now_secs() - 7200)
    });
    drop(h);
}

/// Proves a deferred walk is owed for `fx`'s root: once its cooldown is made to have passed
/// (last full scan two hours ago, short of the weekly re-walk), a walk runs.
fn assert_walk_owed(fx: &Fx) {
    let ago = now_secs() - 7200;
    fx.set_last_scan(ago);
    wait_for("the owed walk", || fx.last_scan() != Some(ago));
}

/// VFS-26 AC-3 (R4): an overflow whose replay reports the history lost, of a root with no
/// cursor, or of a root that is unreachable, falls back to the deferred lost-events walk
/// with the cursor held.
#[test]
fn overflow_without_usable_history_holds_and_owes_a_walk() {
    // History lost: nothing scripted, so the fake reports it lost.
    let mut fx = fixture(&["A"]);
    let (h, history) = overflow_indexer(&mut fx);
    let checked = fx.last_scan();
    h.send(Cmd::Watch(watch::WatchEvent::Overflow(fx.root_id)));
    wait_for("the replay", || history.replays.load(Ordering::SeqCst) == 2);
    let held = stored_cursor(&fx.db_path, fx.root_id);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        stored_cursor(&fx.db_path, fx.root_id),
        held,
        "the cursor moved"
    );
    assert_eq!(fx.last_scan(), checked, "the walk is deferred");
    assert_walk_owed(&fx);
    drop(h);

    // No cursor at all: no replay is attempted, none is stored, a walk is owed.
    // The overflow freezes the cursor first (a long quiet delay), so no check stores one
    // after the test deletes it.
    let mut fx = fixture(&["A"]);
    let timing = Timing {
        cursor_every: Duration::from_millis(50),
        replay_quiet: Duration::from_secs(2),
        replay_max: Duration::from_secs(4),
        ..Timing::default()
    };
    let (h, history) = overflow_indexer_timed(&mut fx, Sched::inert(), timing);
    let before = history.replays.load(Ordering::SeqCst);
    h.send(Cmd::Watch(watch::WatchEvent::Overflow(fx.root_id)));
    settled_cursor(&fx);
    cursor::store(&db::open_rw(&fx.db_path).unwrap(), fx.root_id, None).unwrap();
    // Past the replay's due time (2 s after the overflow).
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(history.replays.load(Ordering::SeqCst), before);
    assert_eq!(
        stored_cursor(&fx.db_path, fx.root_id),
        None,
        "a cursor was stored"
    );
    assert_walk_owed(&fx);
    drop(h);

    // Unreachable when the replay is due: no replay, the cursor holds, a walk is owed.
    let mut fx = fixture(&["A"]);
    let (h, history) = overflow_indexer(&mut fx);
    // A name of its own: other test processes may run the same test in the same folder.
    let away = PathBuf::from(format!("{}-lejos", fx.root().display()));
    fs::rename(fx.root(), &away).unwrap();
    let before = history.replays.load(Ordering::SeqCst);
    h.send(Cmd::Watch(watch::WatchEvent::Overflow(fx.root_id)));
    // Read once the overflow froze the cursor: a check before it may still store one.
    let held = settled_cursor(&fx);
    // Still away long after the replay was due (300 ms after the overflow): no replay ran
    // and the cursor holds. Back in place only to show the walk is owed.
    std::thread::sleep(Duration::from_millis(1000));
    assert_eq!(history.replays.load(Ordering::SeqCst), before);
    assert_eq!(stored_cursor(&fx.db_path, fx.root_id), held);
    fs::rename(&away, fx.tree.path()).unwrap();
    assert_walk_owed(&fx);
    drop(h);
}

/// VFS-26 AC-4 (R5): a failed watch never replays; an overflow followed by a failed watch
/// before the replay is due never replays either; the cursor holds and a walk is owed.
#[test]
fn failed_watch_never_replays() {
    let mut fx = fixture(&["A"]);
    let (h, history) = overflow_indexer(&mut fx);
    *history.replay.lock().unwrap() = Some(Ok((Vec::new(), "fake:replayed".into())));
    h.send(Cmd::Watch(watch::WatchEvent::Failed(fx.root_id)));
    h.send(Cmd::Watch(watch::WatchEvent::Overflow(fx.root_id)));
    h.send(Cmd::Watch(watch::WatchEvent::Failed(fx.root_id)));
    let held = settled_cursor(&fx);
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(
        history.replays.load(Ordering::SeqCst),
        1,
        "only the start-up replay"
    );
    assert_eq!(stored_cursor(&fx.db_path, fx.root_id), held);
    assert_walk_owed(&fx);
    drop(h);
}

/// VFS-26 AC-6 (R3, real history on Windows and macOS): an overflow injected after a folder
/// was created replays the real history: the new folder is indexed and no walk runs (on
/// Windows, a row dropped from an untouched folder stays missing; on macOS a replay repeats
/// the last minute, VFS-71 R1). Without usable history the overflow falls back to the
/// lost-events walk.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn overflow_replays_the_real_history() {
    let mut fx = fixture(&["A", "Quieta"]);
    fs::write(fx.root().join("Quieta").join("testigo.txt"), b"x").unwrap();
    settle();
    // Scanned with a real cursor first, so the start replays instead of walking.
    fx.scan();
    let h = IndexerHandle::spawn_with_history(
        fx.db_path.clone(),
        Arc::new(NullSink),
        Sched::inert(),
        None,
        Box::new(OsHistory),
        Timing {
            cursor_every: Duration::from_secs(3600),
            replay_quiet: Duration::from_millis(200),
            replay_max: Duration::from_secs(2),
            ..Timing::default()
        },
    )
    .unwrap();
    // The start-up replay (or, without history, the catch-up walk) is done and listed.
    // (A replay with nothing new may store the same cursor, so wait for a settled root.)
    wait_for("the start-up catch-up", || {
        fx.status() == RootStatus::Ready && fx.pending_dirs() == 0
    });
    std::thread::sleep(Duration::from_millis(1500));
    wait_for("the start-up catch-up listed", || fx.pending_dirs() == 0);
    let stored = stored_cursor(&fx.db_path, fx.root_id);
    let checked = fx.last_scan();
    if cfg!(windows) {
        drop_row(&fx, "testigo.txt");
    }
    settle();
    fs::create_dir(fx.root().join("A").join("Nueva")).unwrap();
    fs::write(fx.root().join("A").join("Nueva").join("dentro.txt"), b"x").unwrap();
    settle();
    if stored.is_some() {
        // Indexed from the live events, then lost: only a replay of A/Nueva brings it back.
        wait_for("the new folder indexed", || {
            has_row(&fx, "dentro.txt") && fx.pending_dirs() == 0
        });
        drop_row(&fx, "dentro.txt");
    }
    h.send(Cmd::Watch(watch::WatchEvent::Overflow(fx.root_id)));
    if stored.is_none() {
        eprintln!("no usable change history on this volume: checking the walk fallback");
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(stored_cursor(&fx.db_path, fx.root_id), None);
        assert_walk_owed(&fx);
        drop(h);
        return;
    }
    // One replay may miss a change just made (VFS-71 R1): overflow again until one lists it.
    let mut sent = Instant::now();
    wait_for("the replay listed the new folder", || {
        if sent.elapsed() > Duration::from_secs(2) {
            h.send(Cmd::Watch(watch::WatchEvent::Overflow(fx.root_id)));
            sent = Instant::now();
        }
        has_row(&fx, "dentro.txt")
    });
    assert!(
        cfg!(target_os = "macos") || !has_row(&fx, "testigo.txt"),
        "an untouched folder was listed"
    );
    assert_eq!(fx.last_scan(), checked, "a full walk ran");
    drop(h);
}

/// VFS-26 R6: each overflow replay writes one diagnostic line with the root id, the folders
/// marked, the milliseconds and the outcome (replayed, or lost and walked), never a file name.
#[test]
fn overflow_replays_are_recorded_without_names() {
    let mut fx = fixture(&["Zorropálido_secreto"]);
    let (records, sink) = capture();
    let sched = Sched::new(
        SchedConfig::default(),
        Box::new(platform::OsThreadPriority::default()),
        None,
        sink,
    );
    let (h, history) = overflow_indexer_with(&mut fx, sched);
    let line = |outcome: &str| -> Option<String> {
        records
            .lock()
            .unwrap()
            .iter()
            .find(|r| r.starts_with("history_replay ") && r.ends_with(outcome))
            .cloned()
    };
    *history.replay.lock().unwrap() = Some(Ok((
        vec![fx.root().join("Zorropálido_secreto")],
        "fake:replayed".into(),
    )));
    h.send(Cmd::Watch(watch::WatchEvent::Overflow(fx.root_id)));
    wait_for("the replayed record", || line("result=replayed").is_some());
    // Nothing scripted now: the history reports itself lost.
    h.send(Cmd::Watch(watch::WatchEvent::Overflow(fx.root_id)));
    wait_for("the lost record", || line("result=lost").is_some());
    drop(h);
    let replayed = line("result=replayed").unwrap();
    assert!(
        replayed.starts_with(&format!("history_replay root={} folders=1 ms=", fx.root_id)),
        "{replayed}"
    );
    let lost = line("result=lost").unwrap();
    assert!(lost.contains("folders=0"), "{lost}");
    let root = fx.root().to_string_lossy().into_owned();
    for r in [replayed, lost] {
        for name in ["Zorro", "secreto", root.as_str()] {
            assert!(!r.contains(name), "{name} in diagnostic record {r}");
        }
    }
}

/// VFS-25 R3 after an upgrade (Windows): an index written by 0.1.1 (version 4, no
/// cloud-only bit) holding a cloud-only `.url` is migrated, which queues the shortcut for
/// the link pass; the pass runs before any walk has recorded the bit, reads the attributes
/// by name, never opens the file, and records it cloud-only and unreadable.
#[cfg(windows)]
#[test]
fn migrated_cloud_only_shortcut_is_never_opened() {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        SetFileAttributesW, FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_OFFLINE,
    };
    let mut fx = fixture(&["A"]);
    let url = fx.root().join("A").join("Banco.url");
    fs::write(&url, "[InternetShortcut]\r\nURL=https://example.com/\r\n").unwrap();
    fx.scan();
    let wide: Vec<u16> = url.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: `wide` is a NUL-terminated path that outlives the call.
    let ok = unsafe {
        SetFileAttributesW(
            wide.as_ptr(),
            FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_ARCHIVE,
        )
    };
    assert_ne!(ok, 0);
    // Back to what 0.1.1 wrote: version 4, no links table, no flag bits beyond bit 0.
    fx.conn
        .execute_batch(
            "UPDATE files SET flags = flags & 1;
             DROP INDEX dirs_unpopulated;
             ALTER TABLE dirs DROP COLUMN unpopulated;
             ALTER TABLE roots DROP COLUMN cloud_only_count;
             ALTER TABLE roots DROP COLUMN links_count;
             DROP TABLE links;
             DROP INDEX dirs_unreadable;
             ALTER TABLE dirs DROP COLUMN error;
             PRAGMA user_version = 4;",
        )
        .unwrap();
    let mut conn = db::open_rw(&fx.db_path).unwrap();
    let (id, cloud) = cloud_bit(&conn, "A", "Banco.url");
    assert!(!cloud, "the migrated row has no bit yet");
    assert_eq!(ingest::pending_links(&conn, 10).unwrap().len(), 1);

    crate::link::read_pending(&mut conn, &|| false).unwrap();
    let (state, target): (i64, Option<String>) = conn
        .query_row(
            "SELECT state, target FROM links WHERE file_id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        (state, target),
        (ingest::LinkState::Unreadable as i64, None)
    );
    assert!(cloud_bit(&conn, "A", "Banco.url").1, "recorded cloud-only");
}

/// VFS-9 R7 (Windows case rule): a replayed path below the root in other capitals is
/// spelled under the stored root when case is ignored, and left out when it is not; a path
/// outside the root, or a sibling sharing a prefix, is always left out.
#[test]
fn replayed_paths_are_matched_to_the_root_ignoring_case_on_windows() {
    let root = Path::new("/Datos/Fotos");
    assert_eq!(
        under_root(Path::new("/datos/FOTOS/Boda/2003"), root, true),
        Some(PathBuf::from("/Datos/Fotos/Boda/2003"))
    );
    assert_eq!(
        under_root(Path::new("/datos/FOTOS/Boda"), root, false),
        None
    );
    assert_eq!(
        under_root(Path::new("/Datos/Fotos/Boda"), root, false),
        Some(PathBuf::from("/Datos/Fotos/Boda"))
    );
    assert_eq!(under_root(Path::new("/Datos/Otros/x"), root, true), None);
    assert_eq!(
        under_root(Path::new("/Datos/Fotos viejas/x"), root, true),
        None
    );
    assert_eq!(under_root(Path::new("/Datos"), root, true), None);
}

/// VFS-9 R7, VFS-1 AC-8: a replayed folder named with the Windows `\\?\` prefix (its path is
/// over 260 characters) is spelled under the plain stored root; without the Windows rule it
/// matches nothing. The prefix is dropped for a drive path and turned back into `\\` for a
/// network share.
#[test]
fn verbatim_replayed_paths_are_matched_to_the_plain_root() {
    let root = Path::new("/Datos/Fotos");
    assert_eq!(
        under_root(Path::new(r"\\?\/datos/Fotos/Boda/2003"), root, true),
        Some(PathBuf::from("/Datos/Fotos/Boda/2003"))
    );
    assert_eq!(
        under_root(Path::new(r"\\?\/Datos/Fotos/Boda"), root, false),
        None
    );
    assert_eq!(
        plain_form(Path::new(r"\\?\C:\Archivo\año")),
        PathBuf::from(r"C:\Archivo\año")
    );
    assert_eq!(
        plain_form(Path::new(r"\\?\UNC\nas\fotos\boda")),
        PathBuf::from(r"\\nas\fotos\boda")
    );
    assert_eq!(
        plain_form(Path::new(r"C:\Archivo")),
        PathBuf::from(r"C:\Archivo")
    );
}

/// A history whose first `current` adds `parent` as a root on its own connection: that call
/// sits between the indexer reading a folder and applying its listing, so the parent's
/// take-in commits exactly in that gap (VFS-31 R2a).
struct TakeInMidListing {
    db_path: PathBuf,
    parent: PathBuf,
    done: Cell<bool>,
}

impl History for TakeInMidListing {
    fn current(&self, _root: &Path) -> Option<String> {
        if !self.done.replace(true) {
            let mut conn = db::open_rw(&self.db_path).unwrap();
            crate::roots::add_root(&mut conn, &self.parent).unwrap();
        }
        None
    }

    fn replay(&self, _root: &Path, _cursor: &str) -> cursor::Replayed {
        Err("no replay".into())
    }
}

/// VFS-31 AC-2, R2a: a parent folder added while the indexer lists a folder of the inner
/// root takes that root in; the listing read under the old root is dropped, so no row lands
/// under the deleted root id, and the next run indexes every file once under the parent.
#[test]
fn a_take_in_during_a_listing_drops_that_listing() {
    let db_dir = tempfile::tempdir().unwrap();
    let tree = tempfile::tempdir().unwrap();
    let parent = dunce::canonicalize(tree.path()).unwrap();
    let inner = parent.join("Fotos");
    fs::create_dir_all(inner.join("2019")).unwrap();
    fs::write(inner.join("2019").join("playa.jpg"), b"x").unwrap();
    fs::write(inner.join("verano.jpg"), b"x").unwrap();
    fs::write(parent.join("raiz.txt"), b"x").unwrap();
    let db_path = db_dir.path().join("index.db");
    let mut conn = db::open_rw(&db_path).unwrap();
    let tx = conn.transaction().unwrap();
    let inner_id = ingest::insert_root(&tx, "test", inner.to_str().unwrap()).unwrap();
    tx.commit().unwrap();
    let history = TakeInMidListing {
        db_path: db_path.clone(),
        parent: parent.clone(),
        done: Cell::new(false),
    };
    let mut retries = Retries::new();
    for _ in 0..2 {
        run(
            &mut conn,
            &history,
            &mut Pass::default(),
            &mut retries,
            &|| false,
            false,
            &mut Sched::inert(),
            &mut |_: &Connection, _: &Pass, _: bool| {},
        )
        .unwrap();
    }
    assert!(history.done.get());
    let count = |sql: &str| -> i64 { conn.query_row(sql, [inner_id], |r| r.get(0)).unwrap() };
    assert_eq!(count("SELECT COUNT(*) FROM dirs WHERE root_id = ?1"), 0);
    assert_eq!(count("SELECT COUNT(*) FROM roots WHERE id = ?1"), 0);
    let files: Vec<String> = conn
        .prepare(
            "SELECT CASE d.rel_path WHEN '' THEN f.name ELSE d.rel_path || '/' || f.name END p \
             FROM files f JOIN dirs d ON d.id = f.dir_id ORDER BY p",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        files,
        ["Fotos/2019/playa.jpg", "Fotos/verano.jpg", "raiz.txt"]
    );
    let dup: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM (SELECT 1 FROM dirs GROUP BY root_id, rel_path HAVING COUNT(*) > 1)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(dup, 0);
}

fn pause(conn: &Connection, root_id: i64, paused: bool) {
    crate::roots::set_root_paused(conn, root_id, paused).unwrap();
}

/// One `run` that yields after `dirs` directories, or runs to the end with `None`.
fn run_for(fx: &mut Fx, dirs: Option<usize>) -> ScanSummary {
    let calls = Cell::new(0usize);
    let stop = || {
        calls.set(calls.get() + 1);
        dirs.is_some_and(|n| calls.get() > n)
    };
    let mut pass = Pass::default();
    run(
        &mut fx.conn,
        &OsHistory,
        &mut pass,
        &mut Retries::new(),
        &stop,
        false,
        &mut Sched::inert(),
        &mut |_: &Connection, _: &Pass, _: bool| {},
    )
    .unwrap();
    pass.summary
}

/// VFS-32 AC-1 (R2, R5): a root paused mid first walk lists nothing while paused and keeps
/// its pending folders; resumed, its walk continues where it stopped and finishes, each
/// folder listed once.
#[test]
fn paused_walk_waits_and_resumes_where_it_stopped() {
    let mut fx = fixture(&["A", "B", "C", "D"]);
    let first = run_for(&mut fx, Some(2)).dirs_listed;
    assert!(first > 0);
    let pending = fx.pending_dirs();
    assert!(pending > 0, "the walk is not done yet");
    let status = fx.status();

    pause(&fx.conn, fx.root_id, true);
    assert_eq!(
        run_for(&mut fx, None).dirs_listed,
        0,
        "nothing listed while paused"
    );
    assert_eq!(fx.pending_dirs(), pending);
    assert_eq!(fx.status(), status, "still the walk it was");
    assert!(
        walking(&fx.conn).unwrap().is_empty(),
        "a paused root is not walked"
    );

    pause(&fx.conn, fx.root_id, false);
    let rest = run_for(&mut fx, None).dirs_listed;
    assert_eq!(fx.status(), RootStatus::Ready);
    assert_eq!(
        first + rest,
        5,
        "the root and its four folders, each listed once"
    );
    assert_eq!(fx.files().len(), 4);
}

/// VFS-32 AC-3 (R3): with root A paused mid walk, root B's first walk runs to the end and
/// B's owed re-walk starts; A keeps its place.
#[test]
fn other_roots_index_while_one_is_paused() {
    let mut fx = fixture(&["A", "B", "C"]);
    run_for(&mut fx, Some(1));
    pause(&fx.conn, fx.root_id, true);
    let pending = fx.pending_dirs();
    let tree2 = tempfile::tempdir().unwrap();
    let root2 = dunce::canonicalize(tree2.path()).unwrap();
    fs::create_dir(root2.join("X")).unwrap();
    let tx = fx.conn.transaction().unwrap();
    let id2 = ingest::insert_root(&tx, "dos", root2.to_str().unwrap()).unwrap();
    tx.commit().unwrap();

    run_for(&mut fx, None);
    assert_eq!(fx.status_of(id2), RootStatus::Ready);
    assert_ne!(fx.status(), RootStatus::Ready);
    assert_eq!(fx.pending_dirs(), pending, "A kept its place");

    let mut owed = Owed::new();
    request_rewalk(&fx.conn, &mut owed, &[fx.root_id, id2], false).unwrap();
    start_owed(&fx.conn, &OsHistory, &mut owed).unwrap();
    assert_eq!(
        fx.status_of(id2),
        RootStatus::Scanning,
        "B's re-walk started"
    );
    assert!(owed.contains_key(&fx.root_id), "A's owed walk stays owed");
}

/// VFS-32 AC-7 (R2, R5, R7): the running indexer does not replay a paused root's history at
/// start; pausing and resuming each write a diagnostic line with the root id only, and the
/// resume replays the history from the stored cursor, marks the folders it names and stores
/// the new cursor. VFS-70 AC-2 (R2): where the history records changes late, the resume replays it
/// once more, and a change only that replay names is indexed without a walk.
#[test]
fn resume_replays_history_and_both_write_a_diagnostic() {
    let mut fx = fixture(&["A", "B"]);
    fs::write(fx.root().join("B").join("tarde.txt"), b"x").unwrap();
    fx.scan();
    let checked = fx.last_scan();
    drop_row(&fx, "tarde.txt");
    cursor::store(&fx.conn, fx.root_id, Some("fake:old")).unwrap();
    pause(&fx.conn, fx.root_id, true);
    let history = Arc::new(FakeHistory::default());
    history.late.store(true, Ordering::SeqCst);
    *history.replay.lock().unwrap() = Some(Ok((vec![fx.root().join("A")], "fake:new".into())));
    let (records, sink) = capture();
    let sched = Sched::new(
        SchedConfig::default(),
        Box::new(platform::OsThreadPriority::default()),
        None,
        sink,
    );
    let h = IndexerHandle::spawn_with_history(
        fx.db_path.clone(),
        Arc::new(NullSink),
        sched,
        None,
        Box::new(Arc::clone(&history)),
        Timing {
            replay_quiet: Duration::from_secs(1),
            ..Timing::default()
        },
    )
    .unwrap();
    let id = fx.root_id;
    let has = |line: &str| records.lock().unwrap().iter().any(|r| r.starts_with(line));
    h.root_paused(id, true);
    wait_until("the pause record", Duration::from_secs(10), || {
        has(&format!("root_pause root={id}"))
    });
    // Watch events queued before the watch was dropped change nothing (R2).
    h.send(Cmd::Watch(watch::WatchEvent::Overflow(id)));
    h.send(Cmd::Watch(watch::WatchEvent::Failed(id)));
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        !has("watch_overflow"),
        "a queued watch event acted on the paused root"
    );
    assert_eq!(
        history.replays.load(Ordering::SeqCst),
        0,
        "no replay while paused"
    );

    pause(&fx.conn, id, false);
    h.root_paused(id, false);
    let line = format!("root_resume root={id} folders=1 result=replayed");
    wait_until("the resume record", Duration::from_secs(10), || has(&line));
    wait_until("the new cursor", Duration::from_secs(10), || {
        stored_cursor(&fx.db_path, id).as_deref() == Some("fake:new")
    });
    *history.replay.lock().unwrap() = Some(Ok((vec![fx.root().join("B")], "fake:late".into())));
    wait_for("the late change", || has_row(&fx, "tarde.txt"));
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(history.replays.load(Ordering::SeqCst), 2, "once is enough");
    assert_eq!(fx.last_scan(), checked, "a full walk ran");
    drop(h);
    for r in records.lock().unwrap().iter() {
        assert!(!r.contains(&*fx.root().to_string_lossy()), "{r}");
    }
}

/// VFS-32 AC-8 (R2): a paused root's pending folders do not make the other roots' small changes a
/// walk: with A paused and more than `incremental_max_dirs` folders pending, a change in B
/// runs in incremental mode.
#[test]
fn paused_backlog_leaves_other_roots_incremental() {
    let names: Vec<String> = (0..70).map(|i| format!("d{i}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut fx = fixture(&refs);
    run_for(&mut fx, Some(1));
    let cfg = SchedConfig::default();
    assert!(fx.pending_dirs() as u64 > cfg.incremental_max_dirs);
    pause(&fx.conn, fx.root_id, true);
    assert_eq!(
        pass_mode(&fx.conn, &cfg, &Retries::new()).unwrap(),
        Mode::Incremental
    );
    pause(&fx.conn, fx.root_id, false);
    assert_eq!(
        pass_mode(&fx.conn, &cfg, &Retries::new()).unwrap(),
        Mode::Walk
    );
}

/// VFS-32 AC-9 (R5): when the resume cannot replay, a root being walked restarts its walk in place
/// (its root folder pending deep, the cursor of now stored); a ready root does not.
#[test]
fn unreplayable_resume_restarts_a_walk_in_place() {
    let mut fx = fixture(&["A", "B"]);
    run_for(&mut fx, Some(2));
    let history = FakeHistory::default();
    assert!(restart_walk(&fx.conn, &history, fx.root_id).unwrap());
    assert_eq!(fx.dir("").unwrap().1, ScanState::PendingDeep as i64);
    assert_eq!(fx.cursor().as_deref(), Some("fake:0"));
    fx.scan();
    assert_eq!(fx.status(), RootStatus::Ready);
    assert!(!restart_walk(&fx.conn, &history, fx.root_id).unwrap());
    assert_eq!(fx.dir("").unwrap().1, CLEAN);
}

/// VFS-32 R1 with VFS-31 R2: a parent folder that takes in a paused root deletes that root's
/// pause key with the root, so a reused id is never born paused.
#[test]
fn taken_in_paused_root_loses_its_pause() {
    let mut fx = fixture(&["A"]);
    pause(&fx.conn, fx.root_id, true);
    let parent = tempfile::tempdir().unwrap();
    let parent_path = dunce::canonicalize(parent.path()).unwrap();
    let inner = parent_path.join("dentro");
    fs::create_dir(&inner).unwrap();
    let tx = fx.conn.transaction().unwrap();
    let inner_id = ingest::insert_root(&tx, "test", inner.to_str().unwrap()).unwrap();
    tx.commit().unwrap();
    pause(&fx.conn, inner_id, true);
    crate::roots::add_root(&mut fx.conn, &parent_path).unwrap();
    assert!(
        !is_paused(&fx.conn, inner_id).unwrap(),
        "the taken-in root's pause is gone"
    );
    assert!(
        is_paused(&fx.conn, fx.root_id).unwrap(),
        "other pauses stay"
    );
}

/// VFS-32 R2: the shortcut pass leaves a paused root's links pending and finds them again
/// once it is resumed.
#[test]
fn paused_root_links_wait_for_the_resume() {
    let mut fx = fixture(&["A"]);
    let url = fx.root().join("A").join("Banco.url");
    fs::write(&url, "[InternetShortcut]\r\nURL=https://example.com/\r\n").unwrap();
    fx.scan();
    assert_eq!(ingest::pending_links(&fx.conn, 10).unwrap().len(), 1);
    pause(&fx.conn, fx.root_id, true);
    assert!(ingest::pending_links(&fx.conn, 10).unwrap().is_empty());
    assert_eq!(
        crate::link::read_pending(&mut fx.conn, &|| false).unwrap(),
        0
    );
    pause(&fx.conn, fx.root_id, false);
    assert_eq!(ingest::pending_links(&fx.conn, 10).unwrap().len(), 1);
}

/// VFS-33 AC-2: a watcher hint naming a folder the user may not read marks only its parent,
/// one below it marks nothing, and a replayed change naming it marks nothing; a readable
/// folder is marked as before. Deleted, it leaves the index when its parent is listed.
#[test]
fn hints_leave_unreadable_folders_alone() {
    let mut fx = fixture(&["Padre/Cerrada", "Padre/Abierta"]);
    fx.scan();
    let (cerrada, _) = fx.dir("Padre/Cerrada").unwrap();
    let tx = fx.conn.transaction().unwrap();
    ingest::record_unreadable(&tx, cerrada, UnreadableReason::NoPermission, true).unwrap();
    tx.commit().unwrap();
    let root = fx.root();
    let inside = [
        root.join("Padre/Cerrada/archivo.txt"),
        root.join("Padre/Cerrada/no/indexada"),
    ];
    for hint in &inside {
        mark_dirty(&mut fx.conn, std::slice::from_ref(hint)).unwrap();
        assert_eq!(fx.pending_dirs(), 0, "{hint:?}");
    }
    let roots = root_paths(&fx.conn).unwrap();
    let tx = fx.conn.transaction().unwrap();
    mark_paths(&tx, &roots, &[root.join("Padre/Cerrada")], true).unwrap();
    tx.commit().unwrap();
    assert_eq!(fx.pending_dirs(), 0, "replayed change");

    mark_dirty(&mut fx.conn, &[root.join("Padre/Abierta/archivo.txt")]).unwrap();
    assert_ne!(fx.dir("Padre/Abierta").unwrap().1, CLEAN);
    assert_eq!(fx.pending_dirs(), 1);
    fx.scan();

    // The folder itself named (here deleted): only its parent is listed, which drops it.
    fs::remove_dir_all(root.join("Padre/Cerrada")).unwrap();
    mark_dirty(&mut fx.conn, &[root.join("Padre/Cerrada")]).unwrap();
    assert_eq!(fx.dir("Padre/Cerrada").unwrap().1, CLEAN);
    assert_ne!(fx.dir("Padre").unwrap().1, CLEAN);
    fx.scan();
    assert!(fx.dir("Padre/Cerrada").is_none());
    assert_eq!(unreadable_count(&fx.conn), 0);
}

/// VFS-33 AC-4: the pass mode counts only the pending folders that are due: many folders
/// waiting for a retry and one due choose incremental; the same folders all due choose walk.
#[test]
fn pass_mode_leaves_out_waiting_retries() {
    let cfg = SchedConfig::default();
    let n = cfg.incremental_max_dirs as usize + 1;
    let names: Vec<String> = (0..=n).map(|i| format!("d{i}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut fx = fixture(&refs);
    fx.scan();
    fx.conn
        .execute(
            "UPDATE dirs SET scan_state = ?1 WHERE rel_path <> ''",
            [ingest::ScanState::PendingShallow as i64],
        )
        .unwrap();
    let later = Instant::now() + Duration::from_secs(3600);
    let mut retries = Retries::new();
    for name in &names[..n] {
        let (id, _) = fx.dir(name).unwrap();
        retries.insert(
            id,
            Retry {
                attempts: 1,
                next_at: later,
            },
        );
    }
    assert_eq!(
        pass_mode(&fx.conn, &cfg, &retries).unwrap(),
        Mode::Incremental
    );
    assert_eq!(
        pass_mode(&fx.conn, &cfg, &Retries::new()).unwrap(),
        Mode::Walk
    );
}

/// Records the indexer states sent to the sink and counts index-changed signals.
#[derive(Default)]
struct StateSink {
    states: Mutex<Vec<IndexerState>>,
    changed: std::sync::atomic::AtomicUsize,
}

impl ProgressSink for Arc<StateSink> {
    fn on_progress(&self, p: &IndexProgress) {
        self.states.lock().unwrap().push(p.state);
    }
    fn on_index_changed(&self) {
        self.changed.fetch_add(1, Ordering::SeqCst);
    }
}

/// VFS-33 AC-5: a small incremental update sends no scanning progress (the status stays as
/// it was) but still signals the index change and ends with a fresh idle snapshot; a full
/// walk sends scanning progress.
#[test]
fn small_updates_publish_no_scanning_state() {
    let fx = fixture(&["A", "B"]);
    let sink = Arc::new(StateSink::default());
    let sched = Sched::new(
        SchedConfig::default(),
        Box::new(platform::OsThreadPriority::default()),
        None,
        sched::log_sink(),
    );
    let h = IndexerHandle::spawn_with(fx.db_path.clone(), Arc::new(Arc::clone(&sink)), sched, None)
        .unwrap();
    let reader = db::open_ro(&fx.db_path).unwrap();
    let files = |name: &str| -> i64 {
        reader
            .query_row("SELECT COUNT(*) FROM files WHERE name = ?1", [name], |r| {
                r.get(0)
            })
            .unwrap()
    };
    let idle = || sink.states.lock().unwrap().last() == Some(&IndexerState::Idle);
    wait_until("the first walk", Duration::from_secs(20), || {
        files("archivo.txt") == 2 && idle()
    });
    assert!(
        sink.states
            .lock()
            .unwrap()
            .contains(&IndexerState::Scanning),
        "a full walk shows"
    );

    // Past the progress throttle, so a scanning snapshot would be sent if allowed.
    std::thread::sleep(PROGRESS_EVERY + Duration::from_millis(100));
    sink.states.lock().unwrap().clear();
    let changed = sink.changed.load(Ordering::SeqCst);
    fs::write(fx.root().join("A/nuevo.txt"), b"x").unwrap();
    let mut conn = db::open_rw(&fx.db_path).unwrap();
    mark_dirty(&mut conn, &[fx.root().join("A/nuevo.txt")]).unwrap();
    h.wake();
    wait_until("the small update", Duration::from_secs(20), || {
        files("nuevo.txt") == 1 && sink.changed.load(Ordering::SeqCst) > changed && idle()
    });
    drop(h);
    assert!(
        !sink
            .states
            .lock()
            .unwrap()
            .contains(&IndexerState::Scanning),
        "{:?}",
        sink.states.lock().unwrap()
    );
}

/// Whether a folder at `rel` is indexed, and how many files it holds.
fn indexed(fx: &Fx, rel: &str) -> Option<i64> {
    fx.dir(rel).map(|(id, _)| {
        fx.conn
            .query_row("SELECT COUNT(*) FROM files WHERE dir_id = ?1", [id], |r| {
                r.get(0)
            })
            .unwrap()
    })
}

/// VFS-33 AC-8: by default a walk skips `node_modules`, the contents of a `CACHEDIR.TAG`
/// folder and a venv's `lib`, but keeps the venv's project files; with the setting on, a new
/// walk indexes everything; off again, the next walk removes it.
#[test]
fn default_exclusions_follow_the_setting() {
    let mut fx = fixture(&[
        "Web/node_modules/pad",
        "Rust/target/debug",
        "Proyecto/lib/site",
        "Normal",
    ]);
    let root = fx.root();
    fs::write(root.join("Rust/target/CACHEDIR.TAG"), b"Signature: x").unwrap();
    fs::write(root.join("Proyecto/pyvenv.cfg"), b"home = /usr").unwrap();
    fs::write(root.join("Proyecto/notas.txt"), b"x").unwrap();
    fx.scan();
    assert_eq!(indexed(&fx, "Normal"), Some(1));
    assert_eq!(indexed(&fx, "Web/node_modules"), None);
    assert_eq!(
        indexed(&fx, "Rust/target"),
        Some(0),
        "the folder, not its contents"
    );
    assert_eq!(indexed(&fx, "Rust/target/debug"), None);
    assert_eq!(indexed(&fx, "Proyecto/lib"), None);
    assert_eq!(
        indexed(&fx, "Proyecto"),
        Some(2),
        "pyvenv.cfg and notas.txt"
    );

    exclude::set_include_all(&fx.conn, true).unwrap();
    assert_eq!(exclude::stale_roots(&fx.conn).unwrap(), vec![fx.root_id]);
    assert!(queue_rewalk(&fx.conn, &OsHistory, fx.root_id).unwrap());
    fx.scan();
    assert_eq!(indexed(&fx, "Web/node_modules/pad"), Some(1));
    assert_eq!(indexed(&fx, "Rust/target"), Some(1));
    assert_eq!(indexed(&fx, "Rust/target/debug"), Some(1));
    assert_eq!(indexed(&fx, "Proyecto/lib/site"), Some(1));
    assert!(exclude::stale_roots(&fx.conn).unwrap().is_empty());

    exclude::set_include_all(&fx.conn, false).unwrap();
    assert!(queue_rewalk(&fx.conn, &OsHistory, fx.root_id).unwrap());
    fx.scan();
    assert_eq!(indexed(&fx, "Web/node_modules"), None);
    assert_eq!(indexed(&fx, "Rust/target"), Some(0));
    assert_eq!(indexed(&fx, "Proyecto/lib"), None);
    assert_eq!(indexed(&fx, "Normal"), Some(1));
}

/// VFS-33 AC-9: a root last walked under another exclusion list (or none recorded, an index
/// from before) owes a full walk when the indexer starts, and records the current one.
#[test]
fn an_older_exclusion_list_owes_a_walk() {
    let mut fx = fixture(&["A"]);
    fx.scan();
    assert!(exclude::stale_roots(&fx.conn).unwrap().is_empty());
    fx.conn
        .execute("DELETE FROM meta WHERE key LIKE 'exclusions/%'", [])
        .unwrap();
    assert_eq!(exclude::stale_roots(&fx.conn).unwrap(), vec![fx.root_id]);
    fx.set_last_scan(1000);
    let h = IndexerHandle::spawn_with(
        fx.db_path.clone(),
        Arc::new(NullSink),
        Sched::inert(),
        Some(Duration::from_secs(3600)),
    )
    .unwrap();
    let reader = db::open_ro(&fx.db_path).unwrap();
    wait_until("the owed walk", Duration::from_secs(20), || {
        reader
            .query_row(
                "SELECT last_full_scan_at FROM roots WHERE id = ?1",
                [fx.root_id],
                |r| r.get::<_, Option<i64>>(0),
            )
            .unwrap()
            .unwrap_or(0)
            > 1000
    });
    drop(h);
    assert!(exclude::stale_roots(&fx.conn).unwrap().is_empty());
}

/// VFS-33 AC-9: a walk during which the switch changed records the setting it started
/// under, so the root is still stale afterwards and owes another walk.
#[test]
fn a_walk_the_switch_changed_halfway_stays_stale() {
    let mut fx = fixture(&["A", "B"]);
    fx.scan();
    assert!(queue_rewalk(&fx.conn, &OsHistory, fx.root_id).unwrap());
    exclude::set_include_all(&fx.conn, true).unwrap();
    fx.scan();
    assert_eq!(exclude::stale_roots(&fx.conn).unwrap(), vec![fx.root_id]);
    assert!(queue_rewalk(&fx.conn, &OsHistory, fx.root_id).unwrap());
    fx.scan();
    assert!(exclude::stale_roots(&fx.conn).unwrap().is_empty());
}

/// The root as `list_roots` reads it (VFS-37 counts included).
fn root_row(fx: &Fx) -> crate::types::Root {
    crate::roots::list_roots(&fx.conn).unwrap().remove(0)
}

/// VFS-37 AC-3 (R3): the end of a full walk stores the root's links and cloud-only files;
/// a cloud-only file (only Windows marks one while listing) is counted by the same pass.
#[cfg(unix)]
#[test]
fn a_full_walk_stores_cloud_only_and_link_counts() {
    let mut fx = fixture(&["A", "B"]);
    std::os::unix::fs::symlink(fx.root().join("A"), fx.root().join("enlace")).unwrap();
    fx.scan();
    let r = root_row(&fx);
    assert_eq!((r.cloud_only, r.links), (Some(0), Some(1)));
    fx.conn
        .execute(
            "UPDATE files SET flags = flags | ?1 WHERE name = 'archivo.txt' \
             AND dir_id = (SELECT id FROM dirs WHERE rel_path = 'A')",
            [ingest::FLAG_CLOUD_ONLY],
        )
        .unwrap();
    refresh_flag_counts(&fx.conn, fx.root_id).unwrap();
    let r = root_row(&fx);
    assert_eq!((r.cloud_only, r.links), (Some(1), Some(1)));
}

/// VFS-37 AC-5 (R2): a folder marked unpopulated loses the mark when it lists again with
/// entries, or is recorded unreadable; off Windows an empty folder is never marked.
#[test]
fn a_folder_that_lists_with_entries_is_not_unpopulated() {
    let mut fx = fixture(&["A"]);
    fs::create_dir(fx.root().join("Vacía")).unwrap();
    fx.scan();
    assert_eq!(root_row(&fx).unpopulated, 0);
    fx.conn
        .execute(
            "UPDATE dirs SET unpopulated = 1, scan_state = ?1 WHERE rel_path = 'A'",
            [ScanState::PendingShallow as i64],
        )
        .unwrap();
    assert_eq!(root_row(&fx).unpopulated, 1);
    fx.scan();
    assert_eq!(root_row(&fx).unpopulated, 0);
    // Nor does a folder that fails to list keep the mark.
    let (a, _) = fx.dir("A").unwrap();
    fx.conn
        .execute("UPDATE dirs SET unpopulated = 1 WHERE id = ?1", [a])
        .unwrap();
    let tx = fx.conn.transaction().unwrap();
    ingest::record_unreadable(&tx, a, UnreadableReason::DiskError, true).unwrap();
    tx.commit().unwrap();
    assert_eq!(root_row(&fx).unpopulated, 0);
}

/// A Cloud Files sync root as OneDrive makes one, registered for the test's life and
/// unregistered on drop (issue 170).
#[cfg(windows)]
struct SyncRoot {
    path: PathBuf,
    connection: Option<i64>,
}

#[cfg(windows)]
mod cloud_files {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::CloudFilters::*;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_BASIC_INFO,
    };

    pub(super) fn wide(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().chain([0]).collect()
    }

    impl SyncRoot {
        /// Registers `path` (an existing empty folder) with on-demand population, like a
        /// provider whose folders fill in when listed.
        pub(super) fn register(path: &Path) -> SyncRoot {
            let name = wide(Path::new("VfsTest"));
            let version = wide(Path::new("1.0"));
            let identity = b"root";
            let reg = CF_SYNC_REGISTRATION {
                StructSize: size_of::<CF_SYNC_REGISTRATION>() as u32,
                ProviderName: name.as_ptr(),
                ProviderVersion: version.as_ptr(),
                SyncRootIdentity: identity.as_ptr().cast(),
                SyncRootIdentityLength: identity.len() as u32,
                ProviderId: windows_sys::core::GUID::from_u128(
                    0x5f1a_77c2_0b3e_4d6a_9e21_7c55_aa10_0170,
                ),
                ..Default::default()
            };
            let policies = CF_SYNC_POLICIES {
                StructSize: size_of::<CF_SYNC_POLICIES>() as u32,
                Hydration: CF_HYDRATION_POLICY {
                    Primary: CF_HYDRATION_POLICY_FULL,
                    Modifier: CF_HYDRATION_POLICY_MODIFIER_NONE,
                },
                Population: CF_POPULATION_POLICY {
                    Primary: CF_POPULATION_POLICY_FULL,
                    Modifier: CF_POPULATION_POLICY_MODIFIER_NONE,
                },
                InSync: CF_INSYNC_POLICY_NONE,
                HardLink: CF_HARDLINK_POLICY_NONE,
                PlaceholderManagement: CF_PLACEHOLDER_MANAGEMENT_POLICY_DEFAULT,
            };
            let p = wide(path);
            // SAFETY: every pointer outlives the call.
            let hr =
                unsafe { CfRegisterSyncRoot(p.as_ptr(), &reg, &policies, CF_REGISTER_FLAG_NONE) };
            assert_eq!(hr, 0, "CfRegisterSyncRoot");
            SyncRoot {
                path: path.to_path_buf(),
                connection: None,
            }
        }

        /// Creates a cloud-only placeholder `name` in `base` (5000 bytes when a file); a
        /// folder is left unpopulated unless `populated`.
        pub(super) fn place(&self, base: &Path, name: &str, dir: bool, populated: bool) {
            let n = wide(Path::new(name));
            let identity = b"id";
            let time = 133_000_000_000_000_000; // 2022, in FILETIME units.
            let mut flags = CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC;
            if populated {
                flags |= CF_PLACEHOLDER_CREATE_FLAG_DISABLE_ON_DEMAND_POPULATION;
            }
            let mut info = CF_PLACEHOLDER_CREATE_INFO {
                RelativeFileName: n.as_ptr(),
                FsMetadata: CF_FS_METADATA {
                    BasicInfo: FILE_BASIC_INFO {
                        CreationTime: time,
                        LastAccessTime: time,
                        LastWriteTime: time,
                        ChangeTime: time,
                        FileAttributes: if dir {
                            FILE_ATTRIBUTE_DIRECTORY
                        } else {
                            FILE_ATTRIBUTE_NORMAL
                        },
                    },
                    FileSize: if dir { 0 } else { 5000 },
                },
                FileIdentity: identity.as_ptr().cast(),
                FileIdentityLength: identity.len() as u32,
                Flags: flags,
                ..Default::default()
            };
            let b = wide(base);
            let mut done = 0u32;
            // SAFETY: every pointer outlives the call.
            let hr = unsafe {
                CfCreatePlaceholders(b.as_ptr(), &mut info, 1, CF_CREATE_FLAG_NONE, &mut done)
            };
            assert_eq!((hr, done), (0, 1), "CfCreatePlaceholders {name}");
        }

        /// Connects a provider that fails every request to fill in a folder.
        pub(super) fn connect_failing(&mut self) {
            let table = [
                CF_CALLBACK_REGISTRATION {
                    Type: CF_CALLBACK_TYPE_FETCH_PLACEHOLDERS,
                    Callback: Some(fail_fetch),
                },
                CF_CALLBACK_REGISTRATION {
                    Type: CF_CALLBACK_TYPE_NONE,
                    Callback: None,
                },
            ];
            let p = wide(&self.path);
            let mut key: CF_CONNECTION_KEY = 0;
            // SAFETY: the table is copied by the call; `key` outlives it.
            let hr = unsafe {
                CfConnectSyncRoot(
                    p.as_ptr(),
                    table.as_ptr(),
                    std::ptr::null(),
                    CF_CONNECT_FLAG_NONE,
                    &mut key,
                )
            };
            assert_eq!(hr, 0, "CfConnectSyncRoot");
            self.connection = Some(key);
        }
    }

    unsafe extern "system" fn fail_fetch(
        info: *const CF_CALLBACK_INFO,
        _params: *const CF_CALLBACK_PARAMETERS,
    ) {
        // SAFETY: the filter passes a valid info for the callback's duration.
        let info = unsafe { &*info };
        let op = CF_OPERATION_INFO {
            StructSize: size_of::<CF_OPERATION_INFO>() as u32,
            Type: CF_OPERATION_TYPE_TRANSFER_PLACEHOLDERS,
            ConnectionKey: info.ConnectionKey,
            TransferKey: info.TransferKey,
            CorrelationVector: std::ptr::null(),
            SyncStatus: std::ptr::null(),
            RequestKey: info.RequestKey,
        };
        // SAFETY: all-zero is a valid CF_OPERATION_PARAMETERS.
        let mut params: CF_OPERATION_PARAMETERS = unsafe { std::mem::zeroed() };
        params.ParamSize = size_of::<CF_OPERATION_PARAMETERS>() as u32;
        params.Anonymous.TransferPlaceholders = CF_OPERATION_PARAMETERS_0_4 {
            Flags: CF_OPERATION_TRANSFER_PLACEHOLDERS_FLAG_NONE,
            CompletionStatus: 0xC000_0001_u32 as i32, // STATUS_UNSUCCESSFUL
            PlaceholderTotalCount: 0,
            PlaceholderArray: std::ptr::null_mut(),
            PlaceholderCount: 0,
            EntriesProcessed: 0,
        };
        // SAFETY: valid operation info and parameters.
        unsafe { CfExecute(&op, &mut params) };
    }

    impl Drop for SyncRoot {
        fn drop(&mut self) {
            if let Some(key) = self.connection {
                // SAFETY: a key CfConnectSyncRoot returned.
                unsafe { CfDisconnectSyncRoot(key) };
            }
            let p = wide(&self.path);
            // SAFETY: a NUL-terminated path.
            unsafe { CfUnregisterSyncRoot(p.as_ptr()) };
        }
    }
}

/// VFS-1 AC-4, VFS-25 R1 (Windows, issue 170): below a real Cloud Files sync root, as
/// OneDrive makes one, cloud-only files and folders, populated or not, are indexed by name
/// with the cloud-only flag, none is taken for a link, and none is downloaded by the scan;
/// a folder its provider fails to fill in is still indexed as a folder. VFS-37 AC-4 (R2, R6):
/// that folder alone is marked unpopulated.
#[cfg(windows)]
#[test]
fn cloud_files_placeholders_are_indexed_by_name_and_never_downloaded() {
    use std::os::windows::fs::MetadataExt;
    let mut fx = fixture(&[]);
    let root = fx.root().join("OneDrive");
    fs::create_dir(&root).unwrap();
    let mut sync = SyncRoot::register(&root);
    sync.place(&root, "apuntes.pdf", false, false);
    sync.place(&root, "Poblada", true, true);
    sync.place(&root.join("Poblada"), "tema1.pptx", false, false);
    sync.place(&root, "SinPoblar", true, false);
    sync.place(&root.join("SinPoblar"), "examen.docx", false, false);
    sync.place(&root, "Vacía", true, false);
    sync.place(&root, "VacíaPoblada", true, true);
    sync.connect_failing();
    fx.scan();

    for (dir, name) in [
        ("OneDrive", "apuntes.pdf"),
        ("OneDrive/Poblada", "tema1.pptx"),
        ("OneDrive/SinPoblar", "examen.docx"),
    ] {
        assert!(cloud_bit(&fx.conn, dir, name).1, "{dir}/{name}");
    }
    let links: i64 = fx
        .conn
        .query_row(
            "SELECT count(*) FROM files WHERE flags & ?1 != 0",
            [ingest::FLAG_LINK],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(links, 0);
    // A folder the provider fails to fill in lists as empty, with no error from Windows: it
    // is indexed as a folder.
    let vacia: i64 = fx
        .conn
        .query_row(
            "SELECT count(*) FROM dirs WHERE rel_path = 'OneDrive/Vacía'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(vacia, 1);
    // VFS-37 AC-4: only the empty folder its provider never filled in is marked unpopulated,
    // not the populated empty one nor the unpopulated one holding a placeholder.
    let marked: Vec<String> = fx
        .conn
        .prepare("SELECT rel_path FROM dirs WHERE unpopulated IS NOT NULL")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(marked, ["OneDrive/Vacía"]);
    let r = root_row(&fx);
    assert_eq!(
        (r.unpopulated, r.cloud_only, r.links),
        (1, Some(3), Some(0))
    );
    // RECALL_ON_DATA_ACCESS stays set: the scan opened no placeholder.
    for f in [
        root.join("apuntes.pdf"),
        root.join("Poblada").join("tema1.pptx"),
        root.join("SinPoblar").join("examen.docx"),
    ] {
        let attrs = fs::symlink_metadata(&f).unwrap().file_attributes();
        assert_ne!(attrs & 0x0040_0000, 0, "{}", f.display());
    }
    drop(sync);
}

/// Adds `n` file rows to the folder `rel` of `fx`'s root, with their FTS rows, in one
/// statement each: a subtree as big as the ones a new exclusion drops, without writing `n`
/// files to disk.
fn add_rows(fx: &mut Fx, rel: &str, n: u32) {
    let tx = fx.conn.transaction().unwrap();
    let dir_id: i64 = tx
        .query_row(
            "SELECT id FROM dirs WHERE root_id = ?1 AND rel_path = ?2",
            params![fx.root_id, rel],
            |r| r.get(0),
        )
        .unwrap();
    tx.execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?2) \
         INSERT INTO files(dir_id, name, name_key, kind, size, mtime, flags) \
         SELECT ?1, 'f' || i || '.txt', 'f' || i || '.txt', 0, 1, 0, 0 FROM n",
        params![dir_id, n],
    )
    .unwrap();
    tx.execute(
        "INSERT INTO files_fts(rowid, name) SELECT id, ?2 || name_key FROM files WHERE dir_id = ?1",
        params![dir_id, crate::search::NAME_START.to_string()],
    )
    .unwrap();
    tx.execute(
        &format!(
            "INSERT INTO file_paths_fts(rowid, path) SELECT f.id, {} \
             FROM files f JOIN dirs d ON d.id = f.dir_id WHERE f.dir_id = ?1",
            ingest::FILE_PATH_SQL
        ),
        [dir_id],
    )
    .unwrap();
    tx.commit().unwrap();
}

fn files_in(conn: &Connection, rel: &str) -> i64 {
    conn.query_row(
        "SELECT COUNT(*) FROM files f JOIN dirs d ON d.id = f.dir_id WHERE d.rel_path = ?1",
        [rel],
        |r| r.get(0),
    )
    .unwrap()
}

/// VFS-39 AC-3: a stop requested while the indexer is inside one long step (a walk deleting
/// a subtree of 1,000,000 files that left the disk, as a new exclusion does) returns within
/// 2 s instead of waiting for the step, and the index stays consistent: the next scan
/// finishes the deletion and keeps the other folders.
#[test]
fn stop_does_not_wait_for_a_long_deletion() {
    let mut fx = fixture(&["keep", "big"]);
    fx.scan();
    add_rows(&mut fx, "big", 1_000_000);
    fs::remove_dir_all(fx.root().join("big")).unwrap();
    let h = IndexerHandle::spawn_with(fx.db_path.clone(), Arc::new(NullSink), Sched::inert(), None)
        .unwrap();
    h.rescan(Some(fx.root_id));
    wait_for("the re-walk", || fx.status() == RootStatus::Scanning);
    std::thread::sleep(Duration::from_millis(300));
    let asked = Instant::now();
    h.shutdown();
    let took = asked.elapsed();
    assert!(took < Duration::from_secs(2), "the stop waited {took:?}");

    fx.scan();
    assert_eq!(files_in(&fx.conn, "big"), 0);
    assert_eq!(files_in(&fx.conn, "keep"), 1);
}

/// Names of the files indexed in the folder `rel`, sorted.
fn names_in(fx: &Fx, rel: &str) -> Vec<String> {
    let (id, _) = fx.dir(rel).expect("folder indexed");
    let mut st = fx
        .conn
        .prepare("SELECT name FROM files WHERE dir_id = ?1 ORDER BY name")
        .unwrap();
    st.query_map([id], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// VFS-34 AC-2, R3, R7: with the default list, a walk indexes `nota.txt` and none of the
/// temporary or partial-download files; a re-listing after a change (what a watcher event
/// triggers) does not index a new `borrador.swp`; a folder named `fotos.part` and its files
/// are indexed, as a pattern never matches a folder.
#[test]
fn the_default_file_filter_applies_to_walks_and_relistings() {
    let mut fx = fixture(&["fotos.part"]);
    let root = fx.root();
    for name in [
        "nota.txt",
        "nota.txt.swp",
        "video.mp4.part",
        "informe.pdf.crdownload",
    ] {
        fs::write(root.join(name), b"x").unwrap();
    }
    fx.scan();
    assert_eq!(names_in(&fx, ""), vec!["nota.txt"]);
    assert_eq!(names_in(&fx, "fotos.part"), vec!["archivo.txt"]);

    fs::write(root.join("borrador.swp"), b"x").unwrap();
    fs::write(root.join("nuevo.txt"), b"x").unwrap();
    mark_dirty(&mut fx.conn, &[root.join("borrador.swp")]).unwrap();
    fx.scan();
    assert_eq!(names_in(&fx, ""), vec!["nota.txt", "nuevo.txt"]);
}

/// Inserts `n` files named by `name(i)` into the root folder's index row, as a walk would.
fn insert_files(fx: &mut Fx, n: usize, name: impl Fn(usize) -> String) {
    let (top, _) = fx.dir("").unwrap();
    let tx = fx.conn.transaction().unwrap();
    for i in 0..n {
        let name = name(i);
        let file = ingest::NewFile {
            name: &name,
            size: 1,
            mtime: 0,
            lossy: false,
        };
        ingest::insert_file(&tx, top, &file).unwrap();
    }
    tx.commit().unwrap();
}

fn count_files(conn: &Connection, like: &str) -> i64 {
    conn.query_row(
        "SELECT COUNT(*) FROM files WHERE name LIKE ?1",
        [like],
        |r| r.get(0),
    )
    .unwrap()
}

/// VFS-34 AC-3, AC-1, R4: adding `*.bak` over 25,000 indexed files of which 12,000 match
/// counts them first, then purges them in batches of 10,000 with no walk and no stale stamp.
/// Stopped after the first batch (the app killed), the purge resumes from its cursor and
/// finishes (search: `tests/file_filter.rs`).
#[test]
fn adding_a_pattern_purges_in_resumable_batches_without_a_walk() {
    let mut fx = fixture(&[]);
    fx.scan();
    insert_files(&mut fx, 25_000, |i| {
        if i % 25 < 12 {
            format!("copia {i}.bak")
        } else {
            format!("foto {i}.jpg")
        }
    });
    refresh_counts(&fx.conn, Some(fx.root_id)).unwrap();
    let last_scan = fx.last_scan();
    assert!(exclude::stale_roots(&fx.conn).unwrap().is_empty());
    assert_eq!(patterns::count_matches(&fx.conn, "*.BAK").unwrap(), 12_000);

    patterns::add(&fx.conn, " *.bak ").unwrap();
    assert!(patterns::list(&fx.conn)
        .unwrap()
        .contains(&"*.bak".to_string()));
    let batch = |fx: &Fx| {
        let tx = begin(&fx.conn).unwrap();
        let n = patterns::purge_batch(&tx).unwrap();
        tx.commit().unwrap();
        n
    };
    // The first batch, then the app is killed: the cursor is kept.
    assert!(batch(&fx).unwrap() > 0);
    assert!(patterns::purge_owed(&fx.conn).unwrap());
    let left = count_files(&fx.conn, "%.bak");
    assert!(left > 0 && left < 12_000, "{left}");

    // Restarted: it resumes and ends, removing its keys.
    let mut batches = 0;
    while batch(&fx).is_some() {
        batches += 1;
        assert!(batches < 10, "the purge never ends");
    }
    assert!(!patterns::purge_owed(&fx.conn).unwrap());
    assert_eq!(count_files(&fx.conn, "%.bak"), 0);
    assert_eq!(count_files(&fx.conn, "%.jpg"), 13_000);
    assert_eq!(root_row(&fx).files, 13_000);
    assert_eq!(fx.last_scan(), last_scan, "no walk ran");
    assert_eq!(fx.pending_dirs(), 0, "no folder was queued");
    assert!(exclude::stale_roots(&fx.conn).unwrap().is_empty());
}

/// VFS-34 AC-4, R5: removing a pattern bumps the generation, so the root owes a full walk;
/// after it, the file the pattern hid is indexed. Adding one does not.
#[test]
fn removing_a_pattern_owes_a_walk_that_brings_files_back() {
    let mut fx = fixture(&[]);
    fs::write(fx.root().join("copia.bak"), b"x").unwrap();
    patterns::add(&fx.conn, "*.bak").unwrap();
    fx.scan();
    assert!(names_in(&fx, "").is_empty());
    assert!(exclude::stale_roots(&fx.conn).unwrap().is_empty());
    assert_eq!(patterns::generation(&fx.conn).unwrap(), 0);

    assert!(patterns::remove(&fx.conn, "*.bak").unwrap());
    assert_eq!(patterns::generation(&fx.conn).unwrap(), 1);
    assert_eq!(exclude::stale_roots(&fx.conn).unwrap(), vec![fx.root_id]);
    assert!(queue_rewalk(&fx.conn, &OsHistory, fx.root_id).unwrap());
    fx.scan();
    assert_eq!(names_in(&fx, ""), vec!["copia.bak"]);
    assert!(exclude::stale_roots(&fx.conn).unwrap().is_empty());

    patterns::add(&fx.conn, "*.bak").unwrap();
    assert!(
        exclude::stale_roots(&fx.conn).unwrap().is_empty(),
        "adding owes no walk"
    );
    patterns::reset(&fx.conn).unwrap();
    assert_eq!(
        patterns::list(&fx.conn).unwrap(),
        patterns::DEFAULT_PATTERNS
    );
    assert_eq!(exclude::stale_roots(&fx.conn).unwrap(), vec![fx.root_id]);
}

/// VFS-34 R5: a stamp written before VFS-34 (`VERSION:include`) reads as generation 0, so
/// upgrading leaves the root current; once the generation moves, it is stale.
#[test]
fn a_stamp_from_before_the_file_filter_is_current() {
    let mut fx = fixture(&["A"]);
    fx.scan();
    fx.conn
        .execute(
            "UPDATE meta SET value = ?1 WHERE key = ?2",
            params![
                format!("{}:0", exclude::VERSION),
                format!("exclusions/{}", fx.root_id)
            ],
        )
        .unwrap();
    assert!(exclude::stale_roots(&fx.conn).unwrap().is_empty());
    patterns::reset(&fx.conn).unwrap();
    assert_eq!(exclude::stale_roots(&fx.conn).unwrap(), vec![fx.root_id]);
}

/// VFS-34 R4, R7: an index from before VFS-34 stores the defaults when the indexer starts
/// and owes their purge, without making any root stale.
#[test]
fn the_defaults_are_stored_and_purged_once() {
    let mut fx = fixture(&[]);
    fx.scan();
    insert_files(&mut fx, 3, |i| format!("viejo {i}.tmp"));
    assert!(!patterns::purge_owed(&fx.conn).unwrap());
    patterns::init(&fx.conn).unwrap();
    assert!(patterns::purge_owed(&fx.conn).unwrap());
    let tx = begin(&fx.conn).unwrap();
    assert_eq!(patterns::purge_batch(&tx).unwrap(), Some(3));
    tx.commit().unwrap();
    assert!(!patterns::purge_owed(&fx.conn).unwrap());
    patterns::init(&fx.conn).unwrap();
    assert!(!patterns::purge_owed(&fx.conn).unwrap(), "only once");
    assert!(exclude::stale_roots(&fx.conn).unwrap().is_empty());
}

/// VFS-34 AC-1, R2: the count before adding a pattern agrees with the exact matcher on
/// names whose folded form differs from their own: NFD accents, `ß`, a ligature that folds to
/// two letters, and literal `%` and `_`, which the SQL narrowing must not read as wildcards.
#[test]
fn the_count_before_adding_matches_the_exact_matcher() {
    let mut fx = fixture(&[]);
    fx.scan();
    let names = [
        "Informe e\u{301}xito.doc", // NFD
        "INFORME ÉXITO.doc",
        "Straße.txt",
        "\u{fb01}cha.pdf", // "ﬁ" ligature
        "ficha.pdf",
        "100%_listo.txt",
        "100ab_listo.txt",
    ];
    insert_files(&mut fx, names.len(), |i| names[i].to_string());
    for (pattern, want) in [
        ("*éxito.doc", 2),
        ("*ß*", 1),
        ("\u{fb01}*", 1),
        ("fi*", 1),
        ("100%_*", 1),
        ("100??_*", 1),
        ("100?_*", 1),
    ] {
        assert_eq!(
            patterns::count_matches(&fx.conn, pattern).unwrap(),
            want,
            "{pattern}"
        );
    }
}

/// VFS-40 AC-1, VFS-43 AC-1, VFS-5 R3: once a removal leaves enough deletions, the idle indexer
/// compacts the index and writes one `compact` record, without ever entering background mode:
/// its slices hold the write lock, and very-low I/O priority would starve them while other
/// writers wait. The only root is removed, so no listing enters it either.
#[test]
fn idle_indexer_compacts_after_a_removal() {
    let mut fx = fixture(&["A", "B/C", "D"]);
    fx.scan();
    crate::roots::remove_root(&mut fx.conn, fx.root_id).unwrap();
    let prio: Log = Arc::default();
    let (records, sink) = capture();
    let sched = Sched::new(
        SchedConfig::default(),
        Box::new(sched::tests::Recorder(Arc::clone(&prio))),
        None,
        sink,
    );
    let h = IndexerHandle::spawn_with_history(
        fx.db_path.clone(),
        Arc::new(NullSink),
        sched,
        None,
        Box::new(OsHistory),
        Timing {
            compact_floor: 1,
            ..Timing::default()
        },
    )
    .unwrap();
    wait_until("the compact record", Duration::from_secs(20), || {
        records
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.starts_with("compact deleted=3 "))
    });
    drop(h);
    let prio = prio.lock().unwrap().clone();
    assert!(!prio.iter().any(|p| p == "bg_begin"), "{prio:?}");
    let left: String = db::open_ro(&fx.db_path)
        .unwrap()
        .query_row(
            "SELECT value FROM meta WHERE key = ?1",
            [compact::DELETED_KEY],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, "0");
}

/// VFS-66 AC-2: a new tree with more folders than a group is written in far fewer commits than
/// folders, and every folder and file is indexed.
#[test]
fn a_new_tree_is_written_in_groups() {
    let mut fx = fixture(&["A"]);
    fx.scan();
    let folders = 3 * GROUP_DIRS;
    for i in 0..folders {
        let d = fx.tree.path().join("A/nuevo").join(format!("{i}"));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("f.txt"), b"x").unwrap();
    }
    let log: Log = Arc::default();
    fx.log_commits(&log);
    fx.mark(&["A"]);
    log.lock().unwrap().clear();
    let mut s = recording_sched(&log, SchedConfig::default(), None);
    let summary = fx.run_with(&mut s);
    assert_eq!(s.mode, Mode::Incremental);
    assert_eq!(summary.dirs_listed as usize, folders + 2);
    assert_eq!(summary.files_added as usize, folders);
    let commits = log
        .lock()
        .unwrap()
        .iter()
        .filter(|c| *c == "commit")
        .count();
    assert!(commits < 20, "{commits} commits");
    let pending: i64 = fx
        .conn
        .query_row("SELECT count(*) FROM dirs WHERE scan_state <> 0", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(pending, 0);
}

/// VFS-66 AC-3: a pass told to stop writes the folders it has listed, in one commit, and leaves
/// the others pending for the next one.
#[test]
fn a_stopped_pass_writes_what_it_listed() {
    let dirs = ["A", "B", "C", "D"];
    let mut fx = fixture(&dirs);
    fx.scan();
    for d in dirs {
        fs::write(fx.tree.path().join(d).join("nuevo.txt"), b"x").unwrap();
    }
    fx.mark(&dirs);
    let log: Log = Arc::default();
    fx.log_commits(&log);
    let mut s = recording_sched(&log, SchedConfig::default(), None);
    let listings = || {
        log.lock()
            .unwrap()
            .iter()
            .filter(|c| *c == "bg_end")
            .count()
    };
    let mut pass = Pass::default();
    run(
        &mut fx.conn,
        &OsHistory,
        &mut pass,
        &mut Retries::new(),
        &|| listings() >= 2,
        false,
        &mut s,
        &mut |_: &Connection, _: &Pass, _: bool| {},
    )
    .unwrap();
    assert_eq!((listings(), pass.summary.files_added), (2, 2));
    let commits = log
        .lock()
        .unwrap()
        .iter()
        .filter(|c| *c == "commit")
        .count();
    assert_eq!(commits, 1);
    let mut s = recording_sched(&Arc::default(), SchedConfig::default(), None);
    let rest = fx.run_with(&mut s);
    assert_eq!((rest.dirs_listed, rest.files_added), (2, 2));
}

/// VFS-66 AC-4: a group is written at its limit of folders, of entries or of time.
#[test]
fn a_group_closes_at_each_limit() {
    let just_under = GROUP_AGE - Duration::from_millis(1);
    assert!(!group_full(GROUP_DIRS - 1, GROUP_ENTRIES - 1, just_under));
    assert!(group_full(GROUP_DIRS, 0, Duration::ZERO));
    assert!(group_full(1, GROUP_ENTRIES, Duration::ZERO));
    assert!(group_full(1, 0, GROUP_AGE));
}

/// VFS-66 AC-4: a folder with as many entries as a group holds is written before the next one
/// is listed.
#[test]
fn a_large_folder_closes_its_group() {
    let mut fx = fixture(&["A", "B"]);
    fx.scan();
    for d in ["A", "B"] {
        for i in 0..GROUP_ENTRIES {
            fs::write(fx.tree.path().join(d).join(format!("{i}")), b"").unwrap();
        }
    }
    fx.mark(&["A", "B"]);
    let log: Log = Arc::default();
    fx.log_commits(&log);
    let mut s = recording_sched(&log, SchedConfig::default(), None);
    fx.run_with(&mut s);
    let calls = log.lock().unwrap().clone();
    let first = calls.iter().position(|c| c == "bg_end").unwrap();
    assert_eq!(calls[first + 1], "commit", "{calls:?}");
}
