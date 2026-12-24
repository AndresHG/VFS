//! The tools (VFS-54 R6–R10, VFS-55 R10–R20) over the app's indexes in one data folder. Every
//! index is opened read-only (R4) and only when a tool needs it; each switch of the app is read on
//! each call (R5), so turning content, meaning or bookmarks off in the app takes effect at
//! the next call. A tool that cannot answer returns a plain-words error (R11).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use vfs_bookmarks::{Bookmarks, Source, SourceHit, SourceOptions};
use vfs_content::ai_scope::{AiScope, ScopeState};
use vfs_content::{ContentHit, Query, Searcher};
use vfs_core::{FileKind, Scope, SearchConfig, SearchFilters, SearchQuery, Vfs};
use vfs_semantic::client::{WorkerConfig, DEFAULT_MEM_CAP};
use vfs_semantic::search::{MeaningConfig, MeaningIndex, IDLE_RELEASE, QUERY_TIMEOUT};
use vfs_semantic::{install, service, MODELS};

mod browse;
mod retrieve;

/// The tools' names, as `tools/list` advertises them and `tools/call` takes them.
const SEARCH: &str = "search";
const RETRIEVE: &str = "retrieve";
const SEARCH_FILES: &str = "search_files";
const SEARCH_DOCUMENTS: &str = "search_documents";
const READ_PASSAGE: &str = "read_passage";
const RELATED_DOCUMENTS: &str = "related_documents";
const INDEX_STATUS: &str = "index_status";
const READ_DOCUMENT: &str = "read_document";
const LIST_FOLDER: &str = "list_folder";
const FILE_INFO: &str = "file_info";

/// Index file name inside the data folder (the app's `INDEX_FILE`).
const INDEX_FILE: &str = "index.db";
/// Most hits `search_files` returns (R6).
const MAX_FILE_HITS: u32 = 50;
/// Most documents `search_documents` returns (R7).
const MAX_DOCUMENTS: u32 = 20;
/// What `search` returns at most: folders and files by name, documents by content (VFS-55 R11).
const SEARCH_FILE_HITS: u32 = 10;
const SEARCH_DOC_HITS: u32 = 5;
/// Passages shown per document hit: enough to cite, few enough to keep answers short.
const PASSAGES_PER_DOC: usize = 3;
/// Chunks `read_passage` may join on each side of the asked one (R8).
const MAX_NEIGHBOURS: u32 = 2;

const NO_INDEX: &str = "VFS has no index here yet: open VFS and add a folder to search.";
const CONTENT_OFF: &str = "Search inside documents is off in VFS (Ajustes).";
const MEANING_OFF: &str = "Search by meaning is off in VFS, or its vectors are not ready yet.";
const SCOPE_EMPTY: &str =
    "No folder is chosen yet in VFS for the AI to read (Ajustes, «Qué puede leer la IA»), so no document content is shared. Names and folders are still found with search_files.";
const SCOPE_UNREADABLE: &str =
    "VFS cannot read the setting of which folders the AI may read, so no document content is shared. Check it in VFS (Ajustes).";

/// The tools' descriptions and input schemas, as `tools/list` returns them.
pub fn definitions() -> Value {
    let mut tools = tool_list();
    for t in tools.as_array_mut().into_iter().flatten() {
        let name = t["name"].as_str().unwrap_or_default().to_owned();
        t["outputSchema"] = output_schema(&name);
    }
    tools
}

/// An object schema with these properties, all required (VFS-55 R20).
/// A JSON type in an output schema; `Opt*` may also be `null`.
#[derive(Clone, Copy)]
enum Ty {
    Str,
    Int,
    Bool,
    Arr,
    OptStr,
    OptInt,
    OptObj,
}

impl Ty {
    fn schema(self) -> Value {
        match self {
            Ty::Str => json!("string"),
            Ty::Int => json!("integer"),
            Ty::Bool => json!("boolean"),
            Ty::Arr => json!("array"),
            Ty::OptStr => json!(["string", "null"]),
            Ty::OptInt => json!(["integer", "null"]),
            Ty::OptObj => json!(["object", "null"]),
        }
    }
}

fn object(props: &[(&str, Ty)]) -> Value {
    let properties: serde_json::Map<String, Value> = props
        .iter()
        .map(|(k, t)| (k.to_string(), json!({"type": t.schema()})))
        .collect();
    let required: Vec<&str> = props.iter().map(|(k, _)| *k).collect();
    json!({"type": "object", "properties": properties, "required": required})
}

