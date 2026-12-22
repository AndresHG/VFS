//! The model's tokenizer in a few MB (VFS-61 R1). The `tokenizers` crate reads and runs the
//! model's own `tokenizer.json`, but keeps a Unigram vocabulary as one hash map per byte of its
//! trie: 336 MB for the 250,002 pieces of multilingual-e5-small, more than the model itself
//! (0.22 and 1.0 alike). [`Pieces`] is that vocabulary as one sorted list, plugged into the
//! same crate, whose normalizer, pre-tokenizer and post-processor stay in charge; it only
//! encodes.

use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use tokenizers::models::unigram::UnigramTrainer;
use tokenizers::{
    AddedToken, DecoderWrapper, Model, NormalizerWrapper, PostProcessorWrapper,
    PreTokenizerWrapper, Token, TokenizerImpl, TruncationParams,
};

/// A tokenizer that encodes with [`Pieces`].
pub type PieceTokenizer = TokenizerImpl<
    Pieces,
    NormalizerWrapper,
    PreTokenizerWrapper,
    PostProcessorWrapper,
    DecoderWrapper,
>;

/// What an unknown character costs below the worst piece, as in SentencePiece.
const UNK_PENALTY: f64 = 10.0;

/// A Unigram vocabulary that finds the best split of a text into pieces. The pieces are found
/// by binary search in their sorted list: a double array (the `yada` crate) took 0.8 s of CPU
/// to build at every start.
pub struct Pieces {
    /// The bytes of every piece, one after another in byte order of the pieces.
    bytes: Vec<u8>,
    /// Where each sorted piece starts in `bytes`, and the end of the last.
    starts: Vec<u32>,
    /// Id of each sorted piece.
    ids: Vec<u32>,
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
        let mut ids: Vec<u32> = (0..vocab.len() as u32).collect();
        ids.sort_unstable_by_key(|&id| vocab[id as usize].0.as_bytes());
        let mut bytes = Vec::new();
        let mut starts = vec![0];
        for &id in &ids {
            bytes.extend_from_slice(vocab[id as usize].0.as_bytes());
            starts.push(bytes.len() as u32);
        }
        let min = vocab.iter().map(|v| v.1).fold(f64::INFINITY, f64::min);
        Ok(Pieces {
            bytes,
            starts,
            ids,
            scores: vocab.iter().map(|v| v.1).collect(),
            unk_id,
            unk_score: min - UNK_PENALTY,
        })
    }

    /// The sorted piece at `i`.
    fn piece(&self, i: usize) -> &[u8] {
        &self.bytes[self.starts[i] as usize..self.starts[i + 1] as usize]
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
            for (id, len) in self.prefixes(&text.as_bytes()[start..]) {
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

impl Model for Pieces {
    type Trainer = UnigramTrainer;

    fn tokenize(&self, text: &str) -> tokenizers::Result<Vec<Token>> {
        Ok(self
            .split(text)
            .into_iter()
            .map(|(id, start, end)| Token::new(id, text[start..end].to_string(), (start, end)))
            .collect())
    }

    fn token_to_id(&self, token: &str) -> Option<u32> {
        self.prefixes(token.as_bytes())
            .find(|&(_, len)| len == token.len())
            .map(|(id, _)| id)
    }

    // Only decoding, saving and training need the pieces back, and the worker does none.
    fn id_to_token(&self, _id: u32) -> Option<String> {
        None
    }

    fn get_vocab(&self) -> HashMap<String, u32> {
        HashMap::new()
    }

    fn get_vocab_size(&self) -> usize {
        self.scores.len()
    }

    fn save(&self, _: &Path, _: Option<&str>) -> tokenizers::Result<Vec<PathBuf>> {
        Err("an encode-only vocabulary cannot be saved".into())
    }

    fn get_trainer(&self) -> UnigramTrainer {
        UnigramTrainer::default()
    }
}

/// The parts of `tokenizer.json` that encoding uses.
#[derive(Deserialize)]
struct TokenizerFile {
    added_tokens: Vec<AddedToken>,
    normalizer: Option<NormalizerWrapper>,
    pre_tokenizer: Option<PreTokenizerWrapper>,
    post_processor: Option<PostProcessorWrapper>,
    model: UnigramFile,
}

#[derive(Deserialize)]
struct UnigramFile {
    #[serde(rename = "type")]
    kind: String,
    unk_id: u32,
    #[serde(default)]
    byte_fallback: bool,
    vocab: Vec<(String, f64)>,
}

/// Reads a Unigram `tokenizer.json`, cutting texts at `max_tokens`.
pub fn load(path: &Path, max_tokens: usize) -> Result<PieceTokenizer, String> {
    let file = BufReader::new(File::open(path).map_err(|e| e.to_string())?);
    let t: TokenizerFile = serde_json::from_reader(file).map_err(|e| e.to_string())?;
    if t.model.kind != "Unigram" || t.model.byte_fallback {
        return Err("not a plain Unigram tokenizer".into());
    }
    let mut tok = PieceTokenizer::new(Pieces::new(&t.model.vocab, t.model.unk_id)?);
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
        let ours = Pieces::new(&vocab, 0).unwrap();
        let theirs = Unigram::from(vocab.clone(), Some(0), false).unwrap();
        let letters = ["a", "b", "c", "i", "ó", "n", "▁", "🙂", "z", "中", "́"];
        // Every text of up to four of these letters, and longer ones from a fixed sequence.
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
        for t in &texts {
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
}
