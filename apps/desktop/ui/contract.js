// Closed sets of the command contract (VFS-1 spec, "Tauri commands and events"; VFS-6): the
// serde values of `crates/vfs-core/src/types.rs`, `api.rs`, `error.rs` and
// `crates/vfs-bookmarks/src/types.rs`, named once for the UI and the development fake backend. The Rust test `contract_js_matches_the_rust_enums`
// (apps/desktop/src-tauri/tests/contract.rs) fails when a set here and its Rust enum differ.

export const FileKind = Object.freeze({
  OTHER: 'other',
  DOCUMENT: 'document',
  PHOTO: 'photo',
  VIDEO: 'video',
  AUDIO: 'audio',
  FOLDER: 'folder',
});

export const RootStatus = Object.freeze({
  PENDING: 'pending',
  SCANNING: 'scanning',
  READY: 'ready',
  UNAVAILABLE: 'unavailable',
  REMOVING: 'removing',
});

export const IndexerState = Object.freeze({ IDLE: 'idle', SCANNING: 'scanning', PAUSED: 'paused' });

export const TruncatedBy = Object.freeze({ CAP: 'cap', DEADLINE: 'deadline' });

export const MatchKind = Object.freeze({ NAME: 'name', PATH: 'path', FUZZY: 'fuzzy', TARGET: 'target' });

/** What kind of link a file result is (VFS-18): `SearchHit.link.kind`. */
export const LinkKind = Object.freeze({ SHORTCUT: 'shortcut', INTERNET: 'internet', SYMLINK: 'symlink' });

// Why a folder could not be listed (VFS-10).
export const UnreadableReason = Object.freeze({
  NO_PERMISSION: 'no_permission', UNAVAILABLE: 'unavailable', CLOUD_ONLY: 'cloud_only', DISK_ERROR: 'disk_error',
});

export const DriveKind = Object.freeze({
  LOCAL: 'local',
  NETWORK: 'network',
  REMOVABLE: 'removable',
  UNKNOWN: 'unknown',
});

export const RevealOutcome = Object.freeze({ REVEALED: 'revealed', OPENED_PARENT: 'opened_parent' });

/** What a search covers, and the `source` of each result (VFS-6). */
export const Source = Object.freeze({ FILES: 'files', BOOKMARKS: 'bookmarks' });

/** The browser a bookmark was read from (VFS-6, VFS-44). */
export const Browser = Object.freeze({ FIREFOX: 'firefox', CHROME: 'chrome', BRAVE: 'brave' });

/** The browser folder a bookmark is under (VFS-6, VFS-44 R5). */
export const BookmarkRoot = Object.freeze({
  MENU: 'menu',
  TOOLBAR: 'toolbar',
  UNFILED: 'unfiled',
  MOBILE: 'mobile',
});

/** `BookmarkStatus.state`, `BrowserStatus.state`: how the last read went (VFS-6, VFS-44). */
export const ReadState = Object.freeze({
  NEVER: 'never',
  READING: 'reading',
  OK: 'ok',
  FROM_BACKUP: 'from_backup',
  NOT_FOUND: 'not_found',
  FAILED: 'failed',
});

/** `Suggestion.kind`: what a suggestion for a search with no hits changes (VFS-13). */
export const SuggestionKind = Object.freeze({
  DROP_FILTERS: 'dropFilters', SPELLING: 'spelling', DROP_TERM: 'dropTerm',
});

/** `SearchQuery.scope`: what the words are matched against (VFS-38); left out means `all`. */
export const Scope = Object.freeze({ ALL: 'all', NAMES: 'names' });

/** Order of a search over several sources (VFS-6). */
export const SortOrder = Object.freeze({
  RELEVANCE: 'relevance', NEWEST: 'newest', OLDEST: 'oldest', NAME: 'name', SIZE: 'size', SOURCE: 'source',
});

/** `ApiError.code`: every code a command can reject with (`Error::code` in error.rs). */
export const ErrorCode = Object.freeze({
  NOT_FOUND: 'not_found',
  NOT_A_DIRECTORY: 'not_a_directory',
  OVERLAPPING_ROOT: 'overlapping_root',
  UNAVAILABLE: 'unavailable',
  SCHEMA_TOO_NEW: 'schema_too_new',
  INVALID_PATTERN: 'invalid_pattern', // VFS-34: the message is the reason
  DB: 'db',
  IO: 'io',
});

/** Why a file-filter pattern is refused: the message of an `invalid_pattern` error (VFS-34 R2). */
export const PatternReason = Object.freeze({
  EMPTY: 'empty',
  SEPARATOR: 'separator',
  NO_LITERAL: 'no_literal',
  DUPLICATE: 'duplicate',
});

/** The UI's own rejection code, when no Tauri runtime answers; never sent by Rust. */
export const UiErrorCode = Object.freeze({ BACKEND_MISSING: 'backend_missing' });

/** `ContentStatus.phase.kind`: what the content run is doing (VFS-27 R8, R11, R15). */
export const ContentPhase = Object.freeze({
  OFF: 'off',
  PAUSED: 'paused',
  CHECKING: 'checking',
  DAMAGED: 'damaged',
  READING: 'reading',
  WAITING: 'waiting',
  FINISHED: 'finished',
  STOPPED: 'stopped',
});