fn output_schema(tool: &str) -> Value {
    match tool {
        SEARCH => object(&[
            ("files", Ty::Arr),
            ("documents", Ty::Arr),
            ("meaning", Ty::OptStr),
            ("documents_note", Ty::OptStr),
        ]),
        RETRIEVE => object(&[
            ("passages", Ty::Arr),
            ("chars", Ty::Int),
            ("truncated", Ty::Bool),
        ]),
        SEARCH_FILES => object(&[
            ("total", Ty::Int),
            ("offset", Ty::Int),
            ("truncated", Ty::Bool),
            ("hits", Ty::Arr),
        ]),
        SEARCH_DOCUMENTS => object(&[
            ("meaning", Ty::OptStr),
            ("partial", Ty::Bool),
            ("total", Ty::Int),
            ("offset", Ty::Int),
            ("documents", Ty::Arr),
        ]),
        READ_PASSAGE => object(&[
            ("file_id", Ty::Int),
            ("path", Ty::Str),
            ("title", Ty::OptStr),
            ("pages", Ty::Arr),
            ("first_ordinal", Ty::Int),
            ("last_ordinal", Ty::Int),
            ("text", Ty::Str),
        ]),
        RELATED_DOCUMENTS => object(&[("documents", Ty::Arr)]),
        INDEX_STATUS => object(&[
            ("roots", Ty::Arr),
            ("files", Ty::Int),
            ("content", Ty::Bool),
            ("ai_scope", Ty::Str),
            ("ai_hidden_documents", Ty::OptInt),
            ("meaning", Ty::Bool),
            ("bookmarks", Ty::Bool),
        ]),
        READ_DOCUMENT => object(&[
            ("file_id", Ty::Int),
            ("path", Ty::Str),
            ("title", Ty::OptStr),
            ("first_ordinal", Ty::Int),
            ("last_ordinal", Ty::Int),
            ("next_ordinal", Ty::OptInt),
            ("pages", Ty::Arr),
            ("text", Ty::Str),
        ]),
        LIST_FOLDER => object(&[
            ("total", Ty::Int),
            ("offset", Ty::Int),
            ("entries", Ty::Arr),
        ]),
        FILE_INFO => object(&[
            ("type", Ty::Str),
            ("file_id", Ty::Int),
            ("path", Ty::Str),
            ("name", Ty::Str),
            ("kind", Ty::Str),
            ("size", Ty::Int),
            ("modified", Ty::OptStr),
            ("content", Ty::OptObj),
            ("ai_readable", Ty::Bool),
            ("ai_note", Ty::OptStr),
        ]),
        _ => json!({"type": "object"}),
    }
}

