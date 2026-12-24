//! Worker side of local embedding (VFS-29 R16): runs in its own process, loads the model once
//! (ONNX Runtime on the CPU, the model's own tokenizer; feature `embedder`), then answers one
//! [`Request`] per line on stdin with unit-length vectors on stdout. Nothing it does reaches
//! the network.
//!
//! Tests start the same binary with `--test-hook=` arguments instead of a model (as the
//! extraction worker's tests do): a fake model whose vectors come from a hash of the text, a
//! worker that never answers, one that allocates without bound. A build without `embedder`
//! runs only those.

use std::io::{BufRead, Write};
use std::path::PathBuf;

use crate::protocol::{Hello, Request, Response, WORKER_VERSION};

/// Test-only behaviours (`--test-hook=<kind>[:<arg>]`); VFS never passes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestHook {
    /// Answer with vectors of this many dimensions derived from each text's hash.
    Fake(usize),
    /// Read requests but never answer.
    Hang,
    /// Allocate and touch memory without bound on the first request.
    Alloc,
    /// Wait this many milliseconds before saying hello, as a slow model load does.
    SlowStart(u64),
    /// Take this many milliseconds per text.
    Slow(u64),
}

/// Command-line options of the worker binary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub model_dir: PathBuf,
    /// Name of the model in the folder; the default one when absent.
    pub model: Option<String>,
    /// Run the model on the graphics card (VFS-69 R7).
    pub graphics: bool,
    pub threads: usize,
    /// Run at normal priority: the worker that embeds search queries, which a user waits on.
    pub foreground: bool,
    pub hooks: Vec<TestHook>,
}

impl Args {
    /// `--model-dir DIR [--model NAME] [--graphics] [--threads N] [--foreground]
    /// [--test-hook=…]`.
    pub fn parse(args: impl Iterator<Item = String>) -> Result<Args, String> {
        let mut a = Args {
            model_dir: PathBuf::new(),
            model: None,
            graphics: false,
            threads: 1,
            foreground: false,
            hooks: Vec::new(),
        };
        let mut it = args;
        while let Some(arg) = it.next() {
            if let Some(h) = arg.strip_prefix("--test-hook=") {
                a.hooks.push(match h.split_once(':') {
                    Some(("fake", dim)) => TestHook::Fake(dim.parse().map_err(|_| "bad fake dim")?),
                    Some(("slow-start", ms)) => {
                        TestHook::SlowStart(ms.parse().map_err(|_| "bad slow-start ms")?)
                    }
                    Some(("slow", ms)) => TestHook::Slow(ms.parse().map_err(|_| "bad slow ms")?),
                    None if h == "hang" => TestHook::Hang,
                    None if h == "alloc" => TestHook::Alloc,
                    _ => return Err(format!("unknown test hook {h}")),
                });
                continue;
            }
            match arg.as_str() {
                "--model-dir" => a.model_dir = it.next().ok_or("--model-dir needs a value")?.into(),
                "--model" => a.model = Some(it.next().ok_or("--model needs a value")?),
                "--graphics" => a.graphics = true,
                "--threads" => {
                    a.threads = it
                        .next()
                        .and_then(|v| v.parse().ok())
                        .filter(|&n| n > 0)
                        .ok_or("--threads needs a positive number")?
                }
                "--foreground" => a.foreground = true,
                other => return Err(format!("unknown argument {other}")),
            }
        }
        if a.model_dir.as_os_str().is_empty() {
            return Err("--model-dir is required".into());
        }
        Ok(a)
    }
}

/// A deterministic unit vector of `dim` values from the hash of `text` (the fake model).
pub fn fake_vector(text: &str, dim: usize) -> Vec<f32> {
    let mut bytes = vec![0u8; dim * 4];
    blake3::Hasher::new()
        .update(text.as_bytes())
        .finalize_xof()
        .fill(&mut bytes);
    let mut v: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| u32::from_le_bytes(*b) as f32 / u32::MAX as f32 - 0.5)
        .collect();
    crate::quant::normalise(&mut v);
    v
}

/// Mean of `len` token vectors of `dim` values each, scaled to unit length.
pub fn mean_pool(hidden: &[f32], len: usize, dim: usize) -> Vec<f32> {
    let mut v = vec![0f32; dim];
    for row in hidden.chunks_exact(dim).take(len) {
        for (acc, x) in v.iter_mut().zip(row) {
            *acc += x;
        }
    }
    crate::quant::normalise(&mut v);
    v
}

