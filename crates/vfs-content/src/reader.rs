//! Read access to the stored chunks for other crates (VFS-29 R5): the embedder walks every
//! document's chunks with their text, through this reader, without opening the content store
//! itself (VFS-2 AC-16).

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension};

use crate::store::{decompress, store_path};
use crate::Result;

use vfs_core::content::ContentState;

/// What tells whether a document's text may have changed (`ChunkReader::doc_stamps`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocStamp {
    pub store: i64,
    pub dir_id: i64,
    pub name: String,
    pub size: i64,
    pub mtime: i64,
    pub attempts: i64,
}

const DOC_STAMPS_SQL: &str =
    "SELECT file_id, dir_id, name, size, mtime, attempts FROM docs WHERE state = ?1";

/// A read-only view of the documents and chunks of the content store.
pub struct ChunkReader {
    conn: Connection,
}

impl ChunkReader {
    /// `Err(Error::Off)` when content search is off for this index.
    pub fn open(index_db: &Path) -> Result<ChunkReader> {
        let path = store_path(index_db);
        if !path.exists() {
            return Err(crate::Error::Off);
        }
        let conn = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(Duration::from_secs(5))?;
        Ok(ChunkReader { conn })
    }

    /// The documents whose text is stored, ascending by id, each with what changes when
    /// its text may have: its place, size and date, the number of its extractions, and the
    /// identity of the store, another one once rebuilt (VFS-65 R1). Read from the `docs_meta`
    /// index, never from the rows that hold the text.
    pub fn doc_stamps(&self) -> Result<Vec<(i64, DocStamp)>> {
        let store: i64 = self
            .conn
            .pragma_query_value(None, "application_id", |r| r.get(0))?;
        let mut st = self.conn.prepare(DOC_STAMPS_SQL)?;
        let mut docs = st
            .query_map([ContentState::Indexed as i64], |r| {
                let stamp = DocStamp {
                    store,
                    dir_id: r.get(1)?,
                    name: r.get(2)?,
                    size: r.get(3)?,
                    mtime: r.get(4)?,
                    attempts: r.get(5)?,
                };
                Ok((r.get(0)?, stamp))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        docs.sort_unstable_by_key(|d| d.0);
        Ok(docs)
    }

    /// The chunks of one document with their text, `(ordinal, text)` in order (VFS-2 R11);
    /// empty when the document has no stored text.
    pub fn chunk_texts(&self, file_id: i64) -> Result<Vec<(u32, String)>> {
        let blob: Option<Vec<u8>> = self
            .conn
            .query_row("SELECT text FROM docs WHERE file_id = ?1", [file_id], |r| {
                r.get(0)
            })
            .optional()?
            .flatten();
        let Some(blob) = blob else {
            return Ok(Vec::new());
        };
        let text = decompress(&blob);
        let mut st = self.conn.prepare_cached(
            "SELECT ordinal, start_byte, end_byte FROM chunks WHERE file_id = ?1 ORDER BY ordinal",
        )?;
        let rows = st.query_map([file_id], |r| {
            Ok((
                r.get::<_, u32>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (ordinal, sb, eb) = row?;
            if let Some(piece) = text.get(sb.max(0) as usize..eb.max(0) as usize) {
                out.push((ordinal, piece.to_string()));
            }
        }
        Ok(out)
    }

    /// Stored chunks, for estimates (VFS-29 R1a: the time to embed this archive).
    pub fn chunk_count(&self) -> Result<u64> {
        let n: i64 = self
            .conn
            .query_row("SELECT count(*) FROM chunks", [], |r| r.get(0))?;
        Ok(n.max(0) as u64)
    }

    /// Whether no document waits in the content queue: every document the indexer found has
    /// been read, skipped or failed, so the chunks are the archive's whole text (VFS-29 R6).
    pub fn queue_empty(&self) -> Result<bool> {
        let n: i64 = self
            .conn
            .query_row("SELECT count(*) FROM queue", [], |r| r.get(0))?;
        Ok(n == 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// VFS-65 AC-4 (R1): the stamps come from the `docs_meta` index alone, never from the
    /// rows that hold the text; a store made again gives other stamps for the same files.
    #[test]
    fn stamps_are_read_without_the_text() {
        let dir = tempfile::tempdir().unwrap();
        let index = dir.path().join("index.db");
        let stamps = || {
            crate::store::open_or_create(&index)
                .unwrap()
                .execute(
                    "INSERT INTO docs(file_id, dir_id, name, size, mtime, state, bytes_read,
                         extract_ms) VALUES (5, 1, 'carta.txt', 10, 20, 2, 10, 1)",
                    [],
                )
                .unwrap();
            let r = ChunkReader::open(&index).unwrap();
            let plan: String = r
                .conn
                .query_row(&format!("EXPLAIN QUERY PLAN {DOC_STAMPS_SQL}"), [2], |r| {
                    r.get(3)
                })
                .unwrap();
            assert!(plan.contains("COVERING INDEX docs_meta"), "{plan}");
            r.doc_stamps().unwrap()
        };
        let first = stamps();
        let s = &first[0].1;
        assert_eq!(
            (&*s.name, s.size, s.mtime, s.attempts),
            ("carta.txt", 10, 20, 1)
        );
        crate::store::delete(&index).unwrap();
        assert_ne!(stamps(), first);
    }
}
