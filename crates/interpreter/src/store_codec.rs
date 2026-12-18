//! Encoding 5: durable `.oo/` objects as n/ text inside a store frame.
//!
//! The frame lives **outside** the value (O31). Two literals are legal only
//! inside it:
//!
//! * (c-1) `~%Name:` system-axis keys — reconstructed onto `ComboVal.system`.
//!   Ordinary eval still mints ⊥ `#system_reserved` (G3 / L2-60 / L2-61).
//! * (c-2) `~%__nlang_effect:` — a store-only system key the decoder strips
//!   and applies to the effect **slot**. It is never left as a value field,
//!   so it cannot move a CAID. Combos that already carry hashed `%effect`
//!   meta (O61 materialize) print that field and do not use this tag.
//!
//! Reading is decoding, not evaluation (O35): the body is parsed to an AST
//! and walked into `Value` / `Commit`. One parser, one reconstruction.

use crate::value::{
    BlurCause, BlurDetail, BottomCause, BottomDetail, CaidVersion, ComboVal, Commit, CommitKind,
    CommitMeta, ContentHash, EffectTag, HashAlgorithm, HorizonParams, MasaRef, ObservationStrategy,
    RefineInfo, Value,
};
use anyhow::{anyhow, Result};
use indexmap::IndexMap;
use nlang_parser::ast::{AtomKind, Expr, ExprKind, Field, FieldKey, Path, Prefix};
use std::sync::Arc;

pub const FRAME: &str = "#nlang/store";

const THUNK: &str = "__nlang_thunk";
const EXPR: &str = "__nlang_expr";
const CLOSURE: &str = "__nlang_closure";
const CONTEXT: &str = "__nlang_context";
const EFFECT: &str = "__nlang_effect";
const CODE: &str = "__nlang_code";
const BOTTOM: &str = "__nlang_bottom";
const BLUR: &str = "__nlang_blur";
const BYTES: &str = "__nlang_bytes";
const RANK: &str = "__nlang_rank";
const REF: &str = "__nlang_ref";
const TOP_CAUSE: &str = "__nlang_top_cause";
const HASH: &str = "__nlang_hash";
/// D116: `within & !without`, both as values on the data axis.
const COMPLEMENT: &str = "__nlang_complement";
/// D112: a root's spread rows, as the sources' canonical spellings. A
/// store-only key like `__nlang_effect`: the decoder takes it off the value.
const SPREADS: &str = "__nlang_spreads";
/// P2e (store form): a record's spreads still waiting for their source.
const PENDING: &str = "__nlang_pending";
/// D114: a closure frame written once per document. One appearance is
/// `{ ~%__nlang_frame: [n, <frame>] }`; every other closure that holds it
/// writes `n`. Rows are sorted after they are written, so a reference may
/// come before its definition: reading collects every definition first.
const FRAME_DEF: &str = "__nlang_frame";

#[derive(Default)]
struct FrameDefs {
    bodies: std::collections::HashMap<usize, Expr>,
    decoded: std::collections::HashMap<usize, Arc<ComboVal>>,
}

#[derive(Default)]
struct FrameTable {
    by_ptr: std::collections::HashMap<usize, usize>,
    by_text: std::collections::HashMap<String, usize>,
    next: usize,
}

thread_local! {
    /// Set when the open store declares an encoding that shares frames.
    static SHARE_FRAMES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static WRITING: std::cell::RefCell<Option<FrameTable>> = const { std::cell::RefCell::new(None) };
    static READING: std::cell::RefCell<FrameDefs> = std::cell::RefCell::new(FrameDefs::default());
}

/// D114: the universe this engine is bound to shares closure frames
/// (encoding 8 and later). Older stores keep one frame per thunk. Set where
/// the engine binds its own store, not where any store is opened: a peer
/// opened later must not change what this universe's working set writes.
pub fn set_share_frames(on: bool) {
    SHARE_FRAMES.with(|c| c.set(on));
}

/// One document's write: frames are numbered within it.
fn document<R>(f: impl FnOnce() -> R) -> R {
    if !SHARE_FRAMES.with(|c| c.get()) {
        return f();
    }
    let outer = WRITING.with(|w| w.replace(Some(FrameTable::default())));
    let r = f();
    WRITING.with(|w| *w.borrow_mut() = outer);
    r
}

fn write_frame(f: &Arc<ComboVal>) -> String {
    if WRITING.with(|w| w.borrow().is_none()) {
        return write_combo(f, 0);
    }
    let ptr = Arc::as_ptr(f) as usize;
    if let Some(n) = WRITING.with(|w| w.borrow().as_ref().and_then(|t| t.by_ptr.get(&ptr).copied())) {
        return n.to_string();
    }
    // Written before it is numbered: frames inside it end first.
    let text = write_combo(f, 0);
    WRITING.with(|w| {
        let mut w = w.borrow_mut();
        let t = w.as_mut().expect("frame table");
        if let Some(&n) = t.by_text.get(&text) {
            t.by_ptr.insert(ptr, n);
            return n.to_string();
        }
        let n = t.next;
        t.next += 1;
        t.by_ptr.insert(ptr, n);
        t.by_text.insert(text.clone(), n);
        format!("{{ ~%{FRAME_DEF}: [{n}, {text}] }}")
    })
}

#[derive(Debug)]
pub enum StoreDocument {
    Value(Value),
    Commit(Commit),
    Staged(ComboVal),
}

pub fn is_framed(bytes: &str) -> bool {
    bytes.trim_start().starts_with(FRAME)
}

pub fn is_framed_bytes(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).ok().is_some_and(is_framed)
}

