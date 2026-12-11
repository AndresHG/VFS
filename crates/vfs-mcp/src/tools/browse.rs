//! Reading the archive by place (VFS-55 R16, R17, R19): a document's text in ranges, a
//! folder's entries, and one file's card.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use vfs_core::browse::{Entry, Indexed, ListOrder};

use super::{date, entry_type, kind_name, Archive};

/// Characters `read_document` returns by default and at most (R16).
const DEFAULT_READ: usize = 8_000;
const MAX_READ: usize = 20_000;
/// Entries `list_folder` returns by default and at most per page (R17).
const DEFAULT_ENTRIES: usize = 50;
pub(super) const MAX_ENTRIES: usize = 200;

#[derive(Deserialize)]
pub(super) struct ReadArgs {
    file_id: Option<i64>,
    path: Option<String>,
    #[serde(default)]
    ordinal: u32,
    max_chars: Option<usize>,
}

#[derive(Deserialize)]
pub(super) struct ListArgs {
    path: Option<String>,
    #[serde(default)]
    sort: ListSort,
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
}

#[derive(Deserialize, Serialize, Default, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(super) enum ListSort {
    #[default]
    Name,
    Newest,
}

#[derive(Deserialize)]
pub(super) struct InfoArgs {
    file_id: Option<i64>,
    path: Option<String>,
}

fn entry(e: &Entry) -> Value {
    if e.is_dir {
        json!({
            "type": entry_type(true),
            "path": e.path,
            "name": e.name,
            "modified": date(e.modified),
            "files": e.files,
            "folders": e.folders,
        })
    } else {
        json!({
            "type": entry_type(false),
            "file_id": e.id,
            "path": e.path,
            "name": e.name,
            "kind": kind_name(e.kind),
            "size": e.size,
            "modified": date(e.modified),
        })
    }
}

impl Archive {
    /// The file a call names by `file_id` or by its absolute path.
    fn file_of(&mut self, file_id: Option<i64>, path: Option<&str>) -> Result<i64, String> {
        match (file_id, path) {
            (Some(id), _) => Ok(id),
            (None, Some(p)) => {
                let vfs = self.vfs()?;
                match vfs
                    .locate(p)
                    .map_err(|e| format!("the index could not be read: {e}"))?
                {
                    Some(Indexed::File(id)) => Ok(id),
                    Some(Indexed::Dir(_)) => Err(format!("{p} is a folder: use list_folder")),
                    None => Err(format!("no indexed file at {p}")),
                }
            }
            (None, None) => Err("give file_id or path".into()),
        }
    }

    /// R16: whole passages from `ordinal` up to the budget, and where to read on.
    pub(super) fn read_document(&mut self, a: ReadArgs) -> Result<Value, String> {
        let id = self.file_of(a.file_id, a.path.as_deref())?;
        let s = self.searcher()?;
        let fail = |e: vfs_content::Error| format!("the document could not be read: {e}");
        let unknown = || format!("no passage {} in document {id}", a.ordinal);
        // VFS-55 R3: a hidden document answers as an unknown one.
        if let Some(ai) = self.ai_scope()? {
            if !s.is_visible(id, &ai).map_err(fail)? {
                return Err(unknown());
            }
        }
        let budget = a.max_chars.unwrap_or(DEFAULT_READ).clamp(1, MAX_READ);
        let (Some(doc), Some(r)) = (
            s.document(id, 0).map_err(fail)?,
            s.read_range(id, a.ordinal, budget).map_err(fail)?,
        ) else {
            return Err(unknown());
        };
        Ok(json!({
            "file_id": id,
            "path": super::path_of(&doc.dir, &doc.name),
            "title": doc.title,
            "first_ordinal": r.first_ordinal,
            "last_ordinal": r.last_ordinal,
            "next_ordinal": r.next_ordinal,
            "pages": r.pages,
            "text": r.text,
        }))
    }

    /// R17: a folder's direct entries, or the indexed folders when no path is given. Names
    /// only, so whatever the AI scope (R4).
    pub(super) fn list_folder(&mut self, a: ListArgs) -> Result<Value, String> {
        let vfs = self.vfs()?;
        let fail = |e: vfs_core::Error| format!("the index could not be read: {e}");
        let dir = match a.path.as_deref() {
            None => None,
            Some(p) => match vfs.locate(p).map_err(fail)? {
                Some(Indexed::Dir(id)) => Some(id),
                Some(Indexed::File(_)) => return Err(format!("{p} is a file: use file_info")),
                None => return Err(format!("no indexed folder at {p}")),
            },
        };
        let order = match a.sort {
            ListSort::Name => ListOrder::Name,
            ListSort::Newest => ListOrder::Newest,
        };
        let limit = a.limit.unwrap_or(DEFAULT_ENTRIES).clamp(1, MAX_ENTRIES);
        let (entries, total) = vfs.list_dir(dir, order, a.offset, limit).map_err(fail)?;
        let entries: Vec<Value> = entries.iter().map(entry).collect();
        Ok(json!({"total": total, "offset": a.offset, "entries": entries}))
    }

    /// R19: one file's card, with whether its content is read and whether the AI may read it.
    pub(super) fn file_info(&mut self, a: InfoArgs) -> Result<Value, String> {
        let id = self.file_of(a.file_id, a.path.as_deref())?;
        let vfs = self.vfs()?;
        let e = vfs
            .file_entry(id)
            .map_err(|e| format!("the index could not be read: {e}"))?
            .ok_or_else(|| format!("no indexed file {id}"))?;
        let mut card = entry(&e);
        // The card's name part answers whatever the scope (R4); content only when visible.
        let (ai_readable, ai_note) = match self.ai_scope() {
            Err(why) => (false, Some(why)),
            Ok(None) => (true, None),
            Ok(Some(ai)) => match vfs_content::Searcher::open(&self.index_db) {
                Ok(s) => {
                    let visible = s.is_visible(id, &ai).unwrap_or(false);
                    let note = (!visible).then(|| {
                        "outside the folders and types chosen in VFS for the AI".to_string()
                    });
                    (visible, note)
                }
                Err(_) => (false, Some(super::CONTENT_OFF.to_string())),
            },
        };
        let content = if ai_readable {
            vfs_content::Searcher::open(&self.index_db)
                .ok()
                .and_then(|s| s.doc_info(id).ok().flatten())
                .map(|d| serde_json::to_value(d).unwrap_or(Value::Null))
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        card["content"] = content;
        card["ai_readable"] = json!(ai_readable);
        card["ai_note"] = json!(ai_note);
        Ok(card)
    }
}