#[cfg(feature = "embedder")]
mod onnx {
    use std::path::Path;

    use memmap2::Mmap;
    use ort::environment::Environment;
    use ort::memory::{AllocationDevice, AllocatorType, MemoryInfo, MemoryType};
    use ort::session::builder::{AutoDevicePolicy, GraphOptimizationLevel, SessionBuilder};
    use ort::session::{InMemorySession, Session, SessionInputValue};
    use ort::value::Tensor;

    use crate::pieces::{self, PieceTokenizer};
    use crate::{Graph, ModelId};

    /// Extension of a conversion under way.
    const PART: &str = "part";

    /// The loaded model.
    pub struct Model {
        pub id: ModelId,
        tokenizer: PieceTokenizer,
        session: Loaded,
    }

    enum Loaded {
        Mapped(InMemorySession<'static>),
        File(Session),
    }

    impl Model {
        /// Loads the model and tokenizer files from `dir`. The weights stay in the file, read
        /// through the system's file cache, instead of being copied into memory (VFS-61 R2).
        pub fn load(
            id: ModelId,
            dir: &Path,
            threads: usize,
            graphics: bool,
        ) -> Result<Model, String> {
            let tokenizer = pieces::load(&dir.join(id.tokenizer_file), id.max_tokens)?;
            let env = ort::init().build().map_err(|e| e.to_string())?;
            let mapped = dir.join(id.mapped_file);
            let onnx = dir.join(id.model_file);
            clean_up(dir);
            if !mapped.exists() {
                match id.graph {
                    Graph::TokenVectors => convert(&env, &onnx, &mapped)?,
                    Graph::Sentence { .. } => edit(&onnx, &mapped)?,
                }
            }
            // Again on every start, in case another program held the file open the first time.
            let _ = std::fs::remove_file(&onnx);
            let session = match id.graph {
                Graph::TokenVectors => Loaded::Mapped(map(&env, &mapped, threads)?),
                Graph::Sentence { .. } => Loaded::File(open(&env, &mapped, threads, graphics)?),
            };
            Ok(Model {
                id,
                tokenizer,
                session,
            })
        }

        /// One unit-length vector per text.
        pub fn embed(&mut self, texts: &[String], query: bool) -> Result<Vec<Vec<f32>>, String> {
            let prefix = if query {
                self.id.query_prefix
            } else {
                self.id.doc_prefix
            };
            let mut out = Vec::with_capacity(texts.len());
            for t in texts {
                let enc = self
                    .tokenizer
                    .encode(format!("{prefix}{t}"), true)
                    .map_err(|e| e.to_string())?;
                let mut ids: Vec<i64> = enc.get_ids().iter().map(|&x| x as i64).collect();
                if ids.is_empty() {
                    ids.push(0);
                }
                let n = ids.len();
                let ints = |v: Vec<i64>| {
                    Tensor::from_array(([1usize, n], v))
                        .map(SessionInputValue::from)
                        .map_err(|e| e.to_string())
                };
                let mut inputs = vec![
                    ("input_ids", ints(ids)?),
                    ("attention_mask", ints(vec![1; n])?),
                ];
                match self.id.graph {
                    Graph::TokenVectors => inputs.push(("token_type_ids", ints(vec![0; n])?)),
                    Graph::Sentence { empty_inputs, .. } => {
                        for name in empty_inputs {
                            let none = Tensor::from_array(([0usize, 512], Vec::<f32>::new()))
                                .map_err(|e| e.to_string())?;
                            inputs.push((name, none.into()));
                        }
                    }
                }
                let outputs = match &mut self.session {
                    Loaded::Mapped(s) => s.run(inputs),
                    Loaded::File(s) => s.run(inputs),
                }
                .map_err(|e| e.to_string())?;
                // The text's own vector pools as a single row.
                let (output, rows) = match self.id.graph {
                    Graph::TokenVectors => (&outputs[0], n),
                    Graph::Sentence { .. } => (&outputs["sentence_embedding"], 1),
                };
                let (_, values) = output
                    .try_extract_tensor::<f32>()
                    .map_err(|e| e.to_string())?;
                out.push(super::mean_pool(values, rows, self.id.dim));
            }
            Ok(out)
        }
    }