fn tool_list() -> Value {
    let kind_names: Vec<Value> = [
        FileKind::Document,
        FileKind::Photo,
        FileKind::Video,
        FileKind::Audio,
        FileKind::Other,
        FileKind::Folder,
    ]
    .into_iter()
    .map(kind_name)
    .collect();
    let source_names: Vec<Value> = [Source::Files, Source::Bookmarks]
        .into_iter()
        .map(|s| serde_json::to_value(s).unwrap_or(Value::Null))
        .collect();
    let sort_names: Vec<Value> = [FileSort::Relevance, FileSort::Newest, FileSort::Oldest]
        .into_iter()
        .map(|s| serde_json::to_value(s).unwrap_or(Value::Null))
        .collect();
    let list_sorts: Vec<Value> = [browse::ListSort::Name, browse::ListSort::Newest]
        .into_iter()
        .map(|s| serde_json::to_value(s).unwrap_or(Value::Null))
        .collect();
    let kinds = json!({
        "type": "array",
        "items": {"type": "string", "enum": kind_names},
        "description": "Only these kinds; empty or missing means every kind."
    });
    let folder = json!({"type": "string", "description": "Absolute folder path: only items inside it, at any depth."});
    let modified_from = json!({"type": "string", "format": "date", "description": "YYYY-MM-DD: only items modified on or after this day (UTC)."});
    let modified_to = json!({"type": "string", "format": "date", "description": "YYYY-MM-DD: only items modified before this day (UTC)."});
    let read_only = json!({"readOnlyHint": true, "openWorldHint": false});
    json!([
        {
            "name": SEARCH,
            "title": "Search everything",
            "description": "Use this first. One query, one call: the best folders and files by name (with paths and modified dates) and the best documents by what they say (each with its best passage). Answers «where is X?», «when did I do X?» (dates) and finds what to read. Go deeper with search_files, search_documents and read_passage.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "Words, a name or a question."},
                    "modified_from": modified_from,
                    "modified_to": modified_to
                },
                "required": ["query"]
            },
            "annotations": read_only
        },
        {
            "name": RETRIEVE,
            "title": "Retrieve passages",
            "description": "The best passages of the user's documents to answer a question (retrieval for RAG): each with its text, score, path, page, file_id and ordinal, best first. Send 2 or 3 phrasings in queries to find more; file_ids limits it to documents already found (kinds, folder and dates then do not apply); max_chars caps the total text. Cite each passage's path.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "The question or its keywords."},
                    "queries": {"type": "array", "items": {"type": "string"}, "maxItems": retrieve::MAX_QUERIES, "description": "Other phrasings of the same question; results are fused without duplicates."},
                    "kinds": kinds,
                    "folder": folder,
                    "modified_from": modified_from,
                    "modified_to": modified_to,
                    "file_ids": {"type": "array", "items": {"type": "integer"}, "maxItems": retrieve::MAX_FILE_IDS, "description": "Only inside these documents (file_id from another result); kinds, folder and dates do not apply."},
                    "limit": {"type": "integer", "minimum": 1, "maximum": retrieve::MAX_PASSAGES, "description": "Most passages; default 10."},
                    "max_chars": {"type": "integer", "minimum": 1, "description": "Most characters of passage text in all; default 12000."}
                }
            },
            "annotations": read_only
        },
        {
            "name": SEARCH_FILES,
            "title": "Search files and bookmarks",
            "description": "Find files, folders and browser bookmarks by name and folder path, tolerant of typos and accents. Returns each item's absolute path (or a bookmark's address). With no query and a folder, kinds or date filter, lists what they keep: with sort newest, the latest files.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "Words of the name or path; quotes keep a phrase."},
                    "kinds": kinds,
                    "folder": folder,
                    "names_only": {"type": "boolean", "description": "Match names only, not folder paths."},
                    "source": {"type": "string", "enum": source_names, "description": "Only this source; missing means files and bookmarks."},
                    "modified_from": modified_from,
                    "modified_to": modified_to,
                    "sort": {"type": "string", "enum": sort_names, "description": "Default relevance; newest or oldest order by modified date."},
                    "limit": {"type": "integer", "minimum": 1, "maximum": MAX_FILE_HITS, "description": "Default 20."},
                    "offset": {"type": "integer", "minimum": 0, "description": "Skip this many hits (paging)."}
                }
            },
            "annotations": read_only
        },
        {
            "name": SEARCH_DOCUMENTS,
            "title": "Search inside documents",
            "description": "Find documents by what they say: their words (BM25), fused with search by meaning when it is on in VFS. Returns each document's path, title and best passages (file_id and ordinal for read_passage).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "Words or a question; quotes keep a phrase."},
                    "kinds": kinds,
                    "folder": folder,
                    "modified_from": modified_from,
                    "modified_to": modified_to,
                    "limit": {"type": "integer", "minimum": 1, "maximum": MAX_DOCUMENTS, "description": "Default 8."},
                    "offset": {"type": "integer", "minimum": 0, "description": "Skip this many documents (paging)."}
                },
                "required": ["query"]
            },
            "annotations": read_only
        },
        {
            "name": READ_PASSAGE,
            "title": "Read a passage",
            "description": "The text of one passage of a document (file_id and ordinal from search_documents or related_documents), with up to 2 neighbouring passages on each side, its path and pages.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_id": {"type": "integer"},
                    "ordinal": {"type": "integer", "minimum": 0},
                    "before": {"type": "integer", "minimum": 0, "maximum": MAX_NEIGHBOURS, "description": "Default 1."},
                    "after": {"type": "integer", "minimum": 0, "maximum": MAX_NEIGHBOURS, "description": "Default 1."}
                },
                "required": ["file_id", "ordinal"]
            },
            "annotations": read_only
        },
        {
            "name": RELATED_DOCUMENTS,
            "title": "Related documents",
            "description": "Up to 5 documents about the same subject as a document (by meaning), each with its path, similarity and closest passage. Needs search by meaning on in VFS.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_id": {"type": "integer"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": vfs_semantic::related::MAX_RELATED, "description": "Default 5."}
                },
                "required": ["file_id"]
            },
            "annotations": read_only
        },
        {
            "name": INDEX_STATUS,
            "title": "Index status",
            "description": "The indexed folders and file count, whether search inside documents, search by meaning and bookmarks are on, and what the AI may read: ai_scope (empty, chosen or unreadable) and ai_hidden_documents.",
            "inputSchema": {"type": "object", "properties": {}},
            "annotations": read_only
        },
        {
            "name": READ_DOCUMENT,
            "title": "Read a document",
            "description": "A document's text by file_id or absolute path, in whole passages from ordinal (default 0) up to max_chars (default 8000); next_ordinal says where to read on, null at the end.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_id": {"type": "integer"},
                    "path": {"type": "string", "description": "Absolute path, instead of file_id."},
                    "ordinal": {"type": "integer", "minimum": 0},
                    "max_chars": {"type": "integer", "minimum": 1, "maximum": 20000}
                }
            },
            "annotations": read_only
        },
        {
            "name": LIST_FOLDER,
            "title": "List a folder",
            "description": "The direct subfolders and files of an indexed folder (absolute path), with sizes, modified dates and counts; no path lists the indexed folders. Paged with offset.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "sort": {"type": "string", "enum": list_sorts, "description": "Default name (folders first)."},
                    "offset": {"type": "integer", "minimum": 0},
                    "limit": {"type": "integer", "minimum": 1, "maximum": browse::MAX_ENTRIES, "description": "Default 50."}
                }
            },
            "annotations": read_only
        },
        {
            "name": FILE_INFO,
            "title": "File card",
            "description": "One file's card by absolute path or file_id: file_id, kind, size, modified date, whether its content is read (passages, pages) and whether the AI may read it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "file_id": {"type": "integer"}
                }
            },
            "annotations": read_only
        }
    ])
}

