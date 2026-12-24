//! The model's tokenizer in a few MB (VFS-61 R1). The `tokenizers` crate reads and runs the
//! model's own `tokenizer.json`, but keeps a Unigram vocabulary as one hash map per byte of its
//! trie: 336 MB for the 250,002 pieces of multilingual-e5-small, more than the model itself
//! (0.22 and 1.0 alike). [`Pieces`] is that vocabulary as one sorted list, plugged into the
//! same crate, whose normalizer, pre-tokenizer and post-processor stay in charge; it only
//! encodes. [`Merges`] does the same for a BPE vocabulary: the 262,144 pieces and 514,906 merges
//! of EmbeddingGemma 2 take 255 MB in the crate's 0.22 and 118 MB in its 1.0 (VFS-69).

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use serde::de::{MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use tokenizers::models::unigram::UnigramTrainer;
use tokenizers::{
    AddedToken, DecoderWrapper, Model, NormalizerWrapper, PostProcessorWrapper,
    PreTokenizerWrapper, Token, TokenizerImpl, TruncationParams,
};

/// A tokenizer that encodes with [`Pieces`] or [`Merges`].
pub type PieceTokenizer = TokenizerImpl<
    Compact,
    NormalizerWrapper,
    PreTokenizerWrapper,
    PostProcessorWrapper,
    DecoderWrapper,
>;

/// What an unknown character costs below the worst piece, as in SentencePiece.
const UNK_PENALTY: f64 = 10.0;

/// The pieces of a vocabulary in byte order, found by binary search: a double array (the
/// `yada` crate) took 0.8 s of CPU to build at every start.
struct Sorted {
    /// The bytes of every piece, one after another in byte order of the pieces.
    bytes: Vec<u8>,
    /// Where each sorted piece starts in `bytes`, and the end of the last.
    starts: Vec<u32>,
    /// Id of each sorted piece.
    ids: Vec<u32>,
}

impl Sorted {
    /// `len` pieces, the bytes and the id of each given by its position.
    fn new<'a>(len: usize, piece: impl Fn(usize) -> (&'a [u8], u32)) -> Sorted {
        let mut order: Vec<u32> = (0..len as u32).collect();
        order.sort_unstable_by_key(|&i| piece(i as usize).0);
        let mut sorted = Sorted {
            bytes: Vec::new(),
            starts: vec![0],
            ids: Vec::with_capacity(len),
        };
        for i in order {
            let (bytes, id) = piece(i as usize);
            sorted.bytes.extend_from_slice(bytes);
            sorted.starts.push(sorted.bytes.len() as u32);
            sorted.ids.push(id);
        }
        sorted
    }

    /// The sorted piece at `i`.
    fn piece(&self, i: usize) -> &[u8] {
        &self.bytes[self.starts[i] as usize..self.starts[i + 1] as usize]
    }

    /// The id of the piece that is exactly `text`.
    fn id(&self, text: &[u8]) -> Option<u32> {
        let i = self.count(0, self.ids.len(), |p| p < text);
        (i < self.ids.len() && self.piece(i) == text).then(|| self.ids[i])
    }

    /// Every piece `text` begins with, shortest first, as `(id, length)`.
    fn prefixes<'a>(&'a self, text: &'a [u8]) -> impl Iterator<Item = (u32, usize)> + 'a {
        // The sorted pieces that share the first `len` bytes of `text`; a piece that is
        // exactly those bytes sorts first.
        let (mut from, mut to) = (0, self.ids.len());
        text.iter()
            .enumerate()
            .map_while(move |(at, &b)| {
                from += self.count(from, to, |p| p[at] < b);
                to = from + self.count(from, to, |p| p[at] == b);
                if from == to {
                    return None;
                }
                let len = at + 1;
                let whole = self.piece(from).len() == len;
                from += whole as usize;
                Some(whole.then(|| (self.ids[from - 1], len)))
            })
            .flatten()
    }

    /// How many sorted pieces of `from..to` satisfy `f`, true for the first ones only.
    fn count(&self, from: usize, to: usize, f: impl Fn(&[u8]) -> bool) -> usize {
        let (mut lo, mut hi) = (from, to);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if f(self.piece(mid)) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo - from
    }
}

/// A Unigram vocabulary that finds the best split of a text into pieces.
pub struct Pieces {
    pieces: Sorted,
    /// Score of each piece, by id.
    scores: Vec<f64>,
    unk_id: u32,
    unk_score: f64,
}

