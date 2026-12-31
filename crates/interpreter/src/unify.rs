use crate::lattice_sketch;
use crate::observation::handle_resource_exhausted;
use crate::type_constraint::{
    constrains_an_atom, get_type_constraint_name, is_type_value_combo, type_constraint_meet,
    TypeConstraint,
};
use crate::value::{
    carries_a_value, normalize_union, primary_bottom_from_culled, BlurDetail, BottomCause,
    BottomDetail, ComboVal,
    EffectTag, MasaRef, Value,
};
use crate::{mbu, EvalContext, Ouroboros};
use indexmap::{IndexMap, IndexSet};
use nlang_parser::ast::AtomKind;
use num_bigint::BigInt;
use num_traits::{ToPrimitive, Zero};
use std::cmp::Ordering;

const EPSILON_COHERENT: f64 = 0.1;

/// REAL_03 §6.7 / Q-037: `ComboVal::pending_spreads` is `#[serde(skip)]` and
/// does not enter the CAID. Two unexpanded spread results (`{ ...{ a: 1 } }`
/// and `{ ...{ b: 2 } }`) therefore share a digest, and a CAID early-out
/// would keep one operand and drop the other — including a disagreement
/// that should have been `⊥ #conflict`.
///
/// The field stays out of identity (G4). A digest that cannot see it is
/// not a license to skip work it would change.
fn caid_is_incomplete(v: &Value) -> bool {
    match v {
        Value::Combo(c) => {
            !c.pending_spreads.is_empty()
                || c.data.values().any(caid_is_incomplete)
                || c.types.values().any(caid_is_incomplete)
                || c.rules.values().any(caid_is_incomplete)
                || c.meta.values().any(caid_is_incomplete)
                || c.system.values().any(caid_is_incomplete)
                || c.local.values().any(caid_is_incomplete)
        }
        Value::Union(xs) => xs.iter().any(caid_is_incomplete),
        Value::Complement { within, without } => {
            caid_is_incomplete(within) || caid_is_incomplete(without)
        }
        _ => false,
    }
}

enum MergeDecision {
    Merge,
    H1Split { theta: f64 },
    H2Split,
}

fn phase_merge_decision(a: &ComboVal, b: &ComboVal) -> MergeDecision {
    // Step 1: MASA compatibility check (H²)
    let h2_incompatible = match (&a.masa_ref, &b.masa_ref) {
        (MasaRef::Top, _) | (_, MasaRef::Top) => false,
        (MasaRef::Digest(da), MasaRef::Digest(db)) => da != db,
    };
    if h2_incompatible {
        return MergeDecision::H2Split;
    }

    // Step 2: H¹ phase obstruction — only for explicit MASA context combos.
    // Top-MASA combos are context-free; geometric check is undefined for them.
    let theta = match (&a.masa_ref, &b.masa_ref) {
        (MasaRef::Digest(_), MasaRef::Digest(_)) => lattice_sketch::phase_diff_between(a, b),
        _ => 0.0,
    };

    // Step 3: three-way decision
    if theta < EPSILON_COHERENT {
        MergeDecision::Merge
    } else {
        MergeDecision::H1Split { theta }
    }
}

fn make_h1_split_bottom(a: &ComboVal, b: &ComboVal, theta: f64) -> Value {
    Value::Bottom(Box::new(BottomDetail {
        cause: BottomCause::H1Split,
        path: None,
        message: Some(format!(
            "H¹ phase obstruction: θ={:.4} rad ≥ ε_coherent={}",
            theta, EPSILON_COHERENT
        )),
        expected: None,
        found: None,
        involved: vec![
            Value::Combo(a.clone()).content_hash(),
            Value::Combo(b.clone()).content_hash(),
        ],
        obstruction_degree: Some(1),
        holonomy: Some(crate::value::Holonomy::Phase(theta)),
    }))
}

fn make_h2_split_bottom(a: &ComboVal, b: &ComboVal) -> Value {
    Value::Bottom(Box::new(BottomDetail {
        cause: BottomCause::H2Split,
        path: None,
        message: Some(format!(
            "H² MASA obstruction: incompatible contexts {} vs {}",
            a.masa_ref, b.masa_ref
        )),
        expected: None,
        found: None,
        involved: vec![
            Value::Combo(a.clone()).content_hash(),
            Value::Combo(b.clone()).content_hash(),
        ],
        obstruction_degree: Some(2),
        holonomy: Some(crate::value::Holonomy::NegI),
    }))
}

/// A `_` anywhere in a value: where the universe is not visible, a reading
/// of it is `_`, and `_` prints back as `_`.
fn has_top(v: &Value) -> bool {
    match v {
        Value::Top | Value::TopCaused { .. } => true,
        Value::Combo(c) => c
            .data
            .values()
            .chain(c.types.values())
            .chain(c.rules.values())
            .chain(c.meta.values())
            .chain(c.system.values())
            .chain(c.local.values())
            .any(has_top),
        Value::Union(items) => items.iter().any(has_top),
        _ => false,
    }
}

/// R-3: a function in this value was made inside a call: its closure has
/// frames (a function made at the root has none). Its printed form does not
/// carry the call's frame.
/// Q-177: a closure frame that captured nothing (the arrow's body reads none
/// of that frame's names; the frame is kept for its position) binds nothing.
fn binds_nothing(f: &Value) -> bool {
    matches!(f, Value::Combo(c) if c.data.is_empty() && c.types.is_empty() && c.rules.is_empty() && c.meta.is_empty() && c.local.is_empty())
}

/// Q-177: the parameter of one rule of an arrow, as written.
fn parameter_as_written(key: &str, rule: &ComboVal) -> Option<String> {
    if let Some(Value::Combo(_)) = rule.get_field("%params") {
        return (key.starts_with('(') && key.ends_with(')')).then(|| key.to_string());
    }
    let name = match rule.get_field("%param") {
        Some(Value::Atom(AtomKind::Str(n), _, _)) => n.clone(),
        Some(_) => return None,
        None => key.to_string(),
    };
    if name.is_empty() || name == "_" || !name.chars().all(|ch| ch.is_alphanumeric() || ch == '_') {
        return None;
    }
    match rule.get_field("%pattern") {
        None => Some(name),
        Some(Value::Combo(t)) if matches!(t.get_field("%kind"), Some(Value::Atom(AtomKind::Tag(k), _, _)) if k == "type") => {
            match t.get_field("%name") {
                Some(Value::Atom(AtomKind::Str(n), _, _)) => Some(format!("{name} @{n}")),
                _ => None,
            }
        }
        Some(pat) => Some(format!("{name} @{{ {} }}", pat.to_nlang(0))),
    }
}

/// Q-177: an arrow value that binds nothing — one rule, every closure frame
/// empty — as the arrow it was written as.
fn arrow_as_written(v: &Value) -> Option<Value> {
    let Value::Combo(c) = v else { return None };
    if !c.data.is_empty() || !c.types.is_empty() || !c.rules.is_empty() || !c.local.is_empty()
        || !c.meta.keys().all(|m| ["kind", "morphism", "rules", "effect"].contains(&m.as_str())) || !["kind", "morphism", "rules"].iter().all(|m| c.meta.get(*m).is_some())
    {
        return None;
    }
    let Some(Value::Combo(rs)) = c.get_field("%rules") else { return None };
    let mut entries = rs.data.iter().chain(rs.rules.iter());
    let (k, rule) = entries.next()?;
    if entries.next().is_some() || !rs.types.is_empty() || !rs.meta.keys().all(|m| m == "effect") {
        return None;
    }
    let Value::Combo(rc) = rule else { return None };
    if !rc.data.is_empty() || !rc.meta.keys().all(|m| ["closure", "code", "param", "params", "pattern", "effect"].contains(&m.as_str())) {
        return None;
    }
    let Some(Value::Code(code)) = rc.get_field("%code") else { return None };
    let Some(Value::Combo(frames)) = rc.get_field("%closure") else { return None };
    // Q-181: a frame that binds names (a sibling the arrow reads in its
    // record) is written too: the record read back builds the frame again,
    // and the reading back decides.
    if !frames.data.values().all(|f| matches!(f, Value::Combo(fc) if fc.types.is_empty() && fc.rules.is_empty() && fc.meta.is_empty() && fc.local.is_empty())) {
        return None;
    }
    let param = parameter_as_written(k, rc)?;
    let e = nlang_parser::parse_stored_expr(&format!("({param} -> {})", code.to_nlang(0))).ok()?;
    Some(Value::Thunk { expr: std::sync::Arc::new(e), closure: Vec::new(), context: None, effect: v.effect() })
}

/// Q-177: a value with each arrow that binds nothing in its data and rules
/// axes written as the arrow; None when there is none.
fn arrows_as_written(v: &Value) -> Option<Value> {
    if let Some(a) = arrow_as_written(v) {
        return Some(a);
    }
    let Value::Combo(c) = v else { return None };
    let mut out = c.clone();
    let mut any = false;
    for (k, x) in c.data.iter() {
        if let Some(w) = arrows_as_written(x) {
            out.data.insert(k.clone(), w);
            any = true;
        }
    }
    for (k, x) in c.rules.iter() {
        if let Some(w) = arrows_as_written(x) {
            out.rules.insert(k.clone(), w);
            any = true;
        }
    }
    any.then(|| Value::Combo(out))
}


/// Q-179: two values are one durable value when they hash alike, or when they
/// hash alike as the store keeps them — a propagated effect is the hashed
/// `%effect` field there (O61), and a value read back from the store carries
/// that field where the same value worked out now carries only the slot.
/// Q-179: the value with each `%effect` field that only restates the effect
/// slot removed — the field the store writes for a propagated effect (O61),
/// which the source never wrote.
fn without_restated_effects(v: &Value) -> Value {
    match v {
        Value::Combo(c) => {
            let mut out = c.clone();
            for x in out.data.values_mut().chain(out.rules.values_mut()) {
                *x = without_restated_effects(x);
            }
            if !out.effect.is_pure() && out.meta.get("effect").map(|e| e.content_hash()) == Some(crate::value::effect_tag_value(out.effect).content_hash()) {
                out.meta.shift_remove("effect");
            }
            Value::Combo(out)
        }
        _ => v.clone(),
    }
}

/// Q-181: the value with each function bound in a closure frame compared
/// without its own frames that bind nothing — the store writes a frame's
/// fields with no frame of their own, where the same sibling built in its
/// record has one that binds nothing (Q-177). A function's own frames stay.
fn without_empty_frames(v: &Value) -> Value {
    frames_as_stored(v, false)
}

fn frames_as_stored(v: &Value, bound: bool) -> Value {
    match v {
        Value::Combo(c) => {
            let mut out = c.clone();
            for x in out.data.values_mut().chain(out.rules.values_mut()) {
                *x = frames_as_stored(x, bound);
            }
            for (k, x) in out.meta.iter_mut() {
                if k != "closure" {
                    *x = frames_as_stored(x, bound);
                }
            }
            if let Some(Value::Combo(fr)) = out.meta.get("closure") {
                let mut fr = fr.clone();
                if bound {
                    fr.data.retain(|_, f| !binds_nothing(f));
                }
                for f in fr.data.values_mut() {
                    *f = frames_as_stored(f, true);
                }
                out.meta.insert("closure".to_string(), Value::Combo(fr));
            }
            Value::Combo(out)
        }
        _ => v.clone(),
    }
}

fn one_durable_value(a: &Value, b: &Value) -> bool {
    a.content_hash() == b.content_hash() || a.for_cas_storage().content_hash() == b.for_cas_storage().content_hash()
}

pub(crate) fn holds_call_names(v: &Value) -> bool {
    match v {
        Value::Combo(c) => {
            if let Some(Value::Combo(frames)) = c.get_field("%closure") {
                if !frames.data.is_empty() {
                    return true;
                }
            }
            c.data
                .values()
                .chain(c.types.values())
                .chain(c.rules.values())
                .chain(c.meta.values())
                .chain(c.local.values())
                .any(holds_call_names)
        }
        _ => false,
    }
}

/// Q-181: a function in this value was made in a call — as `holds_call_names`,
/// except a function one of whose frames binds fields of the record that
/// holds it there (frame i, the i-th record holding it), every other frame
/// binding nothing: it was made in that record.
fn holds_call_names_in(v: &Value, held_in: &[&ComboVal]) -> bool {
    match v {
        Value::Combo(c) => {
            if let Some(Value::Combo(frames)) = c.get_field("%closure") {
                if !frames.data.is_empty() && frames.data.values().all(binds_nothing) {
                    return true;
                }
                for (i, f) in frames.data.values().enumerate() {
                    if binds_nothing(f) {
                        continue;
                    }
                    let Value::Combo(fc) = f else { return true };
                    let Some(r) = held_in.get(i) else { return true };
                    if !fc.types.is_empty() || !fc.rules.is_empty() || !fc.meta.is_empty() || !fc.local.is_empty()
                        || !fc.data.keys().all(|k| r.data.contains_key(k))
                    {
                        return true;
                    }
                }
            }
            let is_record = c.get_field("%rules").is_none() && c.get_field("%closure").is_none();
            let mut inner: Vec<&ComboVal> = held_in.to_vec();
            if is_record {
                inner.push(c);
            }
            c.data
                .values()
                .chain(c.types.values())
                .chain(c.rules.values())
                .chain(c.meta.values())
                .chain(c.local.values())
                .any(|x| holds_call_names_in(x, &inner))
        }
        _ => false,
    }
}

/// Q-148: two applications written alike that do an effect (Q-126 clause
/// 3). In the same frames they are the expression `e1 & e2` there, each
/// side where it was written: it prints back, and observing it does each.
/// Otherwise a meet waiting for both.
fn two_applications(a: Value, b: Value) -> Value {
    if let (
        Value::Thunk { expr: e1, closure: c1, context: None, effect: f1 },
        Value::Thunk { expr: e2, closure: c2, context: None, effect: f2 },
    ) = (&a, &b)
    {
        let same_frames = c1.len() == c2.len()
            && c1.iter().zip(c2.iter()).all(|(f, g)| std::sync::Arc::ptr_eq(f, g) || f.content_hash() == g.content_hash());
        let two_places = crate::FOLDING.with(|f| f.get())
            || (!e1.span.is_unknown() && !e2.span.is_unknown() && e1.span != e2.span);
        if two_places && same_frames && !c1.iter().any(|f| crate::value::is_meet_frame(f)) {
            return Value::Thunk {
                expr: std::sync::Arc::new(nlang_parser::ast::Expr {
                    kind: nlang_parser::ast::ExprKind::Meet(Box::new((**e1).clone()), Box::new((**e2).clone())),
                    span: nlang_parser::ast::Span::unknown(),
                }),
                closure: c1.clone(),
                context: None,
                effect: f1.union(*f2),
            };
        }
    }
    crate::value::pending_meet(a, b)
}

/// Q-152: two effect applications met in the universe's own merge are one
/// expression `e1 & e2` (an `e1 & … & en` already kept takes one more):
/// observing it does each once (Q-126 clause 3). Kept as a meet left for the
/// node, two sides stored alike were one field to the observation, done
/// once: a record written four times did three. Their frames are one: alike,
/// or each the written node the two writes meet on (D118: a field of a met
/// node reads its names there); a call's input is not joined to another.
fn more_applications(a: &Value, b: &Value) -> Option<Value> {
    let (
        Value::Thunk { expr: e1, closure: c1, context: None, effect: f1 },
        Value::Thunk { expr: e2, closure: c2, context: None, effect: f2 },
    ) = (a, b)
    else {
        return None;
    };
    let one_frame = c1.len() == c2.len()
        && c1.iter().zip(c2.iter()).all(|(f, g)| {
            std::sync::Arc::ptr_eq(f, g) || f.content_hash() == g.content_hash() || (f.node_id != 0 && g.node_id != 0)
        });
    one_frame.then(|| Value::Thunk {
        expr: std::sync::Arc::new(nlang_parser::ast::Expr {
            kind: nlang_parser::ast::ExprKind::Meet(Box::new((**e1).clone()), Box::new((**e2).clone())),
            span: nlang_parser::ast::Span::unknown(),
        }),
        closure: c1.clone(),
        context: None,
        effect: f1.union(*f2),
    })
}

/// Q-190 R-2: `...{ k: n }`: a record literal spread where it is written,
/// a field of it reading a name of the universe.
fn a_literal_that_reads(e: &nlang_parser::ast::Expr) -> bool {
    use nlang_parser::ast::ExprKind;
    let core = if let ExprKind::Spread(inner) = &e.kind { inner.as_ref() } else { e };
    matches!(core.kind, ExprKind::Combo { .. })
        && crate::eval::names_read(core, &std::collections::HashSet::new()).iter().any(|n| of_the_universe(n))
}

/// `...{ .. }`, itself spreading nothing.
pub(crate) fn spreads_a_literal_in_place(v: &Value) -> bool {
    matches!(v, Value::Thunk { expr, .. } if spreads_a_literal(expr))
}

pub(crate) fn spreads_a_reading_literal(v: &Value) -> bool {
    matches!(v, Value::Thunk { expr, .. } if a_literal_that_reads(expr))
}

/// P2e (store form): a spread that reads a universe name (`...c`, `...s.t`).
pub(crate) fn spread_reads_a_name(v: &Value) -> bool {
    use nlang_parser::ast::ExprKind;
    let Value::Thunk { expr, .. } = v else { return false };
    match &expr.kind {
        ExprKind::Path(_) => true,
        ExprKind::Spread(inner) => matches!(inner.kind, ExprKind::Path(_)),
        _ => false,
    }
}

/// `...{ k: n }`: a record literal that spreads nothing itself.
pub(crate) fn spreads_a_literal(expr: &nlang_parser::ast::Expr) -> bool {
    use nlang_parser::ast::ExprKind;
    let core = if let ExprKind::Spread(inner) = &expr.kind { inner.as_ref() } else { expr };
    matches!(&core.kind, ExprKind::Combo { fields, .. } if !fields.iter().any(|f| matches!(f.value.kind, ExprKind::Spread(_))))
}

/// Q-188: a spread whose source is an expression that reads the universe
/// (`...(c & { y: 1 })`, `...(f 1)`).
fn spread_may_wait(v: &Value) -> bool {
    let Value::Thunk { expr, effect, .. } = v else { return false };
    // A record literal lands: its fields are definitions as they are. Not one
    // that spreads something itself, nor (R-2) one a field of which reads a
    // name: landed, it would read what that name is at this moment.
    if spreads_a_literal(expr) && !a_literal_that_reads(expr) {
        return false;
    }
    let mut root = std::collections::HashSet::new();
    crate::universe::root_names(expr, &mut root);
    // A builtin type and a system path are no names of the universe (Q-106).
    let named = |n: &String| !n.starts_with("~%") && n != "_" && !crate::type_constraint::TypeConstraint::is_builtin_type_name(n.trim_start_matches('@'));
    effect.is_pure() && (!root.is_empty() || crate::eval::spread_free_names(expr, &Default::default()).iter().any(named))
}

/// Q-192 R-2: a spread that may wait, read in a node named by its path.
fn waits_for_a_path(v: &Value) -> bool {
    spread_may_wait(v) && matches!(v, Value::Thunk { closure, .. } if closure.iter().any(|f| crate::value::frame_path(f).is_some()))
}

/// Q-188: no field of `v` is code that does an effect when it is read. An
/// answer already stored carries its label and does nothing again.
fn nothing_left_to_do(v: &Value) -> bool {
    match v {
        Value::Thunk { effect, .. } => effect.is_pure(),
        Value::Combo(c) => {
            [&c.data, &c.types, &c.rules, &c.meta, &c.system, &c.local].iter().all(|a| a.values().all(nothing_left_to_do))
                && c.pending_spreads.iter().all(nothing_left_to_do)
        }
        _ => true,
    }
}

impl Ouroboros {
    /// Q-188: does this spread stay as written in what the universe stores?
    /// One that reads a universe name does (a reading, D112). So does an
    /// expression that reads the universe, if it makes a record and does no
    /// effect of its own (tried once as bookkeeping): landed, the record would
    /// keep the answer of this moment (D110), or half of one while the name is
    /// not there. One that does an effect lands: its answer is stored (D131).
    fn spread_waits(&self, v: &Value, holder: &ComboVal, ctx: &EvalContext) -> bool {
        spread_reads_a_name(v)
            || (spread_may_wait(v) && {
                let mut c = self.write_context().unwrap_or_else(|| ctx.clone());
                let mut alone = holder.clone();
                alone.pending_spreads = vec![v.clone()];
                let own = || crate::EFFECTS_SKIPPED.with(|n| n.get()) - crate::OTHER_SKIPPED.with(|n| n.get());
                let before = own();
                let out = crate::bookkeeping(|| self.expand_combo_pending(alone, &mut c));
                // A source that is ⊥ is judged at this write, as before.
                matches!(out, Value::Combo(_)) && own() == before && {
                    if matches!(v, Value::Thunk { expr, .. } if a_literal_that_reads(expr)) {
                        // R-2: a literal's fields are not worked out by
                        // spreading it. They are asked by working them out: a
                        // label says what a field reads, not what it does.
                        // R-3: a cell worked out before is not counted again; one
                        // whose own code does an effect says so.
                        let quiet = !self.a_field_does_an_effect(&out, &c);
                        crate::bookkeeping(|| self.force_each_cell(out, &mut c));
                        quiet && own() == before
                    } else {
                        nothing_left_to_do(&out)
                    }
                }
            })
    }

    /// Q-190 R-3: a field of `v` whose own code, not what it reads, does an
    /// effect (`own_effect`, D131).
    fn a_field_does_an_effect(&self, v: &Value, ctx: &EvalContext) -> bool {
        match v {
            Value::Thunk { expr, closure, effect, .. } => !effect.is_pure() && {
                let mut at = ctx.clone();
                at.scopes = closure.clone();
                !self.own_effect(expr, &at).is_pure()
            },
            Value::Combo(c) => c.data.values().chain(c.pending_spreads.iter()).any(|x| self.a_field_does_an_effect(x, ctx)),
            _ => false,
        }
    }

    fn any_waits(&self, side: &ComboVal, ctx: &EvalContext) -> bool {
        side.pending_spreads.iter().any(spread_reads_a_name)
            || side.pending_spreads.iter().any(|v| self.spread_waits(v, side, ctx))
    }

    /// P2e (store form): land a record's spreads of literals; a spread that
    /// reads the universe stays pending (a reading, D112).
    pub(crate) fn land_written_spreads(&self, mut m: ComboVal, c: &mut EvalContext) -> Value {
        let whole = ComboVal { pending_spreads: Vec::new(), ..m.clone() };
        let (keep, now): (Vec<Value>, Vec<Value>) =
            std::mem::take(&mut m.pending_spreads).into_iter().partition(|v| self.spread_waits(v, &whole, c));
        m.pending_spreads = now;
        let mut out = if m.pending_spreads.is_empty() { Value::Combo(m) } else { self.expand_combo_pending(m, c) };
        if let Value::Combo(o) = &mut out {
            if !keep.is_empty() {
                o.pending_spreads.extend(keep);
                *o.cache_id.write().unwrap() = None;
            }
        }
        out
    }
}

/// P2a (store form): every field is code whose frames are path frames, or a
/// pure value that is not a function; records alike, field by field.
fn node_scoped(v: &Value) -> bool {
    match v {
        Value::Thunk { closure, effect, context, .. } => {
            effect.is_pure() && context.is_none() && closure.iter().all(|f| crate::value::frame_path(f).is_some())
        }
        Value::Combo(c) => {
            c.meta.get("morphism").is_none()
                && c.get_field("%closure").is_none()
                && [&c.data, &c.types, &c.rules, &c.meta, &c.system, &c.local].iter().all(|a| a.values().all(node_scoped))
        }
        other => other.effect().is_pure() && !matches!(other, Value::Bottom(_)),
    }
}

/// Q-092: a write that reads the universe met a value whose syntax this
/// engine cannot write back. Refused rather than kept without one side.
#[allow(dead_code)]
fn cannot_keep(v: &Value) -> Value {
    Value::Bottom(Box::new(BottomDetail {
        cause: BottomCause::Conflict,
        message: Some(format!(
            "cannot keep the meet of a reading of the universe with {}: it does not print back as what it reads (pin a new value to replace it)",
            v.to_nlang(0)
        )),
        ..Default::default()
    }))
}

/// Q-173: `_` as a meet sees it — the value Top, the atom `_`, or a field
/// written `k: _` (a thunk of the literal, not yet forced). A meet with it
/// intersects nothing.
fn is_written_top(v: &Value) -> bool {
    match v {
        Value::Top | Value::Atom(AtomKind::Top, _, _) => true,
        Value::Thunk { expr, .. } => matches!(expr.kind, nlang_parser::ast::ExprKind::Atom(AtomKind::Top)),
        _ => false,
    }
}

impl Ouroboros {
    /// D113 (Q-120): a meet with no observation around it is one the
    /// universe makes for itself (is a member already at HEAD, would
    /// `status` list it, does it hold anything to commit). It spends no
    /// fuel; a definition forced on the way is metered. Metered, a member
    /// of more than two thousand fields ran out and `commit` stopped naming
    /// the HEAD that already held it.
    pub fn unify(&self, a: Value, b: Value) -> Value {
        let mut ctx = self.eval_context();
        let free = crate::FREE_MEET.with(|c| c.replace(true));
        let r = self.unify_internal(a, b, &mut ctx);
        crate::FREE_MEET.with(|c| c.set(free));
        r
    }

    /// Q-092: the meet of two writes to the universe. Each coordinate is
    /// decided where the two roots meet it: a coordinate whose value reads
    /// the universe keeps the meet of the writes' syntax; below a coordinate
    /// the meet is ordinary.
    pub fn unify_universe(&self, a: Value, b: Value) -> Value {
        let outer = crate::DEFER_RECIPES.with(|c| c.replace(1));
        let merging = crate::UNMETERED_MERGE.with(|c| c.replace(true));
        let r = self.unify(a, b);
        crate::UNMETERED_MERGE.with(|c| c.set(merging));
        crate::DEFER_RECIPES.with(|c| c.set(outer));
        r
    }

    /// Q-151: the meet of a root and a whole write, judged in the universe
    /// they make (the root, and the write as its working set): a recipe
    /// written at the top reads its names there.
    pub fn unify_universe_in_write(&self, root: ComboVal, write: ComboVal) -> Value {
        let seat = crate::WriteSeat { root: std::sync::Arc::new(root.clone()), staged: Some(std::sync::Arc::new(write.clone())) };
        crate::in_write(seat, || self.unify_universe(Value::Combo(root), Value::Combo(write)))
    }

    /// D113: a meet the universe makes for itself outside `unify_universe`
    /// (a field or spread staged over what is there, refine's check). It
    /// spends no fuel; a definition forced on the way is metered.
    pub fn unify_unmetered(&self, a: Value, b: Value, ctx: &mut EvalContext) -> Value {
        let merging = crate::UNMETERED_MERGE.with(|c| c.replace(true));
        let r = self.unify_internal(a, b, ctx);
        crate::UNMETERED_MERGE.with(|c| c.set(merging));
        r
    }

