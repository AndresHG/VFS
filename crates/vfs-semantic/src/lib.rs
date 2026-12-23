//! Search by meaning for VFS (VFS-29): `vectors.db` beside `content.db`, the embedding run
//! over its chunks, and the client of the local embedding worker.
//!
//! Nothing here runs, and no file is created, unless the caller turns meaning search on
//! (R15). The model itself runs in the `vfs-embed` worker process (feature `embedder`), so the
//! app links neither ONNX Runtime nor the tokenizer (R16).

pub mod client;
pub mod engine;
#[cfg(feature = "embedder")]
mod graph;
pub mod install;
#[cfg(feature = "embedder")]
mod pieces;
pub mod protocol;
pub mod quant;
pub mod related;
pub mod search;
pub mod service;
pub mod store;
pub mod worker;

pub use engine::{run, EmbedError, Embedder, Progress, RunOptions, RunSummary};

/// An embedding model and how VFS uses it; a vector set is kept per (provider, name, dim)
/// (R6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelId {
    pub provider: &'static str,
    pub name: &'static str,
    pub dim: usize,
    /// Prefixes the model expects before a search query and before a document passage.
    pub query_prefix: &'static str,
    pub doc_prefix: &'static str,
    /// Tokens kept per text; a VFS chunk is about 420–440 (29b).
    pub max_tokens: usize,
    /// Files in the model folder: the model as downloaded, and what the worker's first start
    /// makes of it and keeps in its place (VFS-61 R2).
    pub model_file: &'static str,
    pub mapped_file: &'static str,
    pub tokenizer_file: &'static str,
    pub graph: Graph,
    /// Documents are prepared on the graphics card, by a worker of its own; searches use the
    /// processor (VFS-69 R7, R8).
    pub graphics: bool,
}

/// What a model takes and gives besides the tokens of one text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Graph {
    /// One vector per token, averaged here; `mapped_file` is in ONNX Runtime's own format.
    TokenVectors,
    /// The text's vector, as output `sentence_embedding`; `mapped_file` is the ONNX graph with
    /// its 4-bit layers in int8 (VFS-69 D9), and its weights stay in `data_file`.
    Sentence {
        data_file: &'static str,
        /// Inputs for other media, given with no rows of 512 values.
        empty_inputs: &'static [&'static str],
    },
}

/// The local model VFS ships by default (D16): multilingual-e5-small, int8 ONNX (MIT).
pub const LOCAL_MODEL: ModelId = ModelId {
    provider: "local",
    name: "multilingual-e5-small-int8",
    dim: 384,
    query_prefix: "query: ",
    doc_prefix: "passage: ",
    max_tokens: 512,
    model_file: "model.onnx",
    mapped_file: "model.ort",
    tokenizer_file: "tokenizer.json",
    graph: Graph::TokenVectors,
    graphics: false,
};

/// The more precise model a user with a graphics card can choose (VFS-69): EmbeddingGemma 2,
/// 4-bit ONNX (Apache-2.0).
pub const PRECISE_MODEL: ModelId = ModelId {
    provider: "local",
    name: "embeddinggemma-2-q4",
    dim: 768,
    query_prefix: "task: search result | query: ",
    doc_prefix: "title: none | text: ",
    max_tokens: 512,
    model_file: "model_q4.onnx",
    mapped_file: "model_int8.onnx",
    tokenizer_file: "tokenizer.json",
    graph: Graph::Sentence {
        data_file: "model_q4.onnx_data",
        empty_inputs: &["image_features", "video_features", "audio_features"],
    },
    graphics: true,
};

/// The local models a user can choose from, the default first (VFS-69 D7).
pub const MODELS: &[ModelId] = &[LOCAL_MODEL, PRECISE_MODEL];

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("vector store has unknown version {0}")]
    StoreVersion(i64),
    #[error(transparent)]
    Db(#[from] rusqlite::Error),
    #[error(transparent)]
    Content(#[from] vfs_content::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
