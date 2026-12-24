//! `vectors.db` (VFS-29 R6, D8, D10): the vectors of the content chunks, beside `content.db`
//! and never deleted with it. One vector set per (provider, model, dimension); in each, per
//! distinct chunk text, keyed by the hash of that text, a 1-bit row for the scan (`bits`) and
//! an int8 row with its scale for the rescore (`vectors`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

use crate::{quant, ModelId, Result};

/// Version of the schema (`PRAGMA user_version`).
pub const VECTORS_VERSION: i64 = 4;

/// Vectors of a new set from which its mean is taken (the first batch is at least this big).
pub const MEAN_SAMPLE: usize = 64;

/// Hash of a chunk's text: the first 16 bytes of its BLAKE3 digest.
pub type TextHash = [u8; 16];

const SCHEMA: &str = r#"
CREATE TABLE sets(
  id        INTEGER PRIMARY KEY,
  provider  TEXT NOT NULL,
  model     TEXT NOT NULL,
  dim       INTEGER NOT NULL,
  complete  INTEGER NOT NULL DEFAULT 0,   -- has covered every chunk text of the archive once (D20)
  mean      BLOB,                         -- f32 × dim, from the set's first batch; bits are taken from v - mean
  current   INTEGER NOT NULL DEFAULT 0,   -- nothing left to do for `locations` as they are (VFS-65 R2)
  UNIQUE(provider, model, dim)
);
CREATE TABLE vectors(
  set_id  INTEGER NOT NULL,
  hash    BLOB NOT NULL,     -- TextHash of the chunk text
  q8      BLOB NOT NULL,     -- int8 values, dim bytes
  scale   REAL NOT NULL,     -- value ≈ q8 × scale
  PRIMARY KEY(set_id, hash)
) WITHOUT ROWID;
-- Where each chunk text occurs (copies share a hash), so a search maps a vector to its chunks
-- without reading the content store's text.
CREATE TABLE locations(
  file_id  INTEGER NOT NULL,
  ordinal  INTEGER NOT NULL,
  hash     BLOB NOT NULL,
  PRIMARY KEY(file_id, ordinal)
) WITHOUT ROWID;
"#;

/// Document vectors (VFS-53 R1–R3, added in version 3): per set and document, the mean of its
/// chunk vectors minus the set's mean, scaled to unit length, as 1-bit and int8 rows; `sig`
/// identifies the list of chunk texts it was computed from, so only changed documents are
/// computed again.
const DOCS_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS docs(
  set_id   INTEGER NOT NULL,
  file_id  INTEGER NOT NULL,
  sig      BLOB NOT NULL,
  bits     BLOB NOT NULL,
  q8       BLOB NOT NULL,
  scale    REAL NOT NULL,
  PRIMARY KEY(set_id, file_id)
) WITHOUT ROWID;
"#;

/// Added in version 4 (VFS-65): the 1-bit rows apart from the int8 ones, so loading them for a
/// search reads 64 bytes per text and not 450; and the stamp each document had when its chunk
/// texts were last read (`ChunkReader::doc_stamps`), so a run reads changed documents only.
const V4_SCHEMA: &str = r#"
CREATE TABLE bits(
  set_id  INTEGER NOT NULL,
  hash    BLOB NOT NULL,     -- TextHash of the chunk text
  bits    BLOB NOT NULL,     -- sign bits of (v - set mean), dim / 8 bytes
  PRIMARY KEY(set_id, hash)
) WITHOUT ROWID;
CREATE TABLE read_docs(
  file_id  INTEGER PRIMARY KEY,
  stamp    INTEGER           -- NULL: read before stamps were kept
);
"#;

/// Versions 2 and 3 to 4: vectors and locations are kept, nothing is embedded again.
const TO_V4: &str = r#"
INSERT INTO bits SELECT set_id, hash, bits FROM vectors;
ALTER TABLE vectors DROP COLUMN bits;
ALTER TABLE sets ADD COLUMN current INTEGER NOT NULL DEFAULT 0;
INSERT INTO read_docs SELECT DISTINCT file_id, NULL FROM locations;
"#;