    /// D110 and D127: does reading this value read the universe, and does it
    /// read, somewhere, as a horizon? One walk answers both.
    /// Q-187 (I-408, I-334): a field's definition is a set of conjuncts in
    /// canonical order (meta/oo/store_form.md §1): `e1 & e2` written as one
    /// expression and the same writes apart are the same conjuncts; records
    /// meet field by field (P2b). Whichever writes came first, the commit
    /// stores one form: the met record when every conjunct is a record;
    /// otherwise one `&` of syntax, the met record printed back and the other
    /// conjuncts as written, in canonical order — the form a meet the universe
    /// keeps as syntax has. Only when every conjunct is pure, none is a
    /// horizon, and building one did no effect (Q-126 clause 3; D127; Q-151):
    /// otherwise the meet is stored as it is. `at` is the field's path.
    /// Returns whether the normal form was written.
    pub(crate) fn canon_conjuncts(&self, v: Value, at: &[String], ctx: &mut EvalContext) -> (Value, bool) {
        // R-3: a label that is all in the cells it reads (D131) may arrive
        // after the definition; it does not change what was written.
        let label = v.effect();
        if !label.is_pure() {
            if let Some(bare) = self.without_read_labels(&v, ctx) {
                match self.canon_pure_conjuncts(bare, at, ctx) {
                    (Value::Thunk { expr, closure, context, .. }, true) => {
                        return (Value::Thunk { expr, closure, context, effect: label }, true);
                    }
                    (Value::Combo(m), true) => return (self.with_read_labels(Value::Combo(m), ctx), true),
                    _ => {}
                }
            }
            return (v, false);
        }
        self.canon_pure_conjuncts(v, at, ctx)
    }

    /// Q-187 R-4: whether each conjunct of `new`, a meet as written, is one
    /// `held` has: the same code read in the same nodes, or a record each of
    /// whose fields is. `x & y & y` is `x & y`; the stored order is not the
    /// written one, so the two are compared as sets. Not when working `new`
    /// out does an effect: two applications are two (Q-126 clause 3).
    fn adds_nothing(&self, held: &Value, new: &Value, ctx: &EvalContext) -> bool {
        let Value::Thunk { context: None, .. } = new else { return false };
        let mut parts = Vec::new();
        split_conjuncts(new, &mut parts);
        // Q-190 R-4: one closed record written again is as good as several.
        let closed = |p: &Value| matches!(p, Value::Thunk { expr, .. } if matches!(expr.kind, nlang_parser::ast::ExprKind::Combo { closed: true, .. }));
        if (parts.len() < 2 && !parts.iter().any(closed)) || !parts.iter().all(|p| holds_conjunct(held, p)) {
            return false;
        }
        let Some(bare) = self.without_read_labels(new, ctx) else { return false };
        let skipped = crate::EFFECTS_SKIPPED.with(|c| c.get());
        let mut at = self.write_context().unwrap_or_else(|| ctx.clone());
        let _ = crate::bookkeeping(|| {
            let got = self.force_collapsed(bare, &mut at);
            self.force_each_cell(got, &mut at)
        });
        crate::EFFECTS_SKIPPED.with(|c| c.get()) == skipped
    }

    /// Q-187 R-3: a meet whose conjuncts do no effect of their own, without
    /// the labels of what they read; `None` when one does its own.
    pub(crate) fn without_read_labels(&self, v: &Value, ctx: &EvalContext) -> Option<Value> {
        match v {
            Value::Thunk { expr, closure, context, effect } => {
                let mut closure = closure.clone();
                if let Some(f) = closure.first().filter(|f| crate::value::is_meet_frame(f)) {
                    let mut f = (**f).clone();
                    for side in f.local.values_mut() {
                        *side = self.without_read_labels(side, ctx)?;
                    }
                    *f.cache_id.write().unwrap() = None;
                    closure[0] = std::sync::Arc::new(f);
                } else if !effect.is_pure() {
                    let mut at = ctx.clone();
                    at.scopes = closure.clone();
                    if !self.own_effect(expr, &at).is_pure() {
                        return None;
                    }
                }
                Some(Value::Thunk { expr: expr.clone(), closure, context: context.clone(), effect: EffectTag::Pure })
            }
            other if other.effect().is_pure() => Some(other.clone()),
            // R-5: a record the store holds, as `with_read_labels` made it.
            Value::Combo(c) if plain_data(c) && !c.closed && c.pending_spreads.is_empty() => {
                let mut c = c.clone();
                for (_, x) in c.data.iter_mut() {
                    *x = self.without_read_labels(x, ctx)?;
                }
                c.meta.shift_remove("effect");
                c.effect = EffectTag::Pure;
                *c.cache_id.write().unwrap() = None;
                let bare = Value::Combo(c);
                bare.effect().is_pure().then_some(bare)
            }
            _ => None,
        }
    }

    /// Q-187 R-3: the labels back, each field's as its code reads now.
    fn with_read_labels(&self, v: Value, ctx: &EvalContext) -> Value {
        match v {
            // R-4: a meet waiting for the node reads what its sides read.
            Value::Thunk { expr, mut closure, context, effect }
                if closure.first().is_some_and(|f| crate::value::is_meet_frame(f)) =>
            {
                let mut f = (*closure[0]).clone();
                let mut effect = effect;
                for side in f.local.values_mut() {
                    let w = std::mem::replace(side, Value::Top);
                    *side = self.with_read_labels(w, ctx);
                    effect = effect.union(side.effect());
                }
                *f.cache_id.write().unwrap() = None;
                closure[0] = std::sync::Arc::new(f);
                Value::Thunk { expr, closure, context, effect }
            }
            Value::Thunk { expr, closure, context, effect } if effect.is_pure() => {
                let mut at = ctx.clone();
                at.scopes = closure.clone();
                let effect = self.predict_effect(&expr, &at);
                Value::Thunk { expr, closure, context, effect }
            }
            Value::Combo(mut c) if plain_data(&c) => {
                for (_, x) in c.data.iter_mut() {
                    let w = std::mem::replace(x, Value::Top);
                    *x = self.with_read_labels(w, ctx);
                    if !c.closed {
                        c.effect = c.effect.union(x.effect());
                    }
                }
                *c.cache_id.write().unwrap() = None;
                Value::Combo(c)
            }
            other => other,
        }
    }

    fn canon_pure_conjuncts(&self, v: Value, at: &[String], ctx: &mut EvalContext) -> (Value, bool) {
        let is_meet = match &v {
            Value::Thunk { expr, closure, .. } => {
                closure.first().is_some_and(|f| crate::value::is_meet_frame(f))
                    || matches!(expr.kind, nlang_parser::ast::ExprKind::Meet(..))
            }
            _ => false,
        };
        if !is_meet || !v.effect().is_pure() {
            return (v, false);
        }
        let mut parts = Vec::new();
        split_conjuncts(&v, &mut parts);
        // Q-189 R-4: `x & _` is x.
        if parts.iter().any(|p| !matches!(p, Value::Top)) {
            parts.retain(|p| !matches!(p, Value::Top));
        }
        if parts.is_empty() {
            return (v, false);
        }
        // Two written alike that read the universe may be two applications
        // of an effect its label does not show (Q-126 clause 3); a path read
        // twice applies nothing and is one conjunct.
        for (i, x) in parts.iter().enumerate() {
            let hx = x.content_hash();
            let a_path = matches!(x, Value::Thunk { expr, .. } if matches!(expr.kind, nlang_parser::ast::ExprKind::Path(_)));
            if !a_path && parts[i + 1..].iter().any(|y| y.content_hash() == hx) && (self.reads_world_or_horizon(x).0 || reads_a_name(x)) {
                return (v, false);
            }
        }
        let mut records: Vec<ComboVal> = Vec::new();
        let mut codes: Vec<Value> = Vec::new();
        // R-1: unions of data, met into the record's data below.
        let mut unions: Vec<Value> = Vec::new();
        // Q-190 R-1: records alone, a spread waiting in one, stay as written.
        let mut spreads = false;
        // Decided conjuncts that are not records: (what they answer, as written).
        let mut decided: Vec<(Value, Value)> = Vec::new();
        for p in parts {
            if closed_reader(&p) {
                return (v, false);
            }
            if !p.effect().is_pure() || crate::universe::holds_an_effect_recipe(&p) {
                return (v, false);
            }
            // An atom literal reads nothing and is no horizon.
            let literal = matches!(&p, Value::Thunk { expr, .. } if matches!(expr.kind, nlang_parser::ast::ExprKind::Atom(_)))
                || matches!(p, Value::Atom(..));
            let (read, horizon) = if literal { (false, false) } else { self.reads_world_or_horizon(&p) };
            if horizon {
                return (v, false);
            }
            // A conjunct that reads any name (a sibling too) is a reader.
            let read = read || reads_a_name(&p);
            let skipped = crate::EFFECTS_SKIPPED.with(|c| c.get());
            let built = match crate::value::atom_as_written(p.clone()) {
                a @ Value::Atom(..) if literal => Some(a),
                _ => self.conjunct_built(&p, read),
            };
            if crate::EFFECTS_SKIPPED.with(|c| c.get()) != skipped {
                return (v, false);
            }
            match built {
                // Q-189: a list is met element by element here as well.
                Some(Value::Combo(c)) if plain_data(&c) => {
                    // Q-190 R-1: at any depth; printed, the spread is gone.
                    if crate::universe::holds_an_effect_recipe(&Value::Combo(c.clone())) {
                        return (v, false);
                    }
                    spreads |= holds_a_waiting_spread(&c);
                    records.push(c);
                }
                // A closed pure union of records or atoms is its value, each
                // cell of it (D110); a type or a range is a constraint and
                // stays as written.
                // Q-192 R-2: not one a branch of which reads its own field.
                Some(b @ Value::Union(_)) if !read && union_of_data(&b) && !matches!(&p, Value::Thunk { expr, .. } if reads_a_sibling(expr)) => {
                    let mut c = self.eval_context();
                    let b = crate::bookkeeping(|| self.force_each_cell(b, &mut c));
                    if crate::EFFECTS_SKIPPED.with(|c| c.get()) != skipped {
                        return (v, false);
                    }
                    unions.push(b);
                }
                Some(b) if !read && !matches!(b, Value::Bottom(_) | Value::Top | Value::Thunk { .. }) => {
                    decided.push((b, p));
                }
                _ => match code_conjunct(p, at) {
                    Some(q) => codes.push(q),
                    None => return (v, false),
                },
            }
        }
        // D127 R-1: the decided ones meet into one value when one is an atom.
        if decided.iter().any(|(b, _)| matches!(b, Value::Atom(..))) {
            let mut vals: Vec<Value> = decided.into_iter().map(|(b, _)| b).collect();
            vals.sort_by_key(|x| x.content_hash().to_string());
            let mut it = vals.into_iter();
            let first = it.next().unwrap_or(Value::Top);
            let met = it.fold(first, |acc, x| self.unify_internal(acc, x, ctx));
            if !matches!(met, Value::Atom(..)) {
                return (v, false);
            }
            codes.push(met);
        } else {
            for (_, p) in decided {
                match code_conjunct(p, at) {
                    Some(q) => codes.push(q),
                    None => return (v, false),
                }
            }
        }
        if spreads && codes.is_empty() && unions.is_empty() {
            return (v, false);
        }
        records.sort_by_key(|c| Value::Combo(c.clone()).content_hash().to_string());
        let mut merged: Option<Value> = None;
        for mut c in records {
            merged = Some(match merged {
                None => Value::Combo(c),
                Some(Value::Combo(mut m)) => {
                    // Q-190 R-1: their spreads wait in the met record as they
                    // did in each; landed here, one would read this moment.
                    let mut waiting = std::mem::take(&mut m.pending_spreads);
                    for x in std::mem::take(&mut c.pending_spreads) {
                        if !waiting.iter().any(|w| same_spread(w, &x)) {
                            waiting.push(x);
                        }
                    }
                    // A key both write differently: its two values wait for the
                    // node; the projection writes that field's normal form.
                    // Q-191: a type, a meta field or a private one as well.
                    let mut both: [Vec<(String, Value)>; 4] = Default::default();
                    let axes = [("", &m.data, &mut c.data), ("@", &m.types, &mut c.types), ("%", &m.meta, &mut c.meta), ("~", &m.local, &mut c.local)];
                    for ((axis, ms, cs), both) in axes.into_iter().zip(both.iter_mut()) {
                        let keys: Vec<String> = cs.keys().cloned().collect();
                        for k in keys {
                            if let Some(mv) = ms.get(&k) {
                                let mut here = at.to_vec();
                                here.push(if k.starts_with(axis) { k.clone() } else { format!("{axis}{k}") });
                                if same_written(mv, &cs[&k], &here) {
                                    cs.shift_remove(&k);
                                    continue;
                                }
                                if mv.content_hash() != cs[&k].content_hash() {
                                    let cv = cs.shift_remove(&k).unwrap_or(Value::Top);
                                    both.push((k, crate::value::pending_meet(mv.clone(), cv)));
                                }
                            }
                        }
                    }
                    *c.cache_id.write().unwrap() = None;
                    let level = crate::DEFER_RECIPES.with(|d| d.replace(2));
                    let r = self.unify_combo(m, c, ctx);
                    crate::DEFER_RECIPES.with(|d| d.set(level));
                    match r {
                        Value::Combo(mut r) => {
                            let r_axes = [&mut r.data, &mut r.types, &mut r.meta, &mut r.local];
                            for (into, both) in r_axes.into_iter().zip(both) {
                                into.extend(both);
                            }
                            r.pending_spreads.append(&mut waiting);
                            *r.cache_id.write().unwrap() = None;
                            Value::Combo(r)
                        }
                        other => other,
                    }
                }
                Some(_) => return (v, false),
            });
        }
        if merged.as_ref().is_some_and(|m| !matches!(m, Value::Combo(_))) {
            return (v, false);
        }
        // Q-190: its code names the nodes it is written in first: a frame that
        // stands for one binds nothing, as a call's does. Q-192: whatever it
        // is met with — but not where an effect is still to be done: it is
        // done on the way to the store, before any path leads to its node.
        if !unions.is_empty() || !merged.as_ref().is_some_and(|m| self.may_do_an_effect(m, ctx)) {
            if let Some(Value::Combo(m)) = &mut merged {
                names_its_nodes(m, at);
            }
        }
        if !unions.is_empty() {
            // R-1: the record's data and the unions met by value, as the
            // universe meets them apart; the reading fields stay a record.
            let codes_before = codes.len();
            let mut vals = unions;
            let mut reading: Option<ComboVal> = None;
            if let Some(Value::Combo(m)) = merged.take() {
                let (mut d, mut r) = split_reading(&m);
                if !d.data.is_empty() && holds_a_field(&r) {
                    both_declare(&mut d, &mut r);
                }
                if !d.data.is_empty() {
                    vals.push(Value::Combo(d));
                }
                if holds_a_field(&r) {
                    reading = Some(r);
                }
            }
            vals.sort_by_key(|x| x.content_hash().to_string());
            let skipped = crate::EFFECTS_SKIPPED.with(|c| c.get());
            let mut it = vals.into_iter();
            let first = it.next().unwrap_or(Value::Top);
            let met = it.fold(first, |acc, x| self.unify_internal(acc, x, ctx));
            let mut c = self.eval_context();
            let met = crate::bookkeeping(|| self.force_each_cell(met, &mut c));
            let met = self.closed_arrows_built_again(met, at.len().saturating_sub(1));
            if crate::EFFECTS_SKIPPED.with(|c| c.get()) != skipped
                || matches!(met, Value::Bottom(_) | Value::Top | Value::Thunk { .. })
            {
                return (v, false);
            }
            merged = reading.map(Value::Combo);
            if merged.is_none() && codes_before == 0 {
                return (met, true);
            }
            codes.push(met);
        }
        if codes.is_empty() {
            return match merged {
                Some(m) => (m, true),
                None => (v, false),
            };
        }
        // One `&` of syntax, as the meet kept as syntax holds it.
        let mut exprs: Vec<nlang_parser::ast::Expr> = Vec::new();
        let mut printed = true;
        if let Some(Value::Combo(m)) = merged.clone() {
            // As the commit stores it: the record committed alone at this
            // path (Q-186, project_meet_sides).
            let skipped = crate::EFFECTS_SKIPPED.with(|c| c.get());
            let stored = crate::bookkeeping(|| self.project_for_commit(Value::Combo(m.clone()), None, ctx));
            if crate::EFFECTS_SKIPPED.with(|c| c.get()) != skipped {
                return (v, false);
            }
            let Value::Combo(mut m2) = stored else {
                return (v, false);
            };
            // R-2: a record that holds a ⊥ refuses every later write into it:
            // the conjuncts stay as written.
            if !Value::Combo(m2.clone()).bottom_leaves().is_empty() {
                return (v, false);
            }
            self.closed_fields_answered(&mut m2);
            self.closed_arrows_written_back(&mut m2);
            if crate::EFFECTS_SKIPPED.with(|c| c.get()) != skipped {
                return (v, false);
            }
            // R-1: a field may be a record in which a spread waits.
            let whole = Value::Combo(m2.clone());
            match self.answer_syntax(&whole).or_else(|| prints_in_part(&whole).then(|| literal_of_stored(m2.clone(), at)).flatten()) {
                Some(e) => exprs.push(e),
                None => {
                    printed = false;
                    // Q-189 R-4: kept as it is, its code reads in every node
                    // above it, as the one syntax would.
                    if at_its_nodes(&mut m2, at) {
                        merged = Some(Value::Combo(m2));
                    }
                }
            }
        }
        for q in &codes {
            match q {
                Value::Thunk { expr, .. } => exprs.push((**expr).clone()),
                other => match self.answer_syntax(other) {
                    Some(e) => exprs.push(e),
                    None => printed = false,
                },
            }
        }
        if !printed {
            // The met record does not print back: each conjunct in its frame,
            // in canonical order. R-4: by what is written first: an address
            // also says which frames it is read in, and those are named
            // differently before the commit and after it.
            let mut all: Vec<(String, String, Value)> =
                codes.into_iter().chain(merged).map(|x| (x.to_nlang(0), x.content_hash().to_string(), x)).collect();
            all.sort_by(|x, y| (&x.0, &x.1).cmp(&(&y.0, &y.1)));
            all.dedup_by(|x, y| x.1 == y.1);
            let out = all.into_iter().map(|(_, _, x)| x).reduce(crate::value::pending_meet_as_given);
            return match out {
                Some(o) => (o, true),
                None => (v, false),
            };
        }
        let mut keyed: Vec<(String, nlang_parser::ast::Expr)> = exprs.into_iter().map(|e| (e.to_nlang(0), e)).collect();
        keyed.sort_by(|x, y| x.0.cmp(&y.0));
        keyed.dedup_by(|x, y| x.0 == y.0);
        let mut it = keyed.into_iter().map(|(_, e)| e);
        let Some(first) = it.next() else {
            return (v, false);
        };
        let expr = it.fold(first, |acc, e| {
            let span = acc.span;
            nlang_parser::ast::Expr::new(nlang_parser::ast::ExprKind::Meet(Box::new(acc), Box::new(e)), span)
        });
        // Read in the nodes above the field (D118), as each conjunct was.
        let closure = (1..at.len()).map(|i| crate::value::path_frame(&at[..i])).collect();
        (Value::Thunk { expr: std::sync::Arc::new(expr), closure, context: None, effect: EffectTag::Pure }, true)
    }

    /// Q-187: in a met record about to be printed back, each field that is
    /// closed and pure and answers an atom is that atom (D110), at any depth
    /// of records; a reader stays as written, a function as it is.
    fn closed_fields_answered(&self, c: &mut ComboVal) {
        for (_, fv) in c.data.iter_mut() {
            if let Some(t) = named_type_as_written(fv) {
                *fv = t;
                continue;
            }
            match fv {
                Value::Combo(inner) if plain_data(inner) => self.closed_fields_answered(inner),
                Value::Thunk { expr, closure, context: open, effect } if effect.is_pure() => {
                    let names = crate::eval::names_read(expr, &std::collections::HashSet::new());
                    // Q-192: code that reads no name of the universe (`@int`,
                    // `1 | 2`) says the same in any frame: those of a literal
                    // it was spread from would keep the record from printing.
                    let in_any_frame = open.is_none()
                        && !names.iter().any(|n| of_the_universe(n))
                        && !matches!(expr.kind, nlang_parser::ast::ExprKind::Morphism { .. })
                        && !closure.first().is_some_and(|f| crate::value::is_meet_frame(f));
                    let bound = |n: &String| {
                        closure.iter().any(|f| {
                            crate::value::frame_path(f).is_none()
                                && !crate::value::is_meet_frame(f)
                                && f.data.keys().chain(f.local.keys()).any(|k| k.trim_start_matches('~') == n)
                        })
                    };
                    if !names.iter().all(bound) {
                        if in_any_frame {
                            closure.clear();
                        }
                        continue;
                    }
                    if names.is_empty() && matches!(expr.kind, nlang_parser::ast::ExprKind::Atom(_)) {
                        if let a @ Value::Atom(..) = crate::value::atom_as_written(fv.clone()) {
                            *fv = a;
                        }
                        continue;
                    }
                    let mut ctx = self.eval_context();
                    let got = crate::bookkeeping(|| self.force(fv.clone(), &mut ctx));
                    if matches!(&got, Value::Atom(k, _, _) if !matches!(k, AtomKind::Top | AtomKind::Bottom)) {
                        *fv = got;
                    } else if in_any_frame {
                        if let Value::Thunk { closure, .. } = fv {
                            closure.clear();
                        }
                    }
                }
                _ => {}
            }
        }
        *c.cache_id.write().unwrap() = None;
    }

    /// Q-187 R-1: in data, each arrow that binds nothing built again from its
    /// syntax with `depth` empty frames: one value however deep it was built.
    fn closed_arrows_built_again(&self, v: Value, depth: usize) -> Value {
        match v {
            Value::Union(cells) => Value::Union(cells.into_iter().map(|c| self.closed_arrows_built_again(c, depth)).collect()),
            Value::Combo(c) if closed_arrow(&c) => {
                let whole = Value::Combo(c);
                match arrow_as_written(&whole) {
                    Some(Value::Thunk { expr, context, effect, .. }) => {
                        let closure = (0..depth).map(|_| std::sync::Arc::new(ComboVal::default())).collect();
                        let w = Value::Thunk { expr, closure, context, effect };
                        let mut ctx = self.eval_context();
                        let b = crate::bookkeeping(|| self.force(w, &mut ctx));
                        if matches!(&b, Value::Combo(bc) if closed_arrow(bc)) { b } else { whole }
                    }
                    _ => whole,
                }
            }
            Value::Combo(mut c) if plain_data(&c) => {
                let keys: Vec<String> = c.data.keys().cloned().collect();
                for k in keys {
                    if let Some(x) = c.data.get(&k).cloned() {
                        c.data.insert(k, self.closed_arrows_built_again(x, depth + 1));
                    }
                }
                *c.cache_id.write().unwrap() = None;
                Value::Combo(c)
            }
            other => other,
        }
    }

    /// Q-187 R-1: in a met record about to be printed back, a field that is a
    /// function whose syntax reads no name is that syntax, so the record
    /// prints as written and a reader in it stays a reader.
    fn closed_arrows_written_back(&self, c: &mut ComboVal) {
        // Q-190 R-5: a private function or a rule (`~g`, `/f`) as well.
        for (_, fv) in c.data.iter_mut().chain(c.local.iter_mut()).chain(c.rules.iter_mut()).chain(c.types.iter_mut()) {
            match fv {
                Value::Combo(inner) if plain_data(inner) => self.closed_arrows_written_back(inner),
                Value::Combo(inner) if closed_arrow(inner) && fv.effect().is_pure() => {
                    if let Some(w) = arrow_as_written(fv) {
                        *fv = w;
                    }
                }
                _ => {}
            }
        }
        *c.cache_id.write().unwrap() = None;
    }

    /// Q-190 R-1: a literal built without its spreads, and those landed that
    /// read no name; the others wait in it. `None`: it spreads nothing.
    fn built_beside_its_spreads(&self, v: &Value, c: &mut EvalContext) -> Option<Value> {
        let (bare, spreads) = without_its_spreads(v, &|_| true)?;
        Some(crate::bookkeeping(|| match self.force(bare, c) {
            Value::Combo(mut m) => {
                m.pending_spreads.extend(spreads);
                *m.cache_id.write().unwrap() = None;
                self.land_written_spreads(m, c)
            }
            other => other,
        }))
    }

    /// R-2: a literal forced where it is met, the literals it spreads in
    /// place that read a name waiting in it (what else it spreads is worked
    /// out with it: a field may read what a spread brings). `None`: it has
    /// none.
    fn built_beside_waiting_literals(&self, v: &Value, c: &mut EvalContext) -> Option<Value> {
        let (bare, spreads) = without_its_spreads(v, &a_literal_that_reads)?;
        let Value::Combo(mut m) = crate::bookkeeping(|| self.force(bare, c)) else { return None };
        m.pending_spreads.extend(spreads);
        *m.cache_id.write().unwrap() = None;
        Some(Value::Combo(m))
    }

    /// Q-187: a conjunct built as P2b builds a record side: a record, a record
    /// literal (its fields stay as written), or a closed pure recipe forced.
    fn conjunct_built(&self, p: &Value, read: bool) -> Option<Value> {
        match p {
            Value::Combo(_) => Some(p.clone()),
            Value::Thunk { expr, context: None, .. }
                if matches!(expr.kind, nlang_parser::ast::ExprKind::Combo { .. }) =>
            {
                let mut c = self.eval_context();
                // Q-190 R-1: forced, its spreads land with what their names
                // are at this moment. Built without them, those that read a
                // name wait in it, as a record's do.
                if let Some(built) = self.built_beside_its_spreads(p, &mut c) {
                    return Some(built);
                }
                Some(crate::bookkeeping(|| self.force(p.clone(), &mut c)))
            }
            // Q-189: a list literal's elements stay as written, too.
            Value::Thunk { expr, context: None, .. }
                if read && matches!(expr.kind, nlang_parser::ast::ExprKind::List(_)) =>
            {
                crate::universe::literal_record(self, p).map(Value::Combo)
            }
            Value::Thunk { .. } if !read => {
                let mut c = self.eval_context();
                Some(crate::bookkeeping(|| self.force(p.clone(), &mut c)))
            }
            Value::Thunk { .. } => None,
            other => Some(other.clone()),
        }
    }

    pub(crate) fn reads_world_or_horizon(&self, v: &Value) -> (bool, bool) {
        let (read, horizon, _) = self.reads_world_or_horizon_full(v);
        (read, horizon)
    }