/// True when the file is a CAS *value* (root / standard root / put_value),
/// not a commit. Encoding 4 values open with `{"Combo":`; encoding 5 values
/// open with `#nlang/store` and not `commit`.
pub fn is_cas_value_object(bytes: &[u8]) -> bool {
    if let Ok(s) = std::str::from_utf8(bytes) {
        let t = s.trim_start();
        if t.starts_with(FRAME) {
            return !t[FRAME.len()..].trim_start().starts_with("commit");
        }
    }
    bytes.starts_with(br#"{"Combo":"#)
}

/// Read a commit object written in either encoding. Encoding 5 is n/;
/// encoding ≤ 4 is the historical serde JSON. The JSON view keeps the old
/// `root.digest` 32-int array so existing probes that look at the commit
/// as JSON keep measuring the same property.
pub fn value_json_view(bytes: &[u8]) -> anyhow::Result<serde_json::Value> {
    if let Ok(s) = std::str::from_utf8(bytes) {
        if is_framed(s) {
            let v = decode_value(s)?;
            return Ok(serde_json::to_value(&v)?);
        }
    }
    Ok(serde_json::from_slice(bytes)?)
}

pub fn object_json_view(bytes: &[u8]) -> anyhow::Result<serde_json::Value> {
    if let Ok(s) = std::str::from_utf8(bytes) {
        if is_framed(s) {
            let rest = s.trim_start();
            if rest[FRAME.len()..].trim_start().starts_with("commit") {
                return commit_json_view(bytes);
            }
            return value_json_view(bytes);
        }
    }
    serde_json::from_slice(bytes).map_err(|e| anyhow::anyhow!("{e}"))
}

pub fn commit_json_view(bytes: &[u8]) -> anyhow::Result<serde_json::Value> {
    if let Ok(s) = std::str::from_utf8(bytes) {
        if is_framed(s) {
            let c = decode_commit(s)?;
            return Ok(serde_json::to_value(&c)?);
        }
    }
    Ok(serde_json::from_slice(bytes)?)
}

/// 64-hex digest of the universe root named by a commit object.
pub fn commit_root_digest_hex(bytes: &[u8]) -> Option<String> {
    let j = commit_json_view(bytes).ok()?;
    hex_of_digest_field(j.get("root")?.get("digest")?)
}

fn hex_of_digest_field(v: &serde_json::Value) -> Option<String> {
    if let Some(s) = v.as_str() {
        return (s.len() == 64).then(|| s.to_string());
    }
    let a = v.as_array()?;
    let hex: String = a
        .iter()
        .map(|b| format!("{:02x}", b.as_u64().unwrap_or(0)))
        .collect();
    (hex.len() == 64).then_some(hex)
}

/// Standard-root digest a root object names, from bytes, without the engine.
pub fn named_standard_digest(bytes: &str) -> Option<String> {
    let i = bytes.find("__nlang_system_digest")?;
    let tail = &bytes[i..];
    // encoding 4: `"Str":"<64 hex>"`   encoding 5: `: "hex"` after the key
    if let Some(j) = tail.find("\"Str\":\"") {
        let hex: String = tail[j + 7..]
            .chars()
            .take_while(|c| c.is_ascii_hexdigit())
            .collect();
        if hex.len() == 64 {
            return Some(hex);
        }
    }
    if let Some(j) = tail.find(": \"") {
        let hex: String = tail[j + 3..]
            .chars()
            .take_while(|c| c.is_ascii_hexdigit())
            .collect();
        if hex.len() == 64 {
            return Some(hex);
        }
    }
    None
}

pub fn encode_value(value: &Value) -> String {
    document(|| format!("{FRAME}\n{}", write_value(value, 0)))
}

pub fn encode_commit(commit: &Commit) -> String {
    format!("{FRAME} commit\n{}", write_commit(commit))
}

/// The n/ body under the commit frame. The value address of a layout-6
/// commit is `content_hash` of this text decoded as a value (§6.2), not a
/// second encoder and not the evaluator.
pub fn commit_body(commit: &Commit) -> String {
    write_commit(commit)
}

pub fn commit_body_as_value(body: &str) -> Result<Value> {
    expr_to_value(&parse_body(body.trim())?)
}

pub fn commit_body_address(body: &str) -> Result<ContentHash> {
    Ok(commit_body_as_value(body)?.content_hash())
}

/// Address of a framed commit file: the body after the first line, which is
/// what `~%Discovery./identify` is applied to.
pub fn commit_document_address(text: &str) -> Result<ContentHash> {
    let body = text.split_once('\n').map(|(_, b)| b).unwrap_or(text);
    commit_body_address(body)
}

pub fn encode_staged(combo: &ComboVal) -> String {
    document(|| format!("{FRAME} staged\n{}", write_combo(combo, 0)))
}

/// Covering predecessors (D50). Empty set is the line `parents:` with no
/// ids — never omitted, never `parent: _` (that spelling is Commit's).
/// Ids are sorted lexicographically before write (Q15: the field is a set).
pub fn encode_savepoint_parents_line(parents: &[String]) -> String {
    let mut ids = parents.to_vec();
    ids.sort();
    ids.dedup();
    if ids.is_empty() {
        "parents:".to_string()
    } else {
        format!("parents: {}", ids.join(" "))
    }
}

/// Same combo body as staged; the kind marks a local savepoint (○), whose
/// identity is the filename, not a CAID. `parents` is a frame line, not a
/// ComboVal field. `commit` is the 64-hex digest of the commit this circle
/// became (D52); omitted when the circle is not a commit event. `ancestor`
/// is the 64-hex digest of the predecessor commit (D55 as used by log /
/// squash / gc). A pre-arc HEAD has no circle, so the edge names the
/// commit itself — not a circle local id. Omitted on the first commit and
/// on every evolve circle. Annotation, not a covering edge; `h1()` must
/// not count it.
pub fn encode_savepoint(
    combo: &ComboVal,
    parents: &[String],
    commit: Option<&str>,
    ancestor: Option<&str>,
    point: Option<&str>,
) -> String {
    let mut frame = encode_savepoint_parents_line(parents);
    if let Some(d) = commit {
        frame.push('\n');
        frame.push_str("commit: ");
        frame.push_str(d);
    }
    if let Some(id) = ancestor {
        frame.push('\n');
        frame.push_str("ancestor: ");
        frame.push_str(id);
    }
    // D80. Absent line means there was no point. Not a guess, and not
    // written on a declaration older than layout=8.
    if let Some(p) = point {
        frame.push('\n');
        frame.push_str("point: ");
        frame.push_str(p);
    }
    document(|| format!("{FRAME} savepoint\n{frame}\n{}", write_combo(combo, 0)))
}

/// Ids listed on the savepoint frame's `parents:` line. `None` if the line
/// is absent (v0.38/v0.39 files). Unsorted input is accepted and re-sorted
/// — `parents` is a set; refusing would make a readable file unloadable.
pub fn parse_savepoint_parents(bytes: &str) -> Option<Vec<String>> {
    let rest = bytes.trim_start();
    let after = rest
        .strip_prefix(FRAME)
        .and_then(|s| s.strip_prefix(" savepoint"))
        .unwrap_or(rest);
    for line in after.lines() {
        let l = line.trim_start();
        if l.starts_with('{') {
            return None;
        }
        if let Some(ids) = l.strip_prefix("parents:") {
            let mut v: Vec<String> = ids.split_whitespace().map(|s| s.to_string()).collect();
            v.sort();
            v.dedup();
            return Some(v);
        }
    }
    None
}

/// 64-hex digest on the `commit:` frame line. `None` if the line is absent
/// (evolve circles, and every ○ from before this arc).
pub fn parse_savepoint_commit(bytes: &str) -> Option<String> {
    let rest = bytes.trim_start();
    let after = rest
        .strip_prefix(FRAME)
        .and_then(|s| s.strip_prefix(" savepoint"))
        .unwrap_or(rest);
    for line in after.lines() {
        let l = line.trim_start();
        if l.starts_with('{') {
            return None;
        }
        if let Some(rest) = l.strip_prefix("commit:") {
            let s = rest.trim();
            let hex = s.rsplit(':').next().unwrap_or(s);
            if hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
                return Some(hex.to_string());
            }
            return None;
        }
    }
    None
}

/// Token on the `ancestor:` frame line. New writes are a 64-hex commit
/// digest; Repair-2 files used a circle local id. `None` if absent
/// (evolve circles, the first commit, and every ○ from before D55).
pub fn parse_savepoint_ancestor(bytes: &str) -> Option<String> {
    let rest = bytes.trim_start();
    let after = rest
        .strip_prefix(FRAME)
        .and_then(|s| s.strip_prefix(" savepoint"))
        .unwrap_or(rest);
    for line in after.lines() {
        let l = line.trim_start();
        if l.starts_with('{') {
            return None;
        }
        if let Some(rest) = l.strip_prefix("ancestor:") {
            return rest.split_whitespace().next().map(|s| s.to_string());
        }
    }
    None
}

/// 64-hex digest on the `point:` frame line (D80). `None` if the line is
/// absent: a layout≤7 circle, or a layout=8 circle written before any commit.
/// Absence is not a point to invent.
pub fn parse_savepoint_point(bytes: &str) -> Option<String> {
    let rest = bytes.trim_start();
    let after = rest
        .strip_prefix(FRAME)
        .and_then(|s| s.strip_prefix(" savepoint"))
        .unwrap_or(rest);
    for line in after.lines() {
        let l = line.trim_start();
        if l.starts_with('{') {
            return None;
        }
        if let Some(rest) = l.strip_prefix("point:") {
            let s = rest.trim();
            if s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
                return Some(s.to_string());
            }
            return None;
        }
    }
    None
}

/// Combo text of a savepoint (after the frame, `parents:`, optional
/// `commit:`, and optional `ancestor:`).
pub fn savepoint_combo_text(bytes: &str) -> &str {
    let rest = bytes.trim_start();
    let after = rest
        .strip_prefix(FRAME)
        .and_then(|s| s.strip_prefix(" savepoint"))
        .unwrap_or(rest);
    skip_savepoint_frame_lines(after)
}

fn skip_savepoint_frame_lines(body: &str) -> &str {
    let mut body = body.trim_start_matches(['\r', '\n', ' ', '\t']);
    loop {
        if body.starts_with('{') {
            return body;
        }
        let Some(nl) = body.find('\n') else {
            return body;
        };
        let line = body[..nl].trim_start();
        if line.starts_with("parents:")
            || line.starts_with("commit:")
            || line.starts_with("ancestor:")
            || line.starts_with("point:")
        {
            body = body[nl + 1..].trim_start_matches(['\r', '\n', ' ', '\t']);
            continue;
        }
        return body;
    }
}

/// One immutable working-set member (D48). Same combo body as staged; the
/// kind marks a delta, not a snapshot. Identity is the filename, not a CAID.
pub fn encode_injection(combo: &ComboVal) -> String {
    document(|| format!("{FRAME} injection\n{}", write_combo(combo, 0)))
}

pub fn decode_document(bytes: &str) -> Result<StoreDocument> {
    let outer = READING.with(|r| std::mem::take(&mut *r.borrow_mut()));
    let out = decode_document_framed(bytes);
    READING.with(|r| *r.borrow_mut() = outer);
    out
}

/// Every frame definition in a document body, by number.
fn collect_frame_defs(e: &Expr, out: &mut std::collections::HashMap<usize, Expr>) {
    match &e.kind {
        ExprKind::Combo { fields, .. } => {
            if let Ok(Some((n, body))) = frame_definition(e) {
                out.insert(n, body.clone());
            }
            for f in fields {
                collect_frame_defs(&f.value, out);
            }
        }
        ExprKind::List(xs) | ExprKind::Tuple(xs) => xs.iter().for_each(|x| collect_frame_defs(x, out)),
        ExprKind::Join(a, b) | ExprKind::Meet(a, b) => {
            collect_frame_defs(a, out);
            collect_frame_defs(b, out);
        }
        _ => {}
    }
}