/// Tables of earlier schema versions, dropped before the current schema is created: vectors
/// can always be embedded again.
const DROP_ALL: &str = "DROP TABLE IF EXISTS sets; DROP TABLE IF EXISTS vectors;
                        DROP TABLE IF EXISTS locations; DROP TABLE IF EXISTS docs;
                        DROP TABLE IF EXISTS bits; DROP TABLE IF EXISTS read_docs;";

/// Hash of one chunk text (D10).
pub fn text_hash(text: &str) -> TextHash {
    let d = blake3::hash(text.as_bytes());
    d.as_bytes()[..16].try_into().expect("16 bytes")
}

/// Path of the vector store for an index: `vectors.db` next to `index.db`.
pub fn store_path(index_db: &Path) -> PathBuf {
    index_db.with_file_name("vectors.db")
}

/// Whether the vector store exists (it is created only when meaning search is turned on).
pub fn exists(index_db: &Path) -> bool {
    store_path(index_db).exists()
}

/// One stored vector, as the search loads it.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub hash: TextHash,
    pub bits: Vec<u8>,
    pub q8: Vec<i8>,
    pub scale: f32,
}

/// The chunk texts of one document as just read, for [`Store::put_reads`].
pub struct DocRead {
    pub file_id: i64,
    /// Its stamp when it was read; `None` when the document is gone.
    pub stamp: Option<i64>,
    pub chunks: Vec<(u32, TextHash)>,
}

/// What [`Store::put_reads`] changed.
#[derive(Default)]
pub struct Changes {
    /// Documents whose chunk texts are others than before, gone ones too.
    pub docs: Vec<i64>,
    /// Texts those documents had and have no longer; another document may still have them.
    pub dropped: Vec<TextHash>,
}

/// How a set stands against the stored locations.
#[derive(Default)]
pub struct Gaps {
    /// The first chunk of each text without a vector.
    pub missing: Vec<(i64, u32, TextHash)>,
    /// Vectors of texts no chunk has.
    pub unused: Vec<TextHash>,
}

pub struct Store {
    conn: Connection,
}

const CHUNK_HASHES: &str =
    "SELECT ordinal, hash FROM locations WHERE file_id = ?1 ORDER BY ordinal";