    /// Session options on the CPU only: ONNX Runtime's automatic device choice hands the graph
    /// to Core ML on macOS, which was twice as slow and took twice the memory here (measured in
    /// 29c).
    fn builder(env: &Environment, threads: usize) -> Result<SessionBuilder, String> {
        let e = |e: ort::Error<_>| e.to_string();
        // Without the arena, memory used by one long text is returned after it.
        let plain = MemoryInfo::new(
            AllocationDevice::CPU,
            0,
            AllocatorType::Device,
            MemoryType::Default,
        )
        .map_err(|e| e.to_string())?;
        SessionBuilder::new(env)
            .map_err(|e| e.to_string())?
            .with_auto_device(AutoDevicePolicy::PreferCPU)
            .map_err(e)?
            // Level 3 adds only layouts tied to this CPU, which a stored model must not hold.
            .with_optimization_level(GraphOptimizationLevel::Level2)
            .map_err(e)?
            .with_intra_threads(threads)
            .map_err(e)?
            .with_inter_threads(1)
            .map_err(e)?
            .with_allocator(plain)
            .map_err(e)?
            .with_memory_pattern(false)
            .map_err(e)
    }

    /// Deletes what conversions killed half way left in `dir`: a file older than a worker's
    /// time to start is no running worker's.
    fn clean_up(dir: &Path) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let old = || e.metadata().ok()?.modified().ok()?.elapsed().ok();
            if e.path().extension().is_some_and(|x| x == PART)
                && old().is_some_and(|age| age > crate::client::HELLO_TIMEOUT)
            {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }

    /// Writes the downloaded `onnx` in ONNX Runtime's own format, the only one it can use in
    /// place from a mapped file. The two are the same size, so only `mapped` is kept.
    fn convert(env: &Environment, onnx: &Path, mapped: &Path) -> Result<(), String> {
        let part = mapped.with_extension(format!("{}.{PART}", std::process::id()));
        let written = builder(env, 1)?
            .with_config_entry("session.save_model_format", "ORT")
            .map_err(|e| e.to_string())?
            .with_optimized_model_path(&part)
            .map_err(|e| e.to_string())?
            .commit_from_file(onnx)
            .map_err(|e| e.to_string())
            .and_then(|_| {
                // Windows only flushes a file open for writing.
                let f = std::fs::File::options().write(true).open(&part);
                f.and_then(|f| f.sync_all()).map_err(|e| e.to_string())?;
                std::fs::rename(&part, mapped).map_err(|e| e.to_string())
            });
        if let Err(e) = written {
            let _ = std::fs::remove_file(&part);
            // Another worker may have finished the same conversion first.
            return if mapped.exists() { Ok(()) } else { Err(e) };
        }
        Ok(())
    }

    /// Writes the downloaded graph `onnx` with its 4-bit layers in int8 as `edited`.
    fn edit(onnx: &Path, edited: &Path) -> Result<(), String> {
        let bytes = std::fs::read(onnx).map_err(|e| e.to_string())?;
        let bytes = crate::graph::int8_layers(&bytes).ok_or("not the model expected")?;
        let part = edited.with_extension(format!("{}.{PART}", std::process::id()));
        std::fs::File::create(&part)
            .and_then(|mut f| {
                std::io::Write::write_all(&mut f, &bytes)?;
                f.sync_all()?;
                drop(f);
                std::fs::rename(&part, edited)
            })
            .map_err(|e| {
                let _ = std::fs::remove_file(&part);
                e.to_string()
            })
    }

    /// Opens a graph whose weights are in a file beside it, on the graphics card or the
    /// processor.
    fn open(
        env: &Environment,
        path: &Path,
        threads: usize,
        graphics: bool,
    ) -> Result<Session, String> {
        let mut builder = if graphics {
            graphics_builder(env, threads)?
        } else {
            builder(env, threads)?
        };
        builder.commit_from_file(path).map_err(|e| {
            // As in `map`; a graphics card that fails says nothing about the file.
            if !graphics {
                let _ = std::fs::remove_file(path);
            }
            e.to_string()
        })
    }

