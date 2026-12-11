//! The `retrieve` tool (VFS-55 R14, R15): the best passages of the archive for one question,
//! asked in up to [`MAX_QUERIES`] phrasings, over the same retrieval the Chat uses, within the
//! AI scope and a budget of characters.

use serde::Deserialize;
use serde_json::{json, Value};
use vfs_content::meaning::rrf_scored;
use vfs_content::{passage_order, ContentHit, Query, Searcher};
use vfs_core::{FileKind, SearchFilters};

use super::{dates, path_of, Archive};

/// Phrasings of one question a call may send.
pub(super) const MAX_QUERIES: usize = 4;
/// Most passages per call, and the default.
pub(super) const MAX_PASSAGES: u32 = 30;
const DEFAULT_PASSAGES: u32 = 10;
/// Default budget of passage text per call, in characters: about 3,000 tokens.
const DEFAULT_CHARS: usize = 12_000;
/// Documents each phrasing retrieves before its passages are ranked.
const DOCS_PER_QUERY: u32 = 20;
/// Documents one call may name in `file_ids`: each is read once per phrasing.
pub(super) const MAX_FILE_IDS: usize = 20;

#[derive(Deserialize)]
pub(super) struct RetrieveArgs {
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    queries: Vec<String>,
    #[serde(default)]
    kinds: Vec<FileKind>,
    folder: Option<String>,
    modified_from: Option<String>,
    modified_to: Option<String>,
    file_ids: Option<Vec<i64>>,
    limit: Option<u32>,
    max_chars: Option<usize>,
}

/// Where a passage came from, to describe it.
struct Origin {
    page: Option<u32>,
    path: String,
    title: Option<String>,
}

/// A passage: its document and chunk.
type Key = (i64, u32);

/// One phrasing's passages in the Chat's order ([`passage_order`]), recording where each
/// came from.
fn ranked(hits: &[ContentHit], origins: &mut std::collections::HashMap<Key, Origin>) -> Vec<Key> {
    passage_order(hits, usize::MAX)
        .into_iter()
        .map(|(h, p)| {
            origins.entry((h.id, p.ordinal)).or_insert_with(|| Origin {
                page: p.page,
                path: path_of(&h.dir, &h.name),
                title: h.title.clone(),
            });
            (h.id, p.ordinal)
        })
        .collect()
}

impl Archive {
    pub(super) fn retrieve(&mut self, a: RetrieveArgs) -> Result<Value, String> {
        let mut queries: Vec<String> = Vec::new();
        for q in a.query.into_iter().chain(a.queries) {
            if !q.trim().is_empty() && !queries.contains(&q) {
                queries.push(q);
            }
        }
        if queries.is_empty() {
            return Err("give query or queries".into());
        }
        if queries.len() > MAX_QUERIES {
            return Err(format!("at most {MAX_QUERIES} queries"));
        }
        let (modified_from, modified_to) = dates(&a.modified_from, &a.modified_to)?;
        let filters = SearchFilters {
            kinds: a.kinds,
            folder: a.folder,
            modified_from,
            modified_to,
            ..SearchFilters::default()
        };
        let limit = a.limit.unwrap_or(DEFAULT_PASSAGES).clamp(1, MAX_PASSAGES) as usize;
        let budget = a.max_chars.unwrap_or(DEFAULT_CHARS).max(1);
        let s = self.searcher()?;
        let ai = self.ai_scope()?;
        let fail = |e: vfs_content::Error| format!("the search failed: {e}");
        // VFS-55 R3: a hidden document is left out as an unknown one; with only hidden or
        // unknown ids there is nothing to search, never the whole archive (R15).
        let file_ids = match a.file_ids {
            None => None,
            Some(ids) if ids.len() > MAX_FILE_IDS => {
                return Err(format!("at most {MAX_FILE_IDS} file_ids"))
            }
            Some(ids) => {
                let mut visible = Vec::new();
                for id in ids {
                    if ai
                        .as_ref()
                        .map_or(Ok(true), |ai| s.is_visible(id, ai))
                        .map_err(fail)?
                    {
                        visible.push(id);
                    }
                }
                Some(visible)
            }
        };
        let mut origins = std::collections::HashMap::new();
        let mut lists = Vec::new();
        for q in &queries {
            let query = Query::Text(q.clone());
            let hits = match &file_ids {
                None => {
                    s.retrieve_in(&query, &filters, ai.as_ref(), DOCS_PER_QUERY, 0)
                        .map_err(fail)?
                        .hits
                }
                Some(ids) => {
                    let mut hits = Vec::new();
                    for &id in ids {
                        hits.extend(
                            s.retrieve_file(&query, id, limit as u32)
                                .map_err(fail)?
                                .hits,
                        );
                    }
                    hits
                }
            };
            lists.push(ranked(&hits, &mut origins));
        }
        let views: Vec<&[Key]> = lists.iter().map(Vec::as_slice).collect();
        passages(&s, rrf_scored(&views), &origins, limit, budget)
    }
}

/// The fused passages with their text, up to `limit` and `budget` characters; the first one is
/// cut to the budget when it alone is longer.
fn passages(
    s: &Searcher,
    fused: Vec<(Key, f64)>,
    origins: &std::collections::HashMap<Key, Origin>,
    limit: usize,
    budget: usize,
) -> Result<Value, String> {
    let mut out = Vec::new();
    let mut chars = 0usize;
    let mut truncated = false;
    for ((file_id, ordinal), score) in fused {
        let c = &origins[&(file_id, ordinal)];
        if out.len() == limit {
            truncated = true;
            break;
        }
        let Some(t) = s
            .passage_text(file_id, ordinal, 0, 0)
            .map_err(|e| format!("the passage could not be read: {e}"))?
        else {
            continue;
        };
        let n = t.text.chars().count();
        let text = if chars + n <= budget {
            t.text
        } else if out.is_empty() {
            truncated = true;
            t.text.chars().take(budget).collect()
        } else {
            truncated = true;
            break;
        };
        chars += text.chars().count();
        out.push(json!({
            "file_id": file_id,
            "ordinal": ordinal,
            "page": c.page,
            "path": c.path,
            "title": c.title,
            "score": (score * 10_000.0).round() / 10_000.0,
            "text": text,
        }));
    }
    Ok(json!({"passages": out, "chars": chars, "truncated": truncated}))
}