    /// The same walk, and what it walked to: the side as the universe keeps
    /// it once every cell is forced (R-1). A side that reads the universe,
    /// or is not walked, comes back as it is.
    fn reads_world_or_horizon_full(&self, v: &Value) -> (bool, bool, Value) {
        match v {
            Value::Blur(_) => (false, true, v.clone()),
            Value::Ref(_) => (true, false, v.clone()),
            Value::Thunk { context: Some(_), .. } => (false, false, v.clone()),
            Value::Thunk { effect, .. } if !effect.is_pure() => (false, false, v.clone()),
            Value::Top | Value::TopCaused { .. } | Value::Bottom(_) => (false, false, v.clone()),
            _ => {
                let outer = crate::READ_WORLD.with(|c| c.replace(false));
                let mut ctx = self.eval_context();
                // Q-147: deciding is bookkeeping; no effect is done in it. A
                // side holding an effect recipe is kept as written: forced
                // here its effect reads `_`.
                let full = crate::bookkeeping(|| self.force_each_cell(v.clone(), &mut ctx));
                let read = crate::READ_WORLD.with(|c| c.get()) || a_spread_waits_in(&full);
                crate::READ_WORLD.with(|c| c.set(outer));
                let horizon = full.contains_blur();
                (read, horizon, if read || crate::universe::holds_an_effect_recipe(v) { v.clone() } else { full })
            }
        }
    }

    /// D110: does reading this value read the universe? A live reference
    /// always does; an open term (a `$` with no frame) is not decided here.
    fn reads_world(&self, v: &Value) -> bool {
        match v {
            Value::Ref(_) => true,
            Value::Thunk { context: Some(_), .. } => false,
            Value::Thunk { effect, .. } if !effect.is_pure() => false,
            Value::Top | Value::TopCaused { .. } | Value::Bottom(_) => false,
            _ => {
                let outer = crate::READ_WORLD.with(|c| c.replace(false));
                let mut ctx = self.eval_context();
                // Q-120 / D113: deciding is bookkeeping; each cell its own budget.
                let full = crate::bookkeeping(|| self.force_each_cell(v.clone(), &mut ctx));
                let read = crate::READ_WORLD.with(|c| c.get()) || a_spread_waits_in(&full);
                crate::READ_WORLD.with(|c| c.set(outer));
                read
            }
        }
    }

    /// The closed syntax a stored recipe reads as: its own source when it
    /// carries no frame, else its printed form when that reads the same.
    fn syntax_of(&self, v: &Value) -> Option<nlang_parser::ast::Expr> {
        if let Value::Thunk { expr, context: None, closure, .. } = v {
            if closure.is_empty() {
                return Some((**expr).clone());
            }
        }
        if prints_in_part(v) {
            return None;
        }
        let src = v.to_nlang(0);
        let e = nlang_parser::parse_stored_expr(&src).ok()?;
        let mut ctx = self.eval_context();
        let read = crate::bookkeeping(|| self.eval(&e, &mut ctx));
        // A recipe read where the universe is not visible reads `_` on both
        // sides, so its answers cannot tell a lost binding (`{ z: x + n }`
        // printed from a call with `x: 1`). Compare what each lazy field
        // would read: its source and the names it is bound to.
        if !Self::same_reading(v, &read) {
            return None;
        }
        // P2a (store form): code read in its node binds no call's names.
        if matches!(v, Value::Combo(_)) && node_scoped(v) {
            return Some(e);
        }
        // Q-120 / D113: comparing is bookkeeping; each cell its own budget.
        // On one meter the second walk ran out where the first had not, and
        // a record of four thousand fields "did not print back".
        let back = crate::bookkeeping(|| self.force_each_cell(read, &mut ctx));
        let held = crate::bookkeeping(|| self.force_each_cell(v.clone(), &mut ctx));
        (back.content_hash() == held.content_hash()).then_some(e)
    }

    /// Two values read the same, field by field, without forcing: each lazy
    /// field has the same source and the same frames it is read in.
    fn same_reading(a: &Value, b: &Value) -> bool {
        // Q-146: a frame is its source; the `%effect` marks its readings
        // carry (a reader of a committed effect answer) are not.
        fn frames(c: &[std::sync::Arc<ComboVal>]) -> Vec<String> {
            c.iter().map(|f| Value::Combo((**f).clone()).to_nlang_unmarked()).collect()
        }
        fn axis(x: &IndexMap<String, Value>, y: &IndexMap<String, Value>) -> bool {
            x.len() == y.len()
                && x.iter().all(|(k, v)| y.get(k).map_or(false, |w| Ouroboros::same_reading(v, w)))
        }
        match (a, b) {
            (
                Value::Thunk { expr: e1, closure: c1, context: x1, .. },
                Value::Thunk { expr: e2, closure: c2, context: x2, .. },
            ) => {
                // P2a (store form): a path frame is the node the syntax is
                // written in; written back there, its frame is that node too.
                let same_frames = c1.len() == c2.len()
                    && c1.iter().zip(c2.iter()).all(|(f, g)| {
                        crate::value::frame_path(f).is_some()
                            || crate::value::frame_path(g).is_some()
                            || frames(std::slice::from_ref(f)) == frames(std::slice::from_ref(g))
                    });
                x1.is_none() == x2.is_none()
                    && e1.to_nlang(0) == e2.to_nlang(0)
                    && same_frames
            }
            (Value::Combo(x), Value::Combo(y)) => {
                axis(&x.data, &y.data)
                    && axis(&x.types, &y.types)
                    && axis(&x.rules, &y.rules)
                    && axis(&x.meta, &y.meta)
                    && axis(&x.system, &y.system)
                    && axis(&x.local, &y.local)
                    && x.pending_spreads.len() == y.pending_spreads.len()
                    && x.spread_rows == y.spread_rows
            }
            (Value::Thunk { .. }, _) | (_, Value::Thunk { .. }) => a.to_nlang(0) == b.to_nlang(0),
            _ => a.content_hash() == b.content_hash() || a.to_nlang(0) == b.to_nlang(0),
        }
    }

    /// The syntax an answer reads back as: its printed form (a literal's
    /// fields print their source), else the printed form of its full answer
    /// (a record a function built prints `{ z: x }` until forced).
    /// R-3: `holds_call_names` of the value read in full.
    /// R-4: a recipe kept because its answer holds a function a call made
    /// and does not print back (universe.rs, recipe_instead_of_pure_answer).
    pub(crate) fn keeps_its_syntax(&self, v: &Value) -> bool {
        matches!(v, Value::Thunk { context: None, closure, .. } if closure.is_empty())
            && v.effect().is_pure()
            && self.made_in_a_call(v)
            && self.answer_syntax(v).is_none()
    }

    pub(crate) fn made_in_a_call(&self, v: &Value) -> bool {
        // Q-168: one look; a cell in it (a sibling its neighbour reads) is
        // worked out once, in a cache of the look's own.
        holds_call_names(&crate::bookkeeping(|| crate::with_own_cells(|| self.force_each_cell(v.clone(), &mut self.eval_context()))))
    }

    /// A record or a list as its source, when that reads in its node as it
    /// does here.
    fn source_syntax(&self, v: &Value) -> Option<nlang_parser::ast::Expr> {
        if prints_in_part(v) {
            return None;
        }
        // P2a (store form): code read in its node binds no call's names.
        // Q-186 (I-408): judged with the frames that stand for the record as
        // the path they are written as: the record in the working set and the
        // same record read back from HEAD print back alike.
        let as_stored = match v {
            // Not a record with spreads still pending: node_scoped does not
            // look at them (a call's record spread in, a_recipe_that_met_a_write r16).
            Value::Combo(c) if c.pending_spreads.is_empty() => {
                let mut c2 = c.clone();
                crate::value::frames_to_paths(&mut c2, c, &[String::from("~")]);
                Some(Value::Combo(c2))
            }
            _ => None,
        };
        if as_stored.as_ref().is_some_and(node_scoped) {
            return nlang_parser::parse_stored_expr(&v.to_nlang(0)).ok();
        }
        None
    }

    pub(crate) fn answer_syntax(&self, v: &Value) -> Option<nlang_parser::ast::Expr> {
        // A pin of one element leaves a list with a gap there until the pin's
        // own is met in; printed, it would end at the gap.
        if prints_in_part(v) {
            return None;
        }
        if let Some(e) = self.source_syntax(v) {
            return Some(e);
        }
        let mut ctx = self.eval_context();
        // Q-168: as in made_in_a_call.
        let full = crate::bookkeeping(|| crate::with_own_cells(|| self.force_each_cell(v.clone(), &mut ctx)));
        let held = full.content_hash();
        // Q-190 R-1: a field not yet forced may hold a spread that waits once
        // it is: the full answer then prints without it.
        // Q-192: nor is its answer what was written, when a name in it is not
        // read here: `_ & @int` is @int, and the name would be gone.
        let answered = !holds_an_unbound_reader(v);
        let whole = if !answered || prints_in_part(&full) { None } else { Some(full.to_nlang(0)) };
        std::iter::once(v.to_nlang(0)).chain(whole).find_map(|src| {
            let e = nlang_parser::parse_stored_expr(&src).ok()?;
            let mut c = self.eval_context();
            let read = crate::bookkeeping(|| self.eval(&e, &mut c));
            // As in syntax_of: `x + n` bound to `x: 1` and printed alone both
            // read `_` here.
            if !Self::same_reading(v, &read)
                && (has_top(&full) || !Self::same_reading(&full, &read))
            {
                return None;
            }
            let back = crate::bookkeeping(|| self.force_each_cell(read, &mut c));
            (back.content_hash() == held).then_some(e)
        })
        .or_else(|| {
            if !answered || prints_in_part(&full) {
                return None;
            }
            // Q-177: an arrow that binds nothing prints back as written.
            let w = arrows_as_written(&without_restated_effects(&full))?;
            let e = nlang_parser::parse_stored_expr(&w.to_nlang(0)).ok()?;
            let mut c = self.eval_context();
            let read = crate::bookkeeping(|| self.eval(&e, &mut c));
            let back = crate::bookkeeping(|| self.force_each_cell(read, &mut c));
            (back.content_hash() == held
                || one_durable_value(&back, &full)
                || one_durable_value(&without_empty_frames(&back), &without_empty_frames(&full)))
            .then_some(e)
        })
    }

    /// Q-192: some field of `v`, or a function it holds once it is applied,
    /// does an effect.
    fn may_do_an_effect(&self, v: &Value, ctx: &EvalContext) -> bool {
        match v {
            Value::Thunk { expr, effect, .. } => !effect.is_pure() || !self.called(expr, ctx).is_pure(),
            Value::Combo(c) => {
                !c.effect.is_pure()
                    || [&c.data, &c.rules, &c.types, &c.meta, &c.local].iter().any(|a| a.values().any(|x| self.may_do_an_effect(x, ctx)))
            }
            Value::Union(ms) => ms.iter().any(|x| self.may_do_an_effect(x, ctx)),
            _ => false,
        }
    }