    #[cfg(feature = "graphics")]
    fn graphics_builder(env: &Environment, threads: usize) -> Result<SessionBuilder, String> {
        let card = ort::ep::WebGPU::default().build().error_on_failure();
        SessionBuilder::new(env)
            .map_err(|e| e.to_string())?
            .with_intra_threads(threads)
            .map_err(|e| e.to_string())?
            .with_memory_pattern(false)
            .map_err(|e| e.to_string())?
            .with_execution_providers([card])
            .map_err(|e| e.to_string())
    }

    #[cfg(not(feature = "graphics"))]
    fn graphics_builder(_: &Environment, _: usize) -> Result<SessionBuilder, String> {
        Err("this build cannot use the graphics card (feature `graphics`)".into())
    }

    fn map(
        env: &Environment,
        path: &Path,
        threads: usize,
    ) -> Result<InMemorySession<'static>, String> {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        // SAFETY: VFS writes the file once, under another name, and never changes it in place.
        let bytes = unsafe { Mmap::map(&file) }.map_err(|e| e.to_string())?;
        // The one model lives as long as the worker process.
        let bytes: *mut Mmap = Box::into_raw(Box::new(bytes));
        // SAFETY: a valid pointer, freed below only when no session was made from it.
        builder(env, threads)?
            .commit_from_memory_directly(unsafe { &*bytes })
            .map_err(|e| {
                // Not a model this runtime reads: without it the install is incomplete, and
                // the app downloads the model again. Windows does not delete a mapped file.
                drop(unsafe { Box::from_raw(bytes) });
                let _ = std::fs::remove_file(path);
                e.to_string()
            })
    }
}

enum Backend {
    Fake(usize),
    #[cfg(feature = "embedder")]
    Onnx(Box<onnx::Model>),
}

impl Backend {
    fn dim(&self) -> usize {
        match self {
            Backend::Fake(d) => *d,
            #[cfg(feature = "embedder")]
            Backend::Onnx(m) => m.id.dim,
        }
    }

    fn embed(&mut self, texts: &[String], _query: bool) -> Result<Vec<Vec<f32>>, String> {
        match self {
            Backend::Fake(d) => Ok(texts.iter().map(|t| fake_vector(t, *d)).collect()),
            #[cfg(feature = "embedder")]
            Backend::Onnx(m) => m.embed(texts, _query),
        }
    }
}

fn load(args: &Args) -> Result<Backend, String> {
    if let Some(TestHook::Fake(d)) = args.hooks.iter().find(|h| matches!(h, TestHook::Fake(_))) {
        return Ok(Backend::Fake(*d));
    }
    #[cfg(feature = "embedder")]
    {
        let name = args.model.as_deref().unwrap_or(crate::LOCAL_MODEL.name);
        let id = crate::MODELS.iter().find(|m| m.name == name);
        let id = *id.ok_or_else(|| format!("unknown model {name}"))?;
        onnx::Model::load(id, &args.model_dir, args.threads, args.graphics)
            .map(|m| Backend::Onnx(Box::new(m)))
    }
    #[cfg(not(feature = "embedder"))]
    {
        Err("this build has no model runtime (feature `embedder`)".into())
    }
}