fn frame_numbered(n: usize) -> Result<Arc<ComboVal>> {
    if let Some(f) = READING.with(|r| r.borrow().decoded.get(&n).cloned()) {
        return Ok(f);
    }
    let body = READING
        .with(|r| r.borrow().bodies.get(&n).cloned())
        .ok_or_else(|| anyhow!("thunk frame {n} has no definition in this document"))?;
    let Value::Combo(c) = expr_to_value(&body)? else {
        anyhow::bail!("thunk frame {n} is not a combo");
    };
    let f = Arc::new(c);
    READING.with(|r| r.borrow_mut().decoded.insert(n, f.clone()));
    Ok(f)
}

fn decode_document_framed(bytes: &str) -> Result<StoreDocument> {
    let rest = bytes.trim_start();
    if !rest.starts_with(FRAME) {
        anyhow::bail!("not a store document");
    }
    let after = &rest[FRAME.len()..];
    let (kind, body) = match after.strip_prefix(" commit") {
        Some(rest) => ("commit", rest),
        None => match after.strip_prefix(" staged") {
            Some(rest) => ("staged", rest),
            None => match after.strip_prefix(" savepoint") {
                Some(rest) => ("savepoint", rest),
                None => match after.strip_prefix(" injection") {
                    Some(rest) => ("staged", rest),
                    None => ("value", after),
                },
            },
        },
    };
    let body = if kind == "savepoint" {
        skip_savepoint_frame_lines(body)
    } else {
        body.trim_start_matches(['\r', '\n', ' ', '\t'])
    };
    match kind {
        "commit" => Ok(StoreDocument::Commit(decode_commit_body(body)?)),
        "staged" | "savepoint" => match expr_to_value(&parse_body(body)?)? {
            Value::Combo(c) => Ok(StoreDocument::Staged(c)),
            other => anyhow::bail!("staged document is not a combo: {other:?}"),
        },
        _ => Ok(StoreDocument::Value(expr_to_value(&parse_body(body)?)?)),
    }
}

pub fn decode_value(bytes: &str) -> Result<Value> {
    match decode_document(bytes)? {
        StoreDocument::Value(v) => Ok(v),
        StoreDocument::Staged(c) => Ok(Value::Combo(c)),
        StoreDocument::Commit(_) => anyhow::bail!("store document is a commit, not a value"),
    }
}

pub fn decode_commit(bytes: &str) -> Result<Commit> {
    match decode_document(bytes)? {
        StoreDocument::Commit(c) => Ok(c),
        _ => anyhow::bail!("store document is not a commit"),
    }
}

pub fn decode_staged(bytes: &str) -> Result<ComboVal> {
    match decode_document(bytes)? {
        StoreDocument::Staged(c) => Ok(c),
        StoreDocument::Value(Value::Combo(c)) => Ok(c),
        _ => anyhow::bail!("store document is not a staged combo"),
    }
}

/// Digests this document names (GC walk). Encoding 5 dropped the three
/// JSON-syntax scans; this is the semantic replacement.
pub fn refs_of_document(bytes: &str) -> Vec<String> {
    refs_of_document_ex(bytes, false)
}

pub fn refs_of_document_ex(bytes: &str, follow_abandoned: bool) -> Vec<String> {
    let mut out = Vec::new();
    match decode_document(bytes) {
        Ok(StoreDocument::Value(v)) => refs_of_value(&v, &mut out),
        Ok(StoreDocument::Staged(c)) => refs_of_combo(&c, &mut out),
        Ok(StoreDocument::Commit(c)) => refs_of_commit(&c, follow_abandoned, &mut out),
        Err(_) => {}
    }
    out
}

fn parse_body(body: &str) -> Result<Expr> {
    // Q-178 / D140: stored text reads as it was written then.
    let e = nlang_parser::parse_stored_expr(body).map_err(|e| anyhow!("store n/ parse: {e}"))?;
    if body.contains(FRAME_DEF) {
        let mut bodies = std::collections::HashMap::new();
        collect_frame_defs(&e, &mut bodies);
        READING.with(|r| r.borrow_mut().bodies.extend(bodies));
    }
    Ok(e)
}

// ── write ────────────────────────────────────────────────────────────────

