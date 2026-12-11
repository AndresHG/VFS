//! Reading the index as folders (VFS-55 R17, R19): an absolute path to its indexed folder or
//! file, and a folder's direct entries. Names only, from the index, never the disk.

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::db::join_rel;
use crate::{fold_key, FileKind, Result};

/// An indexed file or folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Indexed {
    File(i64),
    Dir(i64),
}

/// One entry of a folder listing, or a file's card.
#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub is_dir: bool,
    /// `dirs.id` or `files.id`.
    pub id: i64,
    pub name: String,
    /// Absolute path, from the original names.
    pub path: String,
    pub kind: FileKind,
    /// Bytes; 0 for a folder.
    pub size: u64,
    /// Unix seconds; a folder's own modified time.
    pub modified: i64,
    /// For a folder: its direct files and subfolders.
    pub files: u64,
    pub folders: u64,
}

/// Order of a listing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ListOrder {
    /// Folders first, then files, each by name (case and accents folded).
    #[default]
    Name,
    /// Newest modified first, folders and files together; ties by name.
    Newest,
}

/// The indexed folder or file at `path`. Compared on folded keys, so case, accents, NFC/NFD
/// and `\` vs `/` do not matter, as the folder filter does; an exact name wins a folded one.
pub fn locate(conn: &Connection, path: &str) -> Result<Option<Indexed>> {
    let raw = path.trim_end_matches(['/', '\\']);
    let key = fold_key(&raw.replace('\\', "/"));
    let mut st = conn.prepare_cached("SELECT id, path, path_key FROM roots")?;
    let roots: Vec<(i64, String, String)> = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (root_id, root_path, root_key) in roots {
        let Some((rel_raw, rel_key)) = below_root(raw, &key, &root_path, &root_key) else {
            continue;
        };
        if let Some((id, _)) = find_dir(conn, root_id, rel_raw.as_deref(), rel_key)? {
            return Ok(Some(Indexed::Dir(id)));
        }
        let split = |r: &str| -> (String, String) {
            let (p, n) = r.rsplit_once('/').unwrap_or(("", r));
            (p.to_owned(), n.to_owned())
        };
        let (parent_key, name_key) = split(rel_key);
        let raw_parts = rel_raw.as_deref().map(split);
        let parent_raw = raw_parts.as_ref().map(|(p, _)| p.as_str());
        let Some((dir, _)) = find_dir(conn, root_id, parent_raw, &parent_key)? else {
            continue;
        };
        let mut id = None;
        if let Some((_, name)) = &raw_parts {
            id = conn
                .query_row(
                    "SELECT id FROM files WHERE dir_id = ?1 AND name = ?2",
                    params![dir, name],
                    |r| r.get(0),
                )
                .optional()?;
        }
        if id.is_none() {
            id = conn
                .query_row(
                    "SELECT id FROM files WHERE dir_id = ?1 AND name_key = ?2 LIMIT 1",
                    params![dir, name_key],
                    |r| r.get(0),
                )
                .optional()?;
        }
        if let Some(id) = id {
            return Ok(Some(Indexed::File(id)));
        }
    }
    Ok(None)
}

/// The part of a path below a root, when the path lies in it or is it: the original spelling
/// with `/` separators when the path spells the root exactly (else `None`), and the folded
/// key. `raw` has no trailing separator; `key` is its folded key.
pub(crate) fn below_root<'k>(
    raw: &str,
    key: &'k str,
    root_path: &str,
    root_key: &str,
) -> Option<(Option<String>, &'k str)> {
    let rest = key.strip_prefix(root_key.trim_end_matches('/'))?;
    if !(rest.is_empty() || rest.starts_with('/')) {
        return None;
    }
    let rel_raw = raw
        .strip_prefix(root_path.trim_end_matches(['/', '\\']))
        .map(|s| s.trim_start_matches(['/', '\\']).replace('\\', "/"));
    Some((rel_raw, rest.trim_start_matches('/')))
}