    /// One coordinate of two universe writes. Neither side reads the
    /// universe: the ordinary meet. Otherwise the meet of both sides'
    /// syntax, in a form that does not depend on which write came first:
    /// the conjuncts that read the universe (or are open) sorted and
    /// deduplicated by their printed form, and every other conjunct met
    /// now into one answer.
    /// Q-148 (record, not predict): two values with one address are two
    /// writes when they hold an application written at two places that does
    /// an effect — its label says so, or forcing one as bookkeeping skips an
    /// effect (Q-126 clause 1: nothing is done).
    fn two_writes(&self, a: &Value, b: &Value, ctx: &mut EvalContext) -> bool {
        // P2d (store form): in a fold every pair is two members' writes; an
        // application that does an effect is two.
        let folding = crate::FOLDING.with(|f| f.get());
        if folding && crate::universe::holds_an_effect_recipe(b) {
            return true;
        }
        fn pairs<'v>(a: &'v Value, b: &'v Value, out: &mut Vec<&'v Value>) {
            let folding = crate::FOLDING.with(|f| f.get());
            match (a, b) {
                (Value::Thunk { expr: e1, context: None, .. }, Value::Thunk { expr: e2, context: None, .. }) => {
                    if folding || (!e1.span.is_unknown() && !e2.span.is_unknown() && e1.span != e2.span) {
                        out.push(a);
                    }
                }
                (Value::Combo(x), Value::Combo(y)) => {
                    for (k, v) in x.data.iter() {
                        if let Some(w) = y.data.get(k) {
                            pairs(v, w, out);
                        }
                    }
                }
                _ => {}
            }
        }
        if crate::universe::holds_an_effect_recipe(a) {
            return true;
        }
        let mut two = Vec::new();
        pairs(a, b, &mut two);
        two.into_iter().any(|v| {
            let before = crate::EFFECTS_SKIPPED.with(|c| c.get());
            // Q-151: forced where the write is read, if it is being met: a
            // recipe written at the top reads its names there, not here.
            let mut c = self.write_context().unwrap_or_else(|| ctx.clone());
            let _ = crate::bookkeeping(|| {
                let got = self.force_collapsed(v.clone(), &mut c);
                self.force_each_cell(got, &mut c)
            });
            crate::EFFECTS_SKIPPED.with(|c| c.get()) != before
        })
    }

    fn meet_coordinate(&self, a: Value, b: Value, ctx: &mut EvalContext) -> Value {
        // Below a coordinate the universe's meet is a meet of that node.
        let outer = IN_COORDINATE.with(|c| c.replace(true));
        let r = self.meet_coordinate_(a, b, ctx);
        IN_COORDINATE.with(|c| c.set(outer));
        r
    }

    fn meet_coordinate_(&self, a: Value, b: Value, ctx: &mut EvalContext) -> Value {
        if matches!(a, Value::Bottom(_) | Value::Top | Value::TopCaused { .. })
            || matches!(b, Value::Bottom(_) | Value::Top | Value::TopCaused { .. })
        {
            // R-2, R-3: `x & _` is x: expanded here, a spread waiting in a met
            // record would land with what its names are at this moment.
            if let (Value::Top, Value::Combo(m)) | (Value::Combo(m), Value::Top) = (&a, &b) {
                if m.effect.is_pure() && !m.pending_spreads.is_empty() && m.pending_spreads.iter().all(spread_may_wait) {
                    return Value::Combo(m.clone());
                }
            }
            return self.unify_internal(a, b, ctx);
        }
        let (ra, ha) = self.reads_world_or_horizon(&a);
        let (rb, hb) = self.reads_world_or_horizon(&b);
        // D127 (Q-121): a write that meets a horizon the universe holds — the
        // coordinate is one, or reads as one somewhere inside — keeps both,
        // and so does a horizon written over a value. The horizon stays the
        // snapshot it is; reading the coordinate answers it. Met at once, the
        // horizon absorbed the write (`r: /f 5000` then `r: 7` answered
        // `already in HEAD`; `r: 7` then `r: /f 5000` lost the 7), or a side
        // that could not print back made the meet a refusal.
        // Q-186 (I-408): a meet already waiting for the node is a set of
        // conjuncts; a write meeting it takes the same normal form, so the
        // same writes in any order are one root. Only when every conjunct is
        // pure: two applications written alike are two (Q-126 clause 3).
        let waiting = |v: &Value| {
            matches!(v, Value::Thunk { closure, .. } if closure.first().is_some_and(|f| crate::value::is_meet_frame(f)))
        };
        let pure_set = (waiting(&a) || waiting(&b)) && {
            let mut all = Vec::new();
            meet_sides(&a, &mut all);
            meet_sides(&b, &mut all);
            all.iter().all(|v| v.effect().is_pure())
        };
        if (ha || hb || pure_set) && a.content_hash() != b.content_hash() {
            // R-1: the same writes in any order are one root. The sides of
            // the meets this coordinate kept before are this meet's sides;
            // each once, in canonical order. What reads as a horizon comes
            // first, so a reading meets the horizon before the writes it
            // kept — `(7 & 8) & h` would be ⊥ where `(h & 7) & 8` is `h`.
            let mut sides = Vec::new();
            meet_sides(&a, &mut sides);
            meet_sides(&b, &mut sides);
            // A side is kept as the universe would keep it alone: the write
            // that came in unforced and the same write read back from the
            // root are one side. The decided writes meet each other, as they
            // would with no horizon there (D127 Q3, R-2): two that clash are a
            // clash, and `@int` with `77777` is `77777`, whichever came first.
            // A horizon, or a recipe that reads the universe (D110), stays a
            // side of its own.
            let mut keyed: Vec<(bool, String, Value)> = Vec::new();
            let mut decided: Option<Value> = None;
            // Q-190 R-1: beside a union, a side that reads the names of nodes
            // waits as well: decided here, it is worked out in each branch.
            let beside_a_union = !(ha || hb) && sides.iter().any(|v| matches!(self.conjunct_built(v, false), Some(Value::Union(_))));
            for v in sides {
                let (read, horizon, forced) = self.reads_world_or_horizon_full(&v);
                // Q-186 (I-408): with no horizon, a conjunct is met as written,
                // as the same two writes meet when they come first.
                let v = if ha || hb { forced } else { v };
                // Q-190 R-4: `^.s` reads the universe as `s` does.
                let up = matches!(&v, Value::Thunk { expr, .. } if reads_from_above(expr));
                if read || horizon || up || (beside_a_union && a_side_reads_a_node(&v)) {
                    keyed.push((!horizon, v.content_hash().to_string(), v));
                } else {
                    decided = Some(match decided {
                        None => v,
                        Some(d) => self.unify_internal(d, v, ctx),
                    });
                }
            }
            if let Some(d) = decided {
                if matches!(d, Value::Bottom(_)) {
                    return d;
                }
                keyed.push((true, d.content_hash().to_string(), d));
            }
            if beside_a_union {
                // No branch is left: refused now, as when the two meet first.
                let met = keyed.iter().map(|(_, _, v)| v.clone()).reduce(|x, y| self.unify_internal(x, y, ctx));
                if let Some(b @ Value::Bottom(_)) = met {
                    return b;
                }
            }
            keyed.sort_by(|x, y| (x.0, &x.1).cmp(&(y.0, &y.1)));
            keyed.dedup_by(|x, y| x.1 == y.1);
            if let Some(met) = keyed.into_iter().map(|(_, _, v)| v).reduce(crate::value::pending_meet) {
                return met;
            }
        }
        let reads = [ra, rb];
        // Q-147: a write that holds an effect recipe not yet observed is a
        // record met on the node it lands on (Q-105, D118), as a record that
        // holds effects' answers is (Q-146): its fields stay as written and
        // the commit observes each once. Kept as one `&` of syntax, the
        // commit would observe the whole as one cell.
        // Q-151 (record, not predict): a recipe whose label does not say it
        // does an effect (a spread lands what the label does not see) says it
        // as the record it builds in the write's universe; and two alike are
        // two writes when the probe sees each skip an effect.
        let labelled = crate::universe::holds_an_effect_recipe(&a) || crate::universe::holds_an_effect_recipe(&b);
        let built_in_write = |v: &Value| -> Option<Value> {
            match v {
                Value::Combo(_) => Some(v.clone()),
                Value::Thunk { expr, closure, context: None, .. }
                    if closure.is_empty() && matches!(expr.kind, nlang_parser::ast::ExprKind::Combo { .. }) =>
                {
                    let mut c = self.write_context()?;
                    // Q-153: building is bookkeeping (D46 (2)): a call it
                    // applies does no effect at evolve.
                    Some(crate::bookkeeping(|| match self.eval(expr, &mut c) {
                        Value::Combo(m) if !m.pending_spreads.is_empty() => self.expand_combo_pending(m, &mut c),
                        o => o,
                    }))
                }
                _ => None,
            }
        };
        let says = !labelled
            && [&a, &b].iter().any(|v| matches!(v, Value::Thunk { context: None, .. }))
            && [&a, &b].iter().any(|v| built_in_write(v).is_some_and(|m| crate::universe::holds_an_effect_recipe(&m)));
        let recorded = !labelled && !says && a.content_hash() == b.content_hash() && self.two_writes(&a, &b, ctx);
        if labelled || says || recorded {
            let build = |v: &Value| -> Option<Value> {
                match v {
                    Value::Combo(_) => Some(v.clone()),
                    // A record literal's fields stay lazy when it is built; a
                    // list's elements do not, so a list that does an effect
                    // is not built here.
                    Value::Thunk { expr, closure, context: None, effect }
                        if closure.is_empty()
                            && (matches!(expr.kind, nlang_parser::ast::ExprKind::Combo { .. })
                                || (matches!(expr.kind, nlang_parser::ast::ExprKind::List(..)) && effect.is_pure())) =>
                    {
                        // Q-151: in the write's universe, its spreads landed.
                        let mut c = self.write_context().unwrap_or_else(|| self.eval_context());
                        // Q-153: bookkeeping, as above.
                        Some(crate::bookkeeping(|| match self.eval(expr, &mut c) {
                            // P2e: a name spread stays a reading.
                            Value::Combo(m) if !m.pending_spreads.is_empty() => self.land_written_spreads(m, &mut c),
                            o => o,
                        }))
                    }
                    _ => None,
                }
            };
            if let (Some(x @ Value::Combo(_)), Some(y @ Value::Combo(_))) = (build(&a), build(&b)) {
                let outer = BESIDE_EFFECTS.with(|c| c.replace(true));
                let r = self.unify_internal(x, y, ctx);
                BESIDE_EFFECTS.with(|c| c.set(outer));
                return r;
            }
            // An effect recipe not built into a record here (a list or a
            // value written at the root, read in its own frame) is not tried:
            // both sides stay, each in its frame, for the observation to
            // force once (Q-092; Q-126 clause 1).
            if [&a, &b].iter().any(|v| matches!(v, Value::Thunk { effect, context: None, .. } if !effect.is_pure())) {
                // P2d (store form): in a fold, two members' applications.
                if crate::FOLDING.with(|f| f.get()) {
                    if let Some(m) = more_applications(&a, &b) {
                        return m;
                    }
                }
                return crate::value::pending_meet(a, b);
            }
        }
        // P2b (store form, meta/oo/store_form.md §1): a record literal is
        // its fields' conjuncts. Two sides that are records meet field by
        // field, whatever they read; a field that reads a name stays as
        // written and reads the met node (D118). Not one `{..} & {..}`.
        {
            let as_record = |v: &Value| -> Option<Value> {
                match v {
                    // Q-190 R-4: a closed literal that reads a name, before
                    // the node it reads is met: its fields stay as written.
                    // Whatever its label: that says what it reads.
                    Value::Thunk { expr, closure, context: None, .. }
                        if matches!(expr.kind, nlang_parser::ast::ExprKind::Combo { closed: true, .. }) && reads_a_name(v) =>
                    {
                        let mut c = if closure.is_empty() { self.write_context().unwrap_or_else(|| self.eval_context()) } else { self.eval_context() };
                        c.scopes = closure.clone();
                        crate::HOLD_COCOON.with(|h| h.set(true));
                        let built = crate::bookkeeping(|| self.eval(expr, &mut c));
                        crate::HOLD_COCOON.with(|h| h.set(false));
                        Some(match built {
                            Value::Combo(m) if !m.pending_spreads.is_empty() => crate::bookkeeping(|| self.land_written_spreads(m, &mut c)),
                            o => o,
                        })
                    }
                    Value::Combo(c)
                        if c.meta.get("morphism").is_none()
                            && c.get_field("%closure").is_none()
                            && c.get_field("%val").is_none()
                            && c.get_field("%kind").is_none() =>
                    {
                        Some(v.clone())
                    }
                    // Q-189: so is a list held element by element. As one `&`
                    // of syntax its elements would lose the frames of the
                    // nodes above them, and read the names of the root.
                    Value::Combo(c)
                        if plain_list(c)
                            && !crate::universe::holds_an_effect_recipe(v)
                            // Two alike may be two applications of an effect
                            // no label shows (Q-151): not decided here.
                            && a.content_hash() != b.content_hash() =>
                    {
                        Some(v.clone())
                    }
                    // One still held as written, in the frames of its nodes.
                    Value::Thunk { expr, closure, context: None, .. }
                        if !closure.is_empty()
                            && matches!(expr.kind, nlang_parser::ast::ExprKind::List(_))
                            && !crate::universe::holds_an_effect_recipe(v)
                            && a.content_hash() != b.content_hash() =>
                    {
                        crate::universe::literal_record(self, v).map(Value::Combo)
                    }
                    // P2e: a literal that spreads a source is built; a spread
                    // of a universe name stays a reading (stored pending).
                    Value::Thunk { expr, closure, context: None, .. }
                        if closure.is_empty()
                            && matches!(expr.kind, nlang_parser::ast::ExprKind::Combo { .. }) =>
                    {
                        let mut c = self.write_context().unwrap_or_else(|| self.eval_context());
                        // Q-153: building is bookkeeping (D46 (2)).
                        // R-2: evaluated whole, a literal spread in place
                        // lands with what its names are at this moment.
                        Some(crate::bookkeeping(|| match self.eval(expr, &mut c) {
                            Value::Combo(m) if !m.pending_spreads.is_empty() => self.land_written_spreads(m, &mut c),
                            o => o,
                        }))
                    }
                    // A literal held in a frame (a field of a record built
                    // here) is built in that frame.
                    Value::Thunk { expr, closure, context: None, .. }
                        if !closure.is_empty()
                            && matches!(expr.kind, nlang_parser::ast::ExprKind::Combo { .. }) =>
                    {
                        let mut c = self.eval_context();
                        Some(self.built_beside_waiting_literals(v, &mut c).unwrap_or_else(|| crate::bookkeeping(|| self.force(v.clone(), &mut c))))
                    }
                    // Q-187 (I-408): a closed pure recipe that builds a record
                    // (an application) is a record side too, whichever write
                    // it meets first.
                    Value::Thunk { effect, context: None, .. }
                        if effect.is_pure() && !reads_a_name(v) && !{ let (r, h) = self.reads_world_or_horizon(v); r || h } =>
                    {
                        let mut c = self.eval_context();
                        let skipped = crate::EFFECTS_SKIPPED.with(|c| c.get());
                        let got = crate::bookkeeping(|| self.force(v.clone(), &mut c));
                        if crate::EFFECTS_SKIPPED.with(|c| c.get()) != skipped {
                            return None;
                        }
                        match got {
                            Value::Combo(m) if plain_record(&m) => Some(Value::Combo(m)),
                            _ => None,
                        }
                    }
                    _ => None,
                }
            };
            // Q-192 R-2: `{ .. } & { .. }` written at once is one record too,
            // as the same fields in one literal are.
            let as_records = |v: &Value| -> Option<Value> {
                if !matches!(v, Value::Thunk { expr, context: None, effect, .. }
                    if effect.is_pure() && matches!(expr.kind, nlang_parser::ast::ExprKind::Meet(..)))
                {
                    return as_record(v);
                }
                let mut parts = Vec::new();
                split_conjuncts(v, &mut parts);
                if !parts.iter().all(|p| matches!(p, Value::Thunk { expr, .. }
                    if matches!(expr.kind, nlang_parser::ast::ExprKind::Combo { closed: false, .. })))
                {
                    return None;
                }
                let mut met: Option<Value> = None;
                for p in parts {
                    let p = as_record(&p)?;
                    if crate::universe::holds_an_effect_recipe(&p) || matches!(&p, Value::Combo(c) if !c.pending_spreads.is_empty()) {
                        return None;
                    }
                    met = Some(match met {
                        None => p,
                        Some(m) => {
                            let mut c = self.write_context().unwrap_or_else(|| self.eval_context());
                            let level = crate::DEFER_RECIPES.with(|c| c.replace(2));
                            let r = self.unify_internal(m, p, &mut c);
                            crate::DEFER_RECIPES.with(|c| c.set(level));
                            r
                        }
                    });
                }
                met.filter(|m| matches!(m, Value::Combo(_)))
            };
            if let (Some(Value::Combo(x)), Some(Value::Combo(y))) = (as_records(&a), as_records(&b)) {
                // Each field a coordinate, as the root's fields are (Q-092).
                // P2e: the readings wait in the met record, each name once.
                let (mut x, mut y) = (x, y);
                let mut readings: Vec<Value> = Vec::new();
                let mut declared: Vec<String> = Vec::new();
                for side in [&mut x, &mut y] {
                    let whole = ComboVal { pending_spreads: Vec::new(), ..side.clone() };
                    let (keep, rest): (Vec<Value>, Vec<Value>) =
                        std::mem::take(&mut side.pending_spreads).into_iter().partition(|v| self.spread_waits(v, &whole, ctx));
                    side.pending_spreads = rest;
                    declared.extend(self.declare_spread(side, &keep));
                    *side.cache_id.write().unwrap() = None;
                    for k in keep {
                        if !readings.iter().any(|r| same_spread(r, &k)) {
                            readings.push(k);
                        }
                    }
                }
                let level = crate::DEFER_RECIPES.with(|c| c.replace(2));
                let mut r = self.unify_combo(x, y, ctx);
                crate::DEFER_RECIPES.with(|c| c.set(level));
                if let Value::Combo(m) = &mut r {
                    if !readings.is_empty() {
                        undeclare(m, declared);
                        m.pending_spreads.extend(readings);
                        *m.cache_id.write().unwrap() = None;
                    }
                }
                return r;
            }
        }
        let own = [
            !reads[0] && self.keeps_its_syntax(&a),
            !reads[1] && self.keeps_its_syntax(&b),
        ];
        // Q-189 R-4: a list still as written, in the frames of its nodes, is
        // not worked out to meet what has no elements.
        let framed_list = |v: &Value| {
            matches!(v, Value::Thunk { expr, closure, context: None, effect }
                if effect.is_pure() && !closure.is_empty() && matches!(expr.kind, nlang_parser::ast::ExprKind::List(_)) && reads_a_name(v))
        };
        if framed_list(&a) || framed_list(&b) {
            return crate::value::pending_meet(a, b);
        }
        // Q-190: a record or a list that reads the names of nodes, and a
        // union. Spread over the branches it would be worked out in each.
        let by_branch = |x: &Value, y: &Value| {
            // R-4: or still as written, in the frames of its nodes.
            (matches!(x, Value::Combo(c) if plain_data(c)) && reads_a_node(x, 1) || matches!(x, Value::Thunk { .. }) && a_side_reads_a_node(x)) && {
                let v = self.conjunct_built(y, false);
                matches!(v, Some(Value::Union(_)))
            }
        };
        if !(reads[0] || reads[1] || own[0] || own[1]) {
            // R-1: nor is such a meet already waiting, when another write comes.
            let waits_beside_a_union = |x: &Value| {
                waits_on_a_node(x) && {
                    let mut parts = Vec::new();
                    split_conjuncts(x, &mut parts);
                    parts.iter().any(|p| matches!(self.conjunct_built(p, false), Some(Value::Union(_))))
                }
            };
            let keep = by_branch(&a, &b) || by_branch(&b, &a) || waits_beside_a_union(&a) || waits_beside_a_union(&b);
            let sides = keep.then(|| (a.clone(), b.clone()));
            let met = self.unify_internal(a, b, ctx);
            return match sides {
                // No branch is left: refused now, as it was.
                Some((a, b)) if !matches!(met, Value::Bottom(_)) => crate::value::pending_meet(a, b),
                _ => met,
            };
        }
        fn flat(e: &nlang_parser::ast::Expr, out: &mut Vec<nlang_parser::ast::Expr>) {
            match &e.kind {
                nlang_parser::ast::ExprKind::Meet(l, r) => {
                    flat(l, out);
                    flat(r, out);
                }
                _ => out.push(e.clone()),
            }
        }
        let mut kept: Vec<nlang_parser::ast::Expr> = Vec::new();
        let mut answers: Vec<Value> = Vec::new();
        // Q-146: the sides kept as syntax, as they were written.
        let mut reading: Vec<Value> = Vec::new();
        for ((v, read), own) in [(&a, reads[0]), (&b, reads[1])].into_iter().zip(own) {
            // D118: a recipe an earlier meet of this coordinate kept is its
            // conjuncts, judged one by one like the other write's — whether
            // it reads the universe as a whole depends on which write it met.
            let own = own
                || matches!(v, Value::Thunk { expr, .. }
                    if matches!(expr.kind, nlang_parser::ast::ExprKind::Meet(..)));
            // Q-189 R-4: a record or a list held field by field, read in the
            // nodes above it, is no answer: worked out with the others it
            // would be written with what its names say today. As written, or,
            // when it does not print as written, each side in its frame.
            if !read && !own && matches!(v, Value::Combo(c) if plain_data(c)) && holds_a_framed_reader(v) {
                match self.source_syntax(v) {
                    Some(e) => {
                        reading.push(v.clone());
                        kept.push(e);
                        continue;
                    }
                    None => return crate::value::pending_meet(a.clone(), b.clone()),
                }
            }
            if !read && !own {
                answers.push(v.clone());
                continue;
            }
            reading.push(v.clone());
            // R-4: a recipe kept because its answer does not print back is
            // its own syntax here too, split into conjuncts as a reading is.
            let e = match v {
                Value::Thunk { expr, .. } if own => (**expr).clone(),
                _ => match self.syntax_of(v) {
                    Some(e) => e,
                    // P2b (store form): a recipe is a conjunct with its
                    // frame; both sides stay, each in its frame.
                    None if matches!(v, Value::Thunk { .. }) => {
                        return crate::value::pending_meet(a.clone(), b.clone());
                    }
                    // Ruling 4 乙: kept, each side in its frame.
                    None => return crate::value::pending_meet(a.clone(), b.clone()),
                },
            };
            let mut parts = Vec::new();
            flat(&e, &mut parts);
            for part in parts {
                if nlang_parser::tier::has_free_dollar(&part) {
                    kept.push(part);
                    continue;
                }
                let outer = crate::READ_WORLD.with(|c| c.replace(false));
                let mut c = self.eval_context();
                let got = crate::bookkeeping(|| self.eval(&part, &mut c));
                // Q-120 / D113: deciding is bookkeeping; each cell its own budget.
                let _ = crate::bookkeeping(|| self.force_each_cell(got.clone(), &mut c));
                let read = crate::READ_WORLD.with(|c| c.get());
                crate::READ_WORLD.with(|c| c.set(outer));
                // R-3: a conjunct whose answer does not print back keeps its
                // syntax, as a reading of the universe does.
                if read
                    || (self.made_in_a_call(&got) && self.answer_syntax(&got).is_none())
                {
                    kept.push(part);
                } else {
                    answers.push(got);
                }
            }
        }
        // Q-146: a record that does not print back only because it holds
        // answers effects gave (a committed `a: g "x"`) is held as it is and
        // met below as a record; one that holds a function a call made is
        // refused (SPEC_10 §2.3.1, Q-092).
        let mut held: Option<Value> = None;
        if let Some(first) = answers.first().cloned() {
            let met = answers
                .into_iter()
                .skip(1)
                .fold(first, |acc, v| self.unify_internal(acc, v, ctx));
            if matches!(met, Value::Bottom(_)) {
                return met;
            }
            if !met.is_top() {
                match self.answer_syntax(&met) {
                    Some(e) => kept.push(e),
                    None if matches!(met, Value::Combo(_))
                        && (!self.made_in_a_call(&met)
                            || !holds_call_names_in(&crate::bookkeeping(|| crate::with_own_cells(|| self.force_each_cell(met.clone(), &mut self.eval_context()))), &[])) =>
                    {
                        held = Some(met)
                    }
                    None => return crate::value::pending_meet(a.clone(), b.clone()),
                }
            }
        }
        let mut keyed: Vec<(String, nlang_parser::ast::Expr)> =
            kept.into_iter().map(|e| (e.to_nlang(0), e)).collect();
        keyed.sort_by(|x, y| x.0.cmp(&y.0));
        keyed.dedup_by(|x, y| x.0 == y.0);
        // Q-146: the held record meets each side that reads as a record, as
        // that side was written: its fields stay as written and read in the
        // met node (D118), as the same fields written into the record at
        // once do. A side that is not a record has no fields to meet: refused.
        if let Some(h) = held {
            let mut sides = Vec::with_capacity(reading.len());
            for v in reading {
                let built = match v {
                    Value::Combo(_) => v,
                    // D144: built here, a closed record in it would work out
                    // what it reads where the universe's names are not.
                    Value::Thunk { ref expr, .. } if builds_a_closed_reader(expr) => {
                        return crate::value::pending_meet(a.clone(), b.clone());
                    }
                    // A list or record literal still held as written, with no
                    // frame: built, its fields stay as written.
                    Value::Thunk { ref expr, ref closure, context: None, .. }
                        if closure.is_empty()
                            && matches!(expr.kind, nlang_parser::ast::ExprKind::List(..) | nlang_parser::ast::ExprKind::Combo { .. }) =>
                    {
                        let mut c = self.eval_context();
                        self.eval(expr, &mut c)
                    }
                    _ => return crate::value::pending_meet(a.clone(), b.clone()),
                };
                if !matches!(built, Value::Combo(_)) {
                    return crate::value::pending_meet(a.clone(), b.clone());
                }
                sides.push(built);
            }
            return sides.into_iter().fold(h, |acc, v| self.unify_internal(acc, v, ctx));
        }
        // Q-190 R-3: one `&` of syntax has no frame. A side that reads a name
        // in the frames of its nodes keeps them: both wait, each in its own.
        if [&a, &b].iter().any(|v| matches!(v, Value::Thunk { closure, context: None, .. } if !closure.is_empty()) && reads_a_name(v)) {
            return crate::value::pending_meet(a, b);
        }
        let mut it = keyed.into_iter().map(|(_, e)| e);
        let Some(first) = it.next() else {
            return Value::Top;
        };
        let expr = it.fold(first, |acc, e| {
            let span = acc.span;
            nlang_parser::ast::Expr::new(
                nlang_parser::ast::ExprKind::Meet(Box::new(acc), Box::new(e)),
                span,
            )
        });
        Value::Thunk {
            expr: std::sync::Arc::new(expr),
            closure: Vec::new(),
            context: None,
            // Q-179: an answer kept as its syntax works its effect out again
            // when the recipe is forced; only a side still held as written
            // brings its slot, as the same writes in one file do.
            effect: [&a, &b].iter().filter(|v| matches!(v, Value::Thunk { .. })).fold(EffectTag::Pure, |e, v| e.union(v.effect())),
        }
    }

    /// When CAID equal: keep caused-Top provenance if either side has it.
    /// Prefer static_cycle over no_coordinate when both are caused; merge
    /// members when both are static_cycle.
    fn prefer_caused_top(a: Value, b: Value) -> Value {
        match (a, b) {
            (
                Value::TopCaused {
                    cause: c1,
                    members: m1,
                },
                Value::TopCaused {
                    cause: c2,
                    members: m2,
                },
            ) => {
                // Prefer static_cycle; merge members when both static.
                if c1 == "static_cycle" || c2 == "static_cycle" {
                    let mut m = m1;
                    m.extend(m2);
                    crate::value::static_cycle_top(m)
                } else {
                    Value::TopCaused {
                        cause: c1,
                        members: m1,
                    }
                }
            }
            (Value::TopCaused { cause, members }, _) | (_, Value::TopCaused { cause, members }) => {
                Value::TopCaused { cause, members }
            }
            (a, _) => a,
        }
    }

    pub fn unify_internal(&self, a: Value, b: Value, ctx: &mut EvalContext) -> Value {
        // A recursive distribution is still a sequence of semantic lattice
        // intersections/unions.  Put the bill at the shared operation rather
        // than only at surface `&` / `|`, so a runtime-sized union or spread
        // cannot make additional merges free.
        // D113: the universe's own merge (staging, members, commit, the
        // observation view) is bookkeeping, not an observation; it spends
        // no fuel. A coordinate is a horizon only when its own definition is.
        // Q-173: `x & _` is x — no subspace is intersected, so no merge is
        // billed. A record's field written on one side only meets `_` on the
        // other; billing it made a path read pay for every field of the union.
        let with_top = is_written_top(&a) || is_written_top(&b);
        let metered = !with_top && !crate::UNMETERED_MERGE.with(|c| c.get()) && !crate::FREE_MEET.with(|c| c.get());
        if let Err(e) = if metered { ctx.check_resources(mbu::ORTHOGONAL_MERGE) } else { Ok(()) } {
            let partial = if crate::observation::needs_partial_body(&e, ctx.strategy) {
                Some(Value::Union(vec![a.clone(), b.clone()]))
            } else {
                None
            };
            return handle_resource_exhausted(e, ctx.strategy, &*ctx, partial, EffectTag::Pure);
        }
        // Stage 2 (call-by-observation): lazy unify — CAID early-out, Top/Thunk
        // preserve thunk, force only when value-judgment needed.
        let id_a = a.content_hash();
        let id_b = b.content_hash();
        // Q-148: one address is one value, but a recipe that does an effect
        // is an application: two written alike are two (Q-126 clause 3,
        // D109). A recipe keeps both sides (the observation does each); what
        // holds one meets field by field down to it.
        let two_writes = id_a == id_b && self.two_writes(&a, &b, ctx);
        if id_a == id_b && !caid_is_incomplete(&a) && !caid_is_incomplete(&b) && !two_writes {
            // Top and TopCaused share a CAID (lattice identity) — prefer
            // caused provenance so static-cycle fields survive combo merge.
            return Self::prefer_caused_top(a, b);
        }
        if id_a == id_b && two_writes && matches!(a, Value::Thunk { .. }) && crate::DEFER_RECIPES.with(|c| c.get()) == 0 {
            return two_applications(a, b);
        }

        // Q-092: the universe's own meet. Two roots meet field by field;
        // each coordinate is decided once (meet_coordinate), ordinary below.
        match crate::DEFER_RECIPES.with(|c| c.get()) {
            1 if matches!((&a, &b), (Value::Combo(_), Value::Combo(_))) => {
                let (Value::Combo(ca), Value::Combo(cb)) = (a, b) else { unreachable!() };
                crate::DEFER_RECIPES.with(|c| c.set(2));
                let r = self.unify_combo(ca, cb, ctx);
                crate::DEFER_RECIPES.with(|c| c.set(1));
                return r;
            }
            0 => {}
            level => {
                crate::DEFER_RECIPES.with(|c| c.set(0));
                let r = self.meet_coordinate(a, b, ctx);
                crate::DEFER_RECIPES.with(|c| c.set(level));
                return r;
            }
        }

        match (&a, &b) {
            (Value::Top | Value::TopCaused { .. }, Value::Thunk { .. }) => return b,
            (Value::Thunk { .. }, Value::Top | Value::TopCaused { .. }) => return a,
            // Atom(Top) alias — the literal `_` evaluates to Value::Top (eval
            // normalization), but manually constructed Atom(Top) still exists.
            // Re-enter as Value::Top rather than short-circuiting `other.clone()`:
            // a bare return would skip the Value::Top-specific handling below —
            // notably the (Top, Union) fall-through to do_unify, which sorts and
            // caps branches — so Atom(Top) & Union would yield an un-normalized
            // union with a different content_hash than Value::Top & Union. The
            // recursion makes Atom(Top) a *faithful* alias (it cannot re-hit this
            // arm: `other` is the non-Top operand).
            (Value::Atom(AtomKind::Top, _, _), other)
            | (other, Value::Atom(AtomKind::Top, _, _)) => {
                return self.unify_internal(Value::Top, other.clone(), ctx)
            }
            // Atom(Bottom) alias — dual of Atom(Top). Literal `_|_` evaluates to
            // Value::Bottom (eval normalization), but complement / manual
            // construction still emit Atom(Bottom). Re-enter as declared-empty
            // Bottom(Conflict) so absorption arms below run (SYNTAX_06 §4.1).
            (Value::Atom(AtomKind::Bottom, _, _), other)
            | (other, Value::Atom(AtomKind::Bottom, _, _)) => {
                return self.unify_internal(BottomCause::Conflict.into(), other.clone(), ctx);
            }
            // Stage 3 (§3a/§3b): a Ref must survive unify un-dereferenced — the
            // force below runs in the *caller's* context (engine-level at evolve
            // field-merge), and dereferencing there is evolve-time snapshotting,
            // i.e. exactly the A-case semantics the C ruling rejected.
            (Value::Top | Value::TopCaused { .. }, Value::Ref(_)) => return b,
            (Value::Ref(_), Value::Top | Value::TopCaused { .. }) => return a,
            // F3 (§3-fix, hygiene note): Ref vs any non-Top concrete value
            // (Combo, Atom, Union, Thunk, etc.) is NOT preserved here — the
            // match falls through to the force path. In an evolve-context
            // (where the caller's ctx is engine-level with a clean system
            // root), force dereferences the Ref against the system root,
            // producing an A-case snapshot. Currently, this path cannot be
            // triggered for legal Ref-bearing unify pairs: evolven fields
            // arrive as combos with Thunk values, not bare Refs; the C-case
            // pipe result (bare Ref) is only unified against Top via the
            // arms above. If future grammar produces (Ref, Atom) or (Ref,
            // Combo) pairs at evolve time, this path should either defer
            // (wrap in Thunk) or receive an explicit spec ruling.
            _ => {}
        }

        if let (Value::Atom(AtomKind::Tag(ta), _, _), Value::Atom(AtomKind::Tag(tb), _, _)) =
            (&a, &b)
        {
            if ta.trim_start_matches('#') == tb.trim_start_matches('#') {
                return a.clone();
            }
        }

        // Q-147: the universe's own merge is bookkeeping and does no effect
        // (Q-126 clause 1, D113): an effect recipe not yet observed meets the
        // other side as a pending meet, both kept (Q-092), for the commit to
        // observe once.
        // A recipe whose label does not say it does an effect (a lambda
        // applied in place, a method of its own record) is forced here as
        // bookkeeping; one that left an effect undone is an effect recipe.
        // Q-148: so is the meet that judges a write (meet_clash, D113).
        // Q-153: an application that carries a call's input (a field a call
        // built, landed by a spread) is one too: forced here it answered `_`
        // and the field was dropped.
        let merging = crate::UNMETERED_MERGE.with(|c| c.get()) || crate::JUDGING_WRITE.with(|c| c.get());
        if merging
            && [&a, &b].iter().any(|v| matches!(v, Value::Thunk { effect, .. } if !effect.is_pure()))
        {
            if let Some(m) = more_applications(&a, &b) {
                return m;
            }
            return crate::value::pending_meet(a, b);
        }
        let (a, b) = if merging && [&a, &b].iter().any(|v| matches!(v, Value::Thunk { .. })) {
            let skipped = crate::EFFECTS_SKIPPED.with(|c| c.get());
            let (x, y) = crate::bookkeeping(|| (self.force_collapsed(a.clone(), ctx), self.force_collapsed(b.clone(), ctx)));
            if crate::EFFECTS_SKIPPED.with(|c| c.get()) != skipped {
                return crate::value::pending_meet(a, b);
            }
            (x, y)
        } else {
            (self.force_collapsed(a, ctx), self.force_collapsed(b, ctx))
        };
        let id_a = a.content_hash();
        let id_b = b.content_hash();
        let two_writes = id_a == id_b && self.two_writes(&a, &b, ctx);
        if id_a == id_b && !caid_is_incomplete(&a) && !caid_is_incomplete(&b) && !two_writes {
            return Self::prefer_caused_top(a, b);
        }
        if two_writes && matches!(a, Value::Thunk { .. }) {
            return two_applications(a, b);
        }
        // Q-149: a value written now and the same value read back from
        // history are one value. History spells a combo's effect as its
        // `%effect` field (O61); the value written now carries it in its tag.
        // Judged once forced: a record's field is a recipe until then, and
        // history holds its answer.
        if id_a != id_b {
            if let Some(stored_is_a) = one_stored_value(&a, &b) {
                return if stored_is_a { a } else { b };
            }
        }

        // Type-marker × Range (E1) — acceptance repair: this early arm owns
        // ONLY the new value kind (Range). Every other kind DECLINES to the
        // established downstream arms (Union distribution, Combo×Combo subtype,
        // Combo×Atom at the atom arm) — hoisting marker×ANY here preempted
        // Union distribution: `(10|20) & @int` regressed to ⊥ (5b501e5 arm-order
        // bug class, 4th occurrence).
        if let Value::Combo(ac) = &a {
            if is_type_value_combo(ac) && matches!(&b, Value::Range { .. }) {
                if let Some(type_name) = get_type_constraint_name(ac) {
                    return type_constraint_meet(b.clone(), &type_name);
                }
            }
        }
        if let Value::Combo(bc) = &b {
            if is_type_value_combo(bc) && matches!(&a, Value::Range { .. }) {
                if let Some(type_name) = get_type_constraint_name(bc) {
                    return type_constraint_meet(a.clone(), &type_name);
                }
            }
        }
        if let (Value::Combo(ac), Value::Combo(bc)) = (&a, &b) {
            if is_type_value_combo(ac) && !is_type_value_combo(bc) {
                if let Some(type_name) = get_type_constraint_name(ac) {
                    // A record met with an atom type carries it in `%val`.
                    if constrains_an_atom(&type_name) && carries_a_value(bc) {
                        return self.meet_into_val(a.clone(), bc.clone(), ctx);
                    }
                    return type_constraint_meet(b.clone(), &type_name);
                }
            }
            if is_type_value_combo(bc) && !is_type_value_combo(ac) {
                if let Some(type_name) = get_type_constraint_name(bc) {
                    if constrains_an_atom(&type_name) && carries_a_value(ac) {
                        return self.meet_into_val(b.clone(), ac.clone(), ctx);
                    }
                    return type_constraint_meet(a.clone(), &type_name);
                }
            }
        }

        match (&a, &b) {
            // Caused Top ≡ Top for lattice unit against non-Top (provenance
            // evaporates on consumption). Two top-like values: prefer
            // TopCaused so evolve can still store static-cycle provenance
            // (bare Top fields are dropped by unify_combo).
            (Value::Top | Value::TopCaused { .. }, Value::Union(_)) => {}
            (Value::Union(_), Value::Top | Value::TopCaused { .. }) => {}
            (Value::TopCaused { cause, members }, Value::Top)
            | (Value::Top, Value::TopCaused { cause, members }) => {
                // Caused preferred over bare (ruling C / Top family priority).
                return Value::TopCaused {
                    cause: cause.clone(),
                    members: members.clone(),
                };
            }
            (
                Value::TopCaused {
                    cause: c1,
                    members: m1,
                },
                Value::TopCaused {
                    cause: c2,
                    members: m2,
                },
            ) => {
                if c1 == "static_cycle" || c2 == "static_cycle" {
                    let mut m = m1.clone();
                    m.extend(m2.iter().cloned());
                    return crate::value::static_cycle_top(m);
                }
                return Value::TopCaused {
                    cause: c1.clone(),
                    members: m1.clone(),
                };
            }
            (Value::Top, Value::Top) => return Value::Top,
            (Value::Top | Value::TopCaused { .. }, _) => return b.bare_top_if_caused(),
            (_, Value::Top | Value::TopCaused { .. }) => return a.bare_top_if_caused(),
            (Value::Bottom(c), _) => return Value::Bottom(c.clone()),
            (_, Value::Bottom(c)) => return Value::Bottom(c.clone()),
            _ => {}
        }

        // D116: a complement is decided by membership (a union member by member).
        let (a, b) = match (a, b) {
            (Value::Complement { within, without }, x) | (x, Value::Complement { within, without }) => {
                return self.meet_complement(x, *within, *without, ctx);
            }
            pair => pair,
        };

        // Range membership / stepless intersection (SPEC_02 §3; range_eval work order).
        // Placed after Top/Bottom identity so those arms stay automatic.
        if let Some(r) = range_unify(&a, &b) {
            return r;
        }

        let nondet =
            a.effect().contains(EffectTag::NonDet) || b.effect().contains(EffectTag::NonDet);
        // Top and TopCaused share a CAID (cause is not in the address). Memo
        // keyed on that digest would let `plain: _` teach `opaque: ⊤+%cause`
        // to evaporate. D67: the fibre must survive meet with a hole.
        // Q-092: a meet of the universe's writes keeps recipes; a memo entry
        // from an ordinary meet of the same pair forced them.
        // R-4: an engine-internal context (eval_context) reads no universe;
        // its meet of a name is not the meet a reading makes.
        let top_like = a.is_top()
            || b.is_top()
            || crate::DEFER_RECIPES.with(|c| c.get()) != 0
            || BESIDE_EFFECTS.with(|c| c.get())
            || !ctx.memo_enabled;
        let in_order = id_a.digest <= id_b.digest;
        let cache_key = if in_order { (id_a, id_b) } else { (id_b, id_a) };
        // Q-126: a record a call made is its own node. Two calls give two
        // records that are written alike: what one meet of them gave is not
        // what the other gives (its fields would be the first call's). The
        // entry is the answer for the nodes that met; others written alike
        // meet again, and spend what reading the entry spent: nothing.
        let node = |v: &Value| match v {
            Value::Combo(c) => c.node_id,
            _ => 0,
        };
        let nodes = if in_order { (node(&a), node(&b)) } else { (node(&b), node(&a)) };
        let mut again = false;
        if !nondet && !top_like {
            if let Ok(memo) = self.unify_memo.read() {
                if let Some((cached_res, met)) = memo.get(&cache_key) {
                    // A list or a union is no node, and what it holds may
                    // be: two written alike that hold calls are two.
                    if *met == nodes && !holds_a_node(&a, 0) && !holds_a_node(&b, 0) {
                        return cached_res.clone();
                    }
                    again = true;
                }
            }
        }
        let free = crate::FREE_MEET.with(|c| c.replace(again || c.get()));
        let mut result = self.do_unify(a.clone(), b.clone(), ctx);
        crate::FREE_MEET.with(|c| c.set(free));
        let combined_effect = a.effect().union(b.effect());
        if let Value::Combo(ref mut cv) = result {
            cv.effect = cv.effect.union(combined_effect);
        }
        if !again
            && !nondet
            && !top_like
            && !matches!(result, Value::Bottom(_))
            && !result.contains_blur()
        {
            if let Ok(mut memo) = self.unify_memo.write() {
                const UNIFY_MEMO_CAP: usize = 100_000;
                if memo.len() >= UNIFY_MEMO_CAP {
                    memo.clear();
                }
                memo.insert(cache_key, (result.clone(), nodes));
            }
        }
        result
    }

    /// Force, collapse a pure wrapper, and force what it held (a written
    /// `{ %val: 5 }` keeps its `%val` lazy).
    fn force_collapsed(&self, v: Value, ctx: &mut EvalContext) -> Value {
        let mut v = self.force(v, ctx).collapse().clone();
        for _ in 0..32 {
            if !matches!(v, Value::Thunk { .. }) {
                break;
            }
            v = self.force(v, ctx).collapse().clone();
        }
        v
    }

    /// SYNTAX_06 §4 #6: a value met with a record goes into its `%val`.
    fn meet_into_val(&self, side: Value, mut cv: ComboVal, ctx: &mut EvalContext) -> Value {
        let existing = cv.get_field("%val").cloned().unwrap_or(Value::Top);
        let merged = self.unify_internal(side, existing, ctx);
        if let Value::Bottom(c) = merged {
            return Value::Bottom(c);
        }
        cv.insert_field("%val", merged);
        Value::Combo(cv)
    }

    fn do_unify(&self, a: Value, b: Value, ctx: &mut EvalContext) -> Value {
        match (a, b) {
            (Value::Atom(AtomKind::Tag(ta), ae, ra), Value::Atom(AtomKind::Tag(tb), be, rb))
                if ta.trim_start_matches('#') == tb.trim_start_matches('#') =>
            {
                Value::Atom(AtomKind::Tag(ta), ae.union(be), ra.or(rb))
            }
            (Value::Atom(ak, ae, ra), Value::Atom(bk, be, rb)) if ak == bk => {
                Value::Atom(ak, ae.union(be), ra.or(rb))
            }
            (Value::Atom(ak, ae, ra), Value::Combo(mut cv))
            | (Value::Combo(mut cv), Value::Atom(ak, ae, ra)) => {
                if is_type_value_combo(&cv) {
                    if let Some(type_name) = get_type_constraint_name(&cv) {
                        return type_constraint_meet(Value::Atom(ak, ae, ra), &type_name);
                    }
                }
                // G2-C: morphisms are not value-carriers — Atom × morphism = ⊥.
                // Non-morphism combos keep %val absorb (pin_nonmorphism_val_absorb).
                if Value::Combo(cv.clone()).is_morphism() {
                    return BottomCause::Conflict.into();
                }
                let val_key = "%val".to_string();
                let existing_val = cv.get_field(&val_key).cloned().unwrap_or(Value::Top);
                let merged_val = self.unify_internal(Value::Atom(ak, ae, ra), existing_val, ctx);
                if let Value::Bottom(c) = merged_val {
                    return Value::Bottom(c);
                }
                cv.insert_field(&val_key, merged_val);
                Value::Combo(cv)
            }
            (Value::Combo(ac), Value::Combo(bc)) => self.unify_combo(ac, bc, ctx),
            // A range met with a record is carried in its `%val`, as an atom is.
            (r @ Value::Range { .. }, Value::Combo(cv)) | (Value::Combo(cv), r @ Value::Range { .. })
                if carries_a_value(&cv) =>
            {
                self.meet_into_val(r, cv, ctx)
            }
            (Value::Union(mut branches), other) | (other, Value::Union(mut branches)) => {
                let max_branches = ctx.max_branches;
                // Preserve source / navigate encounter order among survivors
                // (F4: `({a:1}|7).a` → `1 | _`, partial-field → `_ | 2`).
                // Tropical sort only when over the collection budget so
                // max_branches truncation still prefers light branches.
                if branches.len() > max_branches * 2 {
                    branches.sort_by_key(|b| self.tropical_weight(b));
                }
                let mut results: Vec<Value> = Vec::new();
                // T3 (union_cull): keep culled BottomDetail so all-⊥ can
                // pass the primary member out verbatim (not normalize_union
                // "empty union after normalize" jargon). Sort/cap/nondistrib
                // logic unchanged — arm-order minefield, minimal diff.
                let mut culled: Vec<BottomDetail> = Vec::new();
                // Collect without early cap so structural dedupe can free
                // capacity first (SPEC_01 idempotence before max_branches).
                for branch in branches.into_iter().take(max_branches * 2) {
                    let side = branch.clone();
                    let r = self.unify_internal(branch, other.clone(), ctx);
                    let r = self.settle_pending(r, ctx);
                    // D117: a branch whose meet made a conflict does not
                    // apply, though the conflict stays in its field.
                    let r = match conflict_made(&[&side, &other], &r) {
                        Some(d) if !matches!(r, Value::Bottom(_)) => Value::Bottom(Box::new(d)),
                        _ => r,
                    };
                    match r {
                        Value::Bottom(detail) => {
                            if matches!(detail.cause, BottomCause::H1Split | BottomCause::H2Split) {
                                ctx.had_nondistrib_event = true;
                            }
                            culled.push(*detail);
                        }
                        other => {
                            results.push(other);
                        }
                    }
                }
                if results.is_empty() {
                    return primary_bottom_from_culled(culled);
                }
                let deduped = self.normalize_union_absorbing(results, ctx);
                match deduped {
                    Value::Union(mut bs) if bs.len() > max_branches => {
                        bs.truncate(max_branches);
                        Value::Union(bs)
                    }
                    other => other,
                }
            }
            // Blur unification rules
            // O46: merge blurs as a set of horizon records (not meet / not order).
            (Value::Blur(ba), Value::Blur(bb)) => Value::Blur(BlurDetail::merge_set(&ba, &bb)),
            (Value::Blur(_), b @ Value::Bottom(_)) => b,
            (a @ Value::Bottom(_), Value::Blur(_)) => a,
            (ba @ Value::Blur(_), Value::Top) => ba,
            (Value::Top, bb @ Value::Blur(_)) => bb,
            // O47 / SPEC_03 §90: absorb other into blur without rewriting the
            // snapshot (cause / CAID / horizon params / partial preserved).
            (ba @ Value::Blur(_), _other) => ba,
            (_other, bb @ Value::Blur(_)) => bb,
            (a, b) => Value::Bottom(Box::new(BottomDetail {
                cause: BottomCause::Conflict,
                path: None,
                message: Some(format!(
                    "Incompatible types: {} vs {}",
                    a.to_nlang(0),
                    b.to_nlang(0)
                )),
                expected: Some(a.clone()),
                found: Some(b.clone()),
                involved: vec![a.content_hash(), b.content_hash()],
                ..Default::default()
            })),
        }
    }

    fn unify_combo(&self, a: ComboVal, b: ComboVal, ctx: &mut EvalContext) -> Value {
        // D118: the met node remembers the nodes met into it.
        let mut from: Vec<u64> = a.merged_from.iter().chain(b.merged_from.iter()).copied().collect();
        from.extend([a.node_id, b.node_id].into_iter().filter(|id| *id != 0));
        let depth = MEETING.with(|m| {
            let mut m = m.borrow_mut();
            let d = m.len();
            m.extend(from.iter().copied());
            d
        });
        // D144: a closed record is ⊥ whole where a meet makes a conflict in it.
        let sealed = ((a.closed || b.closed) && !crate::UNMETERED_MERGE.with(|c| c.get())).then(|| (a.clone(), b.clone()));
        SETTLE.with(|t| t.borrow_mut().push(Vec::new()));
        // Q-155: what of the meet is a name's record.
        let read_as = if a.read_as.is_some() || b.read_as.is_some() { crate::value::read_as_met(&a, &b) } else { None };
        let inner = self.unify_combo_inner(a, b, ctx);
        let settle = SETTLE.with(|t| t.borrow_mut().pop()).unwrap_or_default();
        MEETING.with(|m| m.borrow_mut().truncate(depth));
        match inner {
            Value::Combo(c) => {
                let mut c = self.normalize_table(c, ctx);
                // Q-155: a meet is a name's record where its sides are.
                c.read_as = read_as;
                if !from.is_empty() {
                    from.sort_unstable();
                    from.dedup();
                    c.node_id = crate::value::fresh_node_id();
                    c.merged_from = from;
                }
                // D118: a field both writes put in a coordinate's node, read
                // by its names, meets in the met node — now that it exists.
                // The universe's meet decides at once, as it always has.
                if !settle.is_empty() {
                    let met = c.clone();
                    for (display, key) in settle {
                        let axis = match display.as_str() {
                            "@" => &mut c.types,
                            "/" => &mut c.rules,
                            "%" => &mut c.meta,
                            "~%" => &mut c.system,
                            "~" => &mut c.local,
                            _ => &mut c.data,
                        };
                        if let Some(v) = axis.get(&key).cloned() {
                            // Kept as the meet it is (as a metered meet keeps
                            // it); a conflict it makes is made here.
                            // Q-147: deciding is bookkeeping (an effect reads `_`,
                            // which makes no bottom; D135).
                            let forced = crate::bookkeeping(|| self.force_recursive(crate::value::rebind_to_met(&met, v), ctx));
                            if forced.bottom_leaves().into_iter().next().is_some() || matches!(forced, Value::Bottom(_)) {
                                axis.insert(key, forced);
                            }
                        }
                    }
                }
                if let Some(b) = sealed.and_then(|(x, y)| self.conflict_made_sealed(&x, &y, &c, ctx)) {
                    return Value::Bottom(Box::new(b));
                }
                Value::Combo(c)
            }
            other => other,
        }
    }

    /// D144: the fields of a closed record wait for the node, so a conflict
    /// between them can come of a meet that writes neither. The record is ⊥
    /// whole, as when both were values (D117); one written in it is its own.
    fn conflict_made_sealed(&self, a: &ComboVal, b: &ComboVal, met: &ComboVal, ctx: &mut EvalContext) -> Option<BottomDetail> {
        fn sealed_bottom(v: &Value) -> Option<BottomDetail> {
            match v {
                Value::Bottom(d) => Some((**d).clone()),
                Value::Combo(c) if c.closed => c.data.iter().find_map(|(k, x)| {
                    sealed_bottom(x).map(|mut d| {
                        d.path = Some(d.path.map(|p| format!("{k}.{p}")).unwrap_or_else(|| k.clone()));
                        d
                    })
                }),
                _ => None,
            }
        }
        // Only what two writes left for the node can clash there.
        fn holds_a_pending_meet(v: &Value) -> bool {
            match v {
                Value::Thunk { closure, .. } => closure.first().is_some_and(|f| crate::value::is_meet_frame(f)),
                Value::Combo(c) if c.closed => c.data.values().any(holds_a_pending_meet),
                _ => false,
            }
        }
        for (k, v) in met.data.iter() {
            if !holds_a_pending_meet(v) {
                continue;
            }
            let read = |c: &ComboVal, v: &Value, ctx: &mut EvalContext| {
                crate::bookkeeping(|| self.force_recursive(crate::value::rebind_to_met(c, v.clone()), ctx))
            };
            let Some(mut d) = sealed_bottom(&read(met, v, ctx)) else { continue };
            if [a, b].iter().any(|s| s.data.get(k).is_some_and(|x| sealed_bottom(&read(s, x, ctx)).is_some())) {
                continue;
            }
            d.path = Some(d.path.map(|p| format!("{k}.{p}")).unwrap_or_else(|| k.clone()));
            return Some(d);
        }
        None
    }

    /// D144: a closed record has the fields of a spread that waits: while it is
    /// met without the spread, they are there as `_`. Those added.
    fn declare_spread(&self, c: &mut ComboVal, waiting: &[Value]) -> Vec<String> {
        let mut added = Vec::new();
        if c.closed {
            for v in waiting {
                let names = if spreads_a_literal_in_place(v) { spread_fields(v) } else { self.brought_by(v, &mut self.spread_context()).map(|b| axis_names(&b)).unwrap_or_default() };
                for name in names {
                    if c.get_field(&name).is_none() {
                        c.insert_field(&name, Value::Top);
                        added.push(name);
                    }
                }
            }
        }
        added
    }

    /// What a spread brings, landed in a record of its own; it is left there
    /// when what it spreads is not there yet.
    fn brought_by(&self, v: &Value, c: &mut EvalContext) -> Option<ComboVal> {
        let alone = ComboVal { pending_spreads: vec![v.clone()], ..ComboVal::default() };
        match crate::bookkeeping(|| self.expand_combo_pending(alone, c)) {
            Value::Combo(b) => Some(b),
            _ => None,
        }
    }

    /// D144: a spread that has not landed yet, or brings an open record that may
    /// still be given a name it reads: closed says nothing of that record.
    pub(crate) fn may_bring_more(&self, v: &Value, ctx: &EvalContext) -> bool {
        let mut aside = EvalContext { memo_enabled: false, ..ctx.clone() };
        crate::asking(ctx.memo_enabled, || {
            self.brought_by(v, &mut aside).is_some_and(|b| {
                !b.pending_spreads.is_empty() || [&b.data, &b.types, &b.rules, &b.meta, &b.local].iter().any(|a| {
                    a.values().any(|f| match f {
                        Value::Thunk { expr, effect, .. } => effect.is_pure() && (reads_its_own(expr) || self.comes_to_an_open_reader(f, &mut aside)),
                        f => self.still_reads(f, &mut aside),
                    })
                })
            })
        })
    }

    /// D144: the fields a name brought into a closed record that waits read
    /// where they were written: worked out before it is met.
    pub(crate) fn work_out_what_names_brought(&self, c: &mut ComboVal, own: Option<&(ComboVal, Vec<String>)>, ctx: &mut EvalContext) {
        for (axis, fields) in [("", &mut c.data), ("@", &mut c.types), ("/", &mut c.rules), ("%", &mut c.meta), ("~", &mut c.local)] {
            for (k, f) in fields.iter_mut() {
                if as_its_own(own, axis, k, f).is_none() {
                    *f = self.force_recursive(f.clone(), ctx);
                }
            }
        }
        *c.cache_id.write().unwrap() = None;
    }

    /// D144: a field of a closed record that names or calls for a record: an
    /// open one in what it comes to may still be given the names it reads, as
    /// one written in place may (`reads_its_own`). Such a field waits as well.
    /// `w` is the record as it was written, if some field of it waits already.
    /// Asked beside the observation, it does no effect, spends nothing and
    /// keeps nothing.
    pub(crate) fn set_open_records_apart(&self, c: &mut ComboVal, w: Option<ComboVal>, own: Option<&(ComboVal, Vec<String>)>, ctx: &EvalContext) -> Option<ComboVal> {
        let mut aside: Option<EvalContext> = None;
        let mut open: Vec<(usize, String)> = Vec::new();
        for (i, a) in [&c.data, &c.types, &c.rules, &c.meta, &c.local].iter().enumerate() {
            for (k, f) in a.iter() {
                let Some(f) = as_its_own(own, ["", "@", "/", "%", "~"][i], k, f) else { continue };
                let aside = aside.get_or_insert_with(|| EvalContext { memo_enabled: false, ..ctx.clone() });
                if crate::asking(ctx.memo_enabled, || self.comes_to_an_open_reader(f, aside)) {
                    open.push((i, k.clone()));
                }
            }
        }
        if open.is_empty() {
            return w;
        }
        let whole = w.is_none().then(|| c.clone());
        for (i, k) in open {
            [&mut c.data, &mut c.types, &mut c.rules, &mut c.meta, &mut c.local][i].shift_remove(&k);
        }
        *c.cache_id.write().unwrap() = None;
        w.or(whole)
    }

    /// Whether a name or a call in this code, not one inside a function, comes
    /// to a record some field of which still reads a name its node may be
    /// given. What a literal holds is asked, not the literal: it is written
    /// here, and what it reads was asked of its text.
    fn comes_to_an_open_reader(&self, f: &Value, ctx: &mut EvalContext) -> bool {
        use nlang_parser::ast::{Expr, ExprKind};
        fn leaves<'a>(e: &'a Expr, out: &mut Vec<&'a Expr>) {
            match &e.kind {
                ExprKind::Combo { fields, .. } => fields.iter().for_each(|f| leaves(&f.value, out)),
                ExprKind::List(xs) | ExprKind::Tuple(xs) => xs.iter().for_each(|x| leaves(x, out)),
                ExprKind::Meet(a, b) | ExprKind::Join(a, b) => {
                    leaves(a, out);
                    leaves(b, out);
                }
                ExprKind::Atom(_) | ExprKind::Morphism { .. } => {}
                _ => out.push(e),
            }
        }
        let Value::Thunk { expr, closure, context, effect } = f else { return self.still_reads(f, ctx) };
        if !effect.is_pure() || closure.first().is_some_and(|f| crate::value::is_meet_frame(f)) {
            return false;
        }
        // As deep as working it out would go: a call may give a record with
        // no end.
        if ctx.check_resources(0).is_err() {
            crate::ASK_HORIZON.with(|c| c.set(true));
            return false;
        }
        let mut asked = Vec::new();
        leaves(expr, &mut asked);
        ctx.depth += 1;
        let reads = asked.into_iter().any(|e| {
            let leaf = Value::Thunk { expr: std::sync::Arc::new(e.clone()), closure: closure.clone(), context: context.clone(), effect: *effect };
            crate::asked_once(&leaf.clone(), ctx, |ctx| {
                let v = self.force(leaf, ctx);
                if v.contains_blur() {
                    crate::ASK_HORIZON.with(|c| c.set(true));
                }
                v.effect().is_pure() && !matches!(v, Value::Thunk { .. }) && self.still_reads(&v, ctx)
            })
        });
        ctx.depth -= 1;
        reads
    }

    /// `comes_to_an_open_reader`, of what it came to.
    fn still_reads(&self, v: &Value, ctx: &mut EvalContext) -> bool {
        match v {
            Value::Combo(c) if c.meta.contains_key("morphism") => false,
            Value::Combo(c) => {
                // A closed one's fields read the names it has, an open one's
                // any it may be given.
                [&c.data, &c.types, &c.rules, &c.meta, &c.local].iter().any(|a| {
                        a.values().any(|x| match x {
                            Value::Thunk { .. } if c.closed => waits_in_its_record(x, c) || self.comes_to_an_open_reader(x, ctx),
                            Value::Thunk { effect, closure, .. } => {
                                // What a call bound is settled: only a node may
                                // still be given a name.
                                let bare = closure.is_empty() || crate::value::is_meet_frame(&closure[0]);
                                effect.is_pure()
                                    && (if bare { reads_a_name_within(x) } else { names_a_node(x, 0) } || self.comes_to_an_open_reader(x, ctx))
                            }
                            x => self.still_reads(x, ctx),
                        })
                    })
            }
            Value::Union(bs) => bs.iter().any(|b| self.still_reads(b, ctx)),
            _ => false,
        }
    }

    fn unify_combo_inner(&self, a: ComboVal, b: ComboVal, ctx: &mut EvalContext) -> Value {
        // P2e (store form): what the universe stores keeps a name spread as a reading.
        let stored = IN_COORDINATE.with(|c| c.get()) || crate::UNMETERED_MERGE.with(|c| c.get());
        if !stored
            || ![&a, &b].iter().any(|side| self.any_waits(side, ctx))
        {
            // D144: where the names are not at hand, a spread a closed side
            // waits for has its fields all the same.
            let (mut a, mut b) = (a, b);
            let mut declared: Vec<String> = Vec::new();
            for side in [&mut a, &mut b] {
                if side.closed && !side.pending_spreads.is_empty() {
                    if let Value::Combo(c) = self.expand_combo_pending(side.clone(), ctx) {
                        *side = c;
                        let waiting = side.pending_spreads.clone();
                        declared.extend(self.declare_spread(side, &waiting));
                        *side.cache_id.write().unwrap() = None;
                    }
                }
            }
            let mut r = self.unify_combo_inner_body(a, b, ctx);
            if let (Value::Combo(m), false) = (&mut r, declared.is_empty()) {
                undeclare(m, declared);
                *m.cache_id.write().unwrap() = None;
            }
            return r;
        }
        let sides = (a.clone(), b.clone());
        let (mut a, mut b) = (a, b);
        let mut readings: Vec<Value> = Vec::new();
        let mut declared: Vec<String> = Vec::new();
        for side in [&mut a, &mut b] {
            let whole = ComboVal { pending_spreads: Vec::new(), ..side.clone() };
            let (keep, rest): (Vec<Value>, Vec<Value>) =
                std::mem::take(&mut side.pending_spreads).into_iter().partition(|v| self.spread_waits(v, &whole, ctx));
            side.pending_spreads = rest;
            declared.extend(self.declare_spread(side, &keep));
            *side.cache_id.write().unwrap() = None;
            for k in keep {
                if !readings.iter().any(|r| same_spread(r, &k)) {
                    readings.push(k);
                }
            }
        }
        let mut r = self.unify_combo_inner_body(a, b, ctx);
        if let Value::Combo(m) = &mut r {
            undeclare(m, declared);
            m.pending_spreads.extend(readings);
            *m.cache_id.write().unwrap() = None;
            let mut c = self.write_context().unwrap_or_else(|| ctx.clone());
            let (x, y) = sides;
            let (xe, ye, me) = crate::bookkeeping(|| {
                (
                    self.expand_combo_pending(x, &mut c),
                    self.expand_combo_pending(y, &mut c),
                    self.expand_combo_pending(m.clone(), &mut c),
                )
            });
            if conflict_made(&[&xe, &ye], &me).is_some() {
                return me;
            }
        }
        r
    }

    fn unify_combo_inner_body(&self, a: ComboVal, b: ComboVal, ctx: &mut EvalContext) -> Value {
        // forward_spread: expand deferred sources before field lattice merge
        // so `{...(1,2)} |> {s: …}` sees numeric keys from the unbox.
        // Engine-internal expand may re-queue unresolved Top (wrong root);
        // residual pending must survive ComboVal::new below.
        let a = match self.expand_combo_pending(a, ctx) {
            Value::Combo(c) => c,
            other => return self.unify_internal(other, Value::Combo(b), ctx),
        };
        let b = match self.expand_combo_pending(b, ctx) {
            Value::Combo(c) => c,
            other => return self.unify_internal(Value::Combo(a), other, ctx),
        };
        // Q-187 R-6: said of these two records only, not of what their fields
        // work out.
        let beside_effects = BESIDE_EFFECTS.with(|c| c.replace(false));
        // Two branches of one pattern meet when that branch is applied.
        // Until then the bodies are a set keyed by content digest, so the
        // meet does not run an unselected body and does not depend on order.
        if crate::dispatch::is_rule_cocoon(&a) && crate::dispatch::is_rule_cocoon(&b) {
            return self.join_branches(a, b, ctx);
        }
        // D105: two morphisms meet as one table (definition merge).
        if let Some(v) = self.meet_as_tables(&a, &b, ctx) {
            return v;
        }
        // R-5: the label a stored record shows is not a key it brings to a
        // closed one. In the universe's own meet only while the fields of both
        // are as written (R-6): a closed one built at the root holds answers
        // (I-419), as do the records in it, and taking the write there would
        // be read as the old answer.
        let merging = crate::UNMETERED_MERGE.with(|u| u.get());
        let answered = merging
            && [&a, &b].iter().any(|c| c.data.values().any(|x| !matches!(x, Value::Thunk { .. }) && !x.effect().is_pure()));
        let takes = |c: &ComboVal| c.closed && !answered;
        let unlabelled = |mut c: ComboVal, taken: bool| {
            if taken
                && !c.effect.is_pure()
                && c.meta.get("effect").map(|e| e.content_hash())
                    == Some(crate::value::effect_tag_value(c.effect).content_hash())
            {
                c.meta.shift_remove("effect");
                *c.cache_id.write().unwrap() = None;
            }
            c
        };
        let (a_takes, b_takes) = (takes(&a), takes(&b));
        let (a, b) = (unlabelled(a, b_takes), unlabelled(b, a_takes));
        let mut pending_spreads = a.pending_spreads.clone();
        pending_spreads.extend(b.pending_spreads.iter().cloned());
        // Phase 1b: phase-aware merge entry
        match phase_merge_decision(&a, &b) {
            MergeDecision::H2Split => return make_h2_split_bottom(&a, &b),
            MergeDecision::H1Split { theta } => return make_h1_split_bottom(&a, &b, theta),
            MergeDecision::Merge => {}
        }

        if is_type_value_combo(&a) && is_type_value_combo(&b) {
            let ta = get_type_constraint_name(&a);
            let tb = get_type_constraint_name(&b);
            if let (Some(na), Some(nb)) = (ta, tb) {
                if na == nb {
                    return Value::Combo(a);
                }
                let ca = TypeConstraint::from_name(&na);
                let cb = TypeConstraint::from_name(&nb);
                let subtype_check = self.check_subtype_relation(&ca, &cb);
                if subtype_check {
                    return Value::Combo(a);
                }
                let reverse_check = self.check_subtype_relation(&cb, &ca);
                if reverse_check {
                    return Value::Combo(b);
                }
            }
        }

        // Merge each axis by stored name. Flattening through field_keys()
        // + insert_field re-routes a data key `@t` onto the type axis (Q1).
        let merge_axis = |left: &IndexMap<String, Value>,
                          right: &IndexMap<String, Value>,
                          display: &str,
                          engine: &Self,
                          ctx: &mut EvalContext|
         -> Result<IndexMap<String, Value>, BottomDetail> {
            let mut out = IndexMap::new();
            // Content order, not the process-seeded hasher: left's insertion
            // order, then right-only keys in right's order. REAL_03 §6.7's
            // ban on hash-table iteration for serialization applies to
            // evaluation order the same way — fuel makes that order an address.
            let mut keys = IndexSet::new();
            keys.extend(left.keys());
            keys.extend(right.keys());
            let (mut views_a, mut views_b) = (crate::value::MetViews::new(), crate::value::MetViews::new());
            for key in keys {
                // D118: each side's field resolves in its own met node first.
                let va = left.get(key).cloned().map(|v| crate::value::rebind_in(&a, v, &mut views_a)).unwrap_or(Value::Top);
                let vb = right.get(key).cloned().map(|v| crate::value::rebind_in(&b, v, &mut views_b)).unwrap_or(Value::Top);
                let va_is_top = va.is_top();
                let vb_is_top = vb.is_top();
                let shown = format!("{display}{key}");
                let is_no_constraint =
                    |v: &Value, is_top: bool, engine: &Self, ctx: &mut EvalContext| -> bool {
                        if is_top {
                            return true;
                        }
                        let f = engine.force(v.clone(), ctx).collapse().clone();
                        f.is_top()
                    };
                if a.closed
                    && !left.contains_key(key)
                    && !is_no_constraint(&vb, vb_is_top, engine, ctx)
                {
                    return Err(BottomDetail {
                        cause: BottomCause::MissingKey,
                        path: Some(shown.clone()),
                        message: Some(format!("Key '{}' missing in closed Cocoon", shown)),
                        expected: None,
                        found: Some(vb.clone()),
                        involved: vec![],
                        ..Default::default()
                    });
                }
                if b.closed
                    && !right.contains_key(key)
                    && !is_no_constraint(&va, va_is_top, engine, ctx)
                {
                    return Err(BottomDetail {
                        cause: BottomCause::MissingKey,
                        path: Some(shown.clone()),
                        message: Some(format!("Key '{}' missing in incoming closed Cocoon", shown)),
                        expected: Some(va.clone()),
                        found: None,
                        involved: vec![],
                        ..Default::default()
                    });
                }
                // D118: a field both sides write, read by a name of the met
                // node, meets there — not before the met node exists.
                // The universe's own meets (a working set, a write over the
                // root) meet at once: the root is the met node (D110).
                // Q-190 R-5: `x & _` is x, as written: worked out to meet it,
                // `x` would be what its names are at this moment.
                // D144: in an expression as well: a closed record brings `_`.
                {
                    let stored = crate::UNMETERED_MERGE.with(|c| c.get());
                    let top_beside = |t: &Value, x: &Value| {
                        is_written_top(t) && matches!(x, Value::Thunk { context: None, effect, .. } if stored || effect.is_pure())
                    };
                    let kept = if top_beside(&vb, &va) { Some(va.clone()) } else if top_beside(&va, &vb) { Some(vb.clone()) } else { None };
                    if let Some(x) = kept {
                        out.insert(key.clone(), x);
                        continue;
                    }
                }
                // Q-192 R-2: so is a record whose spread waits for this node:
                // its source reads the node, which is not met yet.
                let waits_beside = |t: &Value, x: &Value| is_written_top(t)
                    && matches!(x, Value::Combo(m) if m.effect.is_pure() && !m.pending_spreads.is_empty() && m.pending_spreads.iter().all(waits_for_a_path));
                if waits_beside(&vb, &va) || waits_beside(&va, &vb) {
                    out.insert(key.clone(), if va_is_top { vb } else { va });
                    continue;
                }
                // D118: the same field written once, read in two versions of
                // the node being met, is one field; the met node reads it.
                if crate::UNMETERED_MERGE.with(|c| c.get())
                    && same_field_of_(&va, &vb, va.content_hash() == vb.content_hash() && engine.two_writes(&va, &vb, ctx))
                {
                    out.insert(key.clone(), va);
                    continue;
                }
                // Q-187 R-4: every conjunct of this write is one the field
                // holds, in whatever order it holds them: nothing is added.
                if (crate::UNMETERED_MERGE.with(|c| c.get()) || crate::JUDGING_WRITE.with(|c| c.get()))
                    && engine.adds_nothing(&va, &vb, ctx)
                {
                    out.insert(key.clone(), va);
                    continue;
                }
                // A meet already holding the same field absorbs it (a member
                // written over an earlier one carries that one in it).
                if crate::UNMETERED_MERGE.with(|c| c.get()) {
                    let folding = crate::FOLDING.with(|c| c.get());
                    if holds_field_(&vb, &va, !crate::LANDING.with(|c| c.get()))
                        && !(folding && engine.two_writes(&va, &va, ctx))
                    {
                        out.insert(key.clone(), vb);
                        continue;
                    }
                    // Q-152: a write landing is a new write: an effect
                    // application it brings is not one the working set holds,
                    // however alike (Q-126 clause 3), with a call's input or not
                    // (Q-153).
                    let fresh_effect = crate::LANDING.with(|c| c.get())
                        && matches!(&vb, Value::Thunk { effect, .. } if !effect.is_pure());
                    if !fresh_effect
                        && holds_field_(&va, &vb, !crate::LANDING.with(|c| c.get()))
                        && !(folding && engine.two_writes(&vb, &vb, ctx))
                    {
                        out.insert(key.clone(), va);
                        continue;
                    }
                }
                // Beside a record it is met field by field, as it was.
                let a_record = |v: &Value| {
                    let mut parts = Vec::new();
                    split_conjuncts(v, &mut parts);
                    parts.iter().any(|p| record_as_written(p) || matches!(p, Value::Combo(c) if plain_data(c)))
                };
                let names = !a_record(&va) && !a_record(&vb);
                if !va_is_top
                    && !vb_is_top
                    && va != vb
                    && (!crate::UNMETERED_MERGE.with(|c| c.get()) || IN_COORDINATE.with(|c| c.get()))
                    && (reads_names_of(&va, &a, &b) || reads_names_of(&vb, &a, &b) || waits_above(&va, names) || waits_above(&vb, names))
                {
                    if crate::UNMETERED_MERGE.with(|c| c.get()) {
                        SETTLE.with(|t| {
                            if let Some(top) = t.borrow_mut().last_mut() {
                                top.push((display.to_string(), key.clone()));
                            }
                        });
                    }
                    // One meet left for the node, whatever the grouping of
                    // the writes: what reads none of its names meets now.
                    let mut sides = Vec::new();
                    meet_sides(&va, &mut sides);
                    meet_sides(&vb, &mut sides);
                    let (reading, rest): (Vec<Value>, Vec<Value>) =
                        sides.into_iter().partition(|s| reads_names_of(s, &a, &b) || waits_above(s, names));
                    let mut kept: Vec<Value> = Vec::new();
                    for s in reading {
                        if !kept.iter().any(|k| {
                            same_field_of(k, &s)
                                || k.content_hash() == s.content_hash()
                                || same_conjunct_in(k, &s, &a, &b)
                        }) {
                            kept.push(s);
                        }
                    }
                    let left = kept.into_iter().reduce(crate::value::pending_meet);
                    let rest = rest.into_iter().reduce(|x, y| engine.unify_internal(x, y, ctx)).filter(|r| !r.is_top());
                    let met = match (left, rest) {
                        (Some(l), Some(r)) => crate::value::pending_meet(l, r),
                        (Some(l), None) => l,
                        _ => crate::value::pending_meet(va, vb),
                    };
                    out.insert(key.clone(), met);
                    continue;
                }
                // Q-187 R-6: beside a field that does an effect, one that does
                // none is a coordinate still: what reads a name stays as
                // written and reads the met node (D118). Met at once here,
                // with no universe in sight, the name answered nothing and
                // the definition was gone. A record held field by field is met
                // so again; two literals stay as written.
                let coordinate = beside_effects
                    && !va_is_top
                    && !vb_is_top
                    && ((!crate::universe::holds_an_effect_recipe(&va) && !crate::universe::holds_an_effect_recipe(&vb))
                        || (is_record(&va)
                            && is_record(&vb)
                            && [&va, &vb].iter().any(|v| matches!(v, Value::Combo(_)))
                            && va.content_hash() != vb.content_hash()));
                let merged = if coordinate {
                    engine.meet_coordinate(va, vb, ctx)
                } else {
                    engine.unify_internal(va, vb, ctx)
                };
                if let Value::Bottom(mut detail) = merged {
                    if va_is_top || vb_is_top {
                        out.insert(key.clone(), Value::Bottom(detail));
                        continue;
                    }
                    let cp = detail
                        .path
                        .as_ref()
                        .map(|p| format!("{shown}.{p}"))
                        .unwrap_or_else(|| shown.clone());
                    detail.path = Some(cp);
                    // D117 / SPEC_06 §2: in an open record the conflict stays
                    // in its field. A Cocoon or `#strict` collapses the whole.
                    if !a.closed && !b.closed && ctx.strategy != crate::ObservationStrategy::Strict {
                        out.insert(key.clone(), Value::Bottom(Box::new(order_free(*detail))));
                        continue;
                    }
                    return Err(*detail);
                }
                // Q-190 R-4: what a closed record declares stays declared, also
                // as `_`: left out, a later write of it would be refused.
                if !matches!(&merged, Value::Top) || a.closed || b.closed {
                    out.insert(key.clone(), merged);
                }
            }
            Ok(out)
        };
        let data = match merge_axis(&a.data, &b.data, "", self, ctx) {
            Ok(m) => m,
            Err(d) => return Value::Bottom(Box::new(d)),
        };
        let types = match merge_axis(&a.types, &b.types, "@", self, ctx) {
            Ok(m) => m,
            Err(d) => return Value::Bottom(Box::new(d)),
        };
        let rules = match merge_axis(&a.rules, &b.rules, "/", self, ctx) {
            Ok(m) => m,
            Err(d) => return Value::Bottom(Box::new(d)),
        };
        let meta = match merge_axis(&a.meta, &b.meta, "%", self, ctx) {
            Ok(m) => m,
            Err(d) => return Value::Bottom(Box::new(d)),
        };
        let system = match merge_axis(&a.system, &b.system, "~%", self, ctx) {
            Ok(m) => m,
            Err(d) => return Value::Bottom(Box::new(d)),
        };
        let local = match merge_axis(&a.local, &b.local, "~", self, ctx) {
            Ok(m) => m,
            Err(d) => return Value::Bottom(Box::new(d)),
        };
        let mut out = ComboVal::default();
        out.closed = a.closed || b.closed;
        out.effect = a.effect.union(b.effect);
        out.relations = a
            .relations
            .iter()
            .chain(b.relations.iter())
            .cloned()
            .collect();
        out.data = (data).into();
        out.types = (types).into();
        out.rules = (rules).into();
        out.meta = (meta).into();
        out.system = (system).into();
        out.local = (local).into();
        // Preserve deferred spreads that expand could not resolve yet
        // (forward_spread: evolve/observe-entry unify vs system root).
        out.pending_spreads = pending_spreads;
        // D112: a root's spread rows are a set; the meet holds both.
        out.spread_rows = a.spread_rows.union(&b.spread_rows).cloned().collect();
        Value::Combo(out)
    }

    pub fn check_subtype_relation(&self, child: &TypeConstraint, parent: &TypeConstraint) -> bool {
        match (child, parent) {
            (_, TypeConstraint::Any) => true,
            (TypeConstraint::Int, TypeConstraint::Num) => true,
            (TypeConstraint::Float, TypeConstraint::Num) => true,
            (TypeConstraint::Complex, TypeConstraint::Num) => true,
            (TypeConstraint::Float, TypeConstraint::Complex) => true,
            (TypeConstraint::Unknown(a), TypeConstraint::Unknown(b)) if a == b => true,
            _ => false,
        }
    }
}