fn write_value(v: &Value, indent: usize) -> String {
    match v {
        Value::Top => "_".into(),
        Value::TopCaused { cause, members } => write_wrapper(
            TOP_CAUSE,
            &[
                ("cause", write_tag(cause)),
                (
                    "members",
                    format!(
                        "[{}]",
                        members
                            .iter()
                            .map(|m| quote_string(m))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                ),
            ],
            indent,
        ),
        Value::Atom(kind, effect, rank) => write_atom(kind, *effect, *rank, indent),
        Value::Combo(c) => write_combo(c, indent),
        Value::Union(branches) => {
            let parts: Vec<String> = branches.iter().map(|b| write_value(b, indent)).collect();
            if parts.len() == 1 {
                parts.into_iter().next().unwrap()
            } else {
                format!("({})", parts.join(" | "))
            }
        }
        Value::Code(expr) => write_wrapper(CODE, &[(EXPR, expr.to_nlang(0))], indent),
        Value::Thunk {
            expr,
            closure,
            context,
            effect,
        } => write_thunk(expr, closure, context.as_deref(), *effect, indent),
        Value::Ref(path) => format!("<<{path}>>"),
        Value::Bottom(d) => write_bottom(d, indent),
        Value::Blur(bd) => write_blur(bd, indent),
        Value::Range { start, end, step } => {
            let mut s = format!("{}..{}", write_value(start, 0), write_value(end, 0));
            if let Some(st) = step {
                s.push_str(&format!("..{}", write_value(st, 0)));
            }
            s
        }
        Value::Complement { within, without } => write_wrapper(
            COMPLEMENT,
            &[
                ("within", write_value(within, indent)),
                ("without", write_value(without, indent)),
            ],
            indent,
        ),
    }
}

fn write_atom(kind: &AtomKind, effect: EffectTag, rank: Option<i64>, indent: usize) -> String {
    if matches!(kind, AtomKind::Bytes(_)) || rank.is_some() || !effect.is_pure() {
        if let AtomKind::Bytes(b) = kind {
            let hex = hex::encode(b);
            let mut fields = vec![(BYTES, quote_string(&hex))];
            if !effect.is_pure() {
                fields.push((EFFECT, write_effect(effect)));
            }
            if let Some(r) = rank {
                fields.push((RANK, r.to_string()));
            }
            return write_wrapper_fields(&fields, indent);
        }
        if rank.is_some() || !effect.is_pure() {
            let mut fields = vec![("__nlang_atom", atom_lit(kind))];
            if !effect.is_pure() {
                fields.push((EFFECT, write_effect(effect)));
            }
            if let Some(r) = rank {
                fields.push((RANK, r.to_string()));
            }
            return write_wrapper_fields(&fields, indent);
        }
    }
    atom_lit(kind)
}

fn atom_lit(kind: &AtomKind) -> String {
    match kind {
        AtomKind::Int(i) => i.to_string(),
        AtomKind::Float(f) => {
            let s = f.to_string();
            if s.contains('.') || s.contains('e') || s.contains('E') {
                s
            } else {
                format!("{s}.0")
            }
        }
        AtomKind::Complex(r, i) => {
            if *i >= 0.0 {
                format!("{r}+{i}i")
            } else {
                format!("{r}{i}i")
            }
        }
        AtomKind::Str(s) => quote_string(s),
        AtomKind::MultilineStr(s) => quote_string(s),
        AtomKind::Tag(t) => format!("#{t}"),
        AtomKind::TagStart => "#_|_".into(),
        AtomKind::TagEnd => "#_".into(),
        AtomKind::Regex(s) => format!("r{}", quote_string(s)),
        AtomKind::PathLit(s) => format!("p{}", quote_string(s)),
        AtomKind::Bytes(b) => {
            let s: String = b.iter().map(|&c| c as char).collect();
            if s.contains('"') {
                format!("{{ ~%{BYTES}: {} }}", quote_string(&hex::encode(b)))
            } else {
                format!("b\"{s}\"")
            }
        }
        AtomKind::Uri(s) => format!("u{}", quote_string(s)),
        AtomKind::Time(s) => format!("t{}", quote_string(s)),
        AtomKind::Top => "_".into(),
        AtomKind::Bottom => "_|_".into(),
        AtomKind::Unit => "()".into(),
    }
}

fn write_combo(c: &ComboVal, indent: usize) -> String {
    let open = if c.closed { "{{" } else { "{" };
    let close = if c.closed { "}}" } else { "}" };
    let mut rows: Vec<(String, String)> = Vec::new();
    let push = |rows: &mut Vec<(String, String)>, prefix: &str, k: &str, v: &Value| {
        rows.push((quote_key(prefix, k), write_value(v, indent)));
    };
    for (k, v) in &c.data {
        push(&mut rows, "", k, v);
    }
    for (k, v) in &c.types {
        push(&mut rows, "@", k, v);
    }
    for (k, v) in &c.rules {
        push(&mut rows, "/", k, v);
    }
    for (k, v) in &c.meta {
        push(&mut rows, "%", k, v);
    }
    for (k, v) in &c.system {
        push(&mut rows, "~%", k, v);
    }
    for (k, v) in &c.local {
        push(&mut rows, "~", k, v);
    }
    if !c.spread_rows.is_empty() {
        let spelled: Vec<String> = c.spread_rows.iter().map(|r| quote_string(r)).collect();
        rows.push((format!("~%{SPREADS}"), format!("[{}]", spelled.join(", "))));
    }
    if !c.pending_spreads.is_empty() {
        let mut ps: Vec<(Vec<u8>, &Value)> =
            c.pending_spreads.iter().map(|v| (crate::bn_serial::serialize_bn(v), v)).collect();
        ps.sort_by(|a, b| a.0.cmp(&b.0));
        let spelled: Vec<String> = ps.into_iter().map(|(_, v)| write_value(v, indent)).collect();
        rows.push((format!("~%{PENDING}"), format!("[{}]", spelled.join(", "))));
    }
    // (c-2) runtime slot when it is not already the hashed `%effect` field.
    if !c.effect.is_pure() {
        let materialized = c.meta.get("effect").map(value_as_effect) == Some(c.effect);
        if !materialized {
            rows.push((format!("~%{EFFECT}"), write_effect(c.effect)));
        }
    }
    if rows.is_empty() {
        return if c.closed {
            "{{ }}".into()
        } else {
            "{}".into()
        };
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    let inner = rows
        .into_iter()
        .map(|(k, v)| format!("{k}: {v}"))
        .collect::<Vec<_>>()
        .join(" ");
    format!("{open} {inner} {close}")
}

fn write_thunk(
    expr: &Expr,
    closure: &[Arc<ComboVal>],
    context: Option<&Value>,
    effect: EffectTag,
    indent: usize,
) -> String {
    let frames: Vec<String> = closure.iter().map(write_frame).collect();
    let mut fields = vec![
        (THUNK, "#true".into()),
        (EXPR, expr.to_nlang(0)),
        (CLOSURE, format!("[{}]", frames.join(", "))),
    ];
    if let Some(ctx) = context {
        fields.push((CONTEXT, write_value(ctx, 0)));
    }
    if !effect.is_pure() {
        fields.push((EFFECT, write_effect(effect)));
    }
    write_wrapper_fields(&fields, indent)
}

/// Fields this function may emit, and why they are allowed on a CAS object
/// (REAL_03 §6.7 / §6.9):
///
/// * `__nlang_bottom` / the cause tag — formal channel `.%cause`
/// * `path` — the coordinate the engine already reports; not a new free-text
///   member. `message` is neither hashed nor channelled: **do not write it**.
///
/// Adding a name here is the act that must name a channel. A unit test
/// (`stored_bottom_writes_only_channelled_fields`) locks the allowlist.
fn write_bottom(d: &BottomDetail, indent: usize) -> String {
    let mut fields = vec![(BOTTOM, write_tag(d.cause.as_tag()))];
    if let Some(p) = &d.path {
        fields.push(("path", quote_string(p)));
    }
    write_wrapper_fields(&fields, indent)
}

fn write_blur(bd: &BlurDetail, indent: usize) -> String {
    let mut fields = vec![
        (BLUR, "#true".into()),
        ("cause", write_tag(bd.cause.as_str())),
        ("fuel", bd.horizon.fuel.to_string()),
        ("fuel_remaining", bd.horizon.fuel_remaining.to_string()),
        ("strategy", write_tag(strategy_name(bd.horizon.strategy))),
        ("max_branches", bd.horizon.max_branches.to_string()),
        (
            "max_unification_depth",
            bd.horizon.max_unification_depth.to_string(),
        ),
        (
            "max_lifting_depth",
            bd.horizon.max_lifting_depth.to_string(),
        ),
        (
            "max_pattern_nodes",
            bd.horizon.max_pattern_nodes.to_string(),
        ),
    ];
    if let Some(h) = &bd.partial {
        fields.push(("partial", write_hash(h)));
    }
    if !bd.effect.is_pure() {
        fields.push((EFFECT, write_effect(bd.effect)));
    }
    write_wrapper_fields(&fields, indent)
}

fn write_commit(c: &Commit) -> String {
    let mut rows = vec![
        format!("kind: {}", write_tag(commit_kind_name(c.kind))),
        format!("root: {}", write_hash(&c.root)),
        format!("meta: {}", write_commit_meta(&c.meta)),
    ];
    if let Some(p) = &c.parent {
        rows.push(format!("parent: {}", write_hash(p)));
    } else {
        rows.push("parent: _".into());
    }
    if let Some(ri) = &c.refine_info {
        rows.push(format!("refine: {}", write_refine(ri)));
    }
    format!("{{ {} }}", rows.join(" "))
}

fn write_commit_meta(m: &CommitMeta) -> String {
    let mut rows = Vec::new();
    if let Some(a) = &m.author {
        rows.push(format!("author: {}", quote_string(a)));
    }
    rows.push(format!("timestamp: {}", m.timestamp));
    if let Some(msg) = &m.message {
        rows.push(format!("message: {}", quote_string(msg)));
    }
    if let Some(ab) = &m.abandoned {
        let items: Vec<String> = ab.iter().map(|s| quote_string(s)).collect();
        rows.push(format!("abandoned: [{}]", items.join(", ")));
    }
    if let Some(p) = m.privileged_effect {
        rows.push(format!(
            "privileged_effect: {}",
            if p { "#true" } else { "#false" }
        ));
    }
    if let Some(reported) = &m.reported_bottoms {
        let items: Vec<String> = reported
            .iter()
            .map(|(coord, cause)| quote_string(&format!("{coord} {cause}")))
            .collect();
        rows.push(format!("reported_bottoms: [{}]", items.join(", ")));
    }
    format!("{{ {} }}", rows.join(" "))
}

fn write_refine(ri: &RefineInfo) -> String {
    let src: Vec<String> = ri.source_caids.iter().map(write_hash).collect();
    let tgt: Vec<String> = ri.target_caids.iter().map(write_hash).collect();
    let mut rows = vec![
        format!("source: [{}]", src.join(", ")),
        format!("target: [{}]", tgt.join(", ")),
    ];
    if !ri.shadow_affected.is_empty() {
        let sh: Vec<String> = ri.shadow_affected.iter().map(write_hash).collect();
        rows.push(format!("shadow: [{}]", sh.join(", ")));
    }
    if let Some(st) = &ri.authority_status {
        rows.push(format!("authority_status: {}", quote_string(st)));
    }
    if let Some(a) = &ri.authority {
        rows.push(format!(
            "authority: {{ signer_pubkey_hex: {} signature_hex: {} }}",
            quote_string(&a.signer_pubkey_hex),
            quote_string(&a.signature_hex),
        ));
    }
    format!("{{ {} }}", rows.join(" "))
}

fn write_hash(h: &ContentHash) -> String {
    let digest = hex::encode(&h.digest);
    let mut fields = vec![
        (HASH, "#true".into()),
        ("digest", quote_string(&digest)),
        (
            "version",
            match h.version {
                CaidVersion::V1 => "#v1".into(),
                CaidVersion::V2 => "#v2".into(),
            },
        ),
    ];
    if matches!(h.version, CaidVersion::V2) {
        let masa = match &h.masa_ref {
            MasaRef::Top => "_".into(),
            MasaRef::Digest(d) => quote_string(&hex::encode(d)),
        };
        fields.push(("masa", masa));
        fields.push(("sketch", quote_string(&h.lattice_sketch)));
    }
    write_wrapper_fields(&fields, 0)
}

fn write_wrapper(kind: &str, fields: &[(&str, String)], indent: usize) -> String {
    let mut all = vec![(kind, "#true".into())];
    all.extend(fields.iter().cloned().map(|(k, v)| (k, v)));
    write_wrapper_fields(&all, indent)
}

fn write_wrapper_fields(fields: &[(&str, String)], _indent: usize) -> String {
    let inner = fields
        .iter()
        .map(|(k, v)| {
            let key = if *k == EXPR || k.starts_with("__nlang_") {
                format!("~%{k}")
            } else {
                (*k).to_string()
            };
            format!("{key}: {v}")
        })
        .collect::<Vec<_>>()
        .join(" ");
    format!("{{ {inner} }}")
}

fn write_effect(e: EffectTag) -> String {
    let names = effect_names(e);
    if names.len() == 1 {
        write_tag(names[0])
    } else {
        names
            .into_iter()
            .map(write_tag)
            .collect::<Vec<_>>()
            .join(" | ")
    }
}

fn write_tag(name: &str) -> String {
    format!("#{name}")
}

fn quote_string(s: &str) -> String {
    if s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"\"\"{}\"\"\"", s.replace("\"\"\"", "\\\"\"\""))
    } else {
        format!("\"{s}\"")
    }
}

