//! Keeps the frontend's closed sets (`apps/desktop/ui/contract.js`) in step with the Rust
//! enums whose serde values cross the IPC boundary (VFS-1 X1, AC-12): a variant added,
//! renamed or removed on either side fails here.

use std::collections::BTreeMap;

use serde::Serialize;
use vfs_bookmarks::{BookmarkRoot, Browser, ReadState, SortOrder, Source, SourceHit};
use vfs_content::indexer::StopReason as ContentStop;
use vfs_content::service::{Phase, WaitKind};
use vfs_content::UnreadReason;
use vfs_core::api::RevealOutcome;
use vfs_core::{
    DriveKind, Error, FileKind, IndexerState, LinkKind, MatchKind, RootStatus, Scope,
    SuggestionKind, TruncatedBy, UnreadableReason,
};
use vfs_desktop_lib::ai;

/// `export const Name = Object.freeze({ KEY: 'value', ... });` of contract.js, as
/// name -> values in source order.
fn js_sets(src: &str) -> BTreeMap<String, Vec<String>> {
    let mut sets = BTreeMap::new();
    for chunk in src.split("export const ").skip(1) {
        let Some((name, rest)) = chunk.split_once(" = Object.freeze({") else {
            continue;
        };
        let body = &rest[..rest.find("})").expect("unclosed set")];
        let values = body
            .split('\'')
            .skip(1)
            .step_by(2)
            .map(str::to_string)
            .collect();
        sets.insert(name.trim().to_string(), values);
    }
    sets
}

fn serde_names<T: Serialize>(all: &[T]) -> Vec<String> {
    all.iter()
        .map(|v| match serde_json::to_value(v).unwrap() {
            serde_json::Value::String(s) => s,
            other => panic!("not a string enum: {other}"),
        })
        .collect()
}

/// The match arms have no wildcard, so a new variant stops this from compiling until it is
/// listed here (and then in contract.js).
fn all_file_kinds() -> Vec<FileKind> {
    use FileKind::*;
    let all = vec![Other, Document, Photo, Video, Audio, Folder];
    for k in &all {
        match k {
            Other | Document | Photo | Video | Audio | Folder => {}
        }
    }
    all
}

fn all_root_statuses() -> Vec<RootStatus> {
    use RootStatus::*;
    let all = vec![Pending, Scanning, Ready, Unavailable, Removing];
    for s in &all {
        match s {
            Pending | Scanning | Ready | Unavailable | Removing => {}
        }
    }
    all
}

fn all_indexer_states() -> Vec<IndexerState> {
    use IndexerState::*;
    let all = vec![Idle, Scanning, Paused];
    for s in &all {
        match s {
            Idle | Scanning | Paused => {}
        }
    }
    all
}

fn all_truncations() -> Vec<TruncatedBy> {
    use TruncatedBy::*;
    let all = vec![Cap, Deadline];
    for t in &all {
        match t {
            Cap | Deadline => {}
        }
    }
    all
}

fn all_match_kinds() -> Vec<MatchKind> {
    use MatchKind::*;
    let all = vec![Name, Path, Fuzzy, Target];
    for m in &all {
        match m {
            Name | Path | Fuzzy | Target => {}
        }
    }
    all
}

fn all_link_kinds() -> Vec<LinkKind> {
    use LinkKind::*;
    let all = vec![Shortcut, Internet, Symlink];
    for k in &all {
        match k {
            Shortcut | Internet | Symlink => {}
        }
    }
    all
}

fn all_unreadable_reasons() -> Vec<UnreadableReason> {
    use UnreadableReason::*;
    let all = vec![NoPermission, Unavailable, CloudOnly, DiskError];
    for r in &all {
        match r {
            NoPermission | Unavailable | CloudOnly | DiskError => {}
        }
    }
    all
}

fn all_drive_kinds() -> Vec<DriveKind> {
    use DriveKind::*;
    let all = vec![Local, Network, Removable, Unknown];
    for d in &all {
        match d {
            Local | Network | Removable | Unknown => {}
        }
    }
    all
}

fn all_reveal_outcomes() -> Vec<RevealOutcome> {
    use RevealOutcome::*;
    let all = vec![Revealed, OpenedParent];
    for r in &all {
        match r {
            Revealed | OpenedParent => {}
        }
    }
    all
}