// ── Range lattice ops (closed-closed; anchors = ±∞) ─────────────────────────

/// Returns Some(result) only for the pairs this knife owns (Range×Range,
/// Atom×Range). Everything else — Union, Thunk, Ref, Combo — must DECLINE
/// (None) so the existing machinery runs: Union distribution (do_unify),
/// thunk forcing, combo mismatch. The original Conflict catch-all here
/// preempted Union distribution — `(1|7) & 1..3` measured Conflict instead
/// of 1 (SPEC_07 §4 疊加態平等演化) — same bug class as Atom(Top)&Union
/// (5b501e5): an early arm stealing operands from downstream normalization.
fn range_unify(a: &Value, b: &Value) -> Option<Value> {
    match (a, b) {
        (Value::Range { .. }, Value::Range { .. }) => Some(range_intersect(a, b)),
        (atom @ Value::Atom(_, _, _), Value::Range { start, end, step })
        | (Value::Range { start, end, step }, atom @ Value::Atom(_, _, _)) => {
            Some(range_membership(atom, start, end, step.as_deref()))
        }
        _ => None,
    }
}

fn range_membership(atom: &Value, start: &Value, end: &Value, step: Option<&Value>) -> Value {
    // x must be a numeric atom
    let Some(x) = numeric_f64(atom).and(bound_key(atom)) else {
        return BottomCause::Conflict.into();
    };
    let Some(lo) = bound_key(start) else {
        return BottomCause::Conflict.into();
    };
    let Some(hi) = bound_key(end) else {
        return BottomCause::Conflict.into();
    };
    // closed-closed: lo ≤ x ≤ hi
    if bound_cmp(&lo, &x)
        .map(|o| o == Ordering::Greater)
        .unwrap_or(true)
    {
        return BottomCause::Conflict.into();
    }
    if bound_cmp(&x, &hi)
        .map(|o| o == Ordering::Greater)
        .unwrap_or(true)
    {
        return BottomCause::Conflict.into();
    }
    // step: (x - start) % step == 0; anchors as start use 0 as offset base for density
    if let Some(st) = step {
        if !on_step(atom, start, st) {
            return BottomCause::Conflict.into();
        }
    }
    atom.clone()
}