fn quote_key(prefix: &str, name: &str) -> String {
    // D115: a hidden type or logic key is `~@a` / `~/a`, not a quoted name.
    if prefix == "~" && crate::value::hidden_facet_name(name) {
        return format!("~{name}");
    }
    if is_plain_ident(name) {
        format!("{prefix}{name}")
    } else if name.contains('"') || name.contains('\n') || name.contains('\r') {
        format!("{prefix}{}", quote_string(name))
    } else {
        format!("{prefix}\"{name}\"")
    }
}

fn is_plain_ident(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    if name.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    let mut cs = name.chars();
    matches!(cs.next(), Some(c) if c.is_alphabetic() || c == '_')
        && cs.all(|c| c.is_alphanumeric() || c == '_' || c == '-')
}

fn commit_kind_name(k: CommitKind) -> &'static str {
    match k {
        CommitKind::Standard => "Standard",
        CommitKind::Refine => "Refine",
        CommitKind::Pin => "Pin",
        CommitKind::Squash => "Squash",
    }
}

fn strategy_name(s: ObservationStrategy) -> &'static str {
    match s {
        ObservationStrategy::Blur => "blur",
        ObservationStrategy::Strict => "strict",
        ObservationStrategy::Approximate => "approximate",
    }
}

fn effect_names(e: EffectTag) -> Vec<&'static str> {
    if e.is_pure() {
        return vec!["pure"];
    }
    let mut n = Vec::new();
    if e.contains(EffectTag::IO) {
        n.push("io");
    }
    if e.contains(EffectTag::NonDet) {
        n.push("nondet");
    }
    if e.contains(EffectTag::State) {
        n.push("state");
    }
    if e.contains(EffectTag::Cached) {
        n.push("cached");
    }
    if n.is_empty() {
        n.push("pure");
    }
    n
}

// ── read ─────────────────────────────────────────────────────────────────

fn expr_to_value(expr: &Expr) -> Result<Value> {
    match &expr.kind {
        ExprKind::Atom(kind) => match kind {
            AtomKind::Top => Ok(Value::Top),
            // Q-159: `()` is the Unit atom (SYNTAX_02 §4 #1), not Top. Read back as Top,
            // an object holding a Unit recomputes to another hash and the store is corrupt.
            AtomKind::Unit => Ok(Value::Atom(AtomKind::Unit, EffectTag::Pure, None)),
            AtomKind::Bottom => Ok(Value::Bottom(Box::new(BottomDetail {
                cause: BottomCause::Conflict,
                ..Default::default()
            }))),
            AtomKind::MultilineStr(s) => Ok(Value::Atom(
                AtomKind::Str(s.clone()),
                EffectTag::Pure,
                None,
            )),
            other => Ok(Value::Atom(other.clone(), EffectTag::Pure, None)),
        },
        ExprKind::Combo { fields, closed, .. } => combo_expr_to_value(fields, *closed),
        ExprKind::Join(a, b) => {
            let mut branches = Vec::new();
            flatten_join(a, &mut branches)?;
            flatten_join(b, &mut branches)?;
            Ok(Value::Union(branches))
        }
        ExprKind::List(xs) => {
            let mut fields = IndexMap::new();
            fields.insert(
                "%kind".into(),
                Value::Atom(AtomKind::Tag("list".into()), EffectTag::Pure, None),
            );
            for (i, x) in xs.iter().enumerate() {
                fields.insert(i.to_string(), expr_to_value(x)?);
            }
            Ok(Value::Combo(ComboVal::new(
                fields,
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )))
        }
        ExprKind::Range { start, end, step } => Ok(Value::Range {
            start: Box::new(expr_to_value(start)?),
            end: Box::new(expr_to_value(end)?),
            step: match step {
                Some(s) => Some(Box::new(expr_to_value(s)?)),
                None => None,
            },
        }),
        ExprKind::Structural(inner) => {
            if let ExprKind::Path(p) = &inner.kind {
                Ok(Value::Ref(p.clone().into()))
            } else {
                Ok(Value::Ref(
                    Path {
                        anchor: nlang_parser::ast::PathAnchor::Bare,
                        segments: vec![inner.to_nlang(0)],
                        span: inner.span,
                    }
                    .into(),
                ))
            }
        }
        ExprKind::Path(p) => Ok(Value::Ref(p.clone().into())),
        ExprKind::Context
        | ExprKind::Lens(_, _)
        | ExprKind::Unary { .. }
        | ExprKind::Morphism { .. }
        | ExprKind::Apply(_, _)
        | ExprKind::Pipe(_, _)
        | ExprKind::Meet(_, _)
        | ExprKind::Diff(_, _)
        | ExprKind::Complement(_)
        | ExprKind::Ternary { .. }
        | ExprKind::Add(_, _)
        | ExprKind::Sub(_, _)
        | ExprKind::Mul(_, _)
        | ExprKind::Div(_, _)
        | ExprKind::Rem(_, _)
        | ExprKind::Eq(_, _)
        | ExprKind::Ne(_, _)
        | ExprKind::Lt(_, _)
        | ExprKind::Gt(_, _)
        | ExprKind::Lte(_, _)
        | ExprKind::Gte(_, _)
        | ExprKind::LatticeEq(_, _)
        | ExprKind::Probe(_, _)
        | ExprKind::TypeAnnotation(_, _)
        | ExprKind::Spread(_)
        | ExprKind::Interpolated(_)
        | ExprKind::AnonSet(_)
        | ExprKind::Poset(_)
        | ExprKind::Tuple(_) => Ok(Value::Code(Box::new(expr.clone()))),
        other => anyhow::bail!("store decode: unsupported expr {other:?}"),
    }
}

fn field_axis(key: &FieldKey) -> Result<(&'static str, String)> {
    let raw = match key {
        FieldKey::Named { prefix, name } => {
            return Ok(match prefix {
                Some(Prefix::System) => ("system", name.clone()),
                Some(Prefix::Meta) => ("meta", name.clone()),
                Some(Prefix::Type) => ("types", name.clone()),
                Some(Prefix::Logic) => ("rules", name.clone()),
                Some(Prefix::Private) | Some(Prefix::Local) => ("local", name.clone()),
                _ => ("data", name.clone()),
            });
        }
        FieldKey::Quoted(name) => return Ok(("data", name.clone())),
        FieldKey::Path(p) if p.segments.len() == 1 => p.segments[0].clone(),
        other => anyhow::bail!("store decode: unsupported field key {other:?}"),
    };
    Ok(split_prefixed_name(&raw))
}

fn split_prefixed_name(s: &str) -> (&'static str, String) {
    if let Some(rest) = s.strip_prefix("~%") {
        ("system", rest.to_string())
    } else if let Some(rest) = s.strip_prefix('%') {
        ("meta", rest.to_string())
    } else if let Some(rest) = s.strip_prefix('@') {
        ("types", rest.to_string())
    } else if let Some(rest) = s.strip_prefix('/') {
        ("rules", rest.to_string())
    } else if let Some(rest) = s.strip_prefix('~') {
        ("local", rest.to_string())
    } else {
        ("data", s.to_string())
    }
}

fn flatten_join(expr: &Expr, out: &mut Vec<Value>) -> Result<()> {
    if let ExprKind::Join(a, b) = &expr.kind {
        flatten_join(a, out)?;
        flatten_join(b, out)?;
    } else {
        out.push(expr_to_value(expr)?);
    }
    Ok(())
}

