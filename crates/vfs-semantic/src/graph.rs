//! One edit to a downloaded ONNX graph (VFS-69): its 4-bit layers compute in 8-bit integers
//! instead of floats, about a third less processor time for EmbeddingGemma 2 and for
//! the same vectors (`docs/research/embed-review-2026-12.md`). ONNX Runtime reads that only from
//! the graph, a protobuf message, so an attribute is added to those nodes here; everything else
//! is copied as it is.

/// Field numbers of the ONNX messages the edit walks through.
const MODEL_GRAPH: u64 = 7;
const GRAPH_NODE: u64 = 1;
const NODE_OP_TYPE: u64 = 4;
const NODE_ATTRIBUTE: u64 = 5;

const LAYER: &[u8] = b"MatMulNBits";

/// `onnx` with `accuracy_level` 4 (int8) on every 4-bit layer; `None` when it is not a model
/// with such layers.
pub fn int8_layers(onnx: &[u8]) -> Option<Vec<u8>> {
    // AttributeProto: name (1), i (3) and type (20), which is INT (2).
    let mut attribute = Vec::new();
    put(&mut attribute, 1, b"accuracy_level");
    attribute.extend([3 << 3, 4]);
    put_varint(&mut attribute, 20 << 3);
    attribute.push(2);

    let mut layers = 0;
    let out = rewrite(onnx, MODEL_GRAPH, &mut |graph| {
        rewrite(graph, GRAPH_NODE, &mut |node| {
            let mut node = node.to_vec();
            if fields(&node)?.contains(&(NODE_OP_TYPE, LAYER)) {
                layers += 1;
                put(&mut node, NODE_ATTRIBUTE, &attribute);
            }
            Some(node)
        })
    })?;
    (layers > 0).then_some(out)
}

/// `message` with each length-delimited field `number` replaced by what `f` makes of it.
fn rewrite(
    message: &[u8],
    number: u64,
    f: &mut dyn FnMut(&[u8]) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(message.len() + message.len() / 64);
    let mut rest = message;
    while !rest.is_empty() {
        let before = rest;
        let (n, payload) = field(&mut rest)?;
        match payload {
            Some(p) if n == number => put(&mut out, n, &f(p)?),
            _ => out.extend_from_slice(&before[..before.len() - rest.len()]),
        }
    }
    Some(out)
}

/// The length-delimited fields of `message`.
fn fields(message: &[u8]) -> Option<Vec<(u64, &[u8])>> {
    let mut out = Vec::new();
    let mut rest = message;
    while !rest.is_empty() {
        if let (n, Some(p)) = field(&mut rest)? {
            out.push((n, p));
        }
    }
    Some(out)
}

/// Takes one field off the front of `rest`: its number, and its bytes when length-delimited.
fn field<'a>(rest: &mut &'a [u8]) -> Option<(u64, Option<&'a [u8]>)> {
    let tag = varint(rest)?;
    let payload = match tag & 7 {
        0 => {
            varint(rest)?;
            None
        }
        1 => take(rest, 8).map(|_| None)?,
        2 => {
            let len = varint(rest)?;
            Some(take(rest, usize::try_from(len).ok()?)?)
        }
        5 => take(rest, 4).map(|_| None)?,
        _ => return None,
    };
    Some((tag >> 3, payload))
}

fn take<'a>(rest: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (head, tail) = rest.split_at_checked(n)?;
    *rest = tail;
    Some(head)
}

fn varint(rest: &mut &[u8]) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let b = take(rest, 1)?[0];
        v |= u64::from(b & 0x7f) << shift;
        if b < 0x80 {
            return Some(v);
        }
    }
    None
}

fn put(out: &mut Vec<u8>, number: u64, payload: &[u8]) {
    put_varint(out, number << 3 | 2);
    put_varint(out, payload.len() as u64);
    out.extend_from_slice(payload);
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(fields: &[(u64, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for (n, p) in fields {
            put(&mut out, *n, p);
        }
        out
    }

    /// VFS-69 D9: only the 4-bit layers get the attribute, and every other byte stays; a file
    /// without such layers, or cut short, is refused.
    #[test]
    fn marks_the_4_bit_layers_only() {
        let layer = message(&[(1, b"x"), (NODE_OP_TYPE, LAYER)]);
        let other = message(&[(1, &[b'y'; 200]), (NODE_OP_TYPE, b"Add")]);
        let model = |layer: &[u8]| {
            let graph = message(&[(GRAPH_NODE, &other), (GRAPH_NODE, layer), (5, b"weights")]);
            // ir_version, a plain number, comes before the graph.
            let mut m = vec![1 << 3, 10];
            put(&mut m, MODEL_GRAPH, &graph);
            put(&mut m, 8, b"opset");
            m
        };
        let onnx = model(&layer);
        let mut marked = layer.clone();
        marked.extend(b"\x2a\x15\x0a\x0eaccuracy_level\x18\x04\xa0\x01\x02");
        assert_eq!(int8_layers(&onnx), Some(model(&marked)));
        assert_eq!(int8_layers(&onnx[..onnx.len() - 1]), None);
        assert_eq!(int8_layers(&model(&other)), None);
        assert_eq!(int8_layers(b""), None);
    }
}