fn range_intersect(a: &Value, b: &Value) -> Value {
    let (
        Value::Range {
            start: s1,
            end: e1,
            step: st1,
        },
        Value::Range {
            start: s2,
            end: e2,
            step: st2,
        },
    ) = (a, b)
    else {
        return BottomCause::Conflict.into();
    };
    // Explicit step on either side → deferred (CRT); honest Conflict
    if st1.is_some() || st2.is_some() {
        return BottomCause::Conflict.into();
    }
    let Some(lo1) = bound_key(s1) else {
        return BottomCause::Conflict.into();
    };
    let Some(hi1) = bound_key(e1) else {
        return BottomCause::Conflict.into();
    };
    let Some(lo2) = bound_key(s2) else {
        return BottomCause::Conflict.into();
    };
    let Some(hi2) = bound_key(e2) else {
        return BottomCause::Conflict.into();
    };
    let lo = bound_max(&lo1, &lo2);
    let hi = bound_min(&hi1, &hi2);
    match bound_cmp(&lo, &hi) {
        Some(Ordering::Greater) => BottomCause::Conflict.into(), // empty
        Some(Ordering::Equal) => {
            // singleton collapses to the atom (prefer concrete Int if both match)
            bound_to_value(&lo)
        }
        Some(Ordering::Less) => Value::Range {
            start: Box::new(bound_to_value(&lo)),
            end: Box::new(bound_to_value(&hi)),
            step: None,
        },
        None => BottomCause::Conflict.into(),
    }
}

/// Bound key: (-1, _) = −∞ (TagStart), (1, _) = +∞ (TagEnd), (0, k) = number,
/// kept as written — Q-115: bounds compare by value, exactly, never through f64.
#[derive(Clone)]
struct BoundKey(i8, AtomKind);

fn bound_key(v: &Value) -> Option<BoundKey> {
    match v {
        Value::Atom(AtomKind::TagStart, _, _) => Some(BoundKey(-1, AtomKind::Float(0.0))),
        Value::Atom(AtomKind::TagEnd, _, _) => Some(BoundKey(1, AtomKind::Float(0.0))),
        Value::Atom(k @ (AtomKind::Int(_) | AtomKind::Float(_)), _, _) => Some(BoundKey(0, k.clone())),
        _ => None,
    }
}

fn bound_cmp(a: &BoundKey, b: &BoundKey) -> Option<Ordering> {
    match (a.0, b.0) {
        (-1, -1) | (1, 1) => Some(Ordering::Equal),
        (-1, _) => Some(Ordering::Less),
        (_, -1) => Some(Ordering::Greater),
        (1, _) => Some(Ordering::Greater),
        (_, 1) => Some(Ordering::Less),
        (0, 0) => crate::value::num_cmp(&a.1, &b.1),
        _ => None,
    }
}

fn bound_max(a: &BoundKey, b: &BoundKey) -> BoundKey {
    match bound_cmp(a, b) {
        Some(Ordering::Less) => b.clone(),
        _ => a.clone(),
    }
}

fn bound_min(a: &BoundKey, b: &BoundKey) -> BoundKey {
    match bound_cmp(a, b) {
        Some(Ordering::Greater) => b.clone(),
        _ => a.clone(),
    }
}

fn bound_to_value(k: &BoundKey) -> Value {
    match k.0 {
        -1 => Value::Atom(AtomKind::TagStart, EffectTag::Pure, None),
        1 => Value::Atom(AtomKind::TagEnd, EffectTag::Pure, None),
        _ => match &k.1 {
            // Prefer Int when the float is integral
            AtomKind::Float(f) if f.fract() == 0.0 && f.abs() < (i64::MAX as f64) => {
                Value::Atom(AtomKind::Int(BigInt::from(*f as i64)), EffectTag::Pure, None)
            }
            n => Value::Atom(n.clone(), EffectTag::Pure, None),
        },
    }
}

fn numeric_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Atom(AtomKind::Int(i), _, _) => i.to_f64(),
        Value::Atom(AtomKind::Float(f), _, _) => Some(*f),
        _ => None,
    }
}

fn on_step(x: &Value, start: &Value, step: &Value) -> bool {
    // Integer-preferred path for exactness
    if let (
        Value::Atom(AtomKind::Int(xv), _, _),
        Value::Atom(AtomKind::Int(sv), _, _),
        Value::Atom(AtomKind::Int(st), _, _),
    ) = (x, start, step)
    {
        if st.is_zero() {
            return false;
        }
        let diff = xv - sv;
        return (&diff % st).is_zero();
    }
    // Anchor start: treat as dense base 0 for float step? Prefer numeric start only.
    let (Some(xf), Some(sf), Some(stf)) = (numeric_f64(x), numeric_f64(start), numeric_f64(step))
    else {
        // start is anchor → only accept if step is zero-offset from a numeric reading;
        // for TagStart/-∞ with step, membership reduces to "any number on the ray"
        // with no discrete grid — treat as dense (always on-step if in bounds).
        if matches!(
            start,
            Value::Atom(AtomKind::TagStart | AtomKind::TagEnd, _, _)
        ) {
            return true;
        }
        return false;
    };
    if stf == 0.0 {
        return false;
    }
    let q = (xf - sf) / stf;
    (q - q.round()).abs() < 1e-9
}

/// D117: a conflict kept in a field is a bare `#conflict` at that field.
/// Which values met is a fibre the store does not keep (D65), so the same
/// writes read the same whether they met in memory or came back from it.
pub(crate) fn order_free(d: BottomDetail) -> BottomDetail {
    BottomDetail {
        cause: d.cause,
        path: d.path,
        ..Default::default()
    }
}

/// D117: the conflicts a meet made. A ⊥ leaf of `met` is a conflict when at
/// least two sides held a value at that coordinate (one side's own ⊥ under
/// another side's write counts, as it did when the meet collapsed). A table
/// branch's conflict is that branch's (SPEC_07 §1.1.2): `%rules` is not
/// walked. A whole ⊥ is a conflict at the root. The first coordinate in
/// order is named, so the answer does not depend on the order of the sides.
pub(crate) fn conflict_made(sides: &[&Value], met: &Value) -> Option<BottomDetail> {
    conflict_made_in(sides, met, false)
}

/// Q-191: `conflict_made`, a union too: with `unions`, one no branch of which
/// is left (each holds a conflict the meet made) is a conflict where it is.
/// The sides are worked out: a union writes what a branch of it writes.
pub(crate) fn conflict_made_in(sides: &[&Value], met: &Value, unions: bool) -> Option<BottomDetail> {
    fn axes(c: &ComboVal) -> [(&'static str, &IndexMap<String, Value>); 6] {
        [
            ("", &c.data),
            ("@", &c.types),
            ("/", &c.rules),
            ("%", &c.meta),
            ("~%", &c.system),
            ("~", &c.local),
        ]
    }
    fn field<'a>(c: &'a ComboVal, prefix: &str, k: &str) -> Option<&'a Value> {
        axes(c).into_iter().find(|(p, _)| *p == prefix).and_then(|(_, m)| m.get(k))
    }
    fn walk(met: &Value, sides: &[Option<&Value>], path: &str, unions: bool, out: &mut Vec<BottomDetail>) {
        match met {
            Value::Bottom(d) => {
                let held = sides
                    .iter()
                    .filter(|s| matches!(s, Some(v) if !v.is_top()))
                    .count();
                if held >= 2 {
                    let mut d = (**d).clone();
                    d.path = Some(path.to_string()).filter(|p| !p.is_empty()).or(d.path);
                    out.push(d);
                }
            }
            Value::Combo(c) => {
                for (prefix, map) in axes(c) {
                    for (k, v) in map {
                        if prefix == "%" && k == "rules" {
                            continue;
                        }
                        let child: Vec<Option<&Value>> = sides
                            .iter()
                            .map(|s| match s {
                                Some(Value::Combo(sc)) => field(sc, prefix, k),
                                Some(Value::Union(bs)) if unions => bs.iter().find_map(|b| match b {
                                    Value::Combo(bc) => field(bc, prefix, k),
                                    _ => None,
                                }),
                                // An opaque value (a recipe, an atom) holds
                                // every coordinate below it.
                                Some(other) if !other.is_top() => Some(*other),
                                _ => None,
                            })
                            .collect();
                        let p = if path.is_empty() {
                            format!("{prefix}{k}")
                        } else {
                            format!("{path}.{prefix}{k}")
                        };
                        walk(v, &child, &p, unions, out);
                    }
                }
            }
            Value::Union(branches) if unions => {
                let mut first = None;
                for b in branches {
                    let mut made = Vec::new();
                    walk(b, sides, path, unions, &mut made);
                    match made.into_iter().next() {
                        Some(d) => first = first.or(Some(d)),
                        None => return,
                    }
                }
                if let Some(mut d) = first {
                    d.path = Some(path.to_string()).filter(|p| !p.is_empty());
                    out.push(d);
                }
            }
            _ => {}
        }
    }
    if let Value::Bottom(d) = met {
        return Some((**d).clone());
    }
    let mut out = Vec::new();
    let sides: Vec<Option<&Value>> = sides.iter().map(|s| Some(*s)).collect();
    walk(met, &sides, "", unions, &mut out);
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out.into_iter().next()
}

impl Ouroboros {
    /// The meet of `a` and `b`, and the conflict it made (D117).
    /// D118 / D117: a meet left for the met node is a meet already made.
    /// Whatever asks whether a meet made a conflict (a choice, the evolve
    /// gate) reads those fields as a read of them would, in their node.
    pub(crate) fn settle_pending(&self, v: Value, ctx: &mut EvalContext) -> Value {
        match v {
            Value::Combo(mut c) => {
                // Q-134: the snapshot is read only to rebind a pending meet;
                // without one, copying the record at every level of a nested
                // value cost its depth squared on each settle.
                let is_pend = |v: &Value| matches!(v, Value::Thunk { closure, .. }
                    if closure.first().map(|fr| crate::value::is_meet_frame(fr)).unwrap_or(false));
                let snap = [&c.data, &c.types, &c.local]
                    .iter()
                    .any(|m| m.values().any(is_pend))
                    .then(|| c.clone());
                for map in [&mut c.data, &mut c.types, &mut c.local] {
                    for (_, f) in map.iter_mut() {
                        let cur = std::mem::replace(f, Value::Top);
                        let pend = is_pend(&cur);
                        *f = if pend {
                            let snap = snap.as_ref().expect("a pending field was seen");
                            // Q-192: the record it makes may hold others.
                            let met = self.force(crate::value::rebind_to_met(snap, cur), ctx);
                            if matches!(met, Value::Combo(_)) { self.settle_pending(met, ctx) } else { met }
                        } else if matches!(cur, Value::Combo(_)) {
                            self.settle_pending(cur, ctx)
                        } else { cur };
                    }
                }
                Value::Combo(c)
            }
            other => other,
        }
    }

    pub(crate) fn meet_clash(
        &self,
        a: Value,
        b: Value,
        ctx: &mut EvalContext,
    ) -> (Value, Option<BottomDetail>) {
        // D113 (Q-120): every caller is the universe deciding whether to take
        // a write; that is bookkeeping and spends no fuel. Metered, a write on
        // the last field of a committed record of four thousand fields ran
        // out, read a horizon instead of the clash, and was taken.
        let free = crate::FREE_MEET.with(|c| c.replace(true));
        let judging = crate::JUDGING_WRITE.with(|c| c.replace(true));
        let out = self.meet_clash_(a, b, ctx);
        crate::JUDGING_WRITE.with(|c| c.set(judging));
        crate::FREE_MEET.with(|c| c.set(free));
        out
    }

    fn meet_clash_(&self, a: Value, b: Value, ctx: &mut EvalContext) -> (Value, Option<BottomDetail>) {
        let free = crate::FREE_MEET.with(|c| c.get());
        // Q-187 R-4: a write whose every conjunct is held makes no clash.
        if self.adds_nothing(&a, &b, ctx) {
            return (a, None);
        }
        // D127 Q3 (R-2): the writes a coordinate kept beside a horizon still
        // meet each other; a write is judged on every kept write that is
        // decided, as it would be with no horizon there. Then as before.
        let mut sides = Vec::new();
        meet_sides(&a, &mut sides);
        meet_sides(&b, &mut sides);
        if sides.len() > 2 {
            let walked: Vec<(bool, bool, Value)> =
                sides.iter().map(|v| self.reads_world_or_horizon_full(v)).collect();
            if walked.iter().any(|(_, h, _)| *h) {
                let plain: Vec<Value> = walked
                    .into_iter()
                    .filter(|(r, h, _)| !r && !h)
                    .map(|(_, _, v)| v)
                    .collect();
                if plain.len() >= 2 {
                    let all: Vec<&Value> = plain.iter().collect();
                    let m = plain.iter().cloned().reduce(|x, y| self.unify_internal(x, y, ctx)).unwrap();
                    if let Some(d) = conflict_made(&all, &m) {
                        crate::FREE_MEET.with(|c| c.set(free));
                        return (m, Some(d));
                    }
                }
            }
        }
        let met = self.unify_internal(a.clone(), b.clone(), ctx);
        crate::FREE_MEET.with(|c| c.set(free));
        // Q-148 (D135): settling is bookkeeping; what only the effect can
        // tell is taken as it is, for the commit to observe once.
        let skipped = crate::EFFECTS_SKIPPED.with(|c| c.get());
        let settled = crate::bookkeeping(|| self.settle_pending(met.clone(), ctx));
        if crate::EFFECTS_SKIPPED.with(|c| c.get()) != skipped {
            return (met, None);
        }
        let met = settled;
        let clash = conflict_made(&[&a, &b], &met);
        (met, clash)
    }
}


/// D118: the bare names an unforced value reads (through pending meets).
pub(crate) fn read_names(v: &Value, out: &mut std::collections::HashSet<String>) {
    if let Value::Thunk { expr, closure, .. } = v {
        out.extend(crate::eval::free_bare_names(expr, &std::collections::HashSet::new()));
        for f in closure {
            for side in f.local.values() {
                if matches!(side, Value::Thunk { .. }) && f.local.contains_key("__nlang_meet_l") {
                    read_names(side, out);
                }
            }
        }
    }
}

/// D118: whether an unforced value reads any bare name at all.
pub(crate) fn reads_any_name(v: &Value) -> bool {
    let mut names = std::collections::HashSet::new();
    read_names(v, &mut names);
    names.iter().any(|n| !n.starts_with("~__nlang_meet"))
}

/// Q-182: whether an unforced value reads a bare name of its own — not a
/// system path (`~%Env`), not a builtin type (`x @int`): a name its node may
/// come to define.
pub(crate) fn reads_a_free_name(v: &Value) -> bool {
    let mut names = std::collections::HashSet::new();
    read_names(v, &mut names);
    names.iter().any(|n| {
        !n.starts_with("~%") && !crate::type_constraint::TypeConstraint::is_builtin_type_name(n)
    })
}