fn combo_expr_to_value(fields: &[Field], closed: bool) -> Result<Value> {
    let mut sys: IndexMap<String, (Expr, Option<Value>)> = IndexMap::new();
    let mut combo = ComboVal::default();
    combo.closed = closed;
    for f in fields {
        let (axis, name) = field_axis(&f.key)?;
        if axis == "system" {
            sys.insert(name, (f.value.clone(), None));
        } else {
            let v = expr_to_value(&f.value)?;
            match axis {
                "meta" => {
                    combo.meta.insert(name, v);
                }
                "types" => {
                    combo.types.insert(name, v);
                }
                "rules" => {
                    combo.rules.insert(name, v);
                }
                "local" => {
                    combo.local.insert(name, v);
                }
                _ => {
                    combo.data.insert(name, v);
                }
            }
        }
    }

    if sys.contains_key(THUNK) {
        return decode_thunk(&sys);
    }
    if sys.contains_key(CODE) {
        let expr = sys
            .get(EXPR)
            .map(|(e, _)| e.clone())
            .ok_or_else(|| anyhow!("code wrapper missing expr"))?;
        return Ok(Value::Code(Box::new(expr)));
    }
    if sys.contains_key(BOTTOM) {
        return decode_bottom(&sys, &combo);
    }
    if sys.contains_key(BLUR) {
        return decode_blur(&sys, &combo);
    }
    if sys.contains_key(BYTES) {
        return decode_bytes_wrap(&sys);
    }
    if sys.contains_key(HASH) {
        return Ok(hash_as_value(&decode_hash_from_combo(&combo)?));
    }
    if sys.contains_key(REF) {
        let v = expr_to_value(
            &sys.get("path")
                .ok_or_else(|| anyhow!("ref missing path"))?
                .0,
        )?;
        return Ok(v);
    }
    if sys.contains_key(TOP_CAUSE) {
        return decode_top_cause(&sys, &combo);
    }
    if sys.contains_key(COMPLEMENT) {
        let part = |k: &str| {
            combo
                .data
                .get(k)
                .cloned()
                .ok_or_else(|| anyhow!("complement missing {k}"))
        };
        return Ok(Value::Complement {
            within: Box::new(part("within")?),
            without: Box::new(part("without")?),
        });
    }
    if sys.contains_key("__nlang_atom") {
        return decode_atom_wrap(&sys);
    }

    if let Some((expr, _)) = sys.get(SPREADS) {
        let ExprKind::List(xs) = &expr.kind else {
            anyhow::bail!("store decode: {SPREADS} is not a list");
        };
        for x in xs {
            match &x.kind {
                ExprKind::Atom(AtomKind::Str(r)) => {
                    combo.spread_rows.insert(r.clone());
                }
                _ => anyhow::bail!("store decode: {SPREADS} holds a non-string"),
            }
        }
    }
    if let Some((expr, _)) = sys.get(PENDING) {
        let ExprKind::List(xs) = &expr.kind else {
            anyhow::bail!("store decode: {PENDING} is not a list");
        };
        for x in xs {
            combo.pending_spreads.push(expr_to_value(x)?);
        }
    }
    for (name, (expr, _)) in &sys {
        if name == EFFECT || name == SPREADS || name == PENDING {
            continue;
        }
        combo.system.insert(name.clone(), expr_to_value(expr)?);
    }
    if let Some(e) = combo.meta.get("effect") {
        combo.effect = value_as_effect(e);
    }
    if let Some((expr, _)) = sys.get(EFFECT) {
        combo.effect = value_as_effect(&expr_to_value(expr)?);
    }
    crate::value::own_its_frames(&mut combo);
    Ok(Value::Combo(combo))
}

/// D114: the number and body of `{ ~%__nlang_frame: [n, <frame>] }`, if
/// `x` is one.
fn frame_definition(x: &Expr) -> Result<Option<(usize, &Expr)>> {
    if let ExprKind::Combo { fields, .. } = &x.kind {
        if fields.len() == 1 && field_axis(&fields[0].key)? == ("system", FRAME_DEF.to_string()) {
            if let ExprKind::List(xs) = &fields[0].value.kind {
                if let [n, body] = xs.as_slice() {
                    if let Value::Atom(AtomKind::Int(i), _, _) = expr_to_value(n)? {
                        let i = num_traits::ToPrimitive::to_usize(&i)
                            .ok_or_else(|| anyhow!("thunk frame number out of range"))?;
                        return Ok(Some((i, body)));
                    }
                }
            }
            anyhow::bail!("thunk frame definition is not [number, frame]");
        }
    }
    Ok(None)
}

fn decode_thunk(sys: &IndexMap<String, (Expr, Option<Value>)>) -> Result<Value> {
    let expr = sys
        .get(EXPR)
        .map(|(e, _)| Box::new(e.clone()))
        .ok_or_else(|| anyhow!("thunk missing expr"))?;
    let closure = match sys.get(CLOSURE) {
        Some((e, _)) => match &e.kind {
            ExprKind::List(xs) => {
                let mut frames = Vec::new();
                for x in xs {
                    if let Some((n, _)) = frame_definition(x)? {
                        frames.push(frame_numbered(n)?);
                        continue;
                    }
                    match expr_to_value(x)? {
                        Value::Combo(c) => frames.push(Arc::new(c)),
                        Value::Atom(AtomKind::Int(n), _, _) => {
                            let i = num_traits::ToPrimitive::to_usize(&n).ok_or_else(|| anyhow!("thunk frame number out of range"))?;
                            frames.push(frame_numbered(i)?);
                        }
                        other => anyhow::bail!("thunk frame is not a combo: {other:?}"),
                    }
                }
                frames
            }
            _ => anyhow::bail!("thunk closure is not a list"),
        },
        None => Vec::new(),
    };
    let context = match sys.get(CONTEXT) {
        Some((e, _)) => Some(std::sync::Arc::new(expr_to_value(e)?)),
        None => None,
    };
    let effect = match sys.get(EFFECT) {
        Some((e, _)) => value_as_effect(&expr_to_value(e)?),
        None => EffectTag::Pure,
    };
    Ok(Value::Thunk {
        expr: std::sync::Arc::from(expr),
        closure,
        context,
        effect,
    })
}

fn decode_bottom(sys: &IndexMap<String, (Expr, Option<Value>)>, combo: &ComboVal) -> Result<Value> {
    let cause = match sys.get(BOTTOM) {
        Some((e, _)) => cause_from_value(&expr_to_value(e)?)?,
        None => BottomCause::Conflict,
    };
    let message = combo.data.get("message").and_then(string_of).or_else(|| {
        sys.get("message")
            .and_then(|(e, _)| string_of(&expr_to_value(e).ok()?))
    });
    let path = combo.data.get("path").and_then(string_of).or_else(|| {
        sys.get("path")
            .and_then(|(e, _)| string_of(&expr_to_value(e).ok()?))
    });
    Ok(Value::Bottom(Box::new(BottomDetail {
        cause,
        path,
        message,
        ..Default::default()
    })))
}

fn decode_blur(sys: &IndexMap<String, (Expr, Option<Value>)>, combo: &ComboVal) -> Result<Value> {
    let cause = match combo.data.get("cause") {
        Some(v) => blur_cause_from_value(v)?,
        None => match sys.get("cause") {
            Some((e, _)) => blur_cause_from_value(&expr_to_value(e)?)?,
            None => BlurCause::Timeout,
        },
    };
    let num = |k: &str| -> Result<u64> {
        match combo.data.get(k) {
            Some(Value::Atom(AtomKind::Int(i), _, _)) => Ok(i.to_u64().unwrap_or(0)),
            _ => match sys.get(k) {
                Some((e, _)) => match expr_to_value(e)? {
                    Value::Atom(AtomKind::Int(i), _, _) => Ok(i.to_u64().unwrap_or(0)),
                    _ => Ok(0),
                },
                None => Ok(0),
            },
        }
    };
    use num_traits::ToPrimitive;
    let strategy = match combo.data.get("strategy").or(None) {
        Some(Value::Atom(AtomKind::Tag(t), _, _)) => match t.as_str() {
            "strict" => ObservationStrategy::Strict,
            "approximate" => ObservationStrategy::Approximate,
            _ => ObservationStrategy::Blur,
        },
        _ => match sys.get("strategy") {
            Some((e, _)) => match expr_to_value(e)? {
                Value::Atom(AtomKind::Tag(t), _, _) => match t.as_str() {
                    "strict" => ObservationStrategy::Strict,
                    "approximate" => ObservationStrategy::Approximate,
                    _ => ObservationStrategy::Blur,
                },
                _ => ObservationStrategy::Blur,
            },
            None => ObservationStrategy::Blur,
        },
    };
    let horizon = HorizonParams {
        fuel: num("fuel")?,
        fuel_remaining: num("fuel_remaining")?,
        strategy,
        max_branches: num("max_branches")?,
        max_unification_depth: num("max_unification_depth")?,
        max_lifting_depth: num("max_lifting_depth")?,
        max_pattern_nodes: num("max_pattern_nodes")?,
    };
    let partial = match combo.data.get("partial") {
        Some(v) => Some(value_as_hash(v)?),
        None => match sys.get("partial") {
            Some((e, _)) => Some(value_as_hash(&expr_to_value(e)?)?),
            None => None,
        },
    };
    let effect = match sys.get(EFFECT) {
        Some((e, _)) => value_as_effect(&expr_to_value(e)?),
        None => EffectTag::Pure,
    };
    Ok(Value::Blur(BlurDetail {
        cause,
        horizon,
        partial,
        partial_body: None,
        effect,
        co_horizons: Vec::new(),
    }))
}

fn decode_bytes_wrap(sys: &IndexMap<String, (Expr, Option<Value>)>) -> Result<Value> {
    let hex = sys
        .get(BYTES)
        .and_then(|(e, _)| string_of(&expr_to_value(e).ok()?))
        .ok_or_else(|| anyhow!("bytes wrapper missing hex"))?;
    let b = hex::decode(&hex).map_err(|e| anyhow!("bytes hex: {e}"))?;
    let effect = match sys.get(EFFECT) {
        Some((e, _)) => value_as_effect(&expr_to_value(e)?),
        None => EffectTag::Pure,
    };
    let rank = match sys.get(RANK) {
        Some((e, _)) => match expr_to_value(e)? {
            Value::Atom(AtomKind::Int(i), _, _) => i.to_i64(),
            _ => None,
        },
        None => None,
    };
    use num_traits::ToPrimitive;
    Ok(Value::Atom(AtomKind::Bytes(b), effect, rank))
}

