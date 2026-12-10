//! What the AI may read (VFS-55 R1, R2, R5, R6, R6a): folders and document types whose content
//! the Chat and the MCP server return. Names and folders stay searchable whatever the scope
//! (R4), and the VFS window's own content search ignores it. The scope is a filter at query
//! time over `content.db`: changing it re-reads nothing.

use std::path::Path;

use rusqlite::types::Value;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use vfs_core::fold_key;

use crate::search::{resolve_scopes, scopes_sql};
use crate::Result;

/// The scope's file in the app data folder: written by the app, read by the MCP server (R6).
pub const SCOPE_FILE: &str = "ai-scope.json";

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

/// A narrowed scope (R1, R2). Every indexed folder is included unless an entry says otherwise:
/// a document is visible when the deepest folder of `include` or `exclude` holding it is an
/// included one, or when none holds it. So excluding a folder hides it, and including a
/// subfolder of an excluded folder shows that subfolder again. An empty `types` means every type.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiScope {
    #[serde(default)]
    pub include: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub types: Vec<String>,
}

impl AiScope {
    /// Whether this scope hides nothing (the default, R1).
    pub fn is_default(&self) -> bool {
        self.include.is_empty() && self.exclude.is_empty() && self.types.is_empty()
    }
}

/// The scope as read from disk (R6a).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopeState {
    /// No file, or a file that hides nothing: the AI sees every read document.
    Default,
    Narrowed(AiScope),
    /// The file exists but cannot be read or parsed: the AI sees no content (fail closed, D7).
    Unreadable,
}

impl ScopeState {
    /// The scope in `data_dir`, read on each call so a running MCP server sees changes (R6).
    pub fn load(data_dir: &Path) -> ScopeState {
        let path = data_dir.join(SCOPE_FILE);
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return ScopeState::Default,
            Err(_) => return ScopeState::Unreadable,
        };
        match serde_json::from_slice::<AiScope>(&bytes) {
            Ok(s) if s.is_default() => ScopeState::Default,
            Ok(s) => ScopeState::Narrowed(s),
            Err(_) => ScopeState::Unreadable,
        }
    }
}

/// Writes `scope` to `data_dir` atomically (a temporary file, then a rename), or removes the
/// file when the scope hides nothing.
pub fn save(data_dir: &Path, scope: &AiScope) -> std::io::Result<()> {
    let path = data_dir.join(SCOPE_FILE);
    if scope.is_default() {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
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
/// include no entry holds (everything is shown by default), and an include also listed as an
/// exclude (the exclude wins). Afterwards every entry's nearest holder has the other kind.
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
                None => !e.include,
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

/// SQL predicate (starting with ` AND`) that keeps the documents `scope` shows, over the
/// `files f` and `dirs d` aliases content search uses; `None` when it shows none.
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
    let entries = normalize(entries);
    let mut params = Vec::new();
    let mut sql = String::new();
    let hidden: Vec<String> = children(&entries, None)
        .into_iter()
        .map(|e| held_sql(&entries, e, &mut params))
        .collect();
    if !hidden.is_empty() {
        sql.push_str(&format!(" AND NOT ({})", hidden.join(" OR ")));
    }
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

    /// Whether a document in folder `doc` is hidden: the same tree walk `scope_clause` turns
    /// into SQL.
    fn hidden(entries: &[Entry], doc: &str) -> bool {
        fn held(entries: &[Entry], n: &Entry, doc: &str) -> bool {
            (doc == n.key || strictly_inside(doc, &n.key))
                && !children(entries, Some(n))
                    .iter()
                    .any(|c| held(entries, c, doc))
        }
        children(entries, None)
            .iter()
            .any(|e| held(entries, e, doc))
    }

    /// VFS-55 AC-1: the deepest folder wins, whatever redundant entries the file holds.
    #[test]
    fn the_deepest_folder_wins() {
        let a = normalize(vec![entry("/r", true), entry("/r/privado", false)]);
        assert!(hidden(&a, "/r/privado/x"));
        assert!(!hidden(&a, "/r/otro"));
        let b = normalize(vec![
            entry("/a", false),
            entry("/a/b", false),
            entry("/a/b/c", true),
        ]);
        assert!(!hidden(&b, "/a/b/c/d"));
        assert!(hidden(&b, "/a/b/x"));
        assert!(hidden(&b, "/a/y"));
        for c in [
            normalize(vec![entry("/a", false), entry("/a", true)]),
            normalize(vec![entry("/a", true), entry("/a", false)]),
            normalize(vec![
                entry("/a", false),
                entry("/a/b", false),
                entry("/a", true),
            ]),
            normalize(vec![
                entry("/a", true),
                entry("/a/b", false),
                entry("/a", false),
            ]),
        ] {
            assert!(hidden(&c, "/a/x"));
            assert!(hidden(&c, "/a/b/x"));
        }
        let d = normalize(vec![
            entry("/a", false),
            entry("/a/b", true),
            entry("/a/b/c", false),
        ]);
        assert!(hidden(&d, "/a/b/c/x"));
        assert!(!hidden(&d, "/a/b/x"));
    }

    /// VFS-55 AC-9: no file is the default; an unparseable file fails closed.
    #[test]
    fn missing_is_default_and_corrupt_is_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(ScopeState::load(dir.path()), ScopeState::Default);
        std::fs::write(dir.path().join(SCOPE_FILE), b"{\"include\": [").unwrap();
        assert_eq!(ScopeState::load(dir.path()), ScopeState::Unreadable);
        let s = AiScope {
            exclude: vec!["/a/b".into()],
            ..AiScope::default()
        };
        save(dir.path(), &s).unwrap();
        assert_eq!(ScopeState::load(dir.path()), ScopeState::Narrowed(s));
        save(dir.path(), &AiScope::default()).unwrap();
        assert!(!dir.path().join(SCOPE_FILE).exists());
    }
}