impl Pieces {
    /// `vocab` in id order.
    pub fn new(vocab: &[(String, f64)], unk_id: u32) -> Result<Pieces, String> {
        if unk_id as usize >= vocab.len() {
            return Err("the vocabulary has no unknown piece".into());
        }
        let min = vocab.iter().map(|v| v.1).fold(f64::INFINITY, f64::min);
        Ok(Pieces {
            pieces: Sorted::new(vocab.len(), |i| (vocab[i].0.as_bytes(), i as u32)),
            scores: vocab.iter().map(|v| v.1).collect(),
            unk_id,
            unk_score: min - UNK_PENALTY,
        })
    }

    /// The best split of `text`, as `(id, start, end)`; neighbouring unknown characters are one
    /// piece. The first of two equal splits wins, as in the `tokenizers` crate.
    fn split(&self, text: &str) -> Vec<(u32, usize, usize)> {
        /// The best way to reach a byte position: its last piece and the total score.
        #[derive(Clone, Copy)]
        struct Best {
            id: u32,
            start: usize,
            score: f64,
        }
        fn reach(slot: &mut Option<Best>, id: u32, start: usize, score: f64) {
            if slot.is_none_or(|b| score > b.score) {
                *slot = Some(Best { id, start, score });
            }
        }
        let mut best: Vec<Option<Best>> = vec![None; text.len() + 1];
        for (start, c) in text.char_indices() {
            // Every character ends a piece or an unknown, so each one's start was reached.
            let here = best[start].map_or(0.0, |b| b.score);
            let mut whole_char = false;
            for (id, len) in self.pieces.prefixes(&text.as_bytes()[start..]) {
                let score = here + self.scores[id as usize];
                reach(&mut best[start + len], id, start, score);
                whole_char |= len == c.len_utf8();
            }
            if !whole_char {
                let slot = &mut best[start + c.len_utf8()];
                reach(slot, self.unk_id, start, here + self.unk_score);
            }
        }
        let mut out: Vec<(u32, usize, usize)> = Vec::new();
        let mut end = text.len();
        while let Some(b) = best[end] {
            match out.last_mut() {
                Some(last) if b.id == self.unk_id && last.0 == self.unk_id => last.1 = b.start,
                _ => out.push((b.id, b.start, end)),
            }
            end = b.start;
        }
        out.reverse();
        out
    }
}

/// One merge of a BPE vocabulary: two neighbouring pieces that become one.
struct Merge {
    pair: (u32, u32),
    /// Its place in the merge list; the lowest is applied first.
    rank: u32,
    id: u32,
}

/// A BPE vocabulary: a text starts as its characters, and the best-ranked merge of two
/// neighbours is applied until none is left.
pub struct Merges {
    pieces: Sorted,
    /// By pair.
    merges: Vec<Merge>,
    /// The piece of each byte, for characters the vocabulary lacks.
    byte_ids: Vec<u32>,
}

impl Merges {
    /// `merges` holds the two sides of each merge, one after another, best first.
    fn new(vocab: &Strings, ids: &[u32], merges: &Strings) -> Result<Merges, String> {
        let pieces = Sorted::new(ids.len(), |i| (vocab.get(i), ids[i]));
        let missing = || "the vocabulary lacks a piece its merges use".to_string();
        let byte_ids = (0..=255u8)
            .map(|b| pieces.id(format!("<0x{b:02X}>").as_bytes()))
            .collect::<Option<Vec<u32>>>()
            .ok_or("the vocabulary has no piece for some byte")?;
        let mut list = Vec::with_capacity(merges.len() / 2);
        let mut joined = Vec::new();
        for rank in 0..merges.len() / 2 {
            let (a, b) = (merges.get(2 * rank), merges.get(2 * rank + 1));
            joined.clear();
            joined.extend_from_slice(a);
            joined.extend_from_slice(b);
            list.push(Merge {
                pair: (
                    pieces.id(a).ok_or_else(missing)?,
                    pieces.id(b).ok_or_else(missing)?,
                ),
                rank: rank as u32,
                id: pieces.id(&joined).ok_or_else(missing)?,
            });
        }
        list.sort_unstable_by_key(|m| m.pair);
        Ok(Merges {
            pieces,
            merges: list,
            byte_ids,
        })
    }