/// D118: whether an unforced value reads a name `c` defines.
pub(crate) fn reads_name_in(v: &Value, c: &ComboVal) -> bool {
    let mut free = std::collections::HashSet::new();
    read_names(v, &mut free);
    defines_one_of(c, &free)
}

/// Whether `c` defines one of these names. Asked from the names read: they
/// are few, and a node asks this of each of its fields (Q-189: from the
/// node's keys, a list of N elements took N * N steps to write down).
fn defines_one_of(c: &ComboVal, free: &std::collections::HashSet<String>) -> bool {
    [(&c.data, ""), (&c.types, "@"), (&c.rules, "/"), (&c.local, "~")].iter().any(|(axis, prefix)| {
        free.iter().any(|n| axis.contains_key(n) || n.strip_prefix(prefix).is_some_and(|k| axis.contains_key(k)))
    })
        // Q-192 R-1: `%y` is a name of the node like the others; `y` is not it.
        || free.iter().any(|n| n.strip_prefix('%').is_some_and(|k| c.meta.contains_key(k)))
}

/// D118: two lazy fields that are one written field: the same source, read
/// in the same frames but for versions of the nodes being met.
fn same_field_of(va: &Value, vb: &Value) -> bool {
    same_field_of_(va, vb, false)
}

/// Q-148: `applied`: the caller recorded that the pair does an effect.
fn same_field_of_(va: &Value, vb: &Value, applied_known: bool) -> bool {
    let (
        Value::Thunk { expr: e1, closure: c1, context: None, .. },
        Value::Thunk { expr: e2, closure: c2, context: None, .. },
    ) = (va, vb)
    else {
        return false;
    };
    let node = |f: &ComboVal| f.node_id != 0 && MEETING.with(|m| m.borrow().contains(&f.node_id));
    // A meet waiting for this node is one field when its sides are.
    let meet = |f: &ComboVal, g: &ComboVal| {
        crate::value::is_meet_frame(f)
            && crate::value::is_meet_frame(g)
            && f.local.len() == g.local.len()
            && f.local.iter().zip(g.local.iter()).all(|((kf, sf), (kg, sg))| {
                kf == kg && (same_field_of(sf, sg) || sf.content_hash() == sg.content_hash())
            })
    };
    // Q-148: an application written twice alike is two (Q-126 clause 3):
    // a field that does an effect is the same field only where it was
    // written at one place.
    // P2d (store form): in a fold the two sides are two members' writes.
    let applied = applied_known || matches!(va, Value::Thunk { effect, .. } if !effect.is_pure());
    let one_place = !crate::FOLDING.with(|f| f.get()) && e1.span == e2.span;
    c1.len() == c2.len()
        && c1.iter().any(|f| node(f) || crate::value::is_meet_frame(f))
        && e1.to_nlang(0) == e2.to_nlang(0)
        && (!applied || one_place)
        && c1.iter().zip(c2.iter()).all(|(f, g)| {
            std::sync::Arc::ptr_eq(f, g) || (node(f) && node(g)) || meet(f, g) || f.content_hash() == g.content_hash()
        })
}

/// P2c (store form): one conjunct -- written alike, read in the node being
/// met. Each side's last frame stands for one of the records met (any
/// version of the node); the frames outside it are alike.
fn same_conjunct_in(x: &Value, y: &Value, a: &ComboVal, b: &ComboVal) -> bool {
    let (
        Value::Thunk { expr: e1, closure: c1, context: None, effect: f1 },
        Value::Thunk { expr: e2, closure: c2, context: None, .. },
    ) = (x, y)
    else {
        return false;
    };
    let (Some(l1), Some(l2)) = (c1.last(), c2.last()) else { return false };
    let of_node = |f: &ComboVal| crate::value::frame_of_record(a, f) || crate::value::frame_of_record(b, f);
    e1.to_nlang(0) == e2.to_nlang(0)
        && (f1.is_pure() || (!crate::FOLDING.with(|f| f.get()) && e1.span == e2.span))
        && c1.len() == c2.len()
        && of_node(l1)
        && of_node(l2)
        && c1[..c1.len() - 1].iter().zip(c2[..c2.len() - 1].iter()).all(|(f, g)| {
            std::sync::Arc::ptr_eq(f, g) || f.content_hash() == g.content_hash()
        })
}

/// Q-187 (I-408, I-334): the conjuncts of a field as written, at any depth:
/// the sides of a meet waiting for the node, and the operands of `&` written
/// as one expression (`e1 & e2` is two conjuncts, store_form §1), each in the
/// frame it was written in.
fn split_conjuncts(v: &Value, out: &mut Vec<Value>) {
    if let Value::Thunk { expr, closure, context, effect } = v {
        if let Some(f) = closure.first().filter(|f| crate::value::is_meet_frame(f)) {
            for side in f.local.values() {
                split_conjuncts(side, out);
            }
            return;
        }
        if let nlang_parser::ast::ExprKind::Meet(l, r) = &expr.kind {
            for e in [l, r] {
                let part = Value::Thunk {
                    expr: std::sync::Arc::new((**e).clone()),
                    closure: closure.clone(),
                    context: context.clone(),
                    effect: effect.clone(),
                };
                split_conjuncts(&part, out);
            }
            return;
        }
    }
    out.push(v.clone());
}

/// Q-190 R-3: worked out, a record in `v` still has a spread waiting that
/// reads a name: it is no answer, whatever was looked up to work it out.
fn a_spread_waits_in(v: &Value) -> bool {
    match v {
        Value::Combo(c) => {
            c.pending_spreads.iter().any(spread_may_wait) || c.data.values().any(a_spread_waits_in)
        }
        _ => false,
    }
}

/// The name of a field of the data axis, as a literal writes it.
pub(crate) fn data_key(k: &nlang_parser::ast::FieldKey) -> Option<String> {
    use nlang_parser::ast::{FieldKey, Prefix};
    let n = match k {
        FieldKey::Named { prefix: None | Some(Prefix::Data), name } | FieldKey::Quoted(name) => name.trim(),
        FieldKey::Path(p) if matches!(p.anchor, nlang_parser::ast::PathAnchor::Bare) && p.segments.len() == 1 => {
            p.segments[0].trim()
        }
        _ => return None,
    };
    (!n.starts_with(['@', '~', '%', '/', '_'])).then(|| n.to_string())
}

/// Q-187 R-4: conjunct `p`, as written, is one of `held`'s (see
/// `adds_nothing`). A frame that binds a name `p` reads is a call's unless
/// it is a node: code bound by a call is not compared.
fn holds_conjunct(held: &Value, p: &Value) -> bool {
    use nlang_parser::ast::ExprKind;
    let in_nodes = |v: &Value| match v {
        Value::Thunk { expr, closure, context: None, .. } => {
            let names = crate::eval::names_read(expr, &std::collections::HashSet::new());
            closure.iter().all(|f| {
                crate::value::frame_path(f).is_some()
                    || f.node_id != 0
                    || !f.data.keys().chain(f.local.keys()).any(|k| names.contains(k.trim_start_matches('~')))
            })
        }
        _ => true,
    };
    let field_of = |v: &Value, name: &str| -> Option<Value> {
        match v {
            Value::Combo(c) if plain_data(c) => c.data.get(name).cloned(),
            Value::Thunk { expr, closure, context: None, effect } => match &expr.kind {
                ExprKind::Combo { fields, .. } => {
                    fields.iter().find(|f| data_key(&f.key).as_deref() == Some(name)).map(|f| Value::Thunk {
                        expr: std::sync::Arc::new(f.value.clone()),
                        closure: closure.clone(),
                        context: None,
                        effect: *effect,
                    })
                }
                // Q-189: an element is the list's field of its number.
                ExprKind::List(items) if !items.iter().any(|i| matches!(i.kind, ExprKind::Spread(_))) => {
                    let i = name.parse::<usize>().ok().filter(|i| i.to_string() == name)?;
                    items.get(i).map(|e| Value::Thunk {
                        expr: std::sync::Arc::new(e.clone()),
                        closure: closure.clone(),
                        context: None,
                        effect: *effect,
                    })
                }
                _ => None,
            },
            _ => None,
        }
    };
    let Value::Thunk { expr, closure, context: None, effect } = p else { return false };
    if !in_nodes(p) {
        return false;
    }
    let mut holds = Vec::new();
    split_conjuncts(held, &mut holds);
    let text = expr.without_spans().to_nlang(0);
    let atom = match crate::value::atom_as_written(Value::Thunk {
        expr: expr.clone(),
        closure: Vec::new(),
        context: None,
        effect: EffectTag::Pure,
    }) {
        a @ Value::Atom(..) => Some(a),
        _ => None,
    };
    if holds.iter().any(|h| match (h, &atom) {
        (Value::Atom(..), Some(a)) => h.content_hash() == a.content_hash(),
        (Value::Thunk { expr: e, .. }, _) => in_nodes(h) && e.without_spans().to_nlang(0) == text,
        // Q-189: a list holds a type it was written with worked out.
        (Value::Combo(_), _) => matches!(named_type_as_written(h), Some(Value::Thunk { expr: e, .. }) if e.without_spans().to_nlang(0) == text),
        _ => false,
    }) {
        return true;
    }
    // Q-189: a list written again adds nothing to a list that holds each of
    // its elements.
    if let ExprKind::List(items) = &expr.kind {
        let a_list = |h: &Value| match h {
            Value::Combo(c) => plain_list(c),
            Value::Thunk { expr, .. } => matches!(expr.kind, ExprKind::List(_)),
            _ => false,
        };
        return holds.iter().any(a_list)
            && items.iter().enumerate().all(|(i, e)| {
                if matches!(e.kind, ExprKind::Spread(_)) {
                    return false;
                }
                let w = Value::Thunk {
                    expr: std::sync::Arc::new(e.clone()),
                    closure: closure.clone(),
                    context: None,
                    effect: *effect,
                };
                let mut ws = Vec::new();
                split_conjuncts(&w, &mut ws);
                let mine: Vec<Value> = holds.iter().filter_map(|h| field_of(h, &i.to_string())).collect();
                ws.iter().all(|x| mine.iter().any(|m| holds_conjunct(m, x)))
            });
    }
    let ExprKind::Combo { fields, relations, closed } = &expr.kind else { return false };
    // Q-190 R-4: a closed record also says what may be there: one held
    // already declares no more.
    let declares_no_more = |h: &Value| match h {
        Value::Combo(c) if c.closed && plain_data(c) => {
            c.data.keys().all(|k| fields.iter().any(|f| data_key(&f.key).as_deref() == Some(k.as_str())))
        }
        _ => false,
    };
    !fields.is_empty()
        && relations.is_empty()
        && (!closed || holds.iter().any(declares_no_more))
        && fields.iter().all(|f| {
            let Some(name) = data_key(&f.key) else { return false };
            let w = Value::Thunk {
                expr: std::sync::Arc::new(f.value.clone()),
                closure: closure.clone(),
                context: None,
                effect: *effect,
            };
            let mut ws = Vec::new();
            split_conjuncts(&w, &mut ws);
            let mine: Vec<Value> = holds.iter().filter_map(|h| field_of(h, &name)).collect();
            ws.iter().all(|x| mine.iter().any(|m| holds_conjunct(m, x)))
        })
}

/// Q-187 R-6: a record, or a record literal not yet built.
fn is_record(v: &Value) -> bool {
    match v {
        Value::Combo(c) => plain_record(c),
        Value::Thunk { expr, context: None, .. } => matches!(expr.kind, nlang_parser::ast::ExprKind::Combo { .. }),
        _ => false,
    }
}

/// A record that is data, not a function or a value-carrying record.
fn plain_record(c: &ComboVal) -> bool {
    c.meta.get("morphism").is_none()
        && c.get_field("%closure").is_none()
        && c.get_field("%val").is_none()
        && c.get_field("%kind").is_none()
}

/// Q-189: a record, or a list held element by element: what meets field by
/// field.
fn plain_data(c: &ComboVal) -> bool {
    plain_record(c) || plain_list(c)
}

/// Q-187 R-1: a function whose closures hold only empty frames: it binds
/// no call's names, and its stored syntax reads as it.
fn closed_arrow(c: &ComboVal) -> bool {
    let Some(Value::Combo(rs)) = c.get_field("%rules") else { return false };
    c.meta.get("morphism").is_some()
        && rs.data.values().chain(rs.rules.values()).all(|r| match r {
            Value::Combo(rc) => match rc.get_field("%closure") {
                Some(Value::Combo(cl)) => cl
                    .data
                    .values()
                    .chain(cl.local.values())
                    .all(|f| matches!(f, Value::Combo(x) if Value::Combo(x.clone()).to_nlang(0).trim() == "{}")),
                _ => false,
            },
            _ => false,
        })
}

/// Q-187 R-1: a type value that is a bare type name, as written (`@int`):
/// the value, or a recipe whose expression is its stored form.
fn named_type_as_written(v: &Value) -> Option<Value> {
    let src = match v {
        Value::Combo(_) => v.to_nlang(0),
        Value::Thunk { expr, closure, context: None, .. }
            if closure.iter().all(|f| crate::value::frame_path(f).is_some()) => expr.to_nlang(0),
        _ => return None,
    };
    let t = src.split_whitespace().collect::<Vec<_>>().join(" ");
    let name = t.trim().strip_prefix("{{ %kind: #type %name: \"")?.strip_suffix("\" }}")?;
    if name.is_empty() || !name.chars().all(|ch| ch.is_alphanumeric() || ch == '_') {
        return None;
    }
    let e = nlang_parser::parse_stored_expr(&format!("@{name}")).ok()?;
    Some(Value::Thunk { expr: std::sync::Arc::new(e), closure: Vec::new(), context: None, effect: EffectTag::Pure })
}

/// Q-190 R-6: a record with fields of other axes than data.
fn other_axes(c: &ComboVal) -> bool {
    !(c.types.is_empty() && c.rules.is_empty() && c.local.is_empty() && c.meta.keys().all(|k| k == "effect"))
}

/// Q-190 R-6: a record with a field of any axis, or a spread that waits.
fn holds_a_field(c: &ComboVal) -> bool {
    !c.data.is_empty() || !c.pending_spreads.is_empty() || other_axes(c)
}

/// D144: a field of the closed record `node` that a later write into the
/// record may still change: it does no effect and reads the record it is in.
fn waits_in_its_record(f: &Value, node: &ComboVal) -> bool {
    let Value::Thunk { expr, effect, .. } = f else { return false };
    effect.is_pure() && (reads_name_in(f, node) || reads_its_own(expr) || reads_from_above(expr))
}

/// D144: a record written in this code, at any depth, reads a field of its
/// own, or may read one a spread or a name met with it brings. Unlike
/// `reads_a_sibling`, a field written as a value counts, and what `&` and the
/// branches of `|` put together is one record. An open one may still be given
/// the name it reads: no field of that name need be there yet.
fn reads_its_own(e: &nlang_parser::ast::Expr) -> bool {
    use nlang_parser::ast::{ExprKind, Field, FieldKey};
    fn parts<'a>(e: &'a nlang_parser::ast::Expr, fields: &mut Vec<&'a Field>, rest: &mut Vec<&'a nlang_parser::ast::Expr>, open: &mut bool) {
        match &e.kind {
            ExprKind::Meet(a, b) | ExprKind::Join(a, b) => {
                parts(a, fields, rest, open);
                parts(b, fields, rest, open);
            }
            ExprKind::Combo { fields: f, closed, .. } => {
                *open |= !closed;
                fields.extend(f.iter());
            }
            ExprKind::Atom(_) => {}
            _ => rest.push(e),
        }
    }
    match &e.kind {
        ExprKind::Combo { .. } | ExprKind::Meet(..) | ExprKind::Join(..) => {
            let (mut fields, mut rest) = (Vec::new(), Vec::new());
            let mut brought = false;
            parts(e, &mut fields, &mut rest, &mut brought);
            let mut keys = std::collections::HashSet::new();
            brought |= !rest.is_empty();
            for f in &fields {
                match &f.key {
                    FieldKey::Quoted(k) if k == "..." => brought = true,
                    FieldKey::Named { prefix, name } => {
                        keys.insert(crate::value::in_its_axis(*prefix, name));
                    }
                    FieldKey::Quoted(n) => {
                        keys.insert(n.trim().to_string());
                    }
                    FieldKey::Path(p) => keys.extend(p.segments.first().map(|s| s.trim().to_string())),
                    FieldKey::Pattern(_) => {}
                }
            }
            rest.into_iter().any(reads_its_own)
                || fields.iter().any(|f| {
                    let names = crate::eval::names_read(&f.value, &std::collections::HashSet::new());
                    (brought && names.iter().any(|n| of_the_universe(n))) || names.iter().any(|n| keys.contains(n)) || reads_its_own(&f.value)
                })
        }
        ExprKind::List(items) | ExprKind::Tuple(items) => items.iter().any(reads_its_own),
        _ => false,
    }
}

/// D144: a closed record before the names it spreads land, and the fields of
/// the literals it spreads. `None`: it spreads no name.
pub(crate) fn before_a_name_lands(c: &ComboVal) -> Option<(ComboVal, Vec<String>)> {
    if c.pending_spreads.iter().all(spreads_a_literal_in_place) {
        return None;
    }
    let literal = c.pending_spreads.iter().filter(|v| spreads_a_literal_in_place(v)).flat_map(spread_fields).collect();
    Some((ComboVal { pending_spreads: Vec::new(), ..c.clone() }, literal))
}

/// What the record itself says of its field `k` on `axis`, `f` being all that
/// is said. `None`: a name it spreads brought the field.
fn as_its_own<'a>(own: Option<&'a (ComboVal, Vec<String>)>, axis: &str, k: &str, f: &'a Value) -> Option<&'a Value> {
    let Some((own, literal)) = own else { return Some(f) };
    let k = format!("{axis}{k}");
    if literal.contains(&k) { Some(f) } else { own.get_field(&k) }
}

/// D144: the fields a literal spread writes, each with its axis.
fn spread_fields(v: &Value) -> Vec<String> {
    use nlang_parser::ast::{ExprKind, FieldKey};
    let Value::Thunk { expr, .. } = v else { return Vec::new() };
    let core = if let ExprKind::Spread(inner) = &expr.kind { inner.as_ref() } else { expr.as_ref() };
    let ExprKind::Combo { fields, .. } = &core.kind else { return Vec::new() };
    fields
        .iter()
        .filter_map(|f| match &f.key {
            FieldKey::Quoted(k) if k == "..." => None,
            FieldKey::Named { prefix, name } => Some(crate::value::in_its_axis(*prefix, name)),
            FieldKey::Quoted(n) => Some(n.trim().to_string()),
            FieldKey::Path(p) => p.segments.first().map(|s| s.trim().to_string()),
            FieldKey::Pattern(_) => None,
        })
        .collect()
}

fn axis_names(c: &ComboVal) -> Vec<String> {
    let axis = |p: &'static str, m: &IndexMap<String, Value>| m.keys().map(|k| format!("{p}{k}")).collect::<Vec<_>>();
    [axis("", &c.data), axis("@", &c.types), axis("/", &c.rules), axis("%", &c.meta), axis("~", &c.local)].concat()
}

fn undeclare(c: &mut ComboVal, added: Vec<String>) {
    for name in added {
        if c.get_field(&name).is_some_and(|v| v.is_top()) {
            c.remove_field(&name);
        }
    }
}

/// D144: takes out of a closed record the fields that wait for its node;
/// gives the record as it was written, when there is one.
pub(crate) fn set_waiting_apart(c: &mut ComboVal, own: Option<&(ComboVal, Vec<String>)>) -> Option<ComboVal> {
    let w = c.clone();
    let mut any = false;
    for (axis, from, to) in [
        ("", &w.data, &mut c.data),
        ("@", &w.types, &mut c.types),
        ("/", &w.rules, &mut c.rules),
        ("%", &w.meta, &mut c.meta),
        ("~", &w.local, &mut c.local),
    ] {
        for (k, f) in from.iter() {
            if as_its_own(own, axis, k, f).is_some_and(|f| waits_in_its_record(f, &w)) {
                to.shift_remove(k);
                any = true;
            }
        }
    }
    if !any {
        return None;
    }
    *c.cache_id.write().unwrap() = None;
    Some(w)
}

/// D144: a field set apart that reads one worked out with an effect.
pub(crate) fn next_beside_an_effect(c: &ComboVal, w: &ComboVal) -> Option<(String, Value)> {
    let did: std::collections::HashSet<&String> = c.data.iter().filter(|(_, v)| !v.effect().is_pure()).map(|(k, _)| k).collect();
    if did.is_empty() {
        return None;
    }
    w.data.iter().filter(|(k, _)| !c.data.contains_key(*k)).find_map(|(k, f)| {
        let mut free = std::collections::HashSet::new();
        read_names(f, &mut free);
        free.iter().any(|n| did.contains(n)).then(|| (k.clone(), f.clone()))
    })
}

/// D144: puts them back where they were, in the node they were written in.
pub(crate) fn put_waiting_back(c: &mut ComboVal, w: ComboVal) {
    let node = w.node_id;
    for (from, to) in [
        (w.data, &mut c.data),
        (w.types, &mut c.types),
        (w.rules, &mut c.rules),
        (w.meta, &mut c.meta),
        (w.local, &mut c.local),
    ] {
        let mut worked = std::mem::take(to);
        for (k, f) in from {
            let v = worked.shift_remove(&k).unwrap_or(f);
            to.insert(k, v);
        }
        to.extend(worked);
    }
    c.node_id = node;
    *c.cache_id.write().unwrap() = None;
}

/// D144: a closed record kept as two says in each which fields there are:
/// one left out would be refused where the two meet.
fn both_declare(d: &mut ComboVal, r: &mut ComboVal) {
    if !d.closed {
        return;
    }
    for k in r.data.keys() {
        d.data.entry(k.clone()).or_insert(Value::Top);
    }
    for k in d.data.keys() {
        r.data.entry(k.clone()).or_insert(Value::Top);
    }
    *d.cache_id.write().unwrap() = None;
    *r.cache_id.write().unwrap() = None;
}

/// Q-187 R-1: a met record as two: the fields that read no name (data, at
/// any depth of records) and the fields that read one or are a key two
/// wrote differently (waiting for the node).
fn split_reading(c: &ComboVal) -> (ComboVal, ComboVal) {
    let mut d = c.clone();
    let mut r = c.clone();
    d.data.clear();
    r.data.clear();
    r.types.clear();
    r.rules.clear();
    r.local.clear();
    // Q-190 R-1: a record that spreads a name is read as a whole: a field of
    // its own may have the name it spreads (`{ ...b, b: 1 }`).
    if !c.pending_spreads.is_empty() {
        d.pending_spreads.clear();
        r = c.clone();
        return (d, r);
    }
    // Q-190 R-5: so is one with fields of other axes (`~a`, `@A`): its data
    // may read them, and they are written with it.
    if other_axes(c) {
        d.types.clear();
        d.rules.clear();
        d.local.clear();
        d.meta.retain(|k, _| k == "effect");
        r = c.clone();
        return (d, r);
    }
    for (k, fv) in c.data.iter() {
        match fv {
            Value::Combo(inner) if plain_record(inner) => {
                let (mut di, mut ri) = split_reading(inner);
                let reads = holds_a_field(&ri);
                if reads && !di.data.is_empty() {
                    both_declare(&mut di, &mut ri);
                }
                if !di.data.is_empty() || !reads {
                    d.data.insert(k.clone(), Value::Combo(di));
                }
                if reads {
                    r.data.insert(k.clone(), Value::Combo(ri));
                }
            }
            // Q-190: a list is read or data as a whole.
            Value::Combo(inner) if is_list(inner) && lists_a_reader(inner) => {
                r.data.insert(k.clone(), fv.clone());
            }
            x if reads_unbound(x) => {
                r.data.insert(k.clone(), x.clone());
            }
            x => {
                d.data.insert(k.clone(), x.clone());
            }
        }
    }
    *d.cache_id.write().unwrap() = None;
    *r.cache_id.write().unwrap() = None;
    (d, r)
}

/// Q-190: `frames_to_paths` for a record or a list written at `at`, and
/// for each one in it.
fn names_its_nodes(c: &mut ComboVal, at: &[String]) {
    let node = c.clone();
    for (k, v) in c.data.iter_mut() {
        if let Value::Combo(inner) = v {
            if plain_data(inner) {
                let mut here = at.to_vec();
                here.push(k.clone());
                names_its_nodes(inner, &here);
            }
        }
    }
    crate::value::frames_to_paths(c, &node, at);
    *c.cache_id.write().unwrap() = None;
}

/// Q-190: some element of this list, at any depth, reads a name no call
/// bound.
fn lists_a_reader(c: &ComboVal) -> bool {
    c.data.values().any(|x| match x {
        Value::Combo(inner) => lists_a_reader(inner),
        x => reads_unbound(x),
    })
}

/// Q-187 R-1: a recipe that reads a name no frame of its own binds (a
/// call's frame binds its arguments; a node's path frame and a meet frame
/// bind nothing here).
fn reads_unbound(v: &Value) -> bool {
    match v {
        // Q-192 R-2: a literal here may read its own fields.
        Value::Thunk { expr, .. } if literal_spreads(expr) || reads_a_sibling(expr) => true,
        Value::Combo(c) if !c.pending_spreads.is_empty() => true,
        Value::Thunk { expr, closure, .. } => crate::eval::names_read(expr, &std::collections::HashSet::new())
            .iter()
            .filter(|n| of_the_universe(n))
            .any(|n| {
                !closure.iter().any(|f| {
                    crate::value::frame_path(f).is_none()
                        && !crate::value::is_meet_frame(f)
                        && f.data.keys().chain(f.local.keys()).any(|k| k.trim_start_matches('~') == n.as_str())
                })
            }),
        _ => false,
    }
}

/// Q-192: `reads_unbound` of a field at any depth of records and lists, or of
/// a side of a meet that waits there.
fn holds_an_unbound_reader(v: &Value) -> bool {
    match v {
        Value::Combo(c) if plain_data(c) => c.data.values().any(holds_an_unbound_reader),
        Value::Thunk { closure, .. } if closure.first().is_some_and(|f| crate::value::is_meet_frame(f)) => {
            closure[0].local.values().any(holds_an_unbound_reader)
        }
        Value::Thunk { .. } => reads_unbound(v),
        _ => false,
    }
}

/// Q-187: a union whose branches are records that are data, or atoms.
fn union_of_data(v: &Value) -> bool {
    match v {
        Value::Union(bs) => bs.iter().all(|b| match b {
            Value::Combo(c) => plain_record(c),
            Value::Atom(k, _, _) => !matches!(k, AtomKind::Top | AtomKind::Bottom),
            _ => false,
        }),
        _ => false,
    }
}