/// Entry point of the `vfs-embed` binary.
pub fn worker_main() {
    let args = match Args::parse(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("vfs-embed: {e}");
            std::process::exit(2);
        }
    };
    if !args.foreground {
        vfs_content::process::enter_low_priority();
    }
    let mut backend = match load(&args) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("vfs-embed: cannot load the model: {e}");
            std::process::exit(3);
        }
    };
    for h in &args.hooks {
        if let TestHook::SlowStart(ms) = h {
            std::thread::sleep(std::time::Duration::from_millis(*ms));
        }
    }
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let hello = Hello {
        version: WORKER_VERSION.to_string(),
        dim: backend.dim(),
        // Not asked in the foreground: on Windows the question itself would slow the searches
        // (VFS-67 R3).
        background: !args.foreground && vfs_content::process::has_low_priority(),
    };
    if writeln!(out, "{}", serde_json::to_string(&hello).expect("hello")).is_err()
        || out.flush().is_err()
    {
        return;
    }
    let mut hoard: Vec<Vec<u8>> = Vec::new();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { return };
        if args.hooks.contains(&TestHook::Hang) {
            continue;
        }
        if args.hooks.contains(&TestHook::Alloc) {
            loop {
                hoard.push(vec![1u8; 64 << 20]);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        let resp = match serde_json::from_str::<Request>(&line) {
            Ok(req) => {
                for h in &args.hooks {
                    if let TestHook::Slow(ms) = h {
                        let ms = ms * req.texts.len() as u64;
                        std::thread::sleep(std::time::Duration::from_millis(ms));
                    }
                }
                match backend.embed(&req.texts, req.query) {
                    Ok(vectors) => Response::Vectors { vectors },
                    Err(message) => Response::Failed { message },
                }
            }
            Err(e) => Response::Failed {
                message: format!("bad request: {e}"),
            },
        };
        let line = serde_json::to_string(&resp).expect("response");
        if writeln!(out, "{line}").is_err() || out.flush().is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Result<Args, String> {
        Args::parse(a.iter().map(|s| s.to_string()))
    }

    /// VFS-29 R16: the worker's arguments; a model folder is required. VFS-69 R7: which model,
    /// and whether on the graphics card.
    #[test]
    fn parses_arguments() {
        let a = args(&["--model-dir", "m", "--threads", "2", "--test-hook=fake:8"]).unwrap();
        assert_eq!(a.model_dir, PathBuf::from("m"));
        assert_eq!(a.threads, 2);
        assert!(!a.foreground);
        assert_eq!(a.hooks, vec![TestHook::Fake(8)]);
        assert!(args(&[]).is_err());
        assert!(args(&["--model-dir", "m", "--threads", "0"]).is_err());
        assert!(args(&["--model-dir", "m", "--test-hook=nope"]).is_err());
        assert!(a.model.is_none() && !a.graphics);
        let a = args(&["--model-dir", "m", "--model", "x", "--graphics"]).unwrap();
        assert!(a.model.as_deref() == Some("x") && a.graphics);
        assert!(args(&["--model-dir", "m", "--model"]).is_err());
    }

    /// VFS-29 R16: pooling averages the token vectors and returns a unit vector; the fake
    /// model is deterministic and unit length.
    #[test]
    fn pooling_and_fake_vectors() {
        let v = mean_pool(&[1.0, 0.0, 3.0, 0.0, 9.0, 9.0], 2, 2);
        assert!((v[0] - 1.0).abs() < 1e-6 && v[1].abs() < 1e-6);
        let f = fake_vector("factura del dentista", 16);
        assert_eq!(f, fake_vector("factura del dentista", 16));
        assert!((f.iter().map(|x| x * x).sum::<f32>() - 1.0).abs() < 1e-5);
        assert_ne!(f, fake_vector("gastos médicos", 16));
    }

    /// VFS-61 AC-5: a converted model that does not load is deleted, so the app downloads the
    /// model again; a download that does not convert is left as it was, with no partial file.
    #[cfg(feature = "embedder")]
    #[test]
    fn a_damaged_model_leaves_the_folder_ready_for_a_retry() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("tokenizer.json"),
            r#"{"added_tokens": [], "model": {"type": "Unigram", "unk_id": 0, "vocab": [["<unk>", 0.0]]}}"#,
        )
        .unwrap();
        let files = || {
            let mut names: Vec<_> = std::fs::read_dir(dir.path())
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };
        // What a conversion killed half way left, and one that may still be running.
        let aged = std::fs::File::create(dir.path().join("model.1.part")).unwrap();
        aged.set_modified(std::time::SystemTime::now() - 2 * crate::client::HELLO_TIMEOUT)
            .unwrap();
        drop(aged);
        std::fs::write(dir.path().join("model.2.part"), b"").unwrap();
        std::fs::write(dir.path().join("model.ort"), b"not a model").unwrap();
        assert!(onnx::Model::load(crate::LOCAL_MODEL, dir.path(), 1, false).is_err());
        assert_eq!(files(), ["model.2.part", "tokenizer.json"]);
        std::fs::remove_file(dir.path().join("model.2.part")).unwrap();

        std::fs::write(dir.path().join("model.onnx"), b"not a model").unwrap();
        assert!(onnx::Model::load(crate::LOCAL_MODEL, dir.path(), 1, false).is_err());
        assert_eq!(files(), ["model.onnx", "tokenizer.json"]);
    }
}