/** `phase.kind` of the search by meaning service (VFS-29 R1a, R7). */
export const MeaningPhase = Object.freeze({
  OFF: 'off',
  DOWNLOADING: 'downloading',
  NO_CONTENT: 'noContent',
  NO_FOLDERS: 'noFolders',
  EMBEDDING: 'embedding',
  WAITING: 'waiting',
  PAUSED: 'paused',
  FINISHED: 'finished',
  FAILED: 'failed',
});

/** `settings.model` of search by meaning: the models to choose from (VFS-69 R1). */
export const MeaningModel = Object.freeze({ LIGHT: 'multilingual-e5-small-int8', PRECISE: 'embeddinggemma-2-q4' });

/** `settings.refused`: why the model chosen was given up on this computer (VFS-69 R4). */
export const Refusal = Object.freeze({ FAILED: 'failed', TOO_SLOW: 'tooSlow' });

/** `meaning_graphics`: whether this computer's card serves the more precise model (VFS-69 R2). */
export const Graphics = Object.freeze({ USABLE: 'usable', MISSING: 'missing', UNSUPPORTED: 'unsupported' });

/** `meaning` of a content search answer (VFS-29 R13): whether search by meaning took part. */
export const MeaningUse = Object.freeze({ OFF: 'off', USED: 'used', UNAVAILABLE: 'unavailable' });

/** `phase.reason` of a waiting content run (VFS-27 R6, R7). */
export const ContentWait = Object.freeze({
  NAME_INDEXING: 'nameIndexing',
  DISK_BUSY: 'diskBusy',
  CPU_BUSY: 'cpuBusy',
  IN_USE: 'inUse',
  LOW_SPACE: 'lowSpace',
});

/** `phase.reason` of a content run stopped for a run-level reason (VFS-27 R15, VFS-2 R17). */
export const ContentStop = Object.freeze({
  WORKER_CANNOT_START: 'worker_cannot_start',
  VERSION_MISMATCH: 'version_mismatch',
  WORKER_UNSTABLE: 'worker_unstable',
  STORE_WRITE: 'store_write',
  INDEX_WRITE: 'index_write',
});

/** Why a document's text was not read (VFS-2 R15, VFS-27 R14). */
export const UnreadReason = Object.freeze({
  CLOUD: 'cloud',
  SCANNED: 'scanned',
  PASSWORD: 'password',
  TOO_LARGE: 'too_large',
  UNSUPPORTED: 'unsupported',
  FAILED: 'failed',
});

/** The model provider of «Preguntar a sus documentos» (VFS-28 D1). */
export const Provider = Object.freeze({
  ANTHROPIC: 'anthropic',
  OPENAI: 'openai',
});

/** `ApiError.code` of the AI commands (VFS-28 R2–R4, R13). */
export const AiErrorCode = Object.freeze({
  INVALID_KEY: 'invalid_key',
  NO_CREDIT: 'no_credit',
  SPEND_LIMIT: 'spend_limit',
  SATURATED: 'saturated',
  MODEL_GONE: 'model_gone',
  OFFLINE: 'offline',
  CANCELLED: 'cancelled',
  PROVIDER: 'provider', // the message is the one the provider sent
  BAD_RESPONSE: 'bad_response',
  KEY_INVALID: 'key_invalid',
  NO_KEY: 'no_key',
  KEY_UNREADABLE: 'key_unreadable',
  STORE_UNAVAILABLE: 'store_unavailable',
  STORAGE: 'storage',
  CAP_REACHED: 'cap_reached', // VFS-28 R10: ask again with confirmed
  NO_STORE: 'no_store',
  NO_CHAT: 'no_chat', // VFS-49 R10: the chat was deleted
  SCOPE_UNREADABLE: 'scope_unreadable', // VFS-55 R6a: the AI sees no content
  SCOPE_EMPTY: 'scope_empty', // VFS-55 R1: no folder chosen for the AI yet
});

/** `AiStatus.key.state` (VFS-28 R1, R3). */
export const KeyState = Object.freeze({
  NONE: 'none',
  SAVED: 'saved',
  UNREADABLE: 'unreadable',
});

/** `AiStatus.key.place`: where a saved key is kept (VFS-28 R2). */
export const KeyPlace = Object.freeze({
  CREDENTIAL_STORE: 'credential_store',
  PROTECTED_FILE: 'protected_file',
  SESSION_ONLY: 'session_only',
});

/** Where to keep the key when the OS store refuses it (VFS-28 R2). */
export const KeyFallback = Object.freeze({
  PROTECTED_FILE: 'protected_file',
  SESSION_ONLY: 'session_only',
});

// VFS-55: «Qué puede leer la IA». What the scope says of a folder (R7a), what the scope file
// holds, and the document types it can narrow to (vfs-content `ai_scope::TYPE_GROUPS`).
export const FolderState = Object.freeze({
  OUT: 'out', INCLUDED: 'included', EXCLUDED: 'excluded', INHERITED: 'inherited',
});
export const ScopeFile = Object.freeze({ EMPTY: 'empty', CHOSEN: 'chosen', UNREADABLE: 'unreadable' });
export const ScopeType = Object.freeze({
  PDF: 'pdf', WORD: 'word', EXCEL: 'excel', POWERPOINT: 'powerpoint', TEXT: 'text',
  OPENDOCUMENT: 'opendocument', RTF: 'rtf',
});

/** A project page «Acerca de» opens; the shell holds the addresses (VFS-45 R6). */
export const ProjectPage = Object.freeze({ SOURCE: 'source', LICENSE: 'license' });