    fn merge(&self, a: u32, b: u32) -> Option<&Merge> {
        let i = self.merges.binary_search_by_key(&(a, b), |m| m.pair).ok()?;
        Some(&self.merges[i])
    }

    /// The pieces of `text`, as `(id, start, end)`.
    fn split(&self, text: &str) -> Vec<(u32, usize, usize)> {
        // A piece merged into the one before it has no length left.
        let mut parts: Vec<(u32, usize, usize)> = Vec::with_capacity(text.len());
        for (start, c) in text.char_indices() {
            let end = start + c.len_utf8();
            match self.pieces.id(&text.as_bytes()[start..end]) {
                Some(id) => parts.push((id, start, end)),
                None => parts.extend(
                    (start..end).map(|i| (self.byte_ids[text.as_bytes()[i] as usize], i, i + 1)),
                ),
            }
        }
        let mut next: Vec<usize> = (1..=parts.len()).collect();
        let mut prev: Vec<Option<usize>> = (0..parts.len()).map(|i| i.checked_sub(1)).collect();
        // The best rank first, then the leftmost.
        let mut queue = BinaryHeap::new();
        let offer = |queue: &mut BinaryHeap<_>, parts: &[(u32, usize, usize)], a: usize, b| {
            if let Some(m) = parts
                .get::<usize>(b)
                .and_then(|p| self.merge(parts[a].0, p.0))
            {
                queue.push(Reverse((m.rank, a, m.id)));
            }
        };
        for i in 0..parts.len() {
            offer(&mut queue, &parts, i, i + 1);
        }
        while let Some(Reverse((_, at, id))) = queue.pop() {
            let right = next[at];
            if parts[at].1 == parts[at].2 || right == parts.len() {
                continue;
            }
            // Either side may have been merged since the pair was queued.
            if self.merge(parts[at].0, parts[right].0).map(|m| m.id) != Some(id) {
                continue;
            }
            parts[at] = (id, parts[at].1, parts[right].2);
            parts[right].1 = parts[right].2;
            next[at] = next[right];
            if let Some(p) = prev.get_mut(next[at]) {
                *p = Some(at);
            }
            if let Some(before) = prev[at] {
                offer(&mut queue, &parts, before, at);
            }
            offer(&mut queue, &parts, at, next[at]);
        }
        parts.retain(|p| p.1 < p.2);
        parts
    }
}

/// Either vocabulary, for the `tokenizers` crate.
pub enum Compact {
    Unigram(Pieces),
    Bpe(Merges),
}

impl Model for Compact {
    type Trainer = UnigramTrainer;

    fn tokenize(&self, text: &str) -> tokenizers::Result<Vec<Token>> {
        let split = match self {
            Compact::Unigram(p) => p.split(text),
            Compact::Bpe(m) => m.split(text),
        };
        // The text of a token is only for decoding, and part of a character is not text.
        let value = |start, end| text.get(start..end).unwrap_or_default().to_string();
        Ok(split
            .into_iter()
            .map(|(id, start, end)| Token::new(id, value(start, end), (start, end)))
            .collect())
    }

    fn token_to_id(&self, token: &str) -> Option<u32> {
        match self {
            Compact::Unigram(p) => p.pieces.id(token.as_bytes()),
            Compact::Bpe(m) => m.pieces.id(token.as_bytes()),
        }
    }

    // Only decoding, saving and training need the pieces back, and the worker does none.
    fn id_to_token(&self, _id: u32) -> Option<String> {
        None
    }

    fn get_vocab(&self) -> HashMap<String, u32> {
        HashMap::new()
    }

    fn get_vocab_size(&self) -> usize {
        match self {
            Compact::Unigram(p) => p.pieces.ids.len(),
            Compact::Bpe(m) => m.pieces.ids.len(),
        }
    }

    fn save(&self, _: &Path, _: Option<&str>) -> tokenizers::Result<Vec<PathBuf>> {
        Err("an encode-only vocabulary cannot be saved".into())
    }

    fn get_trainer(&self) -> UnigramTrainer {
        UnigramTrainer::default()
    }
}

/// Many short strings in one buffer: a `String` each would take ten times the memory while a
/// vocabulary loads.
#[derive(Default)]
struct Strings {
    bytes: Vec<u8>,
    ends: Vec<u32>,
}

