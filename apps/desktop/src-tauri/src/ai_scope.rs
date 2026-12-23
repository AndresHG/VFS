//! «Qué puede leer la IA» in Ajustes (VFS-55 R7, R7a, R8, R9, variant D): the folders the AI
//! reads, a window that finds folders by name or level by level, and the counts. The window
//! edits a draft scope the UI holds; only `ai_scope_save` writes the file, and a saved scope
//! starts a meaning run (R5a). Every command reads the index only.

use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::State;
use vfs_content::ai_scope::{self, AiScope, FolderState, ScopeState, MAX_NAMED_FOLDERS};
use vfs_core::api::ApiError;
use vfs_core::browse::Entry;

use crate::ai::{storage_error, AiState};
use crate::meaning::MeaningRuns;
use crate::AppState;

/// Folders a name search shows (R7a).
const SEARCH_ROWS: usize = 6;
/// Above this many documents the screen suggests more specific folders (R8).
const MANY_DOCUMENTS: u64 = 100_000;

/// What the file holds, as the screen tells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ScopeFile {
    Empty,
    Chosen,
    Unreadable,
}

impl ScopeFile {
    pub const ALL: [ScopeFile; 3] = [ScopeFile::Empty, ScopeFile::Chosen, ScopeFile::Unreadable];
}

/// How many read documents a scope shows, and the first preparation's time (R8).
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScopeCounts {
    pub visible: u64,
    pub total: u64,
    /// Above [`MANY_DOCUMENTS`].
    pub many: bool,
    /// Preparing them for search by meaning, on a fast and a slow PC; `None` while it is off.
    pub seconds_fast: Option<u64>,
    pub seconds_slow: Option<u64>,
}

/// A folder of the list (R7): an included folder with the folders taken out of it, or a name
/// rule with the folders it covers.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopeItem {
    /// The included folder; for a name rule, `None`.
    pub path: Option<String>,
    /// The name rule's folded name.
    pub name: Option<String>,
    /// The name rule as the first folder of that name spells it.
    pub label: Option<String>,
    /// Folders a name rule covers.
    pub folders: u64,
    /// Read documents the AI reads there.
    pub docs: u64,
    /// Excluded folders inside it.
    pub exceptions: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopeView {
    pub file: ScopeFile,
    pub scope: AiScope,
    pub items: Vec<ScopeItem>,
    pub counts: ScopeCounts,
}

/// A folder in the window (R7a).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderRow {
    pub id: i64,
    pub name: String,
    pub path: String,
    pub has_children: bool,
    pub state: FolderState,
}

