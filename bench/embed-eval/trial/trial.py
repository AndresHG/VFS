"""Temporary: the VFS-29 trial of EmbeddingGemma 2 on Windows, beside the shipped model.

    trial.py prepare DIR            download both models, build the int8-arithmetic Gemma
    trial.py worker DIR EXE         the shipped worker: memory, CPU, vectors
    trial.py compare DIR            cosine of DIR's vectors with the Mac's (reference.npz)
    trial.py record DIR             write reference.npz from DIR's vectors
"""

import gzip, json, shutil, subprocess, sys, time
from pathlib import Path

import numpy as np

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import models  # noqa: E402

GEMMA, E5 = "embeddinggemma-2-q4", "e5-small-int8"
DIMS = {"e5": 384, "gemma": 768}


def texts():
    with gzip.open(HERE.parent / "timing_sample.jsonl.gz", "rt", encoding="utf-8") as f:
        rows = [json.loads(line)["text"] for line in f]
    return [t for t in rows if len(t) >= 1800][:40]


def prepare(d):
    import onnx
    from tokenizers import Tokenizer

    d.mkdir(parents=True, exist_ok=True)
    (d / "e5").mkdir(exist_ok=True)
    e5, _ = models.fetch(E5)
    shutil.copyfile(e5[0], d / "e5.onnx")
    shutil.copyfile(e5[0], d / "e5" / "model.onnx")
    shutil.copyfile(e5[1], d / "e5" / "tokenizer.json")
    g, _ = models.fetch(GEMMA)
    shutil.copyfile(g[2], d / "model_q4.onnx_data")
    m = onnx.load(g[0], load_external_data=False)
    n = 0
    for node in m.graph.node:
        if node.op_type == "MatMulNBits":
            kept = [a for a in node.attribute if a.name != "accuracy_level"]
            del node.attribute[:]
            node.attribute.extend(kept + [onnx.helper.make_attribute("accuracy_level", 4)])
            n += 1
    onnx.save(m, d / "gemma.onnx")
    print("MatMulNBits nodes set:", n)
    for name, key, path in (("e5", E5, e5[1]), ("gemma", GEMMA, g[1])):
        tok = Tokenizer.from_file(path)
        tok.no_padding()
        tok.enable_truncation(models.MAX_TOKENS)
        doc = models.MODELS[key]["prefix"][1]
        lines = [" ".join(map(str, tok.encode(doc + t).ids)) for t in texts()]
        (d / f"{name}.ids").write_text("\n".join(lines) + "\n")


def worker(d, exe):
    import psutil

    p = subprocess.Popen([exe, "--model-dir", str(d / "e5"), "--threads", "2"],
                         stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    print("hello", p.stdout.readline().decode().strip())
    ps = psutil.Process(p.pid)

    def ask(ts):
        p.stdin.write(json.dumps({"texts": ts, "query": False}).encode() + b"\n")
        p.stdin.flush()
        return json.loads(p.stdout.readline())["vectors"]

    ts = texts()
    ask(ts[:1])
    c0, t0, out = sum(ps.cpu_times()[:2]), time.perf_counter(), []
    for t in ts:
        out += ask([t])
    wall, cpu = time.perf_counter() - t0, sum(ps.cpu_times()[:2]) - c0
    m = ps.memory_full_info() if sys.platform == "win32" else ps.memory_info()
    print(f"shipped worker, 2 threads: wall {wall * 1e3 / len(ts):.0f} ms, cpu {cpu * 1e3 / len(ts):.0f} ms per text;",
          {k: v >> 20 for k, v in m._asdict().items() if v > 1 << 20}, "MB")
    if sys.platform == "darwin":
        print(subprocess.run(["footprint", str(p.pid)], capture_output=True, text=True).stdout.split("\n")[1])
    p.stdin.close()
    p.wait(20)
    np.asarray(out, np.float32).tofile(d / "e5-worker.f32")


def vectors(d):
    out = {}
    for f in sorted(d.glob("*.f32")):
        v = np.fromfile(f, np.float32).reshape(-1, DIMS[f.stem.split("-")[0]])
        out[f.stem] = v / np.linalg.norm(v, axis=1, keepdims=True)
    return out


def compare(d):
    ref = np.load(HERE / "reference.npz")
    for name, v in vectors(d).items():
        r = ref[name.split("-")[0]][:len(v)]
        cos = (v * r).sum(1) / np.linalg.norm(r, axis=1)
        # The five nearest texts of each text: does a different machine rank them the same?
        def near(x):
            s = x @ x.T
            np.fill_diagonal(s, -1)
            return np.argsort(-s, axis=1)[:, :5]
        same = np.mean([len(set(a) & set(b)) / 5 for a, b in zip(near(v), near(r))])
        print(f"{name}: cosine with the Mac min {cos.min():.4f} mean {cos.mean():.4f}; same 5 nearest {same:.0%}")


def record(d):
    v = vectors(d)
    np.savez_compressed(HERE / "reference.npz", e5=v["e5-cpu"], gemma=v["gemma-cpu"])


if __name__ == "__main__":
    a = sys.argv
    {"prepare": prepare, "worker": worker, "compare": compare, "record": record}[a[1]](Path(a[2]), *a[3:])