impl Strings {
    fn push(&mut self, s: &str) {
        self.bytes.extend_from_slice(s.as_bytes());
        self.ends.push(self.bytes.len() as u32);
    }

    fn get(&self, i: usize) -> &[u8] {
        let start = if i == 0 { 0 } else { self.ends[i - 1] };
        &self.bytes[start as usize..self.ends[i] as usize]
    }

    fn len(&self) -> usize {
        self.ends.len()
    }
}

/// The pairs of a BPE model's `merges`, two strings each.
impl<'de> Deserialize<'de> for Strings {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Strings, D::Error> {
        struct Pairs;
        impl<'de> Visitor<'de> for Pairs {
            type Value = Strings;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a list of pairs of pieces")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Strings, A::Error> {
                let mut out = Strings::default();
                while let Some((a, b)) = seq.next_element::<(String, String)>()? {
                    out.push(&a);
                    out.push(&b);
                }
                Ok(out)
            }
        }
        d.deserialize_seq(Pairs)
    }
}

/// `vocab`: a list of scored pieces (Unigram) or a map from piece to id (BPE).
enum Vocab {
    Scored(Vec<(String, f64)>),
    Ids(Strings, Vec<u32>),
}

impl<'de> Deserialize<'de> for Vocab {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Vocab, D::Error> {
        struct Either;
        impl<'de> Visitor<'de> for Either {
            type Value = Vocab;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a vocabulary")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vocab, A::Error> {
                let mut out = Vec::new();
                while let Some(v) = seq.next_element()? {
                    out.push(v);
                }
                Ok(Vocab::Scored(out))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Vocab, A::Error> {
                let (mut pieces, mut ids) = (Strings::default(), Vec::new());
                while let Some((piece, id)) = map.next_entry::<String, u32>()? {
                    pieces.push(&piece);
                    ids.push(id);
                }
                Ok(Vocab::Ids(pieces, ids))
            }
        }
        d.deserialize_any(Either)
    }
}

/// The parts of `tokenizer.json` that encoding uses.
#[derive(Deserialize)]
struct TokenizerFile {
    added_tokens: Vec<AddedToken>,
    normalizer: Option<NormalizerWrapper>,
    pre_tokenizer: Option<PreTokenizerWrapper>,
    post_processor: Option<PostProcessorWrapper>,
    model: ModelFile,
}

#[derive(Deserialize)]
struct ModelFile {
    #[serde(rename = "type")]
    kind: String,
    unk_id: Option<u32>,
    #[serde(default)]
    byte_fallback: bool,
    #[serde(default)]
    ignore_merges: bool,
    continuing_subword_prefix: Option<String>,
    end_of_word_suffix: Option<String>,
    vocab: Vocab,
    #[serde(default)]
    merges: Strings,
}

impl ModelFile {
    fn compact(self) -> Result<Compact, String> {
        match (self.kind.as_str(), &self.vocab, self.unk_id) {
            ("Unigram", Vocab::Scored(vocab), Some(unk)) if !self.byte_fallback => {
                Ok(Compact::Unigram(Pieces::new(vocab, unk)?))
            }
            ("BPE", Vocab::Ids(pieces, ids), _)
                if self.byte_fallback
                    && !self.ignore_merges
                    && self.continuing_subword_prefix.is_none()
                    && self.end_of_word_suffix.is_none() =>
            {
                Ok(Compact::Bpe(Merges::new(pieces, ids, &self.merges)?))
            }
            _ => Err("not a plain Unigram tokenizer, nor a BPE one with a piece per byte".into()),
        }
    }
}

