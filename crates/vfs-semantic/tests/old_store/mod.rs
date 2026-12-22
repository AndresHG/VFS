//! Turns a current `vectors.db` back into one of an earlier version, for the upgrade tests.

use std::path::Path;

use vfs_semantic::store;

/// The store as version 3 kept it: the 1-bit rows beside the int8 ones, no stamps (VFS-65).
pub fn as_version_3(index_db: &Path) -> rusqlite::Connection {
    let c = rusqlite::Connection::open(store::store_path(index_db)).unwrap();
    c.execute_batch(
        "ALTER TABLE vectors ADD COLUMN bits BLOB NOT NULL DEFAULT x'';
         UPDATE vectors SET bits = (SELECT b.bits FROM bits b
           WHERE b.set_id = vectors.set_id AND b.hash = vectors.hash);
         DROP TABLE bits; DROP TABLE read_docs; ALTER TABLE sets DROP COLUMN current;
         PRAGMA user_version = 3;",
    )
    .unwrap();
    c
}