fn decode_atom_wrap(sys: &IndexMap<String, (Expr, Option<Value>)>) -> Result<Value> {
    let inner = expr_to_value(
        &sys.get("__nlang_atom")
            .ok_or_else(|| anyhow!("atom wrapper missing payload"))?
            .0,
    )?;
    let effect = match sys.get(EFFECT) {
        Some((e, _)) => value_as_effect(&expr_to_value(e)?),
        None => EffectTag::Pure,
    };
    let rank = match sys.get(RANK) {
        Some((e, _)) => match expr_to_value(e)? {
            Value::Atom(AtomKind::Int(i), _, _) => i.to_i64(),
            _ => None,
        },
        None => None,
    };
    use num_traits::ToPrimitive;
    match inner {
        Value::Atom(k, _, _) => Ok(Value::Atom(k, effect, rank)),
        Value::Top => Ok(Value::Atom(AtomKind::Top, effect, rank)),
        other => Ok(other),
    }
}

fn decode_top_cause(
    sys: &IndexMap<String, (Expr, Option<Value>)>,
    combo: &ComboVal,
) -> Result<Value> {
    // write_wrapper puts `cause` / `members` on the data axis (`cause: #tag`),
    // not on `~%`. Reading only `sys` dropped every fibre to `#no_coordinate`.
    let tag_of = |v: &Value| match v {
        Value::Atom(AtomKind::Tag(t), _, _) => Some(t.clone()),
        _ => None,
    };
    let cause = combo
        .data
        .get("cause")
        .and_then(tag_of)
        .or_else(|| {
            sys.get("cause")
                .and_then(|(e, _)| expr_to_value(e).ok())
                .as_ref()
                .and_then(tag_of)
        })
        .unwrap_or_else(|| "no_coordinate".into());
    let members = match combo.data.get("members") {
        Some(Value::Combo(c)) => {
            let mut m = Vec::new();
            for (_, v) in c.all_fields_iter() {
                if let Some(s) = string_of(&v) {
                    m.push(s);
                }
            }
            m
        }
        _ => match sys.get("members") {
            Some((e, _)) => match &e.kind {
                ExprKind::List(xs) => {
                    let mut m = Vec::new();
                    for x in xs {
                        if let Some(s) = string_of(&expr_to_value(x)?) {
                            m.push(s);
                        }
                    }
                    m
                }
                _ => Vec::new(),
            },
            None => Vec::new(),
        },
    };
    Ok(Value::TopCaused { cause, members })
}

fn decode_hash_from_combo(c: &ComboVal) -> Result<ContentHash> {
    let digest = c
        .data
        .get("digest")
        .and_then(string_of)
        .ok_or_else(|| anyhow!("hash missing digest"))?;
    let digest = hex::decode(&digest).map_err(|e| anyhow!("hash digest: {e}"))?;
    let version = match c.data.get("version") {
        Some(Value::Atom(AtomKind::Tag(t), _, _)) if t == "v2" => CaidVersion::V2,
        _ => CaidVersion::V1,
    };
    let mut h = ContentHash {
        algorithm: HashAlgorithm::Sha256,
        version: version.clone(),
        masa_ref: MasaRef::Top,
        lattice_sketch: String::new(),
        digest,
    };
    if matches!(version, CaidVersion::V2) {
        match c.data.get("masa") {
            Some(Value::Top) | Some(Value::TopCaused { .. }) | None => {}
            Some(Value::Atom(AtomKind::Str(s), _, _)) => {
                if let Ok(d) = hex::decode(s) {
                    h.masa_ref = MasaRef::Digest(d);
                }
            }
            _ => {}
        }
        if let Some(s) = c.data.get("sketch").and_then(string_of) {
            h.lattice_sketch = s;
        }
    }
    Ok(h)
}

fn decode_commit_body(body: &str) -> Result<Commit> {
    let expr = parse_body(body)?;
    let Value::Combo(c) = expr_to_value(&expr)? else {
        anyhow::bail!("commit body is not a combo");
    };
    let kind = match c.data.get("kind") {
        Some(Value::Atom(AtomKind::Tag(t), _, _)) => match t.as_str() {
            "Refine" => CommitKind::Refine,
            "Pin" => CommitKind::Pin,
            "Squash" => CommitKind::Squash,
            _ => CommitKind::Standard,
        },
        _ => CommitKind::Standard,
    };
    let root = match c.data.get("root") {
        Some(v) => value_as_hash(v)?,
        None => anyhow::bail!("commit missing root"),
    };
    let parent = match c.data.get("parent") {
        None | Some(Value::Top) | Some(Value::TopCaused { .. }) => None,
        Some(v) => Some(value_as_hash(v)?),
    };
    let meta = match c.data.get("meta") {
        Some(Value::Combo(m)) => decode_commit_meta(m),
        _ => CommitMeta::default(),
    };
    let refine_info = match c.data.get("refine") {
        Some(Value::Combo(r)) => Some(decode_refine(r)?),
        _ => None,
    };
    Ok(Commit {
        parent,
        root,
        meta,
        kind,
        refine_info,
        cache_id: crate::value::default_cache_id(),
    })
}

fn decode_commit_meta(m: &ComboVal) -> CommitMeta {
    let author = m.data.get("author").and_then(string_of);
    let message = m.data.get("message").and_then(string_of);
    let timestamp = match m.data.get("timestamp") {
        Some(Value::Atom(AtomKind::Int(i), _, _)) => {
            use num_traits::ToPrimitive;
            i.to_u64().unwrap_or(0)
        }
        _ => 0,
    };
    let abandoned = match m.data.get("abandoned") {
        Some(Value::Combo(list)) => {
            let mut v = Vec::new();
            let mut i = 0;
            while let Some(item) = list.data.get(&i.to_string()) {
                if let Some(s) = string_of(item) {
                    v.push(s);
                }
                i += 1;
            }
            if v.is_empty() {
                None
            } else {
                Some(v)
            }
        }
        Some(Value::Atom(AtomKind::Str(s), _, _)) => Some(vec![s.clone()]),
        _ => None,
    };
    let privileged_effect = match m.data.get("privileged_effect") {
        Some(Value::Atom(AtomKind::Tag(t), _, _)) => Some(t == "true"),
        _ => None,
    };
    let reported_bottoms = match m.data.get("reported_bottoms") {
        Some(Value::Combo(list)) => {
            let mut v = Vec::new();
            let mut i = 0;
            while let Some(item) = list.data.get(&i.to_string()) {
                if let Some(s) = string_of(item) {
                    if let Some((coord, cause)) = s.rsplit_once(' ') {
                        if cause.starts_with('#') {
                            v.push((coord.to_string(), cause.to_string()));
                        }
                    }
                }
                i += 1;
            }
            if v.is_empty() {
                None
            } else {
                Some(v)
            }
        }
        Some(Value::Atom(AtomKind::Str(s), _, _)) => {
            s.rsplit_once(' ').and_then(|(coord, cause)| {
                cause
                    .starts_with('#')
                    .then(|| vec![(coord.to_string(), cause.to_string())])
            })
        }
        _ => None,
    };
    CommitMeta {
        author,
        timestamp,
        message,
        abandoned,
        privileged_effect,
        reported_bottoms,
    }
}

fn decode_refine(r: &ComboVal) -> Result<RefineInfo> {
    let authority = match r.data.get("authority") {
        Some(Value::Combo(a)) => {
            let signer = a.data.get("signer_pubkey_hex").and_then(string_of);
            let sig = a.data.get("signature_hex").and_then(string_of);
            match (signer, sig) {
                (Some(signer_pubkey_hex), Some(signature_hex)) => {
                    Some(crate::value::AuthorityInfo {
                        signer_pubkey_hex,
                        signature_hex,
                    })
                }
                _ => None,
            }
        }
        _ => None,
    };
    Ok(RefineInfo {
        source_caids: list_hashes(r.data.get("source"))?,
        target_caids: list_hashes(r.data.get("target"))?,
        authority,
        shadow_affected: list_hashes(r.data.get("shadow")).unwrap_or_default(),
        authority_status: r.data.get("authority_status").and_then(string_of),
    })
}

fn list_hashes(v: Option<&Value>) -> Result<Vec<ContentHash>> {
    let Some(v) = v else {
        return Ok(Vec::new());
    };
    match v {
        Value::Combo(c) => {
            let mut out = Vec::new();
            let mut i = 0;
            while let Some(item) = c.data.get(&i.to_string()) {
                out.push(value_as_hash(item)?);
                i += 1;
            }
            Ok(out)
        }
        other => Ok(vec![value_as_hash(other)?]),
    }
}