fn all_sources() -> Vec<Source> {
    use Source::*;
    let all = vec![Files, Bookmarks];
    for s in &all {
        match s {
            Files | Bookmarks => {}
        }
    }
    all
}

fn all_scopes() -> Vec<Scope> {
    use Scope::*;
    let all = vec![All, Names];
    for s in &all {
        match s {
            All | Names => {}
        }
    }
    all
}

fn all_sort_orders() -> Vec<SortOrder> {
    use SortOrder::*;
    let all = vec![Relevance, Newest, Oldest, Name, Size, Source];
    for s in &all {
        match s {
            Relevance | Newest | Oldest | Name | Size | Source => {}
        }
    }
    all
}

fn all_suggestion_kinds() -> Vec<SuggestionKind> {
    use SuggestionKind::*;
    let all = vec![DropFilters, Spelling, DropTerm];
    for k in &all {
        match k {
            DropFilters | Spelling | DropTerm => {}
        }
    }
    all
}

fn all_bookmark_roots() -> Vec<BookmarkRoot> {
    use BookmarkRoot::*;
    let all = vec![Menu, Toolbar, Unfiled, Mobile];
    for r in &all {
        match r {
            Menu | Toolbar | Unfiled | Mobile => {}
        }
    }
    all
}

fn all_browsers() -> Vec<Browser> {
    use Browser::*;
    let all = vec![Firefox, Chrome, Brave];
    for b in &all {
        match b {
            Firefox | Chrome | Brave => {}
        }
    }
    all
}

fn all_read_states() -> Vec<ReadState> {
    use ReadState::*;
    let all = vec![Never, Reading, Ok, FromBackup, NotFound, Failed];
    for r in &all {
        match r {
            Never | Reading | Ok | FromBackup | NotFound | Failed => {}
        }
    }
    all
}

fn all_pattern_reasons() -> Vec<vfs_core::PatternError> {
    use vfs_core::PatternError::*;
    let all = vec![Empty, Separator, NoLiteral, Duplicate];
    for r in &all {
        match r {
            Empty | Separator | NoLiteral | Duplicate => {}
        }
        // The error message the UI reads is the serde name.
        assert_eq!(serde_names(&[*r])[0], r.to_string());
    }
    all
}

fn all_error_codes() -> Vec<String> {
    let all = vec![
        Error::NotFound(String::new()),
        Error::NotADirectory(String::new()),
        Error::OverlappingRoot {
            relation: vfs_core::OverlapRelation::Same,
            existing: String::new(),
        },
        Error::Unavailable(String::new()),
        Error::SchemaTooNew,
        Error::InvalidPattern(vfs_core::PatternError::Empty),
        Error::Db(rusqlite::Error::InvalidQuery),
        Error::Io(std::io::Error::other("x")),
    ];
    for e in &all {
        match e {
            Error::NotFound(_)
            | Error::NotADirectory(_)
            | Error::OverlappingRoot { .. }
            | Error::Unavailable(_)
            | Error::SchemaTooNew
            | Error::InvalidPattern(_)
            | Error::Db(_)
            | Error::Io(_) => {}
        }
    }
    all.iter().map(|e| e.code().to_string()).collect()
}

