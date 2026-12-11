//! What the AI may read (VFS-55 R1, R2, R5, R6, R6a): the folders and document types whose
//! content the Chat and the MCP server return, chosen by the user; nothing until they choose.
//! Names and folders stay searchable whatever the scope (R4), and the VFS window's own search
//! by words ignores it. For the AI the scope is a filter at query time over `content.db`:
//! changing it re-reads nothing.

use std::path::Path;

use rusqlite::types::Value;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use vfs_core::fold_key;

use crate::search::{resolve_scopes, scopes_sql};
use crate::Result;

/// The scope's file in the app data folder: written by the app, read by the MCP server (R6).
pub const SCOPE_FILE: &str = "ai-scope.json";

/// Folders of one name Ajustes counts, at most (R7a); a name rule itself has no cap (D12).
pub const MAX_NAMED_FOLDERS: usize = 2_000;

/// Document types the user can pick (R1), each with the extensions it covers. Every extension
/// of [`crate::protocol::SUPPORTED`] is in exactly one group.
pub const TYPE_GROUPS: &[(&str, &[&str])] = &[
    ("pdf", &["pdf"]),
    ("word", &["doc", "docx"]),
    ("excel", &["xls", "xlsx", "csv"]),
    ("powerpoint", &["ppt", "pptx"]),
    ("text", &["txt", "md"]),
    ("opendocument", &["odt", "ods", "odp"]),
    ("rtf", &["rtf"]),
];

/// The chosen scope (R1, R2). Nothing is visible unless an entry says so: a document is visible
/// when the deepest folder of `include` or `exclude` holding it is an included one. So including
/// a folder shows it, and excluding a subfolder of an included folder hides that subfolder
/// again. Every folder named as one of `names` (folded) counts as included at its own depth
/// (D12). An empty `types` means every type.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiScope {
    #[serde(default)]
    pub include: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    /// Folder names, folded: «Todas las carpetas llamadas X».
    #[serde(default)]
    pub names: Vec<String>,
    #[serde(default)]
    pub types: Vec<String>,
}

impl AiScope {
    /// Whether the scope includes anything (R1): a folder or a folder name.
    pub fn chooses_any(&self) -> bool {
        !self.include.is_empty() || !self.names.is_empty()
    }
}

/// The scope as read from disk (R6a).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopeState {
    /// No file, or no folder included: the AI sees no content until the user chooses (R1).
    Empty,
    Chosen(AiScope),
    /// The file exists but cannot be read or parsed: the AI sees no content (fail closed, D7).
    Unreadable,
    /// Every read document, for tools that open an index of their own (the CLI, tests); never
    /// read from the file.
    All,
}

impl ScopeState {
    /// The scope in `data_dir`, read on each call so a running MCP server sees changes (R6).
    pub fn load(data_dir: &Path) -> ScopeState {
        let path = data_dir.join(SCOPE_FILE);
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return ScopeState::Empty,
            Err(_) => return ScopeState::Unreadable,
        };
        match serde_json::from_slice::<AiScope>(&bytes) {
            Ok(s) if !s.chooses_any() => ScopeState::Empty,
            Ok(s) => ScopeState::Chosen(s),
            Err(_) => ScopeState::Unreadable,
        }
    }

    /// The filter content queries apply: `None` for every document, an error when the AI may
    /// read nothing ([`Error::ScopeEmpty`](crate::Error::ScopeEmpty),
    /// [`Error::ScopeUnreadable`](crate::Error::ScopeUnreadable)).
    pub fn filter(&self) -> Result<Option<&AiScope>> {
        match self {
            ScopeState::All => Ok(None),
            ScopeState::Chosen(s) => Ok(Some(s)),
            ScopeState::Empty => Err(crate::Error::ScopeEmpty),
            ScopeState::Unreadable => Err(crate::Error::ScopeUnreadable),
        }
    }
}