/// «Todas las carpetas llamadas X» (R7a).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NameRule {
    /// As the first folder spells it.
    pub label: String,
    /// Folded, as the scope stores it.
    pub name: String,
    pub folders: u64,
    pub docs: u64,
    pub on: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderSearch {
    pub rows: Vec<FolderRow>,
    pub name_rule: Option<NameRule>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderLevel {
    /// The folders from the root down to the one listed; empty at the top.
    pub crumbs: Vec<Crumb>,
    pub rows: Vec<FolderRow>,
}

#[derive(Debug, Serialize)]
pub struct Crumb {
    pub id: i64,
    pub name: String,
}

fn data_dir(ai: &AiState) -> PathBuf {
    ai.index_db()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default()
}

/// Read documents `scope` shows, and all read documents; 0 of 0 with no content store.
fn doc_counts(index_db: &Path, scope: &AiScope) -> Result<(u64, u64), ApiError> {
    match vfs_content::Searcher::open(index_db) {
        Ok(s) => s.ai_counts(scope).map_err(storage_error),
        Err(_) => Ok((0, 0)),
    }
}

/// Read documents in each folder of `paths`, whatever the scope; one store open for all.
fn folder_docs(index_db: &Path, paths: &[String]) -> Result<Vec<u64>, ApiError> {
    let Ok(s) = vfs_content::Searcher::open(index_db) else {
        return Ok(vec![0; paths.len()]);
    };
    paths
        .iter()
        .map(|p| {
            let only = AiScope {
                include: vec![p.clone()],
                ..AiScope::default()
            };
            Ok(s.ai_counts(&only).map_err(storage_error)?.0)
        })
        .collect()
}

/// Read documents `scope` shows, none when it chooses no folder, and all read documents.
pub(crate) fn shown_docs(index_db: &Path, scope: &AiScope) -> Result<(u64, u64), ApiError> {
    let (visible, total) = doc_counts(index_db, scope)?;
    Ok((if scope.chooses_any() { visible } else { 0 }, total))
}

/// The chunks of `visible` documents out of `total`, at the archive's average per document.
pub(crate) fn shown_chunks(index_db: &Path, visible: u64, total: u64) -> u64 {
    if visible == 0 {
        return 0;
    }
    let chunks = vfs_content::ChunkReader::open(index_db)
        .and_then(|r| r.chunk_count())
        .unwrap_or(0);
    (chunks * visible).checked_div(total).unwrap_or(0)
}

fn counts(index_db: &Path, scope: &AiScope, meaning_on: bool) -> Result<ScopeCounts, ApiError> {
    let (visible, total) = shown_docs(index_db, scope)?;
    let (mut fast, mut slow) = (None, None);
    if meaning_on {
        let offer = crate::meaning::offer_for(
            crate::meaning::chosen(index_db.parent().unwrap_or(Path::new(""))),
            shown_chunks(index_db, visible, total),
            0,
        );
        (fast, slow) = (Some(offer.seconds_fast), Some(offer.seconds_slow));
    }
    Ok(ScopeCounts {
        visible,
        total,
        many: visible > MANY_DOCUMENTS,
        seconds_fast: fast,
        seconds_slow: slow,
    })
}

fn view(index_db: &Path, data: &Path, meaning_on: bool) -> Result<ScopeView, ApiError> {
    let (file, scope) = match ScopeState::load(data) {
        ScopeState::Chosen(s) => (ScopeFile::Chosen, s),
        ScopeState::Unreadable => (ScopeFile::Unreadable, AiScope::default()),
        ScopeState::Empty | ScopeState::All => (ScopeFile::Empty, read_types(data)),
    };
    let mut items = Vec::new();
    for path in &scope.include {
        let exceptions: Vec<String> = scope
            .exclude
            .iter()
            .filter(|e| {
                AiScope {
                    include: vec![path.clone()],
                    ..AiScope::default()
                }
                .folder_state(e)
                    == FolderState::Inherited
            })
            .cloned()
            .collect();
        let mine = AiScope {
            include: vec![path.clone()],
            exclude: exceptions.clone(),
            types: scope.types.clone(),
            ..AiScope::default()
        };
        items.push(ScopeItem {
            path: Some(path.clone()),
            name: None,
            label: None,
            folders: 1,
            docs: doc_counts(index_db, &mine)?.0,
            exceptions,
        });
    }
    for name in &scope.names {
        let mine = AiScope {
            names: vec![name.clone()],
            types: scope.types.clone(),
            ..AiScope::default()
        };
        let (folders, label) = named_folders(index_db, name)?;
        items.push(ScopeItem {
            path: None,
            name: Some(name.clone()),
            label: Some(label),
            folders,
            docs: doc_counts(index_db, &mine)?.0,
            exceptions: Vec::new(),
        });
    }
    let counts = counts(index_db, &scope, meaning_on)?;
    Ok(ScopeView {
        file,
        scope,
        items,
        counts,
    })
}

/// The types of a scope file that chooses no folder yet, so a type choice is kept (R1).
fn read_types(data: &Path) -> AiScope {
    std::fs::read(data.join(ai_scope::SCOPE_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice::<AiScope>(&b).ok())
        .map(|s| AiScope {
            types: s.types,
            ..AiScope::default()
        })
        .unwrap_or_default()
}

/// How many folders a name rule covers, and the name as the first of them spells it.
fn named_folders(index_db: &Path, name: &str) -> Result<(u64, String), ApiError> {
    let conn = vfs_core::db::open_ro(index_db).map_err(storage_error)?;
    let found =
        vfs_core::browse::dirs_named(&conn, name, MAX_NAMED_FOLDERS).map_err(storage_error)?;
    let label = found
        .iter()
        .find_map(|(_, rel, _)| rel.rsplit('/').next().filter(|n| !n.is_empty()))
        .unwrap_or(name)
        .to_owned();
    Ok((found.len() as u64, label))
}

/// A row from `dirs` alone (R9): its documents come after, from [`ai_scope_folder_docs`].
fn row(scope: &AiScope, e: Entry) -> FolderRow {
    FolderRow {
        has_children: e.folders > 0,
        state: scope.folder_state(&e.path),
        id: e.id,
        name: e.name,
        path: e.path,
    }
}

#[tauri::command(async)]
pub fn ai_scope_get(
    ai: State<'_, AiState>,
    meaning: State<'_, MeaningRuns>,
) -> Result<ScopeView, ApiError> {
    view(ai.index_db(), &data_dir(&ai), meaning.enabled())
}

/// The counts the window shows for its draft (R7a, R8).
#[tauri::command(async)]
pub fn ai_scope_preview(
    ai: State<'_, AiState>,
    meaning: State<'_, MeaningRuns>,
    scope: AiScope,
) -> Result<ScopeCounts, ApiError> {
    counts(ai.index_db(), &scope, meaning.enabled())
}

/// Writes the scope atomically and starts a meaning run (R5a, R6).
#[tauri::command(async)]
pub fn ai_scope_save(
    ai: State<'_, AiState>,
    meaning: State<'_, MeaningRuns>,
    scope: AiScope,
) -> Result<ScopeView, ApiError> {
    let data = data_dir(&ai);
    ai_scope::save(&data, &scope).map_err(storage_error)?;
    meaning.notify_scope_changed();
    view(ai.index_db(), &data, meaning.enabled())
}

/// The draft after the one action on the folder at `path` (R7a).
#[tauri::command(async)]
pub fn ai_scope_toggle(scope: AiScope, path: String) -> AiScope {
    scope.toggle(&path)
}

/// The draft with the name rule for `name` added or removed (R7a).
#[tauri::command(async)]
pub fn ai_scope_toggle_name(scope: AiScope, name: String) -> AiScope {
    scope.toggle_name(&name)
}

/// Folders by name for the draft `scope`, and «Todas las carpetas llamadas X» when several
/// share the exact name (R7a).
#[tauri::command(async)]
pub fn ai_scope_folders(
    state: State<'_, AppState>,
    ai: State<'_, AiState>,
    query: String,
    scope: AiScope,
) -> Result<FolderSearch, ApiError> {
    folder_search(&state.vfs()?, ai.index_db(), &query, &scope)
}

fn folder_search(
    vfs: &vfs_core::Vfs,
    db: &Path,
    query: &str,
    scope: &AiScope,
) -> Result<FolderSearch, ApiError> {
    let found = vfs.search_dirs(query, SEARCH_ROWS)?;
    let named = vfs.dirs_named(query, MAX_NAMED_FOLDERS)?;
    let name_rule = if named.len() > 1 {
        let key = vfs_core::fold_key(query.trim());
        let label = found
            .iter()
            .find(|e| vfs_core::fold_key(&e.name) == key)
            .map(|e| e.name.clone())
            .unwrap_or_else(|| query.trim().to_owned());
        let docs = doc_counts(
            db,
            &AiScope {
                names: vec![key.clone()],
                ..AiScope::default()
            },
        )?
        .0;
        Some(NameRule {
            label,
            on: scope.names.contains(&key),
            name: key,
            folders: named.len() as u64,
            docs,
        })
    } else {
        None
    };
    let rows = found.into_iter().map(|e| row(scope, e)).collect();
    Ok(FolderSearch { rows, name_rule })
}

/// A folder's subfolders, or the roots for no `dir_id`, for the draft `scope` (R7a, R9).
#[tauri::command(async)]
pub fn ai_scope_children(
    state: State<'_, AppState>,
    dir_id: Option<i64>,
    scope: AiScope,
) -> Result<FolderLevel, ApiError> {
    let vfs = state.vfs()?;
    let crumbs = match dir_id {
        Some(id) => vfs
            .dir_ancestors(id)?
            .into_iter()
            .map(|e| Crumb {
                id: e.id,
                name: e.name,
            })
            .collect(),
        None => Vec::new(),
    };
    let rows = vfs
        .subfolders(dir_id)?
        .into_iter()
        .map(|e| row(&scope, e))
        .collect();
    Ok(FolderLevel { crumbs, rows })
}

/// Read documents in each folder of `paths`, whatever the scope (R7a, R9): the window asks for
/// the rows it shows once they are drawn.
#[tauri::command(async)]
pub fn ai_scope_folder_docs(
    ai: State<'_, AiState>,
    paths: Vec<String>,
) -> Result<Vec<u64>, ApiError> {
    folder_docs(ai.index_db(), &paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vfs_core::db::{self, ingest};

    /// An index with root `r` holding `Privado`, `a/Facturas` and `b/Facturas`; `(temp, index,
    /// root path)`.
    fn index() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("index.db");
        vfs_core::Vfs::open(&db_path).unwrap().shutdown();
        let mut conn = db::open_rw(&db_path).unwrap();
        let tx = conn.transaction().unwrap();
        let root = dir.path().join("r");
        let id = ingest::insert_root(&tx, "test", &root.to_string_lossy()).unwrap();
        let top: i64 = tx
            .query_row("SELECT id FROM dirs WHERE root_id = ?1", [id], |r| r.get(0))
            .unwrap();
        ingest::insert_dir(&tx, id, top, "Privado", 1).unwrap();
        for p in ["a", "b"] {
            let d = ingest::insert_dir(&tx, id, top, p, 1).unwrap();
            ingest::insert_dir(&tx, id, d, &format!("{p}/Facturas"), 1).unwrap();
        }
        tx.commit().unwrap();
        (dir, db_path, root)
    }

    /// VFS-55 AC-5 (R7): adding the root and excluding one subfolder lists the root «excepto»
    /// that subfolder.
    #[test]
    fn the_list_shows_the_root_except_its_excluded_subfolder() {
        let (dir, db_path, root) = index();
        let p = |rel: &str| root.join(rel).to_string_lossy().into_owned();
        let scope = AiScope::default()
            .toggle(&root.to_string_lossy())
            .toggle(&p("Privado"));
        ai_scope::save(dir.path(), &scope).unwrap();
        let v = view(&db_path, dir.path(), false).unwrap();
        assert_eq!(v.file, ScopeFile::Chosen);
        assert_eq!(v.items.len(), 1);
        assert_eq!(v.items[0].path.as_deref(), Some(&*root.to_string_lossy()));
        assert_eq!(v.items[0].exceptions, [p("Privado")]);
    }

    /// VFS-55 AC-16 (R7a): «Todas las carpetas llamadas X» is offered when several folders share
    /// the exact name searched, and not for one.
    #[test]
    fn a_name_rule_is_offered_for_several_folders_of_that_name() {
        let (_dir, db_path, _root) = index();
        let vfs = vfs_core::Vfs::open(&db_path).unwrap();
        let s = folder_search(&vfs, &db_path, "facturas", &AiScope::default()).unwrap();
        let rule = s.name_rule.expect("two folders named Facturas");
        assert_eq!(
            (
                rule.label.as_str(),
                rule.name.as_str(),
                rule.folders,
                rule.on
            ),
            ("Facturas", "facturas", 2, false)
        );
        assert_eq!(s.rows.len(), 2);
        let one = folder_search(&vfs, &db_path, "privado", &AiScope::default()).unwrap();
        assert!(one.name_rule.is_none());
        assert_eq!(one.rows.len(), 1);
        vfs.shutdown();
    }

    /// VFS-55 AC-10 (R8): with nothing chosen the screen shows 0 of the read documents; the
    /// estimate appears only while search by meaning is on.
    #[test]
    fn nothing_chosen_counts_none() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("index.db");
        for i in 1..=3 {
            vfs_content::testing::write_doc(&db, i, "Texto.").unwrap();
        }
        let c = counts(&db, &AiScope::default(), false).unwrap();
        assert_eq!((c.visible, c.many, c.seconds_fast), (0, false, None));
        let v = view(&db, dir.path(), true).unwrap();
        assert_eq!(v.file, ScopeFile::Empty);
        assert_eq!(v.counts.seconds_fast, Some(0));
    }

    /// VFS-63 AC-1 (R1): the confirmation counts and times the documents of the chosen folders
    /// only, the same figures as «Qué puede leer la IA», and says when none is chosen.
    #[test]
    fn the_meaning_offer_follows_the_chosen_folders() {
        let (dir, db_path, root) = index();
        let mut conn = db::open_rw(&db_path).unwrap();
        let tx = conn.transaction().unwrap();
        let mut docs = Vec::new();
        for (folder, name) in [
            ("Privado", "1"),
            ("Privado", "2"),
            ("Privado", "3"),
            ("a", "4"),
        ] {
            let sql = "SELECT id FROM dirs WHERE rel_path = ?1";
            let dir_id: i64 = tx.query_row(sql, [folder], |r| r.get(0)).unwrap();
            let name = format!("{name}.txt");
            let f = ingest::NewFile {
                name: &name,
                size: 1,
                mtime: 1,
                lossy: false,
            };
            ingest::insert_file(&tx, dir_id, &f).unwrap();
            docs.push((tx.last_insert_rowid(), dir_id, name));
        }
        tx.commit().unwrap();
        for (id, dir_id, name) in docs {
            let text = "Un texto del documento. ".repeat(200);
            vfs_content::testing::write_doc_at(&db_path, id, dir_id, &name, &text).unwrap();
        }
        let none = crate::meaning::offer(&db_path, &vfs_semantic::LOCAL_MODEL, 9).unwrap();
        assert!(!none.folders_chosen);
        assert_eq!(
            (none.documents, none.total_documents, none.chunks),
            (0, 4, 0)
        );
        let only_a = AiScope::default().toggle(&root.join("a").to_string_lossy());
        ai_scope::save(dir.path(), &only_a).unwrap();
        let o = crate::meaning::offer(&db_path, &vfs_semantic::LOCAL_MODEL, 9).unwrap();
        assert!(o.folders_chosen && o.chunks > 0);
        assert_eq!((o.documents, o.total_documents), (1, 4));
        let shown = counts(&db_path, &only_a, true).unwrap();
        assert_eq!(shown.seconds_slow, Some(o.seconds_slow));
        ai_scope::save(
            dir.path(),
            &AiScope::default().toggle(&root.to_string_lossy()),
        )
        .unwrap();
        let all = crate::meaning::offer(&db_path, &vfs_semantic::LOCAL_MODEL, 9).unwrap();
        assert_eq!((all.documents, all.chunks), (4, 4 * o.chunks));
    }
}
