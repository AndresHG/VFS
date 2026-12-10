//! The `retrieve` tool (VFS-55 R14, R15): the best passages of the archive for one question,
//! asked in up to [`MAX_QUERIES`] phrasings, over the same retrieval the Chat uses, within the
//! AI scope and a budget of characters.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{json, Value};
use vfs_content::{ContentHit, Query, Searcher};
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
/// Reciprocal rank fusion constant, as content search fuses words and meaning (VFS-29 D7).
const RRF_K: f64 = vfs_content::meaning::RRF_K;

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
    #[serde(default)]
    file_ids: Vec<i64>,
    limit: Option<u32>,
    max_chars: Option<usize>,
}

/// A passage of one phrasing's results.
#[derive(Clone)]
struct Candidate {
    file_id: i64,
    ordinal: u32,
    page: Option<u32>,
    path: String,
    title: Option<String>,
}

/// One phrasing's passages, best first: the best passage of each document in document order,
/// then each one's second best, and so on, so one long document cannot fill the list.
fn ranked(hits: &[ContentHit]) -> Vec<Candidate> {
    let depth = hits.iter().map(|h| h.passages.len()).max().unwrap_or(0);
    let mut out = Vec::new();
    for i in 0..depth {
        for h in hits {
            if let Some(p) = h.passages.get(i) {
                out.push(Candidate {
                    file_id: h.id,
                    ordinal: p.ordinal,
                    page: p.page,
                    path: path_of(&h.dir, &h.name),
                    title: h.title.clone(),
                });
            }
        }
    }
    out
}

/// Fuses the phrasings' lists by reciprocal rank: a passage found by several phrasings rises,
/// and each passage appears once. Ties keep first-seen order.
fn fuse(lists: Vec<Vec<Candidate>>) -> Vec<(Candidate, f64)> {
    let mut by_key: HashMap<(i64, u32), usize> = HashMap::new();
    let mut fused: Vec<(Candidate, f64)> = Vec::new();
    for list in lists {
        for (rank, c) in list.into_iter().enumerate() {
            let add = 1.0 / (RRF_K + rank as f64 + 1.0);
            match by_key.get(&(c.file_id, c.ordinal)) {
                Some(&i) => fused[i].1 += add,
                None => {
                    by_key.insert((c.file_id, c.ordinal), fused.len());
                    fused.push((c, add));
                }
            }
        }
    }
    fused.sort_by(|a, b| b.1.total_cmp(&a.1));
    fused
}

impl Archive {
    pub(super) fn retrieve(&mut self, a: RetrieveArgs) -> Result<Value, String> {
        let mut queries: Vec<String> = a.query.into_iter().chain(a.queries).collect();
        queries.retain(|q| !q.trim().is_empty());
        queries.dedup();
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
        // VFS-55 R3: a hidden document is left out as an unknown one.
        let mut file_ids = Vec::new();
        for id in a.file_ids {
            if ai
                .as_ref()
                .map_or(Ok(true), |ai| s.is_visible(id, ai))
                .map_err(fail)?
            {
                file_ids.push(id);
            }
        }
        let mut lists = Vec::new();
        for q in &queries {
            let query = Query::Text(q.clone());
            let hits = if file_ids.is_empty() {
                s.retrieve_in(&query, &filters, ai.as_ref(), DOCS_PER_QUERY, 0)
                    .map_err(fail)?
                    .hits
            } else {
                let mut hits = Vec::new();
                for &id in &file_ids {
                    hits.extend(
                        s.retrieve_file(&query, id, limit as u32)
                            .map_err(fail)?
                            .hits,
                    );
                }
                hits
            };
            lists.push(ranked(&hits));
        }
        passages(&s, fuse(lists), limit, budget)
    }
}

/// The fused passages with their text, up to `limit` and `budget` characters; the first one is
/// cut to the budget when it alone is longer.
fn passages(
    s: &Searcher,
    fused: Vec<(Candidate, f64)>,
    limit: usize,
    budget: usize,
) -> Result<Value, String> {
    let mut out = Vec::new();
    let mut chars = 0usize;
    let mut truncated = false;
    for (c, score) in fused {
        if out.len() == limit {
            truncated = true;
            break;
        }
        let Some(t) = s
            .passage_text(c.file_id, c.ordinal, 0, 0)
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
            "file_id": c.file_id,
            "ordinal": c.ordinal,
            "page": c.page,
            "path": c.path,
            "title": c.title,
            "score": (score * 10_000.0).round() / 10_000.0,
            "text": text,
        }));
    }
    Ok(json!({"passages": out, "chars": chars, "truncated": truncated}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(file_id: i64, ordinal: u32) -> Candidate {
        Candidate {
            file_id,
            ordinal,
            page: None,
            path: String::new(),
            title: None,
        }
    }

    /// VFS-55 AC-12 (R15): a passage found by two phrasings comes once, ahead of passages
    /// found by one.
    #[test]
    fn phrasings_fuse_without_duplicates() {
        let fused = fuse(vec![
            vec![cand(1, 0), cand(2, 0)],
            vec![cand(2, 0), cand(3, 1)],
        ]);
        let keys: Vec<(i64, u32)> = fused.iter().map(|(c, _)| (c.file_id, c.ordinal)).collect();
        assert_eq!(keys, [(2, 0), (1, 0), (3, 1)]);
    }
}