/// Reads a `tokenizer.json`, cutting texts at `max_tokens`.
pub fn load(path: &Path, max_tokens: usize) -> Result<PieceTokenizer, String> {
    let file = BufReader::new(File::open(path).map_err(|e| e.to_string())?);
    let t: TokenizerFile = serde_json::from_reader(file).map_err(|e| e.to_string())?;
    let mut tok = PieceTokenizer::new(t.model.compact()?);
    tok.with_normalizer(t.normalizer)
        .with_pre_tokenizer(t.pre_tokenizer)
        .with_post_processor(t.post_processor);
    tok.add_special_tokens(&t.added_tokens);
    tok.with_truncation(Some(TruncationParams {
        max_length: max_tokens,
        ..Default::default()
    }))
    .map_err(|e| e.to_string())?;
    Ok(tok)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokenizers::models::unigram::Unigram;

    /// Every text of up to four of these letters, and longer ones from a fixed sequence.
    fn texts(letters: &[&str]) -> Vec<String> {
        let mut texts = vec![String::new()];
        for len in 1..=4u32 {
            for mut i in 0..letters.len().pow(len) {
                let mut t = String::new();
                for _ in 0..len {
                    t.push_str(letters[i % letters.len()]);
                    i /= letters.len();
                }
                texts.push(t);
            }
        }
        let mut x = 7usize;
        for _ in 0..200 {
            let mut t = String::new();
            for _ in 0..60 {
                x = (x * 1103515245 + 12345) & 0x7fff_ffff;
                t.push_str(letters[(x >> 16) % letters.len()]);
            }
            texts.push(t);
        }
        texts
    }

    /// VFS-61 AC-1: the same ids and offsets as the `tokenizers` crate's own Unigram, over
    /// texts with ties, accents, unknown characters alone and in a row, and an empty text.
    #[test]
    fn splits_like_the_tokenizers_crate() {
        let vocab: Vec<(String, f64)> = [
            ("<unk>", 0.0),
            ("a", -2.0),
            ("b", -2.0),
            ("ab", -4.0), // ties with a + b
            ("c", -3.0),
            ("abc", -6.5),
            ("ó", -4.0),
            ("ción", -5.0),
            ("ci", -4.5),
            ("n", -2.5),
            ("i", -2.5),
            ("▁", -1.5),
            ("▁a", -2.75),
            ("🙂", -9.0),
        ]
        .map(|(s, x)| (s.to_string(), x))
        .to_vec();
        let ours = Compact::Unigram(Pieces::new(&vocab, 0).unwrap());
        let theirs = Unigram::from(vocab.clone(), Some(0), false).unwrap();
        let letters = ["a", "b", "c", "i", "ó", "n", "▁", "🙂", "z", "中", "́"];
        for t in &texts(&letters) {
            assert_eq!(
                ours.tokenize(t).unwrap(),
                theirs.tokenize(t).unwrap(),
                "{t:?}"
            );
        }
        for (id, (piece, _)) in vocab.iter().enumerate() {
            assert_eq!(ours.token_to_id(piece), Some(id as u32));
        }
        assert_eq!(ours.token_to_id("abca"), None);
        assert!(Pieces::new(&vocab, 99).is_err());
    }

    /// VFS-69 AC-7: the same ids and offsets as the `tokenizers` crate's own BPE, over texts with
    /// merges that compete, repeated letters, characters the vocabulary lacks and an empty text.
    #[test]
    fn merges_like_the_tokenizers_crate() {
        let mut names: Vec<String> = (0..=255u8).map(|b| format!("<0x{b:02X}>")).collect();
        let merges = [
            ("a", "b"),
            ("a", "a"),
            ("b", "c"),
            ("ab", "c"),
            ("▁", "a"),
            ("aa", "aa"),
            ("▁a", "b"),
            ("c", "▁a"),
            ("ó", "n"),
            ("i", "ón"),
        ];
        names.extend(["a", "b", "c", "i", "n", "ó", "▁"].map(String::from));
        for (a, b) in merges {
            names.push(format!("{a}{b}"));
        }
        let json = serde_json::json!({
            "added_tokens": [],
            "model": {
                "type": "BPE",
                "byte_fallback": true,
                "vocab": names.iter().zip(0u32..).collect::<HashMap<_, _>>(),
                "merges": merges,
            },
        });
        let t: TokenizerFile = serde_json::from_str(&json.to_string()).unwrap();
        let ours = t.model.compact().unwrap();
        let theirs: tokenizers::models::bpe::BPE =
            serde_json::from_str(&json["model"].to_string()).unwrap();
        let letters = ["a", "b", "c", "i", "ó", "n", "▁", "🙂", "z"];
        for t in &texts(&letters) {
            let ids = |tokens: Vec<Token>| -> Vec<_> {
                tokens.into_iter().map(|t| (t.id, t.offsets)).collect()
            };
            let (ours, theirs) = (ours.tokenize(t).unwrap(), theirs.tokenize(t).unwrap());
            assert_eq!(ids(ours), ids(theirs), "{t:?}");
        }
    }
}