/// The app's indexes in one data folder, opened on demand and read-only.
pub struct Archive {
    data_dir: PathBuf,
    index_db: PathBuf,
    /// The name index, kept open between calls; dropped after an error so the next call
    /// reopens it (the app may have rebuilt the index).
    vfs: Option<Vfs>,
    /// The ranker by meaning: created on the first search by meaning, holding the model only
    /// until VFS-29's idle release (R2).
    meaning: Option<MeaningIndex>,
}

#[derive(Deserialize)]
struct FilesArgs {
    #[serde(default)]
    query: String,
    #[serde(default)]
    kinds: Vec<FileKind>,
    folder: Option<String>,
    #[serde(default)]
    names_only: bool,
    source: Option<Source>,
    modified_from: Option<String>,
    modified_to: Option<String>,
    #[serde(default)]
    sort: FileSort,
    limit: Option<u32>,
    #[serde(default)]
    offset: u32,
}

/// `search_files`' orders (VFS-55 R10): content results stay ranked by relevance (D8).
#[derive(Serialize, Deserialize, Default, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum FileSort {
    #[default]
    Relevance,
    Newest,
    Oldest,
}

impl From<FileSort> for vfs_bookmarks::SortOrder {
    fn from(s: FileSort) -> vfs_bookmarks::SortOrder {
        use vfs_bookmarks::SortOrder;
        match s {
            FileSort::Relevance => SortOrder::Relevance,
            FileSort::Newest => SortOrder::Newest,
            FileSort::Oldest => SortOrder::Oldest,
        }
    }
}

#[derive(Deserialize)]
struct SearchArgs {
    query: String,
    modified_from: Option<String>,
    modified_to: Option<String>,
}

/// What the AI may read, as `index_status` reports it (VFS-55 R13).
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum AiScopeStatus {
    /// Nothing is chosen yet: the AI reads nothing (R1).
    Empty,
    /// Only what the setting shows.
    Chosen,
    /// The setting cannot be read: nothing (R6a).
    Unreadable,
}

#[derive(Deserialize)]
struct DocumentsArgs {
    query: String,
    #[serde(default)]
    kinds: Vec<FileKind>,
    folder: Option<String>,
    modified_from: Option<String>,
    modified_to: Option<String>,
    limit: Option<u32>,
    #[serde(default)]
    offset: u32,
}

#[derive(Deserialize)]
struct PassageArgs {
    file_id: i64,
    ordinal: u32,
    before: Option<u32>,
    after: Option<u32>,
}

#[derive(Deserialize)]
struct RelatedArgs {
    file_id: i64,
    limit: Option<usize>,
}

