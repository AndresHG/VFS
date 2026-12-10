//! Reading the index as folders (VFS-55 R17, R19): an absolute path to its indexed folder or
//! file, and a folder's direct entries. Names only, from the index, never the disk.

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::db::join_rel;
use crate::{fold_key, FileKind, Result};

/// What an absolute path names in the index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Located {
    Dir(i64),
    File(i64),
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
pub fn locate(conn: &Connection, path: &str) -> Result<Option<Located>> {
    let raw = path.trim_end_matches(['/', '\\']).replace('\\', "/");
    let key = fold_key(&raw);
    let mut st = conn.prepare_cached("SELECT id, path, path_key FROM roots")?;
    let roots: Vec<(i64, String, String)> = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (root_id, root_path, root_key) in roots {
        let root_key = root_key.trim_end_matches('/');
        let Some(rest) = key.strip_prefix(root_key) else {
            continue;
        };
        if !(rest.is_empty() || rest.starts_with('/')) {
            continue;
        }
        let root_raw = root_path.trim_end_matches(['/', '\\']).replace('\\', "/");
        // The original spelling of the part below the root when the path spells the root
        // exactly; else only the folded key is known.
        let rel_raw = raw
            .strip_prefix(&root_raw)
            .map(|s| s.trim_start_matches('/').to_owned());
        let rel_key = rest.trim_start_matches('/');
        if let Some(id) = dir_id(conn, root_id, rel_raw.as_deref(), rel_key)? {
            return Ok(Some(Located::Dir(id)));
        }
        let (parent_key, name_key) = rel_key.rsplit_once('/').unwrap_or(("", rel_key));
        let (parent_raw, name_raw) = match rel_raw.as_deref() {
            Some(r) => {
                let (p, n) = r.rsplit_once('/').unwrap_or(("", r));
                (Some(p), Some(n))
            }
            None => (None, None),
        };
        let Some(dir) = dir_id(conn, root_id, parent_raw, parent_key)? else {
            continue;
        };
        let mut exact = None;
        if let Some(n) = name_raw {
            exact = conn
                .query_row(
                    "SELECT id FROM files WHERE dir_id = ?1 AND name = ?2",
                    params![dir, n],
                    |r| r.get(0),
                )
                .optional()?;
        }
        let id = match exact {
            Some(id) => Some(id),
            None => conn
                .query_row(
                    "SELECT id FROM files WHERE dir_id = ?1 AND name_key = ?2 LIMIT 1",
                    params![dir, name_key],
                    |r| r.get(0),
                )
                .optional()?,
        };
        if let Some(id) = id {
            return Ok(Some(Located::File(id)));
        }
    }
    Ok(None)
}

fn dir_id(conn: &Connection, root_id: i64, raw: Option<&str>, key: &str) -> Result<Option<i64>> {
    if let Some(raw) = raw {
        let id = conn
            .query_row(
                "SELECT id FROM dirs WHERE root_id = ?1 AND rel_path = ?2",
                params![root_id, raw],
                |r| r.get(0),
            )
            .optional()?;
        if id.is_some() {
            return Ok(id);
        }
    }
    Ok(conn
        .query_row(
            "SELECT id FROM dirs WHERE root_id = ?1 AND path_key = ?2 LIMIT 1",
            params![root_id, key],
            |r| r.get(0),
        )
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