/// Writes `scope` to `data_dir` atomically: a temporary file, then a rename.
pub fn save(data_dir: &Path, scope: &AiScope) -> std::io::Result<()> {
    let path = data_dir.join(SCOPE_FILE);
    let tmp = data_dir.join(format!("{SCOPE_FILE}.tmp"));
    std::fs::write(&tmp, serde_json::to_vec_pretty(scope)?)?;
    std::fs::rename(&tmp, &path)
}

/// Lower-case extensions the scope's types cover; empty when every type is visible.
fn extensions(types: &[String]) -> Vec<&'static str> {
    TYPE_GROUPS
        .iter()
        .filter(|(g, _)| types.iter().any(|t| t == g))
        .flat_map(|(_, exts)| exts.iter().copied())
        .collect()
}

/// Folded comparison key of a folder path.
fn folder_key(p: &str) -> String {
    fold_key(&p.replace('\\', "/"))
        .trim_end_matches('/')
        .to_owned()
}

/// One folder of the scope, resolved against the index.
#[derive(Clone)]
struct Entry {
    key: String,
    include: bool,
    scopes: Vec<crate::search::Scope>,
}

/// `inner` lies strictly inside `outer` (folded keys).
fn strictly_inside(inner: &str, outer: &str) -> bool {
    inner
        .strip_prefix(outer)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Drops the entries that change nothing: one whose nearest holding entry has its kind, an
/// exclude no entry holds (nothing is shown by default), and an include also listed as an
/// exclude (the exclude wins). Afterwards every entry's nearest holder has the other kind, and
/// every top entry is an include.
fn normalize(entries: Vec<Entry>) -> Vec<Entry> {
    // First the ties: an include also excluded loses, and a key listed twice counts once.
    let mut unique: Vec<Entry> = Vec::new();
    for e in entries {
        if let Some(o) = unique.iter_mut().find(|o| o.key == e.key) {
            if !e.include {
                *o = e;
            }
        } else {
            unique.push(e);
        }
    }
    // Then, with no two entries on one key, the nearest holder of each is unique.
    let keep: Vec<bool> = unique
        .iter()
        .map(|e| {
            let holder = unique
                .iter()
                .filter(|o| strictly_inside(&e.key, &o.key))
                .max_by_key(|o| o.key.len());
            match holder {
                Some(h) => h.include != e.include,
                None => e.include,
            }
        })
        .collect();
    unique
        .into_iter()
        .zip(keep)
        .filter_map(|(e, k)| k.then_some(e))
        .collect()
}

/// The entries directly inside `parent` (`None`: the top) of a [`normalize`]d list.
fn children<'a>(entries: &'a [Entry], parent: Option<&'a Entry>) -> Vec<&'a Entry> {
    let holds =
        |outer: Option<&Entry>, e: &Entry| outer.is_none_or(|o| strictly_inside(&e.key, &o.key));
    entries
        .iter()
        .filter(|e| holds(parent, e))
        .filter(|e| {
            // Directly inside: no other entry inside `parent` holds it.
            !entries
                .iter()
                .any(|o| holds(parent, o) && strictly_inside(&e.key, &o.key))
        })
        .collect()
}

/// `(in N AND NOT (child OR …))`: a document lies in `n` and no deeper entry overrides it.
fn held_sql(entries: &[Entry], n: &Entry, params: &mut Vec<Value>) -> String {
    let mut sql = scopes_sql(&n.scopes, params);
    let kids = children(entries, Some(n));
    if !kids.is_empty() {
        let parts: Vec<String> = kids.iter().map(|c| held_sql(entries, c, params)).collect();
        sql = format!("({sql} AND NOT ({}))", parts.join(" OR "));
    }
    sql
}

/// Documents a name rule shows (D12): a folder of the path, below its root, is named as a rule,
/// deeper than every folder entry holding the document; one test per entry and name, not per
/// named folder, so a name found in thousands of folders costs no more. `None` with no names.
fn names_sql(names: &[String], entries: &[Entry], params: &mut Vec<Value>) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    let probes: Vec<String> = names.iter().map(|n| format!("/{n}/")).collect();
    let named_in = |from: Option<usize>, params: &mut Vec<Value>| {
        let parts: Vec<&str> = probes
            .iter()
            .map(|p| match from {
                Some(from) => {
                    params.push(Value::Integer(from as i64));
                    params.push(Value::Text(p.clone()));
                    "instr('/' || substr(d.path_key, ?) || '/', ?) > 0"
                }
                None => {
                    params.push(Value::Text(p.clone()));
                    "instr('/' || d.path_key || '/', ?) > 0"
                }
            })
            .collect();
        format!("({})", parts.join(" OR "))
    };
    let mut sql = named_in(None, params);
    // The deepest folder entry holding the document decides when no named folder lies below it.
    let mut blocks = Vec::new();
    for s in entries.iter().flat_map(|e| &e.scopes) {
        let inside = scopes_sql(std::slice::from_ref(s), params);
        let from = s
            .rel
            .as_deref()
            .map_or(1, |rel| fold_key(rel).chars().count() + 2);
        let deeper = named_in(Some(from), params);
        blocks.push(format!("({inside} AND NOT {deeper})"));
    }
    if !blocks.is_empty() {
        sql = format!("({sql} AND NOT ({}))", blocks.join(" OR "));
    }
    Some(sql)
}