fn parse<T: for<'de> Deserialize<'de>>(args: &Value) -> Result<T, String> {
    serde_json::from_value(args.clone()).map_err(|e| format!("invalid arguments: {e}"))
}

impl Archive {
    pub fn new(data_dir: &Path) -> Archive {
        Archive {
            data_dir: data_dir.to_path_buf(),
            index_db: data_dir.join(INDEX_FILE),
            vfs: None,
            meaning: None,
        }
    }

    /// Runs tool `name`; `None` for an unknown tool.
    pub fn call(&mut self, name: &str, args: &Value) -> Option<Result<Value, String>> {
        Some(match name {
            SEARCH => parse(args).and_then(|a| self.search(a)),
            RETRIEVE => parse(args).and_then(|a| self.retrieve(a)),
            SEARCH_FILES => parse(args).and_then(|a| self.search_files(a)),
            SEARCH_DOCUMENTS => parse(args).and_then(|a| self.search_documents(a)),
            READ_PASSAGE => parse(args).and_then(|a| self.read_passage(a)),
            RELATED_DOCUMENTS => parse(args).and_then(|a| self.related_documents(a)),
            INDEX_STATUS => self.index_status(),
            READ_DOCUMENT => parse(args).and_then(|a| self.read_document(a)),
            LIST_FOLDER => parse(args).and_then(|a| self.list_folder(a)),
            FILE_INFO => parse(args).and_then(|a| self.file_info(a)),
            _ => return None,
        })
    }

    fn vfs(&mut self) -> Result<Vfs, String> {
        if let Some(v) = &self.vfs {
            return Ok(v.clone());
        }
        if !self.index_db.exists() {
            return Err(NO_INDEX.into());
        }
        let v = Vfs::open_read_only(&self.index_db, SearchConfig::default())
            .map_err(|e| format!("the index could not be read: {e}"))?;
        self.vfs = Some(v.clone());
        Ok(v)
    }

    /// Whether search by meaning serves, as in the app (VFS-29 R11): its switch is on and a
    /// complete vector set exists.
    fn meaning_serves(&self) -> bool {
        service::load_settings(&self.data_dir).enabled
            && vfs_semantic::store::Store::open_ro(&self.index_db)
                .ok()
                .flatten()
                .and_then(|s| s.search_set().ok().flatten())
                .is_some()
    }

    /// The content searcher, fused with meaning while it serves (R5, R7).
    fn searcher(&mut self) -> Result<Searcher, String> {
        if !self.index_db.exists() {
            return Err(NO_INDEX.into());
        }
        let s = match Searcher::open(&self.index_db) {
            Ok(s) => s,
            Err(vfs_content::Error::Off) => return Err(CONTENT_OFF.into()),
            Err(e) => return Err(format!("the document store could not be read: {e}")),
        };
        if !self.meaning_serves() {
            return Ok(s);
        }
        let ranker = self
            .meaning
            .get_or_insert_with(|| meaning_index(&self.data_dir, &self.index_db))
            .clone();
        Ok(s.with_meaning(std::sync::Arc::new(ranker)))
    }

    /// What the AI may read (VFS-55 R1, R3, R6, R6a), read on each call: `None` shows
    /// everything; an error when nothing is chosen or the file cannot be read.
    fn ai_scope(&self) -> Result<Option<AiScope>, String> {
        match ScopeState::load(&self.data_dir) {
            ScopeState::All => Ok(None),
            ScopeState::Chosen(s) => Ok(Some(s)),
            ScopeState::Empty => Err(SCOPE_EMPTY.into()),
            ScopeState::Unreadable => Err(SCOPE_UNREADABLE.into()),
        }
    }