fn value_as_hash(v: &Value) -> Result<ContentHash> {
    match v {
        Value::Combo(c) if c.system.contains_key(HASH) || c.data.contains_key("digest") => {
            let digest = c
                .data
                .get("digest")
                .or_else(|| c.system.get("digest"))
                .and_then(string_of)
                .ok_or_else(|| anyhow!("hash combo missing digest"))?;
            let digest = hex::decode(&digest).map_err(|e| anyhow!("hash digest: {e}"))?;
            let version = match c.data.get("version").or_else(|| c.meta.get("version")) {
                Some(Value::Atom(AtomKind::Tag(t), _, _)) if t == "v2" => CaidVersion::V2,
                _ => CaidVersion::V1,
            };
            let mut h = ContentHash {
                algorithm: HashAlgorithm::Sha256,
                version: version.clone(),
                masa_ref: MasaRef::Top,
                lattice_sketch: String::new(),
                digest,
            };
            if matches!(version, CaidVersion::V2) {
                match c.data.get("masa") {
                    Some(Value::Atom(AtomKind::Str(s), _, _)) => {
                        if let Ok(d) = hex::decode(s) {
                            h.masa_ref = MasaRef::Digest(d);
                        }
                    }
                    _ => {}
                }
                if let Some(s) = c.data.get("sketch").and_then(string_of) {
                    h.lattice_sketch = s;
                }
            }
            Ok(h)
        }
        Value::Atom(AtomKind::Str(s), _, _) => ContentHash::parse(s).or_else(|_| {
            let d = hex::decode(s).map_err(|e| anyhow!("hash string: {e}"))?;
            Ok(ContentHash::v1(d))
        }),
        _ => anyhow::bail!("not a content hash: {v:?}"),
    }
}

fn hash_as_value(h: &ContentHash) -> Value {
    let mut c = ComboVal::default();
    c.system.insert(
        HASH.into(),
        Value::Atom(AtomKind::Tag("true".into()), EffectTag::Pure, None),
    );
    c.data.insert(
        "digest".into(),
        Value::Atom(AtomKind::Str(hex::encode(&h.digest)), EffectTag::Pure, None),
    );
    c.data.insert(
        "version".into(),
        Value::Atom(
            AtomKind::Tag(match h.version {
                CaidVersion::V1 => "v1".into(),
                CaidVersion::V2 => "v2".into(),
            }),
            EffectTag::Pure,
            None,
        ),
    );
    if matches!(h.version, CaidVersion::V2) {
        c.data.insert(
            "masa".into(),
            match &h.masa_ref {
                MasaRef::Top => Value::Top,
                MasaRef::Digest(d) => {
                    Value::Atom(AtomKind::Str(hex::encode(d)), EffectTag::Pure, None)
                }
            },
        );
        c.data.insert(
            "sketch".into(),
            Value::Atom(
                AtomKind::Str(h.lattice_sketch.clone()),
                EffectTag::Pure,
                None,
            ),
        );
    }
    Value::Combo(c)
}

pub(crate) fn value_as_effect(v: &Value) -> EffectTag {
    match v {
        Value::Atom(AtomKind::Tag(t), _, _) => effect_from_name(t),
        Value::Union(xs) => xs
            .iter()
            .fold(EffectTag::Pure, |a, b| a.union(value_as_effect(b))),
        _ => EffectTag::Pure,
    }
}

fn effect_from_name(t: &str) -> EffectTag {
    match t.trim_start_matches('#') {
        "io" => EffectTag::IO,
        "nondet" => EffectTag::NonDet,
        "state" => EffectTag::State,
        "cached" => EffectTag::Cached,
        _ => EffectTag::Pure,
    }
}

fn string_of(v: &Value) -> Option<String> {
    match v {
        Value::Atom(AtomKind::Str(s), _, _) | Value::Atom(AtomKind::MultilineStr(s), _, _) => {
            Some(s.clone())
        }
        _ => None,
    }
}

fn cause_from_value(v: &Value) -> Result<BottomCause> {
    // A durable cause is a tag. A tag this engine does not know, and any
    // non-tag, is `#unrecognized_cause` (D94). `#object_undecodable` remains
    // the REAL_03 §6.6 verdict for a value the decoder did not return.
    const _: () = BottomCause::CAUSE_TAG_ROUND_TRIP;
    match v {
        Value::Atom(AtomKind::Tag(t), _, _) => Ok(BottomCause::from_stored_tag(t)),
        _ => Ok(BottomCause::UnrecognizedCause),
    }
}

fn blur_cause_from_value(v: &Value) -> Result<BlurCause> {
    let tag = match v {
        Value::Atom(AtomKind::Tag(t), _, _) => t.trim_start_matches('#').to_string(),
        Value::Atom(AtomKind::Str(s), _, _) => s.clone(),
        _ => return Ok(BlurCause::Timeout),
    };
    Ok(match tag.as_str() {
        "fuel_exhausted" => BlurCause::FuelExhausted,
        "stack_overflow" => BlurCause::StackOverflow,
        "max_depth_exceeded" => BlurCause::MaxDepthExceeded,
        "timeout" => BlurCause::Timeout,
        other => BlurCause::MathSingularity(other.to_string()),
    })
}

// ── GC refs ──────────────────────────────────────────────────────────────

pub fn refs_of_value(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Combo(c) => refs_of_combo(c, out),
        Value::Union(xs) => {
            for x in xs {
                refs_of_value(x, out);
            }
        }
        Value::Atom(AtomKind::Str(s), _, _) => push_digest_string(s, out),
        Value::Thunk {
            closure, context, ..
        } => {
            for f in closure {
                refs_of_combo(f, out);
            }
            if let Some(c) = context {
                refs_of_value(c, out);
            }
        }
        Value::Blur(bd) => {
            if let Some(h) = &bd.partial {
                out.push(hex::encode(&h.digest));
            }
            if let Some(body) = &bd.partial_body {
                refs_of_value(body, out);
            }
            for rec in &bd.co_horizons {
                if let Some(h) = &rec.partial {
                    out.push(hex::encode(&h.digest));
                }
            }
        }
        Value::Range { start, end, step } => {
            refs_of_value(start, out);
            refs_of_value(end, out);
            if let Some(s) = step {
                refs_of_value(s, out);
            }
        }
        Value::Complement { within, without } => {
            refs_of_value(within, out);
            refs_of_value(without, out);
        }
        _ => {}
    }
}

fn refs_of_combo(c: &ComboVal, out: &mut Vec<String>) {
    for map in [&c.data, &c.types, &c.rules, &c.meta, &c.system, &c.local] {
        for v in map.values() {
            refs_of_value(v, out);
        }
    }
}

fn refs_of_commit(c: &Commit, follow_abandoned: bool, out: &mut Vec<String>) {
    out.push(hex::encode(&c.root.digest));
    if let Some(p) = &c.parent {
        out.push(hex::encode(&p.digest));
    }
    if let Some(ri) = &c.refine_info {
        for h in ri.source_caids.iter().chain(ri.target_caids.iter()) {
            out.push(hex::encode(&h.digest));
        }
    }
    if follow_abandoned {
        if let Some(ab) = &c.meta.abandoned {
            for s in ab {
                push_digest_string(s, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_bottom_writes_only_channelled_fields() {
        let d = BottomDetail {
            cause: BottomCause::Conflict,
            path: Some("bad".into()),
            message: Some("Incompatible types: 1 vs 2".into()),
            expected: Some(Value::from(BottomCause::Conflict)),
            found: Some(Value::from(BottomCause::Conflict)),
            involved: vec![],
            obstruction_degree: None,
            holonomy: None,
        };
        let s = write_bottom(&d, 0);
        assert!(s.contains("__nlang_bottom"), "cause wrapper missing: {s}");
        assert!(s.contains("#conflict"), "cause tag missing: {s}");
        assert!(
            !s.contains("message"),
            "unchannelled field was persisted: {s}"
        );
        assert!(
            !s.contains("expected") && !s.contains("found") && !s.contains("involved"),
            "non-channel fields leaked into the object: {s}"
        );
        // Read side still accepts a legacy `message` (S3).
        let legacy = "{ ~%__nlang_bottom: #divergent message: \"from an older engine\" }";
        let v = expr_to_value(&parse_body(legacy).expect("parse")).expect("decode");
        match v {
            Value::Bottom(detail) => {
                assert_eq!(detail.cause, BottomCause::Divergent);
                assert_eq!(
                    detail.message.as_deref(),
                    Some("from an older engine")
                );
            }
            other => panic!("expected a bottom, got {other:?}"),
        }
    }


    #[test]
    fn thunk_wrapper_roundtrips_as_thunk() {
        let src = r#"{
  ~%__nlang_thunk: #true
  ~%__nlang_expr: 1
  ~%__nlang_closure: []
}"#;
        let v = expr_to_value(&parse_body(src).expect("parse")).expect("decode");
        assert!(matches!(v, Value::Thunk { .. }), "got {v:?}");
    }
}

fn push_digest_string(s: &str, out: &mut Vec<String>) {
    if s.len() == 64
        && s.bytes()
            .all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f' | b'A'..=b'F'))
    {
        out.push(s.to_lowercase());
        return;
    }
    if let Some(d) = s.strip_prefix("hash:sha256:") {
        if let Some(hex) = d.rsplit(':').next() {
            if hex.len() == 64 {
                out.push(hex.to_lowercase());
            }
        }
    }
}