fn chunk_rows(st: &mut rusqlite::Statement, file_id: i64) -> Result<Vec<(u32, TextHash)>> {
    let rows = st.query_map([file_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

impl Store {
    /// Opens the store, creating it when missing.
    pub fn open(index_db: &Path) -> Result<Store> {
        let mut conn = Connection::open(store_path(index_db))?;
        conn.busy_timeout(Duration::from_secs(10))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        let v: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if v < 2 {
            // Version 1 (29c part 1, never released) kept uncentred bits.
            conn.execute_batch(DROP_ALL)?;
            conn.execute_batch(SCHEMA)?;
            conn.execute_batch(DOCS_SCHEMA)?;
            conn.execute_batch(V4_SCHEMA)?;
            conn.pragma_update(None, "user_version", VECTORS_VERSION)?;
        } else if v < VECTORS_VERSION {
            // Version 2 gains the document vectors (VFS-53 R3), 3 the tables of VFS-65.
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            // Another process may have brought it up to date while this one waited.
            if tx.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? == v {
                tx.execute_batch(DOCS_SCHEMA)?;
                tx.execute_batch(V4_SCHEMA)?;
                tx.execute_batch(TO_V4)?;
                tx.pragma_update(None, "user_version", VECTORS_VERSION)?;
            }
            tx.commit()?;
        } else if v != VECTORS_VERSION {
            return Err(crate::Error::StoreVersion(v));
        }
        Ok(Store { conn })
    }

    /// Opens an existing store read-only (for searching); `None` when there is none.
    pub fn open_ro(index_db: &Path) -> Result<Option<Store>> {
        let path = store_path(index_db);
        if !path.exists() {
            return Ok(None);
        }
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(Duration::from_secs(5))?;
        Ok(Some(Store { conn }))
    }

    /// The id of `model`'s vector set, created empty when missing.
    pub fn set_id(&self, model: &ModelId) -> Result<i64> {
        self.conn.execute(
            "INSERT OR IGNORE INTO sets(provider, model, dim) VALUES (?1, ?2, ?3)",
            params![model.provider, model.name, model.dim as i64],
        )?;
        Ok(self.conn.query_row(
            "SELECT id FROM sets WHERE provider = ?1 AND model = ?2 AND dim = ?3",
            params![model.provider, model.name, model.dim as i64],
            |r| r.get(0),
        )?)
    }

    /// The set searches use (R10): the newest complete one, with its model's dimension.
    pub fn search_set(&self) -> Result<Option<(i64, usize)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, dim FROM sets WHERE complete = 1 ORDER BY id DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as usize)),
            )
            .optional()?)
    }

    /// Whether the set was made by `model`.
    pub fn is_of(&self, set: i64, model: &ModelId) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sets
                 WHERE id = ?1 AND provider = ?2 AND model = ?3 AND dim = ?4)",
            params![set, model.provider, model.name, model.dim as i64],
            |r| r.get(0),
        )?)
    }

    /// Whether a set holds any vector.
    pub fn has_vectors(&self, set: i64) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM vectors WHERE set_id = ?1)",
            [set],
            |r| r.get(0),
        )?)
    }

    /// Whether `model` has a set that holds any vector.
    pub fn has_vectors_of(&self, model: &ModelId) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM vectors JOIN sets ON sets.id = set_id
                 WHERE provider = ?1 AND model = ?2 AND dim = ?3)",
            params![model.provider, model.name, model.dim as i64],
            |r| r.get(0),
        )?)
    }

    /// Hashes stored in a set.
    pub fn hashes(&self, set: i64) -> Result<HashSet<TextHash>> {
        let mut st = self
            .conn
            .prepare("SELECT hash FROM bits WHERE set_id = ?1")?;
        let rows = st.query_map([set], |r| r.get::<_, Vec<u8>>(0))?;
        let mut out = HashSet::new();
        for h in rows {
            if let Ok(h) = TextHash::try_from(h?.as_slice()) {
                out.insert(h);
            }
        }
        Ok(out)
    }

    /// The mean the set's sign bits are taken against; `None` before its first batch.
    pub fn mean(&self, set: i64) -> Result<Option<Vec<f32>>> {
        let blob: Option<Vec<u8>> = self
            .conn
            .query_row("SELECT mean FROM sets WHERE id = ?1", [set], |r| r.get(0))
            .optional()?
            .flatten();
        Ok(blob.map(|b| {
            b.as_chunks::<4>()
                .0
                .iter()
                .map(|c| f32::from_le_bytes(*c))
                .collect()
        }))
    }

    /// Stores one batch of vectors in one transaction (R7: a batch is stored whole or not at
    /// all, so a resumed run sends nothing twice). A set's first batch also fixes its mean:
    /// these models' vectors share a large common component, and sign bits taken around the
    /// mean keep the 1-bit scan as good as a float search (measured in 29c on the 29b corpus).
    pub fn insert(&mut self, set: i64, batch: &[(TextHash, Vec<f32>)]) -> Result<()> {
        if batch.is_empty() {
            return Ok(());
        }
        let mean = match self.mean(set)? {
            Some(m) => m,
            None => {
                let dim = batch[0].1.len();
                let mut m = vec![0f32; dim];
                for (_, v) in batch {
                    m.iter_mut()
                        .zip(v)
                        .for_each(|(a, x)| *a += x / batch.len() as f32);
                }
                let blob: Vec<u8> = m.iter().flat_map(|x| x.to_le_bytes()).collect();
                self.conn.execute(
                    "UPDATE sets SET mean = ?2 WHERE id = ?1",
                    params![set, blob],
                )?;
                m
            }
        };
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut st = tx.prepare_cached(
                "INSERT OR REPLACE INTO vectors(set_id, hash, q8, scale) VALUES (?1, ?2, ?3, ?4)",
            )?;
            let mut st_bits = tx.prepare_cached(
                "INSERT OR REPLACE INTO bits(set_id, hash, bits) VALUES (?1, ?2, ?3)",
            )?;
            for (hash, v) in batch {
                let (q, scale) = quant::int8(v);
                let q: Vec<u8> = q.into_iter().map(|x| x as u8).collect();
                st.execute(params![set, &hash[..], q, scale as f64])?;
                st_bits.execute(params![set, &hash[..], quant::centred_bits(v, &mean)])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The stamp of every document whose chunk texts are recorded; `None` when it was read
    /// before stamps were kept.
    pub fn read_stamps(&self) -> Result<HashMap<i64, Option<i64>>> {
        let mut st = self.conn.prepare("SELECT file_id, stamp FROM read_docs")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Records the chunk texts of documents just read, in one transaction, and adds to
    /// `changes` the documents whose texts are others than before. No set is current until
    /// its next run ends, so a run cut short is taken up whole. A document read again with the
    /// same texts only gets its new stamp.
    pub fn put_reads(&mut self, reads: &[DocRead], changes: &mut Changes) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut old = tx.prepare_cached(CHUNK_HASHES)?;
            let mut del = tx.prepare_cached("DELETE FROM locations WHERE file_id = ?1")?;
            let mut ins = tx.prepare_cached(
                "INSERT INTO locations(file_id, ordinal, hash) VALUES (?1, ?2, ?3)",
            )?;
            let mut stamp = tx.prepare_cached(
                "INSERT OR REPLACE INTO read_docs(file_id, stamp) VALUES (?1, ?2)",
            )?;
            let mut forget = tx.prepare_cached("DELETE FROM read_docs WHERE file_id = ?1")?;
            for d in reads {
                let had = chunk_rows(&mut old, d.file_id)?;
                if had != d.chunks {
                    del.execute([d.file_id])?;
                    for (ordinal, h) in &d.chunks {
                        ins.execute(params![d.file_id, ordinal, &h[..]])?;
                    }
                    let now: HashSet<&TextHash> = d.chunks.iter().map(|c| &c.1).collect();
                    changes.docs.push(d.file_id);
                    changes
                        .dropped
                        .extend(had.iter().map(|c| c.1).filter(|h| !now.contains(h)));
                }
                match d.stamp {
                    Some(s) => stamp.execute(params![d.file_id, s])?,
                    None => forget.execute([d.file_id])?,
                };
            }
            tx.execute("UPDATE sets SET current = 0 WHERE current <> 0", [])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Whether the set had nothing left to do when its last run ended and no document was
    /// read since.
    pub fn is_current(&self, set: i64) -> Result<bool> {
        Ok(self
            .conn
            .query_row("SELECT current FROM sets WHERE id = ?1", [set], |r| {
                r.get(0)
            })?)
    }

    pub fn set_current(&self, set: i64) -> Result<()> {
        // Written only when it changes, so an unchanged archive writes nothing (VFS-50).
        self.conn.execute(
            "UPDATE sets SET current = 1 WHERE id = ?1 AND current = 0",
            [set],
        )?;
        Ok(())
    }

    /// Compares the whole set with every location: two sequential reads, no text.
    pub fn gaps(&self, set: i64) -> Result<Gaps> {
        let mut st = self
            .conn
            .prepare("SELECT hash FROM bits WHERE set_id = ?1 ORDER BY hash")?;
        let mut stored: Vec<(TextHash, bool)> = Vec::new();
        let mut rows = st.query([set])?;
        while let Some(r) = rows.next()? {
            stored.push((r.get(0)?, false));
        }
        let mut missing = Vec::new();
        let mut seen: HashSet<TextHash> = HashSet::new();
        self.each_location(
            |file_id, ordinal, h| match stored.binary_search_by(|s| s.0.cmp(&h)) {
                Ok(i) => stored[i].1 = true,
                Err(_) if seen.insert(h) => missing.push((file_id, ordinal, h)),
                Err(_) => {}
            },
        )?;
        let unused = stored.iter().filter(|s| !s.1).map(|s| s.0).collect();
        Ok(Gaps { missing, unused })
    }

    /// Those of `hashes` that no chunk has.
    pub fn without_chunk(&self, hashes: Vec<TextHash>) -> Result<Vec<TextHash>> {
        let mut left: HashSet<TextHash> = hashes.into_iter().collect();
        if !left.is_empty() {
            self.each_location(|_, _, h| {
                left.remove(&h);
            })?;
        }
        Ok(left.into_iter().collect())
    }

    /// Whether the set has a vector for a text.
    pub fn contains(&self, set: i64, hash: &TextHash) -> Result<bool> {
        let mut st = self
            .conn
            .prepare_cached("SELECT 1 FROM bits WHERE set_id = ?1 AND hash = ?2")?;
        Ok(st.exists(params![set, &hash[..]])?)
    }

    /// Calls `f(file_id, ordinal, hash)` for every chunk, document by document.
    pub fn each_location(&self, mut f: impl FnMut(i64, u32, TextHash)) -> Result<()> {
        let mut st = self
            .conn
            .prepare("SELECT file_id, ordinal, hash FROM locations ORDER BY file_id, ordinal")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            f(r.get(0)?, r.get(1)?, r.get(2)?);
        }
        Ok(())
    }

    /// Every chunk's text hash and place, `(hash, file_id, ordinal)`, sorted by hash: copies
    /// of a text sit together, and a search finds them by binary search.
    pub fn locations(&self) -> Result<Vec<(TextHash, i64, u32)>> {
        let mut out = Vec::new();
        self.each_location(|file_id, ordinal, h| out.push((h, file_id, ordinal)))?;
        out.sort_unstable();
        Ok(out)
    }

    /// The hashes and sign bits of a set, for the in-memory scan: the bits of row `i` are
    /// `bits[i * dim / 8 ..][.. dim / 8]`.
    pub fn bit_rows(&self, set: i64) -> Result<(Vec<TextHash>, Vec<u8>)> {
        // A store of version 3, opened read-only before the first run of this version, still
        // has them beside the int8 rows.
        let sql = |table| format!("SELECT hash, bits FROM {table} WHERE set_id = ?1 ORDER BY hash");
        let mut st = self
            .conn
            .prepare(&sql("bits"))
            .or_else(|_| self.conn.prepare(&sql("vectors")))?;
        let rows = st.query_map([set], |r| {
            Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))
        })?;
        let (mut hashes, mut bits) = (Vec::new(), Vec::new());
        for row in rows {
            let (h, b) = row?;
            if let Ok(h) = TextHash::try_from(h.as_slice()) {
                hashes.push(h);
                bits.extend_from_slice(&b);
            }
        }
        Ok((hashes, bits))
    }

    /// The int8 row and scale of one text, for the rescore.
    pub fn q8(&self, set: i64, hash: &TextHash) -> Result<Option<(Vec<i8>, f32)>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT q8, scale FROM vectors WHERE set_id = ?1 AND hash = ?2")?;
        Ok(st
            .query_row(params![set, &hash[..]], |r| {
                Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, f64>(1)?))
            })
            .optional()?
            .map(|(q, s)| (q.into_iter().map(|x| x as i8).collect(), s as f32)))
    }

    /// Deletes the vectors of texts that no chunk has any more (R6).
    pub fn delete(&mut self, set: i64, hashes: &[TextHash]) -> Result<()> {
        if hashes.is_empty() {
            return Ok(());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            for table in ["vectors", "bits"] {
                let mut st = tx.prepare(&format!(
                    "DELETE FROM {table} WHERE set_id = ?1 AND hash = ?2"
                ))?;
                for h in hashes {
                    st.execute(params![set, &h[..]])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Marks whether a set holds a vector for every chunk text.
    pub fn set_complete(&self, set: i64, complete: bool) -> Result<()> {
        // Written only when it changes, so an unchanged archive writes nothing (VFS-50).
        self.conn.execute(
            "UPDATE sets SET complete = ?2 WHERE id = ?1 AND complete <> ?2",
            params![set, complete as i64],
        )?;
        Ok(())
    }

    /// Drops every set but `keep` and their vectors (R10: once the new set is complete).
    pub fn drop_other_sets(&mut self, keep: i64) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM vectors WHERE set_id <> ?1", [keep])?;
        tx.execute("DELETE FROM bits WHERE set_id <> ?1", [keep])?;
        tx.execute("DELETE FROM docs WHERE set_id <> ?1", [keep])?;
        tx.execute("DELETE FROM sets WHERE id <> ?1", [keep])?;
        tx.commit()?;
        Ok(())
    }

    /// Every vector of a set, in hash order.
    pub fn rows(&self, set: i64) -> Result<Vec<Row>> {
        let mut st = self.conn.prepare(
            "SELECT hash, bits, q8, scale FROM vectors JOIN bits USING (set_id, hash)
                 WHERE set_id = ?1 ORDER BY hash",
        )?;
        let rows = st.query_map([set], |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                r.get::<_, Vec<u8>>(1)?,
                r.get::<_, Vec<u8>>(2)?,
                r.get::<_, f64>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (hash, bits, q8, scale) = row?;
            if let Ok(hash) = TextHash::try_from(hash.as_slice()) {
                out.push(Row {
                    hash,
                    bits,
                    q8: q8.into_iter().map(|x| x as i8).collect(),
                    scale: scale as f32,
                });
            }
        }
        Ok(out)
    }

    /// The chunk texts of one document, `(ordinal, hash)` in ordinal order.
    pub fn chunk_hashes(&self, file_id: i64) -> Result<Vec<(u32, TextHash)>> {
        let mut st = self.conn.prepare_cached(CHUNK_HASHES)?;
        chunk_rows(&mut st, file_id)
    }

    /// The signature of every stored document vector of a set (VFS-53 R2).
    pub fn doc_sigs(&self, set: i64) -> Result<HashMap<i64, TextHash>> {
        let mut st = self
            .conn
            .prepare("SELECT file_id, sig FROM docs WHERE set_id = ?1")?;
        let rows = st.query_map([set], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
        })?;
        let mut out = HashMap::new();
        for row in rows {
            let (id, sig) = row?;
            if let Ok(sig) = TextHash::try_from(sig.as_slice()) {
                out.insert(id, sig);
            }
        }
        Ok(out)
    }

    /// Stores document vectors `(file_id, sig, unit vector)` in one transaction (VFS-53 R1).
    pub fn put_docs(&mut self, set: i64, docs: &[(i64, TextHash, Vec<f32>)]) -> Result<()> {
        if docs.is_empty() {
            return Ok(());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut st = tx.prepare_cached(
                "INSERT OR REPLACE INTO docs(set_id, file_id, sig, bits, q8, scale)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for (file_id, sig, v) in docs {
                let (q, scale) = quant::int8(v);
                let q: Vec<u8> = q.into_iter().map(|x| x as u8).collect();
                st.execute(params![
                    set,
                    file_id,
                    &sig[..],
                    quant::bits(v),
                    q,
                    scale as f64
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Deletes the document vectors of documents gone (VFS-53 R2).
    pub fn delete_docs(&mut self, set: i64, file_ids: &[i64]) -> Result<()> {
        if file_ids.is_empty() {
            return Ok(());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut st =
                tx.prepare_cached("DELETE FROM docs WHERE set_id = ?1 AND file_id = ?2")?;
            for id in file_ids {
                st.execute(params![set, id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The document ids and 1-bit document rows of a set, for the related scan (VFS-53 R5):
    /// the bits of row `i` are `bits[i * dim / 8 ..][.. dim / 8]`. A store without the table
    /// (version 2, opened read-only before its first run) has none.
    pub fn doc_bits(&self, set: i64) -> Result<(Vec<i64>, Vec<u8>)> {
        let mut st = match self
            .conn
            .prepare("SELECT file_id, bits FROM docs WHERE set_id = ?1")
        {
            Ok(st) => st,
            Err(_) => return Ok((Vec::new(), Vec::new())),
        };
        let rows = st.query_map([set], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
        })?;
        let (mut ids, mut bits) = (Vec::new(), Vec::new());
        for row in rows {
            let (id, b) = row?;
            ids.push(id);
            bits.extend_from_slice(&b);
        }
        Ok((ids, bits))
    }

    /// The int8 document row and scale of one document (VFS-53 R5).
    pub fn doc_q8(&self, set: i64, file_id: i64) -> Result<Option<(Vec<i8>, f32)>> {
        let mut st = match self
            .conn
            .prepare_cached("SELECT q8, scale FROM docs WHERE set_id = ?1 AND file_id = ?2")
        {
            Ok(st) => st,
            Err(_) => return Ok(None),
        };
        Ok(st
            .query_row(params![set, file_id], |r| {
                Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, f64>(1)?))
            })
            .optional()?
            .map(|(q, s)| (q.into_iter().map(|x| x as i8).collect(), s as f32)))
    }

    /// Number of vectors in a set.
    pub fn count(&self, set: i64) -> Result<u64> {
        let n: i64 =
            self.conn
                .query_row("SELECT count(*) FROM bits WHERE set_id = ?1", [set], |r| {
                    r.get(0)
                })?;
        Ok(n.max(0) as u64)
    }
}