    fn search_files(&mut self, a: FilesArgs) -> Result<Value, String> {
        let vfs = self.vfs()?;
        let sources: Vec<Source> = a.source.into_iter().collect();
        let marks = if sources.is_empty() || sources.contains(&Source::Bookmarks) {
            Bookmarks::open_read_only(&vfs_bookmarks::bookmarks_db_path(&self.index_db))
                .ok()
                .flatten()
        } else {
            None
        };
        let (modified_from, modified_to) = dates(&a.modified_from, &a.modified_to)?;
        // VFS-55 R18: no words lists what the filters keep, such as the newest files.
        let filtered = !a.kinds.is_empty()
            || a.folder.is_some()
            || modified_from.is_some()
            || modified_to.is_some();
        if a.query.trim().is_empty() && !filtered {
            return Err("give a query, or a folder, kinds or date filter".into());
        }
        let query = SearchQuery {
            text: a.query,
            filters: SearchFilters {
                kinds: a.kinds,
                folder: a.folder,
                modified_from,
                modified_to,
                ..SearchFilters::default()
            },
            limit: a.limit.unwrap_or(20).clamp(1, MAX_FILE_HITS),
            offset: a.offset,
            sort: Default::default(),
            scope: if a.names_only {
                Scope::Names
            } else {
                Scope::All
            },
        };
        let options = SourceOptions {
            sources,
            sort: a.sort.into(),
            ..SourceOptions::default()
        };
        let r = vfs_bookmarks::sources::search_sources(&vfs, marks.as_ref(), &query, &options)
            .map_err(|e| {
                self.vfs = None;
                format!("the search failed: {e}")
            })?;
        let hits: Vec<Value> = r.hits.iter().map(source_hit).collect();
        Ok(json!({"total": r.total, "offset": a.offset, "truncated": r.truncated, "hits": hits}))
    }

    fn search_documents(&mut self, a: DocumentsArgs) -> Result<Value, String> {
        let (modified_from, modified_to) = dates(&a.modified_from, &a.modified_to)?;
        let s = self.searcher()?;
        let filters = SearchFilters {
            kinds: a.kinds,
            folder: a.folder,
            modified_from,
            modified_to,
            ..SearchFilters::default()
        };
        let k = a.limit.unwrap_or(8).clamp(1, MAX_DOCUMENTS);
        let ai = self.ai_scope()?;
        let r = s
            .retrieve_in(&Query::Text(a.query), &filters, ai.as_ref(), k, a.offset)
            .map_err(|e| format!("the search failed: {e}"))?;
        let meaning = serde_json::to_value(r.meaning).unwrap_or(Value::Null);
        let documents: Vec<Value> = r.hits.iter().map(document).collect();
        Ok(json!({
            "meaning": meaning,
            "partial": r.partial,
            "total": r.total,
            "offset": a.offset,
            "documents": documents,
        }))
    }

    /// Names and content in one call (VFS-55 R11). The name part always answers (R4); when
    /// content cannot (off, no store, scope unreadable), `documents` is empty and
    /// `documents_note` says why.
    fn search(&mut self, a: SearchArgs) -> Result<Value, String> {
        let files = self.search_files(FilesArgs {
            query: a.query.clone(),
            kinds: Vec::new(),
            folder: None,
            names_only: false,
            source: Some(Source::Files),
            modified_from: a.modified_from.clone(),
            modified_to: a.modified_to.clone(),
            sort: FileSort::Relevance,
            limit: Some(SEARCH_FILE_HITS),
            offset: 0,
        })?;
        let docs = self.search_documents(DocumentsArgs {
            query: a.query,
            kinds: Vec::new(),
            folder: None,
            modified_from: a.modified_from,
            modified_to: a.modified_to,
            limit: Some(SEARCH_DOC_HITS),
            offset: 0,
        });
        let (documents, meaning, note) = match docs {
            Ok(mut d) => {
                for doc in d["documents"].as_array_mut().into_iter().flatten() {
                    if let Some(p) = doc["passages"].as_array_mut() {
                        p.truncate(1);
                    }
                }
                (d["documents"].take(), d["meaning"].take(), Value::Null)
            }
            Err(why) => (json!([]), Value::Null, json!(why)),
        };
        Ok(json!({
            "files": files["hits"],
            "documents": documents,
            "meaning": meaning,
            "documents_note": note,
        }))
    }

    fn read_passage(&mut self, a: PassageArgs) -> Result<Value, String> {
        let s = self.searcher()?;
        let fail = |e: vfs_content::Error| format!("the passage could not be read: {e}");
        let before = a.before.unwrap_or(1).min(MAX_NEIGHBOURS);
        let after = a.after.unwrap_or(1).min(MAX_NEIGHBOURS);
        let unknown = || format!("no passage {} in document {}", a.ordinal, a.file_id);
        // VFS-55 R3: a hidden document answers as an unknown one.
        if let Some(ai) = self.ai_scope()? {
            if !s.is_visible(a.file_id, &ai).map_err(fail)? {
                return Err(unknown());
            }
        }
        let doc = s.document(a.file_id, 0).map_err(fail)?;
        let text = s
            .passage_text(a.file_id, a.ordinal, before, after)
            .map_err(fail)?;
        let (Some(doc), Some(text)) = (doc, text) else {
            return Err(unknown());
        };
        let mut pages: Vec<u32> = s
            .chunk_pages(a.file_id)
            .map_err(fail)?
            .into_iter()
            .filter(|(o, _)| (text.first_ordinal..=text.last_ordinal).contains(o))
            .filter_map(|(_, p)| p)
            .collect();
        pages.dedup();
        Ok(json!({
            "file_id": a.file_id,
            "path": path_of(&doc.dir, &doc.name),
            "title": doc.title,
            "pages": pages,
            "first_ordinal": text.first_ordinal,
            "last_ordinal": text.last_ordinal,
            "text": text.text,
        }))
    }