/// SQL predicate (starting with ` AND`) that keeps the documents `scope` shows, over the
/// `files f` and `dirs d` aliases content search uses; `None` when it shows none.
/// `held(top include) OR …`, where `held(N)` is «in N and not held by an entry inside N».
pub(crate) fn scope_clause(
    conn: &Connection,
    scope: &AiScope,
) -> Result<Option<(String, Vec<Value>)>> {
    let mut entries = Vec::new();
    for (list, include) in [(&scope.exclude, false), (&scope.include, true)] {
        for folder in list {
            let scopes = resolve_scopes(conn, folder)?;
            if !scopes.is_empty() {
                entries.push(Entry {
                    key: folder_key(folder),
                    include,
                    scopes,
                });
            }
        }
    }
    // A root that is, or lies inside, a folder named as a rule is an include at the top (D12),
    // as `AiScope::folder_state` sees it.
    for name in &scope.names {
        let mut st = conn.prepare_cached(
            "SELECT id, path_key FROM roots WHERE instr('/' || path_key || '/', ?1) > 0",
        )?;
        let roots: Vec<(i64, String)> = st
            .query_map([format!("/{name}/")], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (root_id, key) in roots {
            entries.push(Entry {
                key: key.trim_end_matches('/').to_owned(),
                include: true,
                scopes: vec![crate::search::Scope { root_id, rel: None }],
            });
        }
    }
    let mut params = Vec::new();
    let mut shown: Vec<String> = Vec::new();
    let tree = normalize(entries.clone());
    for e in children(&tree, None) {
        shown.push(held_sql(&tree, e, &mut params));
    }
    if let Some(named) = names_sql(&scope.names, &entries, &mut params) {
        shown.push(named);
    }
    if shown.is_empty() {
        return Ok(None);
    }
    let mut sql = format!(" AND ({})", shown.join(" OR "));
    if !scope.types.is_empty() {
        let exts = extensions(&scope.types);
        if exts.is_empty() {
            return Ok(None);
        }
        let likes = exts
            .iter()
            .map(|e| {
                params.push(Value::Text(format!("%.{e}")));
                "lower(f.name) LIKE ?"
            })
            .collect::<Vec<_>>()
            .join(" OR ");
        sql.push_str(&format!(" AND ({likes})"));
    }
    Ok(Some((sql, params)))
}

/// What the scope says of one folder, as Ajustes shows it (R7a).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FolderState {
    /// No rule shows it.
    Out,
    /// Included by its own entry.
    Included,
    /// Excluded by its own entry.
    Excluded,
    /// Shown by an included folder or a name rule above it, or by its own name.
    Inherited,
}