/// A root's folder by its original relative path when known, else by folded key: its id and
/// relative path.
pub(crate) fn find_dir(
    conn: &Connection,
    root_id: i64,
    raw: Option<&str>,
    key: &str,
) -> Result<Option<(i64, String)>> {
    if let Some(raw) = raw {
        let hit = conn
            .prepare_cached("SELECT id, rel_path FROM dirs WHERE root_id = ?1 AND rel_path = ?2")?
            .query_row(params![root_id, raw], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        if hit.is_some() {
            return Ok(hit);
        }
    }
    Ok(conn
        .prepare_cached(
            "SELECT id, rel_path FROM dirs WHERE root_id = ?1 AND path_key = ?2 LIMIT 1",
        )?
        .query_row(params![root_id, key], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?)
}

const DIR_COLUMNS: &str = "d.id, r.path, d.rel_path, d.mtime,
    (SELECT count(*) FROM files f WHERE f.dir_id = d.id),
    (SELECT count(*) FROM dirs c WHERE c.parent_id = d.id)";

fn dir_entry(r: &rusqlite::Row) -> rusqlite::Result<Entry> {
    let (root, rel): (String, String) = (r.get(1)?, r.get(2)?);
    let path = join_rel(&root, &rel);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.clone());
    Ok(Entry {
        is_dir: true,
        id: r.get(0)?,
        name,
        path: path.to_string_lossy().into_owned(),
        kind: FileKind::Folder,
        size: 0,
        modified: r.get(3)?,
        files: r.get::<_, i64>(4)? as u64,
        folders: r.get::<_, i64>(5)? as u64,
    })
}

const FILE_SQL: &str = "SELECT f.id, f.name, f.kind, f.size, f.mtime, r.path, d.rel_path
    FROM files f JOIN dirs d ON d.id = f.dir_id JOIN roots r ON r.id = d.root_id";

fn file_row(r: &rusqlite::Row) -> rusqlite::Result<Entry> {
    let name: String = r.get(1)?;
    let path = join_rel(&r.get::<_, String>(5)?, &r.get::<_, String>(6)?).join(&name);
    Ok(Entry {
        is_dir: false,
        id: r.get(0)?,
        name,
        path: path.to_string_lossy().into_owned(),
        kind: FileKind::from_code(r.get(2)?),
        size: r.get::<_, i64>(3)? as u64,
        modified: r.get(4)?,
        files: 0,
        folders: 0,
    })
}

/// The card of an indexed file.
pub fn file_entry(conn: &Connection, file_id: i64) -> Result<Option<Entry>> {
    Ok(conn
        .query_row(&format!("{FILE_SQL} WHERE f.id = ?1"), [file_id], file_row)
        .optional()?)
}

/// The indexed roots as folders, each with its counts of direct entries.
pub fn list_roots(conn: &Connection) -> Result<Vec<Entry>> {
    let mut st = conn.prepare(&format!(
        "SELECT {DIR_COLUMNS} FROM dirs d JOIN roots r ON r.id = d.root_id
         WHERE d.parent_id IS NULL ORDER BY r.path"
    ))?;
    let out = st
        .query_map([], dir_entry)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(out)
}

/// The direct subfolders of folder `dir_id` by name, or the roots for `None` (VFS-55 R7a, R9):
/// `dirs` only, by `dirs_parent`.
pub fn subfolders(conn: &Connection, dir_id: Option<i64>) -> Result<Vec<Entry>> {
    let Some(id) = dir_id else {
        return list_roots(conn);
    };
    let mut st = conn.prepare(&format!(
        "SELECT {DIR_COLUMNS} FROM dirs d JOIN roots r ON r.id = d.root_id WHERE d.parent_id = ?1"
    ))?;
    let mut out: Vec<Entry> = st
        .query_map([id], dir_entry)?
        .collect::<rusqlite::Result<_>>()?;
    out.sort_by_cached_key(|e| fold_key(&e.name));
    Ok(out)
}

/// Folder `dir_id` and the folders above it up to its root, root first (VFS-55 R7a: the
/// breadcrumb).
pub fn ancestors(conn: &Connection, dir_id: i64) -> Result<Vec<Entry>> {
    let mut out = Vec::new();
    let mut next = Some(dir_id);
    while let Some(id) = next {
        let row = conn
            .query_row(
                &format!(
                    "SELECT {DIR_COLUMNS}, d.parent_id FROM dirs d
                     JOIN roots r ON r.id = d.root_id WHERE d.id = ?1"
                ),
                [id],
                |r| Ok((dir_entry(r)?, r.get::<_, Option<i64>>(6)?)),
            )
            .optional()?;
        let Some((e, parent)) = row else { break };
        out.push(e);
        next = parent;
    }
    out.reverse();
    Ok(out)
}

/// Folders whose name holds `query` (case and accents folded), best first: the exact name,
/// then names that start with it, then the rest, each by shorter path; at most `limit`
/// (VFS-55 R7a). Reads `dirs_fts` for three characters or more, else scans `dirs`.
pub fn search_dirs(conn: &Connection, query: &str, limit: usize) -> Result<Vec<Entry>> {
    let key = fold_key(query.trim());
    if key.is_empty() {
        return Ok(Vec::new());
    }
    // Candidates beyond `limit`, so the exact and prefix names can rise.
    const CANDIDATES: usize = 500;
    let filter = if key.chars().count() >= 3 {
        "d.id IN (SELECT rowid FROM dirs_fts WHERE dirs_fts MATCH ?1)"
    } else {
        "instr(d.name_key, ?1) > 0"
    };
    let arg = if key.chars().count() >= 3 {
        format!("name_key : \"{}\"", key.replace('"', "\"\""))
    } else {
        key.clone()
    };
    let mut st = conn.prepare(&format!(
        "SELECT {DIR_COLUMNS}, d.name_key FROM dirs d JOIN roots r ON r.id = d.root_id
         WHERE {filter} LIMIT {CANDIDATES}"
    ))?;
    let mut hits: Vec<(u8, usize, Entry)> = st
        .query_map([arg], |r| {
            let e = dir_entry(r)?;
            let name_key: String = r.get(6)?;
            Ok((name_key, e))
        })?
        .filter_map(|row| row.ok())
        .filter(|(name_key, _)| name_key.contains(&key))
        .map(|(name_key, e)| {
            let tier = if name_key == key {
                0
            } else if name_key.starts_with(&key) {
                1
            } else {
                2
            };
            (tier, e.path.len(), e)
        })
        .collect();
    hits.sort_by_key(|h| (h.0, h.1));
    Ok(hits.into_iter().take(limit).map(|(_, _, e)| e).collect())
}

/// Folders named exactly `name` (folded), at most `limit`: each as its root id, relative path,
/// and folded absolute key with `/` separators (VFS-55 R1 `names`, D12).
pub fn dirs_named(
    conn: &Connection,
    name: &str,
    limit: usize,
) -> Result<Vec<(i64, String, String)>> {
    let key = fold_key(name.trim());
    if key.is_empty() {
        return Ok(Vec::new());
    }
    let (filter, arg) = if key.chars().count() >= 3 {
        (
            "d.id IN (SELECT rowid FROM dirs_fts WHERE dirs_fts MATCH ?1) AND d.name_key = ?2",
            format!("name_key : \"{}\"", key.replace('"', "\"\"")),
        )
    } else {
        ("d.name_key = ?2 AND ?1 = ?1", String::new())
    };
    let mut st = conn.prepare(&format!(
        "SELECT d.root_id, d.rel_path, r.path_key, d.path_key FROM dirs d
         JOIN roots r ON r.id = d.root_id WHERE {filter} LIMIT {limit}"
    ))?;
    let out = st
        .query_map(params![arg, key], |r| {
            let (root_key, path_key): (String, String) = (r.get(2)?, r.get(3)?);
            let root_key = root_key.trim_end_matches('/').to_owned();
            let full = if path_key.is_empty() {
                root_key
            } else {
                format!("{root_key}/{path_key}")
            };
            Ok((r.get(0)?, r.get(1)?, full))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(out)
}

/// The direct subfolders and files of folder `dir_id` in `order`, from `offset`, at most
/// `limit`, with the count of all entries.
pub fn list_dir(
    conn: &Connection,
    dir_id: i64,
    order: ListOrder,
    offset: usize,
    limit: usize,
) -> Result<(Vec<Entry>, u64)> {
    let mut st = conn.prepare(&format!(
        "SELECT {DIR_COLUMNS} FROM dirs d JOIN roots r ON r.id = d.root_id WHERE d.parent_id = ?1"
    ))?;
    let mut entries: Vec<Entry> = st
        .query_map([dir_id], dir_entry)?
        .collect::<rusqlite::Result<_>>()?;
    let mut st = conn.prepare(&format!("{FILE_SQL} WHERE f.dir_id = ?1"))?;
    for e in st.query_map([dir_id], file_row)? {
        entries.push(e?);
    }
    match order {
        ListOrder::Name => entries.sort_by_cached_key(|e| (!e.is_dir, fold_key(&e.name))),
        ListOrder::Newest => {
            entries.sort_by_cached_key(|e| (std::cmp::Reverse(e.modified), fold_key(&e.name)))
        }
    }
    let total = entries.len() as u64;
    let page = entries.into_iter().skip(offset).take(limit).collect();
    Ok((page, total))
}