    fn related_documents(&mut self, a: RelatedArgs) -> Result<Value, String> {
        if !self.meaning_serves() {
            return Err(MEANING_OFF.into());
        }
        let s = self.searcher()?;
        let ai = self.ai_scope()?;
        let fail = |e: vfs_content::Error| format!("related documents could not be read: {e}");
        // VFS-55 R3: a hidden document has no related list, as an unknown one.
        if let Some(ai) = &ai {
            if !s.is_visible(a.file_id, ai).map_err(fail)? {
                return Ok(json!({"documents": []}));
            }
        }
        let n = a
            .limit
            .unwrap_or(vfs_semantic::related::MAX_RELATED)
            .clamp(1, vfs_semantic::related::MAX_RELATED);
        // Hidden documents are left out of the list, so ask for every candidate when narrowed.
        let ask = if ai.is_some() {
            vfs_semantic::related::MAX_RELATED
        } else {
            n
        };
        let related = vfs_semantic::related::related(&self.index_db, a.file_id, ask)
            .map_err(|e| format!("related documents could not be read: {e}"))?;
        let triples: Vec<(i64, u32, f32)> = related
            .iter()
            .map(|r| (r.file_id, r.ordinal, r.score))
            .collect();
        let mut hits = s.related_hits(&triples).map_err(fail)?;
        if let Some(ai) = &ai {
            let mut kept = Vec::with_capacity(hits.len());
            for h in hits {
                if s.is_visible(h.id, ai).map_err(fail)? {
                    kept.push(h);
                }
            }
            hits = kept;
        }
        hits.truncate(n);
        let documents: Vec<Value> = hits.iter().map(document).collect();
        Ok(json!({"documents": documents}))
    }

    fn index_status(&mut self) -> Result<Value, String> {
        let vfs = self.vfs()?;
        let fail = |e: vfs_core::Error| format!("the index could not be read: {e}");
        let roots: Vec<Value> = vfs
            .list_roots()
            .map_err(fail)?
            .iter()
            .map(|r| json!({"path": r.path, "files": r.files, "paused": r.paused}))
            .collect();
        let files = vfs.stats().map_err(fail)?.files;
        let bookmarks =
            Bookmarks::open_read_only(&vfs_bookmarks::bookmarks_db_path(&self.index_db))
                .ok()
                .flatten()
                .is_some_and(|b| b.is_enabled());
        // VFS-55 R13: whether folders are chosen for the AI, and how much it cannot read.
        let content = Searcher::open(&self.index_db).ok();
        let fail = |e: vfs_content::Error| format!("the document store could not be read: {e}");
        let (ai_scope, ai_hidden) = match (ScopeState::load(&self.data_dir), &content) {
            (ScopeState::Chosen(s), Some(c)) => {
                let (visible, total) = c.ai_counts(&s).map_err(fail)?;
                (AiScopeStatus::Chosen, total - visible)
            }
            (ScopeState::Chosen(_) | ScopeState::All, _) => (AiScopeStatus::Chosen, 0),
            (state, content) => {
                let total = match content {
                    Some(c) => c.ai_counts(&AiScope::default()).map_err(fail)?.1,
                    None => 0,
                };
                let status = if state == ScopeState::Empty {
                    AiScopeStatus::Empty
                } else {
                    AiScopeStatus::Unreadable
                };
                (status, total)
            }
        };
        Ok(json!({
            "roots": roots,
            "files": files,
            "content": content.is_some(),
            "ai_scope": ai_scope,
            "ai_hidden_documents": ai_hidden,
            "meaning": self.meaning_serves(),
            "bookmarks": bookmarks,
        }))
    }
}