/// VFS-29: every `phase.kind` of the search by meaning service; the match makes a new variant
/// fail to compile here until it is listed.
fn meaning_phase_kinds() -> Vec<String> {
    use vfs_semantic::service::Phase as M;
    let all = vec![
        M::Off,
        M::Downloading { done: 0, total: 0 },
        M::NoContent,
        M::NoFolders,
        M::Embedding,
        M::Waiting {
            reason: WaitKind::InUse,
        },
        M::Paused,
        M::Finished,
        M::Failed {
            detail: String::new(),
        },
    ];
    for p in &all {
        match p {
            M::Off
            | M::Downloading { .. }
            | M::NoContent
            | M::NoFolders
            | M::Embedding
            | M::Waiting { .. }
            | M::Paused
            | M::Finished
            | M::Failed { .. } => {}
        }
    }
    all.iter()
        .map(|p| {
            serde_json::to_value(p).unwrap()["kind"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect()
}

/// VFS-29 R13: every `meaning` value of a content search answer.
fn meaning_uses() -> Vec<String> {
    use vfs_content::MeaningUse as U;
    let all = [U::Off, U::Used, U::Unavailable];
    for u in &all {
        match u {
            U::Off | U::Used | U::Unavailable => {}
        }
    }
    serde_names(&all)
}

/// VFS-69 R2, R4: why the more precise model cannot be chosen, or was given up.
fn all_graphics() -> Vec<vfs_desktop_lib::graphics::Graphics> {
    use vfs_desktop_lib::graphics::Graphics::*;
    let all = vec![Usable, Missing, Unsupported];
    for g in &all {
        match g {
            Usable | Missing | Unsupported => {}
        }
    }
    all
}

fn all_refusals() -> Vec<vfs_semantic::service::Refusal> {
    use vfs_semantic::service::Refusal::*;
    let all = vec![Failed, TooSlow];
    for r in &all {
        match r {
            Failed | TooSlow => {}
        }
    }
    all
}

/// `Phase` is tagged by `kind`; the set holds the tags (VFS-27 R8).
fn content_phase_kinds() -> Vec<String> {
    let all = vec![
        Phase::Off,
        Phase::Paused,
        Phase::Checking,
        Phase::Damaged,
        Phase::Reading,
        Phase::Waiting {
            reason: WaitKind::InUse,
        },
        Phase::Finished,
        Phase::Stopped {
            reason: ContentStop::StoreWrite,
            detail: String::new(),
        },
    ];
    for p in &all {
        match p {
            Phase::Off
            | Phase::Paused
            | Phase::Checking
            | Phase::Damaged
            | Phase::Reading
            | Phase::Waiting { .. }
            | Phase::Finished
            | Phase::Stopped { .. } => {}
        }
    }
    all.iter()
        .map(|p| {
            serde_json::to_value(p).unwrap()["kind"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect()
}

fn all_content_waits() -> Vec<WaitKind> {
    let all = vec![
        WaitKind::NameIndexing,
        WaitKind::DiskBusy,
        WaitKind::CpuBusy,
        WaitKind::InUse,
        WaitKind::LowSpace,
    ];
    for w in &all {
        match w {
            WaitKind::NameIndexing
            | WaitKind::DiskBusy
            | WaitKind::CpuBusy
            | WaitKind::InUse
            | WaitKind::LowSpace => {}
        }
    }
    all
}

fn all_content_stops() -> Vec<ContentStop> {
    let all = vec![
        ContentStop::WorkerCannotStart,
        ContentStop::VersionMismatch,
        ContentStop::WorkerUnstable,
        ContentStop::StoreWrite,
        ContentStop::IndexWrite,
    ];
    for r in &all {
        match r {
            ContentStop::WorkerCannotStart
            | ContentStop::VersionMismatch
            | ContentStop::WorkerUnstable
            | ContentStop::StoreWrite
            | ContentStop::IndexWrite => {}
        }
    }
    all
}

fn all_unread_reasons() -> Vec<UnreadReason> {
    let all = vec![
        UnreadReason::Cloud,
        UnreadReason::Scanned,
        UnreadReason::Password,
        UnreadReason::TooLarge,
        UnreadReason::Unsupported,
        UnreadReason::Failed,
    ];
    for r in &all {
        match r {
            UnreadReason::Cloud
            | UnreadReason::Scanned
            | UnreadReason::Password
            | UnreadReason::TooLarge
            | UnreadReason::Unsupported
            | UnreadReason::Failed => {}
        }
    }
    all
}

/// VFS-28: both providers (D1).
fn all_providers() -> Vec<vfs_ai::Provider> {
    let all = vec![vfs_ai::Provider::Anthropic, vfs_ai::Provider::OpenAi];
    for p in &all {
        match p {
            vfs_ai::Provider::Anthropic | vfs_ai::Provider::OpenAi => {}
        }
    }
    all
}

/// VFS-1 X1, AC-12: every set of contract.js equals the serde values of its Rust enum, and
/// contract.js has no set this test does not check (besides the UI's own `UiErrorCode`).
/// VFS-38 R14: `Scope` is checked like VFS-6 AC-11's `Source`. VFS-45 R6: `ProjectPage`.
#[test]
fn contract_js_matches_the_rust_enums() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../ui/contract.js");
    let sets = js_sets(&std::fs::read_to_string(path).unwrap());
    let expected: BTreeMap<String, Vec<String>> = [
        ("FileKind", serde_names(&all_file_kinds())),
        ("RootStatus", serde_names(&all_root_statuses())),
        ("IndexerState", serde_names(&all_indexer_states())),
        ("TruncatedBy", serde_names(&all_truncations())),
        ("MatchKind", serde_names(&all_match_kinds())),
        ("LinkKind", serde_names(&all_link_kinds())),
        ("DriveKind", serde_names(&all_drive_kinds())),
        ("UnreadableReason", serde_names(&all_unreadable_reasons())),
        ("RevealOutcome", serde_names(&all_reveal_outcomes())),
        ("ErrorCode", all_error_codes()),
        ("Source", serde_names(&all_sources())),
        ("BookmarkRoot", serde_names(&all_bookmark_roots())),
        ("Browser", serde_names(&all_browsers())),
        ("ReadState", serde_names(&all_read_states())),
        ("SuggestionKind", serde_names(&all_suggestion_kinds())),
        ("SortOrder", serde_names(&all_sort_orders())),
        ("PatternReason", serde_names(&all_pattern_reasons())),
        ("Scope", serde_names(&all_scopes())),
        ("ContentPhase", content_phase_kinds()),
        ("MeaningPhase", meaning_phase_kinds()),
        ("MeaningUse", meaning_uses()),
        (
            "MeaningModel",
            vfs_semantic::MODELS.iter().map(|m| m.name.into()).collect(),
        ),
        ("Refusal", serde_names(&all_refusals())),
        ("Graphics", serde_names(&all_graphics())),
        ("ContentWait", serde_names(&all_content_waits())),
        ("ContentStop", serde_names(&all_content_stops())),
        ("UnreadReason", serde_names(&all_unread_reasons())),
        ("Provider", serde_names(&all_providers())),
        ("AiErrorCode", serde_names(&ai::AiErrorCode::all())),
        ("KeyState", ai::key_states()),
        ("KeyPlace", serde_names(&ai::KeyPlace::all())),
        ("KeyFallback", serde_names(&ai::KeyFallback::all())),
        (
            "FolderState",
            serde_names(&vfs_content::ai_scope::FolderState::ALL),
        ),
        (
            "ScopeFile",
            serde_names(&vfs_desktop_lib::ai_scope::ScopeFile::ALL),
        ),
        (
            "ScopeType",
            vfs_content::ai_scope::TYPE_GROUPS
                .iter()
                .map(|(g, _)| g.to_string())
                .collect(),
        ),
        (
            "ProjectPage",
            serde_names(&vfs_desktop_lib::feedback::ProjectPage::all()),
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    for (name, values) in &expected {
        let mut js = sets
            .get(name)
            .unwrap_or_else(|| panic!("{name} missing"))
            .clone();
        let mut rust = values.clone();
        js.sort();
        rust.sort();
        assert_eq!(js, rust, "{name}");
    }
    let extra: Vec<&String> = sets
        .keys()
        .filter(|k| !expected.contains_key(*k) && *k != "UiErrorCode")
        .collect();
    assert!(extra.is_empty(), "unchecked sets in contract.js: {extra:?}");
}

/// VFS-6 AC-11: the `source` tag of a result is spelled like the `Source` it comes from, so
/// the UI tells results apart with the one `Source` set.
#[test]
fn source_hit_tags_are_the_source_values() {
    let file = SourceHit::Files(vfs_core::SearchHit {
        id: 1,
        name: "a".into(),
        dir: "/d".into(),
        kind: FileKind::Other,
        size: 0,
        modified: 0,
        matched: MatchKind::Name,
        is_dir: false,
        copies: Vec::new(),
        link: None,
        cloud_only: false,
    });
    let mark = SourceHit::Bookmarks(vfs_bookmarks::BookmarkHit {
        id: 2,
        is_folder: false,
        title: "t".into(),
        url: "https://x.es/".into(),
        root: BookmarkRoot::Menu,
        folder: vec!["Recetas".into()],
        browser: Browser::Chrome,
        also_in: vec![Browser::Brave],
        profile: None,
        added: 3,
        matched: MatchKind::Path,
        openable: true,
    });
    for hit in [file, mark] {
        let v = serde_json::to_value(&hit).unwrap();
        assert_eq!(v["source"], serde_json::to_value(hit.source()).unwrap());
    }
}