/// Whether something in `v` holds more than it prints: `[…]` spells the
/// elements from 0 up to the first one missing, and no other field; a spread
/// still waiting for its name is not spelled at all (Q-190 R-1).
fn prints_in_part(v: &Value) -> bool {
    match v {
        Value::Combo(c) => {
            !c.pending_spreads.is_empty()
                || (is_list(c) && (0..c.data.len()).any(|i| !c.data.contains_key(&i.to_string()))) || c.data.values().any(prints_in_part)
        }
        Value::Union(vs) => vs.iter().any(prints_in_part),
        _ => false,
    }
}

/// Q-189: a list held element by element, and nothing else.
fn plain_list(c: &ComboVal) -> bool {
    is_list(c)
        && c.meta.get("morphism").is_none()
        && c.get_field("%closure").is_none()
        && c.get_field("%val").is_none()
}

/// Q-189 R-4: the code in a record or list written at `at`, whose frames are
/// all paths, takes the path of each node above it: one a meet kept as syntax
/// was written with none. Whether every frame was a path.
fn at_its_nodes(c: &mut ComboVal, at: &[String]) -> bool {
    let above: Vec<std::sync::Arc<ComboVal>> = (1..=at.len()).map(|i| crate::value::path_frame(&at[..i])).collect();
    let mut all = true;
    for (k, v) in c.data.iter_mut() {
        match v {
            Value::Thunk { closure, context: None, .. } => {
                if closure.iter().all(|f| crate::value::frame_path(f).is_some()) {
                    *closure = above.clone();
                } else {
                    all = false;
                }
            }
            Value::Combo(inner) if plain_data(inner) => {
                let mut here = at.to_vec();
                here.push(k.clone());
                all &= at_its_nodes(inner, &here);
            }
            _ => {}
        }
    }
    *c.cache_id.write().unwrap() = None;
    all
}

/// Q-189 R-4: a field somewhere in this record or list is code that reads a
/// name in a frame.
fn holds_a_framed_reader(v: &Value) -> bool {
    match v {
        Value::Combo(c) => c.data.values().any(|x| match x {
            Value::Thunk { closure, .. } => !closure.is_empty() && reads_a_name(x),
            _ => holds_a_framed_reader(x),
        }),
        _ => false,
    }
}

/// Q-190 R-1: the record `m` at `at`, as a commit stores it, as a literal.
fn literal_of_stored(mut m: ComboVal, at: &[String]) -> Option<nlang_parser::ast::Expr> {
    spell_the_spreads(&mut m, at).then_some(())?;
    let mut expr = nlang_parser::parse_stored_expr(&Value::Combo(m).to_nlang(0)).ok()?;
    spread_keys(&mut expr);
    Some(expr)
}

/// Q-190 R-1: a record or list literal with a spread in it, at any depth.
fn literal_spreads(e: &nlang_parser::ast::Expr) -> bool {
    use nlang_parser::ast::{ExprKind, FieldKey};
    match &e.kind {
        ExprKind::Combo { fields, .. } => fields.iter().any(|f| matches!(&f.key, FieldKey::Quoted(k) if k == "...") || literal_spreads(&f.value)),
        ExprKind::List(items) => items.iter().any(literal_spreads),
        _ => false,
    }
}

/// Q-190 R-1: two spreads waiting in one record that read alike: the same
/// source, in frames that are the nodes above it.
fn same_spread(a: &Value, b: &Value) -> bool {
    fn in_nodes(v: &Value) -> bool {
        matches!(v, Value::Thunk { closure, context: None, .. }
            if closure.iter().all(|f| crate::value::frame_path(f).is_some() || f.node_id != 0))
    }
    // Written alike: a label is what the source read, not what was written.
    let alike = matches!((a, b), (Value::Thunk { expr: x, .. }, Value::Thunk { expr: y, .. }) if x.to_nlang(0) == y.to_nlang(0));
    a.content_hash() == b.content_hash() || (alike && in_nodes(a) && in_nodes(b))
}

/// Q-190 R-1: every spread field of the literal `e` under the one key a
/// spread has.
fn spread_keys(e: &mut nlang_parser::ast::Expr) {
    use nlang_parser::ast::{ExprKind, FieldKey};
    match &mut e.kind {
        ExprKind::Combo { fields, .. } => {
            for f in fields.iter_mut() {
                match &mut f.key {
                    FieldKey::Quoted(k) if k.starts_with("...") && k[3..].trim().is_empty() => k.truncate(3),
                    _ => spread_keys(&mut f.value),
                }
            }
        }
        ExprKind::List(items) => items.iter_mut().for_each(spread_keys),
        _ => {}
    }
}

/// Q-190 R-1: the record at `at` with each waiting spread as the field its
/// literal spells it as. False when some code in it is not pure, or is read
/// in a frame that is not the node it is written in.
fn spell_the_spreads(c: &mut ComboVal, at: &[String]) -> bool {
    fn in_place(v: &Value, at: &[String]) -> bool {
        let Value::Thunk { closure, context: None, effect, .. } = v else { return false };
        let n = closure.len();
        effect.is_pure()
            && n <= at.len()
            && closure.iter().enumerate().all(|(i, f)| crate::value::frame_path(f).is_some_and(|p| p == at[..at.len() - (n - 1 - i)]))
    }
    let own = std::mem::take(&mut c.pending_spreads);
    // `[…]` spells its elements and nothing else.
    let whole_list = own.is_empty() && (0..c.data.len()).all(|i| c.data.contains_key(&i.to_string()));
    if !plain_data(c) || (is_list(c) && !whole_list) || !own.iter().all(|s| in_place(s, &at[..at.len() - 1])) {
        return false;
    }
    let mut data = IndexMap::new();
    for (i, s) in own.into_iter().enumerate() {
        // Told apart by blanks, which `spread_keys` takes off again.
        data.insert(format!("...{}", " ".repeat(i)), s);
    }
    for (k, mut v) in std::mem::take(&mut c.data) {
        if k.starts_with("...") {
            return false;
        }
        let mut here = at.to_vec();
        here.push(k.clone());
        let ok = match &mut v {
            Value::Combo(x) => spell_the_spreads(x, &here),
            Value::Thunk { .. } => in_place(&v, at),
            Value::Atom(..) => v.effect().is_pure(),
            _ => false,
        };
        if !ok {
            return false;
        }
        data.insert(k, v);
    }
    c.data = data.into();
    *c.cache_id.write().unwrap() = None;
    true
}

/// Q-190 R-1: a spread of a name waits in this record or list, at any depth.
fn holds_a_waiting_spread(c: &ComboVal) -> bool {
    !c.pending_spreads.is_empty() || c.data.values().any(|x| matches!(x, Value::Combo(i) if holds_a_waiting_spread(i)))
}

/// Q-190: some code in this record or list, `depth` nodes down from where it
/// is written, reads a name a node gives. A name a call's frame gives (no
/// literal: it has no `node_id`) is the same in every branch and does not
/// move.
fn reads_a_node(v: &Value, depth: usize) -> bool {
    match v {
        // R-1: a spread still waiting is a reading of the name it spreads.
        Value::Combo(c) => !c.pending_spreads.is_empty() || c.data.values().any(|x| match x {
            // R-1: or a field that is itself a meet waiting (`s & _`).
            Value::Thunk { .. } => names_a_node(x, depth) || waits_on_a_node(x),
            _ => reads_a_node(x, depth + 1),
        }),
        _ => false,
    }
}

/// Q-190 R-5: a record or list still as written: met with another before the
/// node is there, its names would be read in frames that miss some of them.
fn record_as_written(v: &Value) -> bool {
    matches!(v, Value::Thunk { expr, .. } if matches!(expr.kind, nlang_parser::ast::ExprKind::Combo { .. } | nlang_parser::ast::ExprKind::List(_)))
}

/// Q-190 R-5: a field that reads what is above its record: `^.s`, and with
/// `names` (in the universe) a name or a path too, of a record held field by
/// field. Met now it would be what they are at this moment. A record or list
/// written there is met field by field instead.
fn waits_above(v: &Value, names: bool) -> bool {
    matches!(v, Value::Thunk { expr, effect, .. }
        if !record_as_written(v) && (reads_from_above(expr) || (names && effect.is_pure() && reads_a_name(v))))
}

/// Q-190 R-4: a name read from a node above (`^.s`) is in this code.
fn reads_from_above(expr: &nlang_parser::ast::Expr) -> bool {
    crate::eval::paths_read(expr, &std::collections::HashSet::new()).iter().any(|e| {
        matches!(&e.kind, nlang_parser::ast::ExprKind::Path(p) if matches!(p.anchor, nlang_parser::ast::PathAnchor::Parent(_)))
    })
}

/// Q-192 R-2: a record literal, at any depth, one field of which reads another
/// that a later write may narrow (`{ q: e, e: @int }`). Its own names are names
/// of the node it is met into (D118). A field written as a value (`e: 1`), or
/// as the name of one, is not narrowed: what reads it is worked out as before.
fn reads_a_sibling(e: &nlang_parser::ast::Expr) -> bool {
    use nlang_parser::ast::{ExprKind, Field, FieldKey, PathAnchor};
    // The records of one `&` are one record.
    fn conjuncts<'a>(e: &'a nlang_parser::ast::Expr, fields: &mut Vec<&'a Field>, rest: &mut Vec<&'a nlang_parser::ast::Expr>) {
        match &e.kind {
            ExprKind::Meet(a, b) => {
                conjuncts(a, fields, rest);
                conjuncts(b, fields, rest);
            }
            ExprKind::Combo { fields: f, .. } => fields.extend(f.iter()),
            _ => rest.push(e),
        }
    }
    match &e.kind {
        ExprKind::Combo { .. } | ExprKind::Meet(..) => {
            let (mut fields, mut rest) = (Vec::new(), Vec::new());
            conjuncts(e, &mut fields, &mut rest);
            if rest.into_iter().any(reads_a_sibling) {
                return true;
            }
            let mut open: std::collections::HashMap<String, Option<&str>> = std::collections::HashMap::new();
            let mut fixed: std::collections::HashSet<String> = std::collections::HashSet::new();
            for f in &fields {
                let key = match &f.key {
                    FieldKey::Named { prefix, name } => crate::value::in_its_axis(*prefix, name),
                    FieldKey::Quoted(n) => n.trim().to_string(),
                    FieldKey::Path(p) => match p.segments.first() {
                        Some(s) => s.trim().to_string(),
                        None => continue,
                    },
                    FieldKey::Pattern(_) => continue,
                };
                let value = match &f.value.kind {
                    ExprKind::Atom(AtomKind::Int(_) | AtomKind::Float(_) | AtomKind::Str(_)) => true,
                    ExprKind::Atom(AtomKind::Tag(t)) => t.trim() != "_",
                    _ => false,
                };
                let of = match &f.value.kind {
                    // `e.f: 1` writes one field of the record `e`.
                    _ if matches!(&f.key, FieldKey::Path(p) if p.segments.len() > 1) => None,
                    _ if value => {
                        fixed.insert(key);
                        continue;
                    }
                    ExprKind::Path(p) if p.anchor == PathAnchor::Bare && p.segments.len() == 1 => Some(p.segments[0].trim()),
                    _ => None,
                };
                open.insert(key, of);
            }
            // A name of a field that is not open is as good as its value.
            let is_open = |n: &str| {
                let mut at = n;
                for _ in 0..64 {
                    match open.get(at) {
                        None => return false,
                        Some(None) => return true,
                        Some(Some(next)) if fixed.contains(*next) && !open.contains_key(*next) => return false,
                        Some(Some(next)) if open.contains_key(*next) => at = *next,
                        Some(Some(_)) => return true,
                    }
                }
                true
            };
            fields.iter().any(|f| {
                crate::eval::names_read(&f.value, &std::collections::HashSet::new()).iter().any(|n| is_open(n))
                    || reads_a_sibling(&f.value)
            })
        }
        // D144: a tuple is a closed record; one in it reads its own names too.
        ExprKind::List(items) | ExprKind::Tuple(items) => items.iter().any(reads_a_sibling),
        ExprKind::Join(a, b) => reads_a_sibling(a) || reads_a_sibling(b),
        _ => false,
    }
}

/// Q-190: `reads_a_node` for one piece of code.
fn names_a_node(x: &Value, depth: usize) -> bool {
    let Value::Thunk { expr, closure, .. } = x else { return false };
    if literal_spreads(expr) || reads_a_sibling(expr) {
        return true;
    }
    closure.len() > depth
        && crate::eval::names_read(expr, &std::collections::HashSet::new()).iter().filter(|n| of_the_universe(n)).any(|n| {
            let gives = |f: &std::sync::Arc<ComboVal>| f.data.keys().chain(f.local.keys()).any(|k| k.trim_start_matches('~') == n.as_str());
            match closure.iter().rposition(gives) {
                Some(i) => closure[i].node_id != 0,
                None => true,
            }
        })
}

/// Q-190 R-1: a record literal without its spreads, and they, each read where
/// the literal is. `None` when it spreads nothing.
fn without_its_spreads(v: &Value, taken: &dyn Fn(&nlang_parser::ast::Expr) -> bool) -> Option<(Value, Vec<Value>)> {
    use nlang_parser::ast::ExprKind;
    let Value::Thunk { expr, closure, context, effect } = v else { return None };
    let at = |e: &nlang_parser::ast::Expr| Value::Thunk {
        expr: std::sync::Arc::new(e.clone()),
        closure: closure.clone(),
        context: context.clone(),
        effect: *effect,
    };
    let mut bare = expr.as_ref().clone();
    let ExprKind::Combo { fields, .. } = &mut bare.kind else { return None };
    let (spread, kept): (Vec<_>, Vec<_>) =
        std::mem::take(fields).into_iter().partition(|f| matches!(f.value.kind, ExprKind::Spread(_)) && taken(&f.value));
    if spread.is_empty() {
        return None;
    }
    *fields = kept;
    Some((at(&bare), spread.iter().map(|f| at(&f.value)).collect()))
}

/// Q-190 R-1: a record or list as its literal.
fn a_literal(v: &Value) -> bool {
    use nlang_parser::ast::ExprKind;
    matches!(v, Value::Thunk { expr, context: None, .. } if matches!(expr.kind, ExprKind::Combo { .. } | ExprKind::List(_)))
}

/// Q-190 R-1: this side of a meet, built or as its literal, or a meet kept
/// as written, reads the names of nodes.
fn a_side_reads_a_node(v: &Value) -> bool {
    match v {
        Value::Thunk { .. } if a_literal(v) => names_a_node(v, 0),
        Value::Thunk { .. } => waits_on_a_node(v),
        _ => reads_a_node(v, 1),
    }
}

/// Q-190 R-1: a meet kept as written, one of whose sides reads the names of
/// nodes.
fn waits_on_a_node(v: &Value) -> bool {
    let Value::Thunk { expr, closure, context: None, .. } = v else { return false };
    if let Some(f) = closure.first().filter(|f| crate::value::is_meet_frame(f)) {
        return f.local.values().any(|side| match side {
            Value::Thunk { closure, .. } if !closure.first().is_some_and(|f| crate::value::is_meet_frame(f)) => names_a_node(side, 0),
            _ => a_side_reads_a_node(side),
        });
    }
    match &expr.kind {
        nlang_parser::ast::ExprKind::Meet(..) => names_a_node(v, 0),
        // Q-192 R-2: a union, a branch of which reads its own field.
        nlang_parser::ast::ExprKind::Join(..) => reads_a_sibling(expr),
        _ => false,
    }
}

/// Q-189: `%kind` says `#list`, worked out or still as written by hand.
fn is_list(c: &ComboVal) -> bool {
    c.meta.get("kind").is_some_and(|k| {
        matches!(crate::value::atom_as_written(k.clone()), Value::Atom(AtomKind::Tag(t), _, _) if t.trim_start_matches('#') == "list")
    })
}

/// Q-187: a conjunct kept as code, in the form a meet kept as syntax holds it:
/// with no frame, read in the node (D118). Only when no frame it carries binds
/// a name it reads, and each path marker it carries names a node above the
/// field: then the frames say only where it was written.
fn code_conjunct(p: Value, at: &[String]) -> Option<Value> {
    // Q-189: an element of a list that reads no name is held worked out; a
    // type or a closed function is its syntax again, as a record's field is.
    let p = match &p {
        Value::Combo(c) if closed_arrow(c) => arrow_as_written(&p)?,
        Value::Combo(_) => named_type_as_written(&p)?,
        _ => p,
    };
    let Value::Thunk { expr, closure, context: None, effect } = p else {
        return None;
    };
    let above: Vec<std::sync::Arc<ComboVal>> = (1..at.len()).map(|i| crate::value::path_frame(&at[..i])).collect();
    let names = crate::eval::names_read(&expr, &std::collections::HashSet::new());
    for f in &closure {
        if crate::value::is_meet_frame(f) {
            return None;
        }
        if let Some(path) = crate::value::frame_path(f) {
            if path.len() >= at.len() || at[..path.len()] != path[..] {
                return None;
            }
            continue;
        }
        if f.data.keys().chain(f.local.keys()).any(|k| names.contains(k.trim_start_matches('~'))) {
            // A frame that is a node above the field stands for it (D118).
            let home = (f.node_id != 0).then(|| crate::MET_HOMES.with(|h| h.borrow().get(&f.node_id).cloned())).flatten();
            match home {
                Some(path) if path.len() < at.len() && at[..path.len()] == path[..] => {
                    let own = at.last().is_some_and(|k| names.contains(k.as_str()) && f.data.contains_key(k));
                    if own && path.len() + 1 == at.len() {
                        return None;
                    }
                }
                _ => return None,
            }
        }
    }
    Some(Value::Thunk { expr, closure: above, context: None, effect })
}

/// Q-187 R-4: a name the universe answers: not a module (`~%Math`), not a
/// type name of the engine's; a user's `@T` is one, written or not yet.
fn of_the_universe(n: &str) -> bool {
    !n.starts_with("~%")
        && !n.strip_prefix('@').is_some_and(crate::type_constraint::TypeConstraint::is_builtin_type_name)
}

/// Q-187 R-4: a closed record somewhere in this conjunct reads a name (a
/// record literal spread in place waits instead: Q-190 R-2). It is built whole where it is met (its
/// fields do not wait for the node, or carry the frames of the literal they
/// came from), so a normal form cannot say what it reads: such a meet stays
/// as written.
fn closed_reader(v: &Value) -> bool {
    fn in_expr(e: &nlang_parser::ast::Expr) -> bool {
        use nlang_parser::ast::ExprKind as K;
        match &e.kind {
            K::Combo { closed, fields, .. } => {
                (*closed && crate::eval::names_read(e, &std::collections::HashSet::new()).iter().any(|n| of_the_universe(n)))
                    || fields.iter().any(|f| in_expr(&f.value))
            }
            K::List(xs) | K::Tuple(xs) => xs.iter().any(in_expr),
            K::Meet(a, b) | K::Join(a, b) => in_expr(a) || in_expr(b),
            K::Spread(a) => in_expr(a),
            _ => false,
        }
    }
    match v {
        Value::Thunk { expr, .. } => in_expr(expr),
        Value::Combo(c) if plain_record(c) => c.data.values().any(|x| (c.closed && reads_a_name(x)) || closed_reader(x)),
        _ => false,
    }
}

/// Q-192: some code in `v`, at any depth, reads a name of the universe.
pub(crate) fn reads_a_name_within(v: &Value) -> bool {
    match v {
        Value::Thunk { closure, .. } if closure.first().is_some_and(|f| crate::value::is_meet_frame(f)) => {
            closure[0].local.values().any(reads_a_name_within)
        }
        // Q-192 R-2: a literal binds the names of its own fields; the code in
        // it reads them in its node all the same.
        Value::Thunk { expr, .. } => reads_a_name(v) || reads_a_sibling(expr),
        Value::Combo(c) => {
            [&c.data, &c.types, &c.rules, &c.meta, &c.local].iter().any(|a| a.values().any(reads_a_name_within))
                || c.pending_spreads.iter().any(reads_a_name_within)
        }
        Value::Union(bs) => bs.iter().any(reads_a_name_within),
        _ => false,
    }
}

/// D144: building this code works out a closed record that reads a name of
/// the universe, or a tuple that does (a list is built with its elements).
fn builds_a_closed_reader(e: &nlang_parser::ast::Expr) -> bool {
    use nlang_parser::ast::ExprKind;
    match &e.kind {
        ExprKind::List(items) => items.iter().any(builds_a_closed_reader),
        ExprKind::Meet(a, b) | ExprKind::Join(a, b) => builds_a_closed_reader(a) || builds_a_closed_reader(b),
        ExprKind::Combo { closed: true, .. } | ExprKind::Tuple(_) => {
            crate::eval::names_read(e, &std::collections::HashSet::new()).iter().any(|n| of_the_universe(n))
        }
        _ => false,
    }
}

/// Q-187: a recipe whose expression reads some name it does not bind.
pub(crate) fn reads_a_name(v: &Value) -> bool {
    match v {
        Value::Thunk { expr, .. } => crate::eval::names_read(expr, &std::collections::HashSet::new())
            .iter()
            .any(|n| of_the_universe(n)),
        _ => false,
    }
}

/// Q-187: one value written alike in two records, up to the frames it was
/// written in: a lazy atom and the atom, or the same code read in the same
/// nodes (code_conjunct).
fn same_written(a: &Value, b: &Value, at: &[String]) -> bool {
    let norm = |v: &Value| -> Option<String> {
        match crate::value::atom_as_written(v.clone()) {
            x @ Value::Atom(..) => Some(x.content_hash().to_string()),
            t @ Value::Thunk { .. } => code_conjunct(t, at).map(|q| q.content_hash().to_string()),
            other => Some(other.content_hash().to_string()),
        }
    };
    if a.content_hash() == b.content_hash() || matches!((norm(a), norm(b)), (Some(x), Some(y)) if x == y) {
        return true;
    }
    // The same code with the same frames, but for the record holding the
    // field (the frame that binds the field's own key).
    let key = at.last().map(|k| k.as_str()).unwrap_or("");
    let shape = |v: &Value| -> Option<(String, Vec<String>, bool)> {
        let Value::Thunk { expr, closure, context, .. } = v else {
            return None;
        };
        let frames = closure
            .iter()
            .filter(|f| !f.data.contains_key(key))
            .map(|f| Value::Combo((**f).clone()).content_hash().to_string())
            .collect();
        Some((expr.to_nlang(0), frames, context.is_some()))
    };
    matches!((shape(a), shape(b)), (Some(x), Some(y)) if x == y)
}

/// The sides of a meet waiting for the node, at any depth, in order.
fn meet_sides(v: &Value, out: &mut Vec<Value>) {
    if let Value::Thunk { closure, .. } = v {
        if let Some(f) = closure.first().filter(|f| crate::value::is_meet_frame(f)) {
            for side in f.local.values() {
                meet_sides(side, out);
            }
            return;
        }
    }
    out.push(v.clone());
}

/// Whether `big`, a meet waiting for the node, has `small` as one of its
/// sides (at any depth): the same written field.
fn holds_field(big: &Value, small: &Value) -> bool {
    holds_field_(big, small, true)
}

/// Q-148: `later`: `big` was written over `small` (a member over an earlier one).
fn holds_field_(big: &Value, small: &Value, later: bool) -> bool {
    let Value::Thunk { closure, expr: big_expr, .. } = big else {
        return false;
    };
    // Q-148: two applications kept as `e1 & e2` (one written over the
    // other) hold each part, as a pending meet holds its sides.
    if let (true, nlang_parser::ast::ExprKind::Meet(..), Value::Thunk { expr: small_expr, effect, context: None, .. }) = (later, &big_expr.kind, small) {
        if !closure.first().is_some_and(|f| crate::value::is_meet_frame(f)) {
            let _ = effect;
            fn parts(e: &nlang_parser::ast::Expr, out: &mut Vec<String>) {
                out.push(e.without_spans().to_nlang(0));
                if let nlang_parser::ast::ExprKind::Meet(l, r) = &e.kind {
                    parts(l, out);
                    parts(r, out);
                }
            }
            let mut ps = vec![big_expr.without_spans().to_nlang(0)];
            if let nlang_parser::ast::ExprKind::Meet(l, r) = &big_expr.kind {
                parts(l, &mut ps);
                parts(r, &mut ps);
            }
            let want = small_expr.without_spans().to_nlang(0);
            if ps.iter().any(|p| *p == want) {
                return true;
            }
        }
    }
    let Some(f) = closure.first().filter(|f| crate::value::is_meet_frame(f)) else {
        return false;
    };
    f.local.values().any(|side| {
        same_field_of(side, small) || side.content_hash() == small.content_hash() || holds_field_(side, small, later)
    })
}

thread_local! {
    /// D118: fields a universe's meet left for the met node, per meet.
    static SETTLE: std::cell::RefCell<Vec<Vec<(String, String)>>> = const { std::cell::RefCell::new(Vec::new()) };
    /// D118: the universe's meet is deciding a coordinate (below the root).
    static IN_COORDINATE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Q-187 R-6: two records are meeting, one of which holds an effect recipe.
    static BESIDE_EFFECTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// D118: the nodes the meets under way are meeting, outermost first.
    static MEETING: std::cell::RefCell<Vec<u64>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// D120: whether an unforced field reads a name its own node defines.
pub(crate) fn reads_its_node(v: &Value, node: &ComboVal) -> bool {
    reads_names_of(v, node, node)
}

/// D118: whether an unforced value reads a name either side defines.
fn reads_names_of(v: &Value, a: &ComboVal, b: &ComboVal) -> bool {
    let mut free = std::collections::HashSet::new();
    read_names(v, &mut free);
    defines_one_of(a, &free) || defines_one_of(b, &free)
}

/// Q-126: a value that is no node and holds what is one, or what has yet to
/// be worked out — a list, a union: which nodes meet is not known from it.
/// A node itself is known by its own number.
fn holds_a_node(v: &Value, depth: u8) -> bool {
    let inside = |f: &Value| match f {
        Value::Thunk { .. } => true,
        Value::Combo(g) if g.node_id != 0 => true,
        // R-7: however deep (a list nested ten deep is still a list).
        _ => holds_a_node(f, depth.saturating_add(1)),
    };
    match v {
        Value::Combo(c) if c.node_id == 0 => {
            [&c.data, &c.local, &c.rules, &c.types].iter().any(|axis| axis.values().any(inside))
        }
        Value::Union(members) => members.iter().any(inside),
        _ => false,
    }
}

/// Q-149: `Some(a holds the field)` when `a` and `b` differ only in how their
/// effect is spelled: one carries O61's `%effect` field, the other the tag,
/// and their stored identities are the same.
fn one_stored_value(a: &Value, b: &Value) -> Option<bool> {
    let (Value::Combo(ca), Value::Combo(cb)) = (a, b) else { return None };
    let (fa, fb) = (ca.meta.contains_key("effect"), cb.meta.contains_key("effect"));
    if fa == fb || (ca.effect.is_pure() && cb.effect.is_pure()) {
        return None;
    }
    let da = crate::bn_serial::content_digest(&a.for_cas_storage());
    let db = crate::bn_serial::content_digest(&b.for_cas_storage());
    (da == db).then_some(fa)
}
