//! Writing the content store by hand, for other crates' tests (feature `test-support`): a
//! document with its chunks as the indexer stores them, the queue, and deleting the store.

use std::path::Path;

use crate::{chunk, store, Result};

/// Stores `text` as document `file_id` (named `doc<id>.txt`), with its chunks, replacing any
/// earlier version.
pub fn write_doc(index_db: &Path, file_id: i64, text: &str) -> Result<()> {
    write_doc_at(index_db, file_id, 1, &format!("doc{file_id}.txt"), text)
}

/// [`write_doc`] for file `name` in folder `dir_id`.
pub fn write_doc_at(
    index_db: &Path,
    file_id: i64,
    dir_id: i64,
    name: &str,
    text: &str,
) -> Result<()> {
    let conn = store::open_or_create(index_db)?;
    conn.execute(
        "INSERT OR REPLACE INTO docs(file_id, dir_id, name, size, mtime, state, bytes_read,
            extract_ms, text, attempts) VALUES (?1, ?2, ?3, 1, 1, 2, 1, 1, ?4,
            COALESCE((SELECT attempts FROM docs WHERE file_id = ?1), 0) + 1)",
        rusqlite::params![file_id, dir_id, name, store::compress(text)],
    )?;
    conn.execute("DELETE FROM chunks WHERE file_id = ?1", [file_id])?;
    for c in chunk::chunks(text, &[]) {
        conn.execute(
            "INSERT INTO chunks VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL)",
            rusqlite::params![
                file_id,
                c.ordinal,
                c.start_byte as i64,
                c.end_byte as i64,
                c.start_char as i64,
                c.end_char as i64
            ],
        )?;
    }
    Ok(())
}

/// [`write_doc`], and the document's words in the full-text index as the indexer stores
/// them, so `retrieve` finds it by its words too.
pub fn write_searchable_doc(index_db: &Path, file_id: i64, text: &str) -> Result<()> {
    write_searchable_doc_at(index_db, file_id, 1, &format!("doc{file_id}.txt"), text)
}

/// [`write_searchable_doc`] for file `name` in folder `dir_id`.
pub fn write_searchable_doc_at(
    index_db: &Path,
    file_id: i64,
    dir_id: i64,
    name: &str,
    text: &str,
) -> Result<()> {
    write_doc_at(index_db, file_id, dir_id, name, text)?;
    let conn = store::open_or_create(index_db)?;
    let keys = crate::analyze::Analyzer::default().index_text(text);
    conn.execute("DELETE FROM content_fts WHERE rowid = ?1", [file_id])?;
    conn.execute(
        "INSERT INTO content_fts(rowid, title, body) VALUES (?1, '', ?2)",
        rusqlite::params![file_id, keys],
    )?;
    Ok(())
}

/// Removes document `file_id` and its chunks.
pub fn remove_doc(index_db: &Path, file_id: i64) -> Result<()> {
    let conn = store::open_or_create(index_db)?;
    conn.execute("DELETE FROM docs WHERE file_id = ?1", [file_id])?;
    conn.execute("DELETE FROM chunks WHERE file_id = ?1", [file_id])?;
    Ok(())
}

/// Puts document `file_id` in the queue (`queued`) or empties the queue.
pub fn set_queued(index_db: &Path, file_id: i64, queued: bool) -> Result<()> {
    if queued {
        return set_queued_at(index_db, file_id, 1, &format!("doc{file_id}.txt"));
    }
    store::open_or_create(index_db)?.execute("DELETE FROM queue", [])?;
    Ok(())
}

/// Puts file `name` of folder `dir_id` in the queue.
pub fn set_queued_at(index_db: &Path, file_id: i64, dir_id: i64, name: &str) -> Result<()> {
    store::open_or_create(index_db)?.execute(
        "INSERT OR REPLACE INTO queue VALUES (?1, ?2, ?3, 1, 1)",
        rusqlite::params![file_id, dir_id, name],
    )?;
    Ok(())
}

/// Deletes the content store, as switching content search off or a rebuild does.
pub fn delete_store(index_db: &Path) -> std::io::Result<()> {
    store::delete(index_db)
}