/// The query ranker the app builds (VFS-29 R13, R15): the downloaded worker, one thread,
/// foreground, the query time limit, released after the idle time.
fn meaning_index(data_dir: &Path, index_db: &Path) -> MeaningIndex {
    let worker = |&model| {
        let model_dir = service::model_dir(data_dir, &model);
        WorkerConfig {
            program: model_dir.join(install::worker_file()),
            args: Vec::new(),
            model_dir,
            model,
            threads: 1,
            foreground: true,
            mem_cap: DEFAULT_MEM_CAP,
            timeout: QUERY_TIMEOUT,
        }
    };
    MeaningIndex::new(
        index_db.to_path_buf(),
        MeaningConfig {
            workers: MODELS.iter().map(worker).collect(),
            idle: IDLE_RELEASE,
        },
    )
}

fn path_of(dir: &str, name: &str) -> String {
    Path::new(dir).join(name).to_string_lossy().into_owned()
}

/// What a hit or folder entry is: `folder` or `file`.
fn entry_type(is_dir: bool) -> &'static str {
    if is_dir {
        "folder"
    } else {
        "file"
    }
}

fn kind_name(kind: FileKind) -> Value {
    serde_json::to_value(kind).unwrap_or(Value::Null)
}

fn source_hit(hit: &SourceHit) -> Value {
    match hit {
        SourceHit::Files(h) => json!({
            "type": entry_type(h.is_dir),
            "path": path_of(&h.dir, &h.name),
            "kind": kind_name(h.kind),
            "size": h.size,
            "modified": date(h.modified),
            "cloud_only": h.cloud_only,
        }),
        SourceHit::Bookmarks(b) => json!({
            "type": if b.is_folder { "bookmark_folder" } else { "bookmark" },
            "title": b.title,
            "url": b.url,
            "folder": b.folder.join(" / "),
            "browser": b.browser,
            "added": date(b.added),
        }),
    }
}

fn document(h: &ContentHit) -> Value {
    let passages: Vec<Value> = h
        .passages
        .iter()
        .take(PASSAGES_PER_DOC)
        .map(|p| json!({"ordinal": p.ordinal, "page": p.page, "snippet": p.snippet}))
        .collect();
    json!({
        "file_id": h.id,
        "path": path_of(&h.dir, &h.name),
        "title": h.title,
        "authors": h.authors,
        "modified": date(h.modified),
        "score": h.score,
        "by_meaning": h.by_meaning,
        "passages": passages,
    })
}

/// `modified_from` and `modified_to` as Unix times (VFS-55 R10).
fn dates(from: &Option<String>, to: &Option<String>) -> Result<(Option<i64>, Option<i64>), String> {
    let one = |d: &Option<String>| d.as_deref().map(parse_date).transpose();
    Ok((one(from)?, one(to)?))
}

/// A `YYYY-MM-DD` day as the Unix time of its UTC midnight; an impossible day is an error.
fn parse_date(s: &str) -> Result<i64, String> {
    chrono::NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d")
        .map(|d| d.and_time(chrono::NaiveTime::MIN).and_utc().timestamp())
        .map_err(|_| format!("invalid date {s:?}: use YYYY-MM-DD"))
}

/// A Unix time as a UTC calendar date, `YYYY-MM-DD`; `None` for an unknown date (0 or
/// negative). Civil-from-days, H. Hinnant's algorithm.
fn date(unix: i64) -> Option<String> {
    if unix <= 0 {
        return None;
    }
    let z = unix.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    Some(format!("{y:04}-{m:02}-{d:02}"))
}

#[cfg(test)]
mod tests {
    use super::{date, parse_date};

    #[test]
    fn dates_are_utc_calendar_days() {
        assert_eq!(date(0), None);
        assert_eq!(date(951_782_400).as_deref(), Some("2000-02-29"));
        assert_eq!(date(1_796_000_000).as_deref(), Some("2026-11-30"));
    }

    /// VFS-55 R10: a date parses to its UTC midnight and back.
    #[test]
    fn dates_parse_to_utc_midnight() {
        assert_eq!(parse_date("2000-02-29"), Ok(951_782_400));
        assert_eq!(
            date(parse_date("2026-11-30").unwrap()).as_deref(),
            Some("2026-11-30")
        );
        assert!(parse_date("2026-13-01").is_err());
        assert!(parse_date("2026-02-31").is_err());
        assert!(parse_date("ayer").is_err());
    }
}