impl FolderState {
    pub const ALL: [FolderState; 4] = [
        FolderState::Out,
        FolderState::Included,
        FolderState::Excluded,
        FolderState::Inherited,
    ];
}

/// The last component of a folded key.
fn last_component(key: &str) -> &str {
    key.rsplit('/').next().unwrap_or(key)
}

impl AiScope {
    fn holds(list: &[String], key: &str) -> bool {
        list.iter().any(|p| folder_key(p) == key)
    }

    /// Whether a folder at folded `key` is shown: the deepest rule at or above it decides (R2).
    fn shows_key(&self, key: &str) -> bool {
        let mut k = key;
        loop {
            if Self::holds(&self.exclude, k) {
                return false;
            }
            if Self::holds(&self.include, k) || self.names.iter().any(|n| n == last_component(k)) {
                return true;
            }
            match k.rsplit_once('/') {
                Some((up, _)) if !up.is_empty() => k = up,
                _ => return false,
            }
        }
    }

    /// The state of the folder at `path` (R7a).
    pub fn folder_state(&self, path: &str) -> FolderState {
        let key = folder_key(path);
        if Self::holds(&self.include, &key) {
            FolderState::Included
        } else if Self::holds(&self.exclude, &key) {
            FolderState::Excluded
        } else if self.shows_key(&key) {
            FolderState::Inherited
        } else {
            FolderState::Out
        }
    }

    /// The scope after the one action Ajustes offers on the folder at `path` (R7a): «Añadir»
    /// an out folder (dropping the entries inside it, which it now covers), «Quitar» an
    /// included one (with the exclusions inside it), «Volver a incluir» an excluded one, or
    /// «Excluir» one an included folder or name shows.
    pub fn toggle(&self, path: &str) -> AiScope {
        let key = folder_key(path);
        let inside = |p: &String| strictly_inside(&folder_key(p), &key);
        let same = |p: &String| folder_key(p) == key;
        let mut next = self.clone();
        match self.folder_state(path) {
            FolderState::Out => {
                next.include.retain(|p| !same(p) && !inside(p));
                next.exclude.retain(|p| !same(p) && !inside(p));
                next.include.push(path.to_owned());
            }
            FolderState::Included => {
                next.include.retain(|p| !same(p));
                next.exclude.retain(|p| !inside(p));
            }
            FolderState::Excluded => next.exclude.retain(|p| !same(p)),
            FolderState::Inherited => next.exclude.push(path.to_owned()),
        }
        next
    }

    /// The scope with the name rule for `name` added, or removed when present (R7a).
    pub fn toggle_name(&self, name: &str) -> AiScope {
        let key = fold_key(name.trim());
        let mut next = self.clone();
        if next.names.contains(&key) {
            next.names.retain(|n| *n != key);
        } else if !key.is_empty() {
            next.names.push(key);
        }
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_supported_extension_is_in_one_group() {
        for ext in crate::protocol::SUPPORTED {
            let n = TYPE_GROUPS.iter().filter(|(_, e)| e.contains(ext)).count();
            assert_eq!(n, 1, "{ext}");
        }
    }

    fn entry(key: &str, include: bool) -> Entry {
        Entry {
            key: key.to_owned(),
            include,
            scopes: Vec::new(),
        }
    }

    /// Whether a document in folder `doc` is hidden: the negation of the tree walk
    /// `scope_clause` turns into SQL.
    fn hidden(entries: &[Entry], doc: &str) -> bool {
        fn held(entries: &[Entry], n: &Entry, doc: &str) -> bool {
            (doc == n.key || strictly_inside(doc, &n.key))
                && !children(entries, Some(n))
                    .iter()
                    .any(|c| held(entries, c, doc))
        }
        !children(entries, None)
            .iter()
            .any(|e| held(entries, e, doc))
    }

    /// VFS-55 AC-1: nothing is visible until included, and the deepest folder wins, whatever
    /// redundant entries the file holds.
    #[test]
    fn the_deepest_folder_wins() {
        assert!(hidden(&normalize(vec![]), "/r/x"));
        let a = normalize(vec![entry("/r", true), entry("/r/privado", false)]);
        assert!(hidden(&a, "/r/privado/x"));
        assert!(!hidden(&a, "/r/otro"));
        assert!(hidden(&a, "/s/otro"));
        let b = normalize(vec![
            entry("/a", true),
            entry("/a/b", false),
            entry("/a/b/c", true),
        ]);
        assert!(!hidden(&b, "/a/b/c/d"));
        assert!(hidden(&b, "/a/b/x"));
        assert!(!hidden(&b, "/a/y"));
        for c in [
            normalize(vec![entry("/a", false), entry("/a", true)]),
            normalize(vec![entry("/a", true), entry("/a", false)]),
            normalize(vec![
                entry("/a/b", false),
                entry("/a", true),
                entry("/a", false),
            ]),
            normalize(vec![entry("/a/b", true), entry("/a/b", false)]),
        ] {
            assert!(hidden(&c, "/a/x"));
            assert!(hidden(&c, "/a/b/x"));
        }
        let d = normalize(vec![
            entry("/a", true),
            entry("/a/b", true),
            entry("/a/b/c", false),
            entry("/z", false),
        ]);
        assert!(hidden(&d, "/a/b/c/x"));
        assert!(!hidden(&d, "/a/b/x"));
        assert!(hidden(&d, "/z/x"));
    }

    /// VFS-55 AC-5 (R7a): adding a root and excluding one subfolder saves one included and one
    /// excluded folder; each folder offers the one action that changes it.
    #[test]
    fn each_folder_offers_one_action() {
        let s = AiScope::default().toggle("/r");
        assert_eq!(s.folder_state("/r"), FolderState::Included);
        assert_eq!(s.folder_state("/r/Privado"), FolderState::Inherited);
        let s = s.toggle("/r/Privado");
        assert_eq!(
            (s.include.clone(), s.exclude.clone()),
            (vec!["/r".to_owned()], vec!["/r/Privado".to_owned()])
        );
        assert_eq!(s.folder_state("/r/privado/x"), FolderState::Out);
        assert_eq!(s.toggle("/r/Privado").exclude, Vec::<String>::new());
        // Quitar the root takes its exclusions with it.
        assert_eq!(s.toggle("/r"), AiScope::default());
        // A name rule shows its folders and what is inside them, at any depth.
        let n = AiScope::default().toggle_name("Facturas");
        assert_eq!(n.names, ["facturas"]);
        assert_eq!(n.folder_state("/r/a/facturas/2024"), FolderState::Inherited);
        assert_eq!(n.folder_state("/r/a"), FolderState::Out);
        assert_eq!(n.toggle_name("FACTURAS").names, Vec::<String>::new());
    }

    /// VFS-55 AC-9: no file, or no folder chosen, is empty; an unparseable file fails closed.
    #[test]
    fn missing_is_empty_and_corrupt_is_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(ScopeState::load(dir.path()), ScopeState::Empty);
        std::fs::write(dir.path().join(SCOPE_FILE), b"{\"include\": [").unwrap();
        assert_eq!(ScopeState::load(dir.path()), ScopeState::Unreadable);
        let only_types = AiScope {
            types: vec!["pdf".into()],
            ..AiScope::default()
        };
        save(dir.path(), &only_types).unwrap();
        assert_eq!(ScopeState::load(dir.path()), ScopeState::Empty);
        let s = AiScope {
            include: vec!["/a".into()],
            exclude: vec!["/a/b".into()],
            ..AiScope::default()
        };
        save(dir.path(), &s).unwrap();
        assert_eq!(ScopeState::load(dir.path()), ScopeState::Chosen(s));
    }
}
