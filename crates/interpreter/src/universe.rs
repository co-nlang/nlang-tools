use crate::value::{
    default_cache_id, AuthorityInfo, BottomCause, ComboVal, Commit, CommitKind, ContentHash,
    EffectTag, RefineInfo, Value,
};
use crate::EvalContext;
use crate::Ouroboros;
use anyhow::Result;
use indexmap::IndexMap;
use nlang_parser::ast::{AtomKind, Expr, ExprKind, Field, FieldKey, Path, PathAnchor, Prefix};

/// Top-level `...X` is the same operator Combo construction already knows:
/// a quoted key `"..."` whose value is the source (usually `ExprKind::Spread`).
/// `Universe::evolve` must flatten it into staged rather than store a
/// coordinate literally named `"..."` (Q-036 / O72).
fn is_spread_field(field: &Field) -> bool {
    matches!(&field.key, FieldKey::Quoted(name) if name == "...")
}

/// A dotted definition is the nested combo it spells (`a.b.c: v` ≡
/// `a: { b: { c: v } }`). One expansion, used by `Universe::evolve` and by
/// combo-literal construction, so every entry that writes a field goes
/// through it. `~%…` stays a single key: root `~%Config.<knob>` is a
/// partial override, and any other `~%` axis is the ownership refusal.
/// Intermediate containers are open — `{| a.b: v |}` is `{| a: { b: v } |}`.
pub fn expand_dotted_field(field: &Field) -> Option<Field> {
    let FieldKey::Path(p) = &field.key else {
        return None;
    };
    if p.anchor != PathAnchor::Bare || p.segments.len() < 2 {
        return None;
    }
    if p.segments[0].trim().starts_with("~%") {
        return None;
    }
    let mut value = field.value.clone();
    for seg in p.segments.iter().skip(1).rev() {
        value = Expr::new(
            ExprKind::Combo {
                fields: vec![Field {
                    key: FieldKey::Path(Path {
                        anchor: PathAnchor::Bare,
                        segments: vec![seg.clone()],
                        span: p.span,
                    }),
                    value,
                    span: field.span,
                }],
                relations: vec![],
                closed: false,
            },
            field.span,
        );
    }
    Some(Field {
        key: FieldKey::Path(Path {
            anchor: PathAnchor::Bare,
            segments: vec![p.segments[0].clone()],
            span: p.span,
        }),
        value,
        span: field.span,
    })
}

/// Coordinate names a field key will occupy in staged (prefixed + bare).
fn field_coords(key: &FieldKey) -> Vec<String> {
    match key {
        FieldKey::Named { name, prefix } => {
            let is_p = matches!(prefix, Some(Prefix::Private) | Some(Prefix::Local));
            let trimmed = name.trim().to_string();
            if is_p {
                vec![trimmed]
            } else {
                let p = match prefix {
                    Some(Prefix::Logic) => "/",
                    Some(Prefix::Type) => "@",
                    Some(Prefix::Meta) => "%",
                    Some(Prefix::System) => "~%",
                    _ => "",
                };
                let stored = format!("{}{}", p, trimmed);
                if stored == trimmed {
                    vec![stored]
                } else {
                    vec![stored, trimmed]
                }
            }
        }
        FieldKey::Quoted(name) => vec![name.trim().to_string()],
        FieldKey::Path(p) if p.segments.len() == 1 && p.anchor == PathAnchor::Bare => {
            vec![p.segments[0].trim().to_string()]
        }
        FieldKey::Path(p) if p.anchor == PathAnchor::Bare && p.segments.len() == 2 => {
            // ~%Config.fuel form — root module + bare field.
            vec![
                p.segments[0].trim().to_string(),
                format!("{}.{}", p.segments[0].trim(), p.segments[1].trim()),
            ]
        }
        _ => vec![],
    }
}

/// Root `~%Config.<bare>` horizon-parameter family (SPEC_08 §3.1) — write exempt.
fn is_root_config_field_write(key: &FieldKey) -> bool {
    match key {
        FieldKey::Path(p)
            if p.anchor == PathAnchor::Bare
                && p.segments.len() == 2
                && p.segments[0].trim() == "~%Config" =>
        {
            let field = p.segments[1].trim();
            !field.is_empty() && !field.contains('%') && !field.starts_with('~')
        }
        _ => false,
    }
}

/// SPEC_09 §6 closed knob table — non-negative Int knobs.
const CONFIG_INT_KNOBS: &[&str] = &[
    "fuel",
    "timeout",
    "max_branches",
    "max_unification_depth",
    "max_lifting_depth",
    "max_pattern_nodes",
];

fn is_known_config_knob(name: &str) -> bool {
    CONFIG_INT_KNOBS.contains(&name) || name == "strategy"
}

/// Knobs that may take `#_` (order supremum / unbound). Criterion (O41):
/// lifting the bound must leave another bound on every path the knob governs.
const CONFIG_UNLIMITED_OK: &[&str] = &["timeout", "max_branches", "max_pattern_nodes"];

/// Validate a root `~%Config.<bare>` RHS after evaluation (SPEC_09 §6).
/// Unknown name / wrong type / ⊥ / Top → `InvalidConfig` (evolve-loud;
/// never stored as a node-level ⊥).
fn validate_config_knob_value(name: &str, val: &Value) -> Result<(), BottomCause> {
    if !is_known_config_knob(name) {
        return Err(BottomCause::InvalidConfig);
    }
    // Collapse pure-wrappers / force residues — validation is on the value.
    let v = val.collapse();
    if matches!(v, Value::Top | Value::TopCaused { .. } | Value::Bottom(_)) {
        return Err(BottomCause::InvalidConfig);
    }
    if name == "strategy" {
        return match v {
            Value::Atom(AtomKind::Tag(s), _, _) => match s.trim_start_matches('#') {
                "blur" | "strict" | "approximate" => Ok(()),
                _ => Err(BottomCause::InvalidConfig),
            },
            _ => Err(BottomCause::InvalidConfig),
        };
    }
    // O41: `#_` is AtomKind::TagEnd (order supremum, SPEC_01 §2.6), not
    // Tag("_") and not lattice Top `_` (AtomKind::Top) — the WARNING table
    // is exactly this distinction. Allowed only where lifting leaves another
    // bound on every path the knob governs.
    if matches!(v, Value::Atom(AtomKind::TagEnd, _, _)) {
        return if CONFIG_UNLIMITED_OK.contains(&name) {
            Ok(())
        } else {
            Err(BottomCause::InvalidConfig)
        };
    }
    // Non-negative integer knobs.
    match v {
        Value::Atom(AtomKind::Int(n), _, _) if *n >= 0i64.into() => Ok(()),
        _ => Err(BottomCause::InvalidConfig),
    }
}

/// True when staged holds anything other than horizon knobs (O37/W4‴).
/// A stage of only `~%Config` is session state, not a commit payload.
pub fn staged_has_committable_content(staged: &ComboVal) -> bool {
    let mut s = staged.clone();
    s.remove_field("~%Config");
    !s.data.is_empty()
        || !s.types.is_empty()
        || !s.rules.is_empty()
        || !s.meta.is_empty()
        || !s.system.is_empty()
        || !s.local.is_empty()
        || !s.spread_rows.is_empty()
}

/// Committable content this member would contribute on its own.
/// Unifying with an empty combo drops a literal `_`. `~%Config` is session
/// state. Either one alone is not committable.
pub fn injection_has_committable_content(engine: &Ouroboros, combo: &ComboVal) -> bool {
    match engine.unify(
        Value::Combo(combo.clone()),
        Value::Combo(ComboVal::default()),
    ) {
        Value::Combo(c) => staged_has_committable_content(&c),
        _ => false,
    }
}

/// Genesis ∧ staged overrides — effective closed config (display + resolve).
pub(crate) fn effective_config(
    root: &ComboVal,
    standard_root: &ComboVal,
    staged: Option<&ComboVal>,
) -> Option<ComboVal> {
    let mut base = match root
        .get_field("~%Config")
        .or_else(|| standard_root.get_field("~%Config"))
    {
        Some(Value::Combo(c)) => c.clone(),
        _ => return None,
    };
    if let Some(s) = staged {
        if let Some(Value::Combo(over)) = s.get_field("~%Config") {
            for (k, v) in over.fields() {
                base.insert_field(&k, v);
            }
        }
    }
    base.closed = true;
    Some(base)
}

fn standard_for_root(engine: &Ouroboros, root: &ContentHash) -> Result<ComboVal> {
    match engine.store.root_standard_digest(root)? {
        Some(digest) => engine
            .standard_roots
            .get(&digest)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("root names unavailable standard root {digest}")),
        // Formats 1/2 were self-contained; keeping the standard layer empty
        // preserves that shape rather than adding today's library to history.
        // Dispatch still has a credential: EvalContext::with_standard_root
        // treats a blank layer as "use the user root's ~% / rules axes".
        None => Ok(ComboVal::default()),
    }
}

/// User LHS write to engine-minted `~%` axis (ownership; not Config.bare).
fn is_system_axis_lhs_forbidden(key: &FieldKey) -> bool {
    if is_root_config_field_write(key) {
        return false;
    }
    match key {
        FieldKey::Named {
            prefix: Some(Prefix::System),
            ..
        } => true,
        FieldKey::Path(p)
            if p.anchor == PathAnchor::Bare
                && !p.segments.is_empty()
                && p.segments[0].trim().starts_with("~%") =>
        {
            true
        }
        _ => false,
    }
}

/// Q-143: a value that is, or holds at any depth, a lazy field that does an
/// effect when forced.
/// Q-185: a record literal (its fields are its own syntax) or a list literal
/// whose every element is a record literal. An element that is an application
/// is not its own syntax: the list stays its recipe and the commit forces it.
fn is_own_syntax_literal(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Combo { .. } => true,
        ExprKind::List(items) => items.iter().all(|i| matches!(i.kind, ExprKind::Combo { .. })),
        _ => false,
    }
}

pub(crate) fn holds_an_effect_recipe(v: &Value) -> bool {
    match v {
        Value::Thunk { effect, .. } => !effect.is_pure(),
        Value::Combo(c) => [&c.data, &c.rules, &c.types, &c.meta, &c.system, &c.local].iter().any(|a| a.values().any(holds_an_effect_recipe)),
        Value::Union(ms) => ms.iter().any(holds_an_effect_recipe),
        _ => false,
    }
}

/// P3: an expression with a free `$` outside the bodies that bind their own
/// (`->`, a nested `|>`, a table branch: D109, the matched input).
fn is_open_term(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Combo { fields, .. } => fields.iter().any(|f| match &f.key {
            FieldKey::Pattern(k) => nlang_parser::tier::has_free_dollar(k),
            _ => is_open_term(&f.value),
        }),
        ExprKind::List(items) | ExprKind::Tuple(items) => items.iter().any(is_open_term),
        _ => nlang_parser::tier::has_free_dollar(e),
    }
}

/// After evolve-time eval, a `#pure` derived answer is not what injection
/// stores (D46 (i) / S3). Eval still runs so evolve-boundary reports stay
/// loud (Config types, `#divergent`, resource horizons). The recipe is
/// what goes into staged; the answer is discarded.
/// Q-127: does this value hold a recipe that carries an effect label — an
/// effect not yet done?
fn holds_an_effect_to_do(v: &Value) -> bool {
    match v {
        Value::Thunk { effect, .. } => !effect.is_pure(),
        Value::Combo(c) => c
            .data
            .values()
            .chain(c.types.values())
            .chain(c.rules.values())
            .chain(c.meta.values())
            .chain(c.system.values())
            .chain(c.local.values())
            .chain(c.pending_spreads.iter())
            .any(holds_an_effect_to_do),
        Value::Union(bs) => bs.iter().any(holds_an_effect_to_do),
        _ => false,
    }
}

/// Q-127 step 17: does any piece of `v` carry a label (a cocoon shields its
/// fields' labels from its own, SPEC_08 §4.2.1)?
fn label_inside(v: &Value) -> bool {
    !v.effect().is_pure()
        || match v {
            Value::Combo(c) => c
                .data
                .values()
                .chain(c.types.values())
                .chain(c.rules.values())
                .chain(c.meta.values())
                .chain(c.system.values())
                .chain(c.local.values())
                .any(label_inside),
            Value::Union(bs) => bs.iter().any(label_inside),
            _ => false,
        }
}

fn recipe_instead_of_pure_answer(
    engine: &Ouroboros,
    expr: &Expr,
    val: Value,
    ctx: &crate::EvalContext,
    read_world: bool,
    ran: bool,
    applied: bool,
    seen: EffectTag,
) -> Value {
    // Q-126: a definition whose evaluation did an effect stores what it
    // observed (SPEC_10 §2.3.1), even when its answer's tag says pure — a
    // cocoon shields its fields' effects (SPEC_08 §4.2.1), and the commit
    // must not redo them.
    if ran {
        return val;
    }
    // Q-187 R-3: a ⊥ worked out from what a name reads is a reading too,
    // labelled or not: the recipe is what stays true when that name changes
    // (SPEC_10 §1.1, D110).
    if read_world && matches!(&val, Value::Bottom(d) if d.cause.may_heal()) {
        return Value::Thunk {
            expr: std::sync::Arc::new(expr.clone()),
            closure: ctx.scopes.clone(),
            context: ctx.context_value.clone(),
            effect: engine.predict_effect(expr, ctx),
        };
    }
    // S3 as measured: `top: 1 + 2` must not land as `3`. Arithmetic is the
    // evolve-time solidification. Other expr kinds keep their eval result
    // (live Refs, `%effect` reads, applications that already ran) -- unless
    // the answer read the universe (D110): then it is a reading of the
    // universe as it is now, and the recipe is what stays true. A literal
    // that reads nothing (a record's fields are lazy, an arrow's body is
    // code) never sets the flag; a table whose patterns read a name does.
    // Step 4b: this definition did no effect itself (`ran` returned above). An
    // answer carrying a label was handed that label by what it read: its
    // recipe is what stays true when that name changes (D110).
    // Step 19: "what it read carried no label" is recorded as it read, not
    // predicted from the text.
    let derived_read = read_world
        && (seen.is_pure()
            || (!val.effect().is_pure()
                && !(applied && holds_an_effect_to_do(&val))));
    // R-4: an answer that holds a function a call made, and does not print
    // back as what it reads (the function captured the call's names), keeps
    // its recipe, which does -- whatever brought it here: a call, a field
    // taken from one, a spread, a record literal holding one. A later write
    // meets that recipe as it would one `&`.
    let unprintable = !derived_read
        && matches!(val, Value::Combo(_) | Value::Thunk { .. })
        && val.effect().is_pure()
        && {
            let outer = crate::READ_WORLD.with(|c| c.get());
            let made = crate::bookkeeping(|| engine.made_in_a_call(&val));
            crate::READ_WORLD.with(|c| c.set(outer));
            made
        }
        && crate::bookkeeping(|| engine.answer_syntax(&val)).is_none();
    if !derived_read && !unprintable && !matches!(
        expr.kind,
        ExprKind::Add(_, _)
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
    ) {
        return val;
    }
    match &val {
        // R-2: a lazy piece of what a call built (`((x -> { z: x + n }) 1).z`
        // is `x + n` bound to `x: 1`) is not this definition's recipe.
        // A reference held in a field is its own form (Q-090), not a piece.
        Value::Thunk { expr: e, .. }
            if (derived_read || unprintable)
                && val.effect().is_pure()
                && !matches!(e.kind, ExprKind::Structural(_))
                && e.to_nlang(0) != expr.to_nlang(0) =>
        {
            Value::Thunk {
                expr: std::sync::Arc::new(expr.clone()),
                closure: ctx.scopes.clone(),
                context: ctx.context_value.clone(),
                effect: engine.predict_effect(expr, ctx),
            }
        }
        Value::Bottom(_) | Value::Blur(_) | Value::Thunk { .. } => val,
        Value::Top | Value::TopCaused { .. } | Value::Ref(_) => val,
        _ if val.effect().is_pure() || derived_read => Value::Thunk {
            expr: std::sync::Arc::new(expr.clone()),
            closure: ctx.scopes.clone(),
            context: ctx.context_value.clone(),
            effect: engine.predict_effect(expr, ctx),
        },
        _ => val,
    }
}

type HashSet<T> = std::collections::HashSet<T>;

/// Q-117: a value the meet with `_` leaves as it is, and whose own reading
/// does not change when a coordinate it does not read arrives: atoms,
/// thunks with no open term, horizons (Q-130), and records and unions of
/// them. Not `_` (a meet drops a field that is `_`), not ⊥ (a meet keeps a
/// bare `#conflict`, D117), not an anchor or a pending spread.
/// Q-191: which coordinates a side writes: the fields of `read`, which is it
/// worked out. A field stands for all below it; one that is written and reads
/// `_` is still written.
fn fields_written(read: &Value) -> Value {
    match read {
        Value::Combo(c) if !c.meta.contains_key("kind") => {
            let mut c = c.clone();
            for axis in [&mut c.data, &mut c.types, &mut c.rules, &mut c.meta, &mut c.local] {
                for v in axis.values_mut() {
                    *v = fields_written(v);
                }
            }
            Value::Combo(c)
        }
        Value::Union(bs) if bs.iter().all(|b| matches!(b, Value::Combo(_))) => {
            Value::Union(bs.iter().map(fields_written).collect())
        }
        _ => written(),
    }
}

/// A coordinate with something written in it, whatever it is.
fn written() -> Value {
    Value::Atom(AtomKind::Unit, EffectTag::Pure, None)
}

/// Q-191: what is held, worked out as `read`: a name that reads `_` is
/// written (`q: e` beside `e: _`), a bare `_` is not.
fn read_as_written(held: &Value, read: &Value) -> Value {
    match (held, read) {
        (Value::Combo(h), Value::Combo(r)) if !r.meta.contains_key("kind") => {
            let mut r = r.clone();
            for (h, r) in [(&h.data, &mut r.data), (&h.types, &mut r.types), (&h.rules, &mut r.rules), (&h.meta, &mut r.meta), (&h.local, &mut r.local)] {
                for (k, v) in r.iter_mut() {
                    if let Some(h) = h.get(k) {
                        *v = read_as_written(h, v);
                    }
                }
            }
            Value::Combo(r)
        }
        // A record as it was written, its fields not yet made.
        (Value::Thunk { expr, .. }, Value::Combo(r)) => {
            let ExprKind::Combo { fields, .. } = &expr.kind else { return read.clone() };
            let mut r = r.clone();
            for f in fields {
                let Some(k) = crate::unify::data_key(&f.key) else { continue };
                if let Some(v) = r.data.get_mut(&k) {
                    let field = Value::Thunk {
                        expr: std::sync::Arc::new(f.value.clone()),
                        closure: Vec::new(),
                        context: None,
                        effect: EffectTag::Pure,
                    };
                    *v = read_as_written(&field, v);
                }
            }
            Value::Combo(r)
        }
        (Value::Thunk { expr, .. }, r) if r.is_top() && expr.to_nlang(0).trim() != "_" => written(),
        _ => read.clone(),
    }
}

/// Q-191: where one side is closed and the other brings a field it does not
/// declare, by what that field reads in the met node (`_` brings nothing).
/// The meet itself cannot tell while a name in the field is not read yet.
fn undeclared(a: &Value, b: &Value, read: &Value) -> Option<Vec<String>> {
    if let Value::Union(branches) = read {
        let mut all = branches.iter().map(|r| undeclared(a, b, r));
        let first = all.next()??;
        return all.all(|x| x.is_some()).then_some(first);
    }
    let (Value::Combo(a), Value::Combo(b), Value::Combo(r)) = (a, b, read) else { return None };
    if [a, b, r].iter().any(|c| c.meta.contains_key("kind")) {
        return None;
    }
    fn axes(c: &ComboVal) -> [&IndexMap<String, Value>; 5] {
        [&c.data, &c.types, &c.rules, &c.meta, &c.local]
    }
    for ((x, y), r) in axes(a).into_iter().zip(axes(b)).zip(axes(r)) {
        let brings = |from: &IndexMap<String, Value>, to: &IndexMap<String, Value>| {
            from.keys().any(|k| k != "effect" && !to.contains_key(k) && r.get(k).is_some_and(|v| !v.is_top()))
        };
        if (a.closed && brings(y, x)) || (b.closed && brings(x, y)) {
            return Some(Vec::new());
        }
        for (k, v) in x {
            if let (Some(w), Some(r)) = (y.get(k), r.get(k)) {
                if let Some(mut p) = undeclared(v, w, r) {
                    p.insert(0, k.clone());
                    return Some(p);
                }
            }
        }
    }
    None
}

/// Q-191: a record literal not built yet, as the data fields it writes; none
/// if it writes anything else (a spread, another axis, a closed record).
fn literal_fields(v: &Value) -> Option<Value> {
    let Value::Thunk { expr, closure, context: None, .. } = v else { return None };
    let ExprKind::Combo { fields, relations, closed: false } = &expr.kind else { return None };
    if !relations.is_empty() {
        return None;
    }
    let mut c = ComboVal::default();
    for f in fields {
        if matches!(f.value.kind, ExprKind::Spread(_)) {
            return None;
        }
        let name = crate::unify::data_key(&f.key)?;
        let field = Value::Thunk {
            expr: std::sync::Arc::new(f.value.clone()),
            closure: closure.clone(),
            context: None,
            effect: EffectTag::Pure,
        };
        c.data.insert(name, field);
    }
    Some(Value::Combo(c))
}

/// Q-191: whether some coordinate is written by both, as far as they are
/// records written out, their fields made or not; anything else may write any.
fn both_write(a: &Value, b: &Value) -> bool {
    let (la, lb) = (literal_fields(a), literal_fields(b));
    let (Value::Combo(a), Value::Combo(b)) = (la.as_ref().unwrap_or(a), lb.as_ref().unwrap_or(b)) else { return true };
    let written_out = |c: &ComboVal| !c.closed && c.pending_spreads.is_empty() && !c.meta.contains_key("kind");
    if !written_out(a) || !written_out(b) {
        return true;
    }
    let (few, many) = if a.data.len() <= b.data.len() { (a, b) } else { (b, a) };
    let both = [(&few.data, &many.data), (&few.types, &many.types), (&few.rules, &many.rules), (&few.meta, &many.meta), (&few.local, &many.local)]
        .into_iter()
        .any(|(x, y)| x.iter().any(|(k, v)| y.get(k).is_some_and(|w| both_write(v, w))));
    both
}

/// Q-191: whether a value holds something not worked out, at any depth.
fn holds_a_recipe(v: &Value) -> bool {
    match v {
        Value::Thunk { .. } => true,
        Value::Combo(c) => {
            [&c.data, &c.types, &c.meta, &c.local].into_iter().any(|m| m.values().any(holds_a_recipe))
        }
        Value::Union(items) => items.iter().any(holds_a_recipe),
        _ => false,
    }
}

/// Q-169: a reference is stored as itself (SYNTAX_07 §2 #4) and read
/// through when it is read: a coordinate that arrives leaves it as it is,
/// and it carries no label to settle.
fn fast_value(v: &Value) -> bool {
    match v {
        Value::Ref(_) => true,
        Value::Atom(kind, ..) => matches!(
            kind,
            AtomKind::Int(_)
                | AtomKind::Float(_)
                | AtomKind::Complex(..)
                | AtomKind::Str(_)
                | AtomKind::MultilineStr(_)
                | AtomKind::Tag(_)
                | AtomKind::Unit
        ),
        Value::Thunk { expr, context, .. } => {
            context.is_none() && !nlang_parser::tier::has_free_dollar(expr)
        }
        Value::Union(items) => items.iter().all(fast_value),
        Value::Combo(c) => {
            fast_combo(c) && c.data.values().chain(c.local.values()).all(fast_value)
        }
        // Q-130: a horizon is a snapshot (D127): what it reads does not
        // change when a coordinate arrives.
        Value::Blur(_) => true,
        _ => false,
    }
}

/// Q-117: a record with only fields (a list's `%kind` is a field too): no
/// table, type, rule, other meta or system axis, no spread waiting or
/// landed, no relation.
fn fast_combo(c: &ComboVal) -> bool {
    !c.closed
        && matches!(c.masa_ref, crate::value::MasaRef::Top)
        && c.pending_spreads.is_empty()
        && c.spread_rows.is_empty()
        && c.relations.is_empty()
        && c.legacy_fields.is_empty()
        && c.legacy_local.is_empty()
        && c.types.is_empty()
        && c.rules.is_empty()
        && c.system.is_empty()
        && c.meta.iter().all(|(k, v)| k == "kind" && fast_value(v))
}

/// Q-117: the record shell of a working set or delta coordinates are
/// added to: open, no table, no spread.
fn fast_combo_shell(c: &ComboVal) -> bool {
    !c.closed
        && matches!(c.masa_ref, crate::value::MasaRef::Top)
        && c.pending_spreads.is_empty()
        && c.spread_rows.is_empty()
        && !c.meta.contains_key("rules")
}

/// Q-117: every bare name a value reads, anywhere inside it.
pub(crate) fn collect_reads(v: &Value, out: &mut HashSet<String>) {
    collect_bare_reads(v, out);
    root_reads(v, out);
}

/// Q-128 R-1: the root's names that `_.`-anchored paths read — a reader
/// through `_.` reads that name as a bare reader does, and nothing around
/// the path binds it.
fn root_reads(v: &Value, out: &mut HashSet<String>) {
    match v {
        Value::Thunk { expr, closure, .. } => {
            root_names(expr, out);
            for f in closure {
                if f.local.contains_key("__nlang_meet_l") {
                    for side in f.local.values() {
                        if matches!(side, Value::Thunk { .. }) {
                            root_reads(side, out);
                        }
                    }
                }
            }
        }
        // Q-132 R-1: a function value's code (see `collect_bare_reads`).
        Value::Code(expr) => root_names(expr, out),
        Value::Union(items) => items.iter().for_each(|x| root_reads(x, out)),
        Value::Combo(c) => {
            for x in c
                .data
                .values()
                .chain(c.types.values())
                .chain(c.rules.values())
                .chain(c.meta.values())
                .chain(c.system.values())
                .chain(c.local.values())
                .chain(c.pending_spreads.iter())
            {
                root_reads(x, out);
            }
        }
        _ => {}
    }
}

/// Q-128 R-1: the first segment of every `_.`-anchored path in `expr`.
pub(crate) fn root_names(expr: &Expr, out: &mut HashSet<String>) {
    match &expr.kind {
        ExprKind::Path(p) if p.anchor == PathAnchor::Root => {
            if let Some(name) = p.segments.first() {
                out.insert(name.trim().to_string());
            }
        }
        ExprKind::Morphism { param, body } => {
            root_names(param, out);
            root_names(body, out);
        }
        ExprKind::Combo { fields, .. } => {
            for field in fields {
                if let FieldKey::Pattern(pe) = &field.key {
                    root_names(pe, out);
                }
                root_names(&field.value, out);
            }
        }
        ExprKind::Apply(a, b) | ExprKind::Pipe(a, b) | ExprKind::Meet(a, b)
        | ExprKind::Join(a, b) | ExprKind::Diff(a, b) | ExprKind::Add(a, b)
        | ExprKind::Sub(a, b) | ExprKind::Mul(a, b) | ExprKind::Div(a, b)
        | ExprKind::Rem(a, b) | ExprKind::Eq(a, b) | ExprKind::Ne(a, b)
        | ExprKind::Lt(a, b) | ExprKind::Gt(a, b) | ExprKind::Lte(a, b)
        | ExprKind::Gte(a, b) | ExprKind::TypeAnnotation(a, b)
        | ExprKind::Lens(a, b) | ExprKind::LatticeEq(a, b) | ExprKind::Probe(a, b) => {
            root_names(a, out);
            root_names(b, out);
        }
        ExprKind::Ternary { cond, then_branch, else_branch } => {
            root_names(cond, out);
            root_names(then_branch, out);
            root_names(else_branch, out);
        }
        ExprKind::Unary { expr, .. } | ExprKind::AnonSet(expr) | ExprKind::Spread(expr)
        | ExprKind::Structural(expr) | ExprKind::Complement(expr) => root_names(expr, out),
        ExprKind::List(items) | ExprKind::Tuple(items) => items.iter().for_each(|x| root_names(x, out)),
        ExprKind::Interpolated(parts) => {
            for part in parts {
                if let nlang_parser::ast::StringPart::Interpolated(e) = part {
                    root_names(e, out);
                }
            }
        }
        ExprKind::Range { start, end, step } => {
            root_names(start, out);
            root_names(end, out);
            if let Some(step) = step {
                root_names(step, out);
            }
        }
        _ => {}
    }
}

/// Q-117: the bare names a value reads (a record's own fields bind theirs).
fn collect_bare_reads(v: &Value, out: &mut HashSet<String>) {
    match v {
        Value::Thunk { .. } => crate::unify::read_names(v, out),
        // Q-132 R-1: a function value's body is code, labelled from what it
        // reads (`relabel_function`), so the value reads it — the parameter
        // too, as the label's prediction resolves it.
        Value::Code(expr) => out.extend(crate::eval::free_bare_names(expr, &HashSet::new())),
        Value::Union(items) => items.iter().for_each(|x| collect_bare_reads(x, out)),
        Value::Combo(c) => {
            // A name a record's own field defines is read in that record.
            let mut inner = HashSet::new();
            for x in c
                .data
                .values()
                .chain(c.types.values())
                .chain(c.rules.values())
                .chain(c.meta.values())
                .chain(c.system.values())
                .chain(c.local.values())
                .chain(c.pending_spreads.iter())
            {
                collect_bare_reads(x, &mut inner);
            }
            out.extend(inner.into_iter().filter(|n| {
                let bare = n.trim_start_matches('~');
                !(c.data.contains_key(n.as_str())
                    || c.local.contains_key(bare)
                    || c.types.contains_key(n.trim_start_matches('@'))
                    || c.rules.contains_key(n.trim_start_matches('/')))
            }));
        }
        _ => {}
    }
}

/// Q-117: what a working set's values read. Q-128: by coordinate, so a
/// name that arrives later reaches the coordinates that read it and no other.
#[derive(Clone)]
struct FastIndex {
    /// Every name read anywhere in the working set (Q-117).
    names: HashSet<String>,
    /// A name read by a top-level coordinate: those coordinates
    /// (`""` data, `"~"` local) — the ones a new value of it is read by.
    readers: std::collections::HashMap<String, Vec<(&'static str, String)>>,
    /// Names read on an axis that is not a coordinate (types, rules, meta,
    /// system): a new value of one of these goes the meet's way.
    opaque: HashSet<String>,
    /// What this session wrote holds a `_` at a coordinate (an in-place
    /// landing only adds values that are not `_`, so this stays true until
    /// the index is made again).
    delta_top: bool,
}

impl FastIndex {
    fn add(&mut self, prefix: &'static str, key: &str, reads: &HashSet<String>) {
        for n in reads {
            self.names.insert(n.clone());
            self.readers.entry(n.clone()).or_default().push((prefix, key.to_string()));
        }
    }
    /// The coordinates that read `prefix``key`, or `None` when something
    /// that is not a coordinate reads it.
    fn readers_of(&self, prefix: &str, key: &str) -> Option<Vec<(&'static str, String)>> {
        let named = [key.to_string(), format!("{prefix}{key}")];
        if named.iter().any(|n| self.opaque.contains(n)) {
            return None;
        }
        let mut out: Vec<(&'static str, String)> = Vec::new();
        for n in &named {
            if let Some(rs) = self.readers.get(n) {
                for r in rs {
                    if !out.contains(r) {
                        out.push(r.clone());
                    }
                }
            }
        }
        Some(out)
    }
}

/// Q-117: the names a working set's values read, or `None` when the
/// working set is not one coordinates can be added to in place (a closed
/// or table working set, spreads waiting or landed).
fn fast_index(staged: &ComboVal) -> Option<FastIndex> {
    let fits = !staged.closed
        && matches!(staged.masa_ref, crate::value::MasaRef::Top)
        && staged.pending_spreads.is_empty()
        && staged.spread_rows.is_empty()
        && !staged.meta.contains_key("rules");
    if !fits {
        return None;
    }
    let mut index = FastIndex {
        names: HashSet::new(),
        readers: Default::default(),
        opaque: HashSet::new(),
        delta_top: false,
    };
    for (k, x) in &staged.data {
        let mut reads = HashSet::new();
        collect_reads(x, &mut reads);
        index.add("", k, &reads);
    }
    for (k, x) in &staged.local {
        let mut reads = HashSet::new();
        collect_reads(x, &mut reads);
        index.add("~", k, &reads);
    }
    for x in staged
        .types
        .values()
        .chain(staged.rules.values())
        .chain(staged.meta.values())
        .chain(staged.system.values())
    {
        collect_reads(x, &mut index.opaque);
    }
    index.names.extend(index.opaque.iter().cloned());
    Some(index)
}

/// Thunk effects read the working set: refresh them after a meet, and keep
/// what this session wrote reading the same values (Q-098).
fn restamp(
    engine: &Ouroboros,
    root: &std::sync::Arc<ComboVal>,
    standard_root: &ComboVal,
    staged: &mut std::sync::Arc<ComboVal>,
    delta: Option<&mut ComboVal>,
    pin: Option<&std::collections::BTreeSet<String>>,
) {
    let _paused = crate::ReadsPaused::new();
    // Q-129: what each value's labels were before this round, to see which changed.
    let before: Vec<(u8, String, Vec<EffectTag>)> = (0u8..6)
        .flat_map(|a| axis_map(staged, a).iter().map(move |(k, v)| (a, k.clone(), sig_of(v))))
        .collect();
    {
        let mut ctx = crate::EvalContext::new_shared(root.clone()).with_standard_root(standard_root.clone());
        ctx.staged = Some(staged.clone());
        let mut next = (**staged).clone();
        refresh_combo_thunks(engine, &ctx, &mut next);
        drop(ctx);
        *staged = std::sync::Arc::new(next);
    }
    let changed: Vec<(u8, String)> = before
        .into_iter()
        .filter(|(a, k, sig)| axis_map(staged, *a).get(k).map(sig_of).as_ref() != Some(sig))
        .map(|(a, k, _)| (a, k))
        .collect();
    if !changed.is_empty() {
        let map = all_readers(staged);
        let readers = |n: &str| Some(map.get(n).cloned().unwrap_or_default());
        let _ = settle_labels(engine, root, standard_root, staged, &changed, &readers);
    }
    let mut ctx = crate::EvalContext::new_shared(root.clone()).with_standard_root(standard_root.clone());
    ctx.staged = Some(staged.clone());
    if let Some(session_delta) = delta {
        // D128: a pin member holds the leaves it wrote, as the working set
        // now reads them — not the working set's coordinate around them
        // (that would pin what other members wrote there).
        if pin.is_some_and(|c| !c.is_empty()) {
            // The pin wrote its own values into the working set at its leaves
            // (`pin_write`): its thunks read the same working set there.
            refresh_combo_thunks(engine, &ctx, session_delta);
            return;
        }
        let mut next = ComboVal::default();
        next.effect = session_delta.effect;
        // Q-098: a working set that is a table keeps a data key as a
        // branch (D100), not under the key. What this session wrote is
        // still the member's; it is never dropped for not being found.
        // P2d (store form): the member is what this evolve wrote; its
        // labels are read in the working set it is part of.
        let _ = &mut next;
        refresh_combo_thunks(engine, &ctx, session_delta);
    }
}

/// Q-129: the names a reader may spell a key with (`k`, `~k`, `@k`, `/k`,
/// `%k`, and the key without its prefix).
fn names_of_key(k: &str) -> Vec<String> {
    let bare = k.trim_start_matches(['@', '~', '/', '%']).to_string();
    let mut out = vec![k.to_string(), bare.clone()];
    for p in ["~", "@", "/", "%"] {
        out.push(format!("{p}{bare}"));
    }
    out.sort();
    out.dedup();
    out
}

/// Q-129: the effect labels a value's thunks carry, in walk order (what
/// `refresh_thunk_effects` writes).
fn effect_sig(v: &Value, out: &mut Vec<EffectTag>) {
    match v {
        // A frame is a view of its node's fields (`capture_free_fields`): a
        // label that moves in it moves in the node's field too, which the
        // signature sees.
        Value::Thunk { effect, .. } => out.push(*effect),
        Value::Combo(c) => combo_sig(c, out),
        _ => effect_sig_rest(v, out),
    }
}

fn combo_sig(c: &ComboVal, out: &mut Vec<EffectTag>) {
    out.push(c.effect);
    for x in c
        .data
        .values()
        .chain(c.types.values())
        .chain(c.rules.values())
        .chain(c.meta.values())
        .chain(c.system.values())
        .chain(c.local.values())
        .chain(c.pending_spreads.iter())
    {
        effect_sig(x, out);
    }
}

fn effect_sig_rest(v: &Value, out: &mut Vec<EffectTag>) {
    match v {
        Value::Union(bs) => {
            for b in bs {
                effect_sig(b, out);
            }
        }
        Value::Range { start, end, step } => {
            effect_sig(start, out);
            effect_sig(end, out);
            if let Some(s) = step {
                effect_sig(s, out);
            }
        }
        Value::Complement { within, without } => {
            effect_sig(within, out);
            effect_sig(without, out);
        }
        _ => {}
    }
}

fn sig_of(v: &Value) -> Vec<EffectTag> {
    let mut out = Vec::new();
    effect_sig(v, &mut out);
    out
}

/// Q-129: set every thunk label in a value to pure (the start of a settle).
/// Q-129 R-1: what a record's fields carry, as its literal folds them
/// (`eval.rs`). Q-132: data, types, rules, meta and local (a record literal
/// with an IO type field is `#io`), not only data and local.
/// Q-179: the `%effect` written on a record (the store writes a propagated
/// effect as that field too, O61).
fn written_effect(c: &ComboVal) -> EffectTag {
    c.meta.get("effect").map(crate::store_codec::value_as_effect).unwrap_or(EffectTag::Pure)
}

/// Q-179: a record's own effect: its slot and the `%effect` written on it.
fn own_effect(c: &ComboVal) -> EffectTag {
    c.effect.union(written_effect(c))
}

fn fields_effect(c: &ComboVal) -> EffectTag {
    let mut e = EffectTag::Pure;
    for v in c
        .data
        .values()
        .chain(c.types.values())
        .chain(c.rules.values())
        .chain(c.meta.values())
        .chain(c.local.values())
    {
        e = e.union(v.effect());
    }
    e
}

/// Q-132: run a label pass over each frame a thunk carries; a frame is
/// replaced only when a label in it moved (the frame is shared otherwise).
///
/// The fields of a record share one frame (`seal_defining_scope`): within one
/// pass (one call from outside the passes, so one working set) each frame is
/// passed once and its result shared, or a record of N fields costs N².
fn in_frames(kind: u8, closure: &mut [std::sync::Arc<ComboVal>], mut pass: impl FnMut(&mut Value)) {
    for f in closure.iter_mut() {
        let key = (kind, std::sync::Arc::as_ptr(f) as usize);
        let done = FRAMES_PASSED.with(|m| m.borrow().as_ref().and_then(|m| m.get(&key).map(|(_, out)| out.clone())));
        if let Some(out) = done {
            *f = out;
            continue;
        }
        let mut v = Value::Combo((**f).clone());
        pass(&mut v);
        let out = match v {
            Value::Combo(c) => {
                let mut was = Vec::new();
                combo_sig(f, &mut was);
                let mut now = Vec::new();
                combo_sig(&c, &mut now);
                if was != now { std::sync::Arc::new(c) } else { f.clone() }
            }
            _ => f.clone(),
        };
        // The frame passed is kept with its result, so its address is not reused.
        FRAMES_PASSED.with(|m| {
            if let Some(m) = m.borrow_mut().as_mut() {
                m.insert(key, (f.clone(), out.clone()));
            }
        });
        *f = out;
    }
}

type FramesPassed = std::collections::HashMap<(u8, usize), (std::sync::Arc<ComboVal>, std::sync::Arc<ComboVal>)>;

thread_local! {
    /// Q-132: the frames one label pass has passed (see `in_frames`).
    static FRAMES_PASSED: std::cell::RefCell<Option<FramesPassed>> = const { std::cell::RefCell::new(None) };
}

/// Q-132: opens the memo of one label pass on the outermost call and closes
/// it when that call returns; inner calls share it.
struct PassScope(bool);

impl PassScope {
    fn enter() -> Self {
        FRAMES_PASSED.with(|m| {
            let mut m = m.borrow_mut();
            if m.is_none() {
                *m = Some(std::collections::HashMap::new());
                PassScope(true)
            } else {
                PassScope(false)
            }
        })
    }
}

impl Drop for PassScope {
    fn drop(&mut self) {
        if self.0 {
            FRAMES_PASSED.with(|m| *m.borrow_mut() = None);
        }
    }
}

/// Q-129 R-1: a record's own label after its fields were stamped again: what
/// it had that its fields did not carry stays; what they carried and no
/// longer carry goes; what they carry now is on it.
fn relabel_record(own: EffectTag, before: EffectTag, after: EffectTag) -> EffectTag {
    let mut e = after;
    for t in [EffectTag::IO, EffectTag::NonDet, EffectTag::State, EffectTag::Cached] {
        if own.contains(t) && !before.contains(t) {
            e = e.union(t);
        }
    }
    e
}

/// Q-132 R-1: a function value (`eval.rs`, the `Morphism` arm and
/// `eval_pattern_morphism`) keeps its body as code (`%code`); when it is
/// built, each rule, `%rules` and the value itself are labelled with what
/// predicting the body gives. A pass labels it again the same way: `rule`
/// gives a rule's new label from its old one and its body; `%rules` and the
/// value take what their rules carry (with `gain`, they only gain it). A
/// value whose rules are not all code (a builtin, a table) is left as it is.
fn relabel_function(c: &mut ComboVal, rule: &dyn Fn(EffectTag, &Expr) -> EffectTag, gain: bool) {
    if !c.closed || !c.meta.contains_key("morphism") {
        return;
    }
    let Some(Value::Combo(rules)) = c.meta.get_mut("rules") else {
        return;
    };
    let is_code = |r: &Value| matches!(r, Value::Combo(rc) if matches!(rc.meta.get("code"), Some(Value::Code(_))));
    if rules.data.is_empty() || !rules.data.values().all(is_code) {
        return;
    }
    let mut e = EffectTag::Pure;
    for r in rules.data.values_mut() {
        if let Value::Combo(rc) = r {
            let now = match rc.meta.get("code") {
                Some(Value::Code(body)) => rule(rc.effect, body),
                _ => rc.effect,
            };
            rc.effect = now;
            e = e.union(now);
        }
    }
    rules.effect = if gain { rules.effect.union(e) } else { e };
    c.effect = if gain { c.effect.union(e) } else { e };
}

fn clear_thunk_effects(v: &mut Value) {
    let _scope = PassScope::enter();
    match v {
        Value::Thunk { effect, closure, .. } => {
            // Q-132: the frame it carries holds labels too, whatever its own was.
            in_frames(0, closure, clear_thunk_effects);
            *effect = EffectTag::Pure;
        }
        Value::Combo(c) => {
            let before = fields_effect(c);
            for x in c
                .data
                .values_mut()
                .chain(c.types.values_mut())
                .chain(c.rules.values_mut())
                .chain(c.meta.values_mut())
                .chain(c.system.values_mut())
                .chain(c.local.values_mut())
            {
                clear_thunk_effects(x);
            }
            for x in &mut c.pending_spreads {
                clear_thunk_effects(x);
            }
            if !c.closed {
                c.effect = relabel_record(c.effect, before, fields_effect(c));
            }
            // Q-132 R-1: a function value is labelled from its code.
            relabel_function(c, &|_, _| EffectTag::Pure, false);
        }
        Value::Union(bs) => {
            for b in bs {
                clear_thunk_effects(b);
            }
        }
        Value::Range { start, end, step } => {
            clear_thunk_effects(start);
            clear_thunk_effects(end);
            if let Some(s) = step {
                clear_thunk_effects(s);
            }
        }
        Value::Complement { within, without } => {
            clear_thunk_effects(within);
            clear_thunk_effects(without);
        }
        _ => {}
    }
}

/// Q-129: who reads each name, on every axis of a working set.
fn all_readers(staged: &ComboVal) -> std::collections::HashMap<String, Vec<(u8, String)>> {
    let mut readers: std::collections::HashMap<String, Vec<(u8, String)>> = Default::default();
    for a in 0u8..6 {
        for (k, v) in axis_map(staged, a) {
            let mut reads = HashSet::new();
            collect_reads(v, &mut reads);
            for n in reads {
                readers.entry(n).or_default().push((a, k.clone()));
            }
        }
    }
    readers
}

/// Q-129: a label goes on to the readers of a value whose label changed,
/// and to theirs, however many hops: what each reads is the working set as
/// it is after the last round, not before it. The values that read a
/// changed one (transitively) start again from pure and only gain labels,
/// round by round, until none changes: the least labels the reads give,
/// whatever order the values were written in. `readers` answers who reads a
/// name; `None` when it cannot (then the caller settles the whole set).
/// Returns the values it touched, or `None` when `readers` could not answer.
fn settle_labels(
    engine: &Ouroboros,
    root: &std::sync::Arc<ComboVal>,
    standard_root: &ComboVal,
    staged: &mut std::sync::Arc<ComboVal>,
    changed: &[(u8, String)],
    readers: &dyn Fn(&str) -> Option<Vec<(u8, String)>>,
) -> Option<Vec<(u8, String)>> {
    let _paused = crate::ReadsPaused::new();
    // The values that read a changed one, however far.
    let mut closure: Vec<(u8, String)> = Vec::new();
    let mut seen: HashSet<(u8, String)> = HashSet::new();
    let mut queue: std::collections::VecDeque<(u8, String)> = changed.iter().cloned().collect();
    while let Some((a, k)) = queue.pop_front() {
        for n in names_of_key(&k) {
            for r in readers(&n)? {
                if seen.insert(r.clone()) {
                    closure.push(r.clone());
                    queue.push_back(r);
                }
            }
        }
        let _ = a;
    }
    if closure.is_empty() {
        return Some(closure);
    }
    {
        let s = std::sync::Arc::make_mut(staged);
        for (a, k) in &closure {
            if let Some(v) = axis_map_mut(s, *a).get_mut(k) {
                clear_thunk_effects(v);
            }
        }
    }
    let mut wave: Vec<(u8, String)> = closure.clone();
    while !wave.is_empty() {
        let mut fresh: Vec<(u8, String, Value)> = Vec::new();
        {
            let mut ctx = crate::EvalContext::new_shared(root.clone()).with_standard_root(standard_root.clone());
            ctx.staged = Some(staged.clone());
            for (a, k) in &wave {
                if let Some(v0) = axis_map(staged, *a).get(k) {
                    let mut v = v0.clone();
                    raise_thunk_effects(engine, &ctx, &mut v);
                    if sig_of(&v) != sig_of(v0) {
                        fresh.push((*a, k.clone(), v));
                    }
                }
            }
        }
        if fresh.is_empty() {
            break;
        }
        // The context is gone: the working set is not copied to be written.
        let s = std::sync::Arc::make_mut(staged);
        let mut next: Vec<(u8, String)> = Vec::new();
        let mut in_next: HashSet<(u8, String)> = HashSet::new();
        for (a, k, v) in fresh {
            axis_map_mut(s, a).insert(k.clone(), v);
            for n in names_of_key(&k) {
                for r in readers(&n).unwrap_or_default() {
                    if seen.contains(&r) && in_next.insert(r.clone()) {
                        next.push(r);
                    }
                }
            }
        }
        *s.cache_id.write().unwrap() = None;
        *s.cycle_frame_id.write().unwrap() = None;
        wave = next;
    }
    Some(closure)
}

/// Q-129: `refresh_thunk_effects`, but a label only gains what the reads
/// give (a settle starts from pure, so it climbs to the least labels).
fn raise_thunk_effects(engine: &Ouroboros, ctx: &crate::EvalContext, val: &mut Value) {
    let _scope = PassScope::enter();
    match val {
        Value::Thunk { expr, effect, closure, .. } => {
            let now = effect.union(engine.predict_effect(expr, ctx));
            // Q-132: the frame it carries, whether or not its own label moved.
            in_frames(1, closure, |v| raise_thunk_effects(engine, ctx, v));
            *effect = now;
        }
        Value::Combo(c) => {
            for v in c
                .data
                .values_mut()
                .chain(c.types.values_mut())
                .chain(c.rules.values_mut())
                .chain(c.meta.values_mut())
                .chain(c.system.values_mut())
                .chain(c.local.values_mut())
            {
                raise_thunk_effects(engine, ctx, v);
            }
            for v in &mut c.pending_spreads {
                raise_thunk_effects(engine, ctx, v);
            }
            // Q-129: a record's own label is its fields' (as when it is built,
            // `eval.rs` record literal): it gains what they now carry. A
            // cocoon keeps its own (GUIDE_03 §4.2.1 Shield: the wall stops it).
            if !c.closed {
                c.effect = c.effect.union(fields_effect(c));
            }
            // Q-132 R-1: a function value is labelled from its code.
            relabel_function(c, &|own, body| own.union(engine.predict_effect(body, ctx)), true);
        }
        Value::Union(branches) => {
            for b in branches {
                raise_thunk_effects(engine, ctx, b);
            }
        }
        Value::Range { start, end, step } => {
            raise_thunk_effects(engine, ctx, start);
            raise_thunk_effects(engine, ctx, end);
            if let Some(s) = step {
                raise_thunk_effects(engine, ctx, s);
            }
        }
        Value::Complement { within, without } => {
            raise_thunk_effects(engine, ctx, within);
            raise_thunk_effects(engine, ctx, without);
        }
        _ => {}
    }
}

/// Q-185: the committed values' labels in the root a commit writes: each
/// coordinate gains what predicting it there gives, round by round until
/// none changes (a value written before a name it reads keeps no stale
/// prediction). Only gains; nothing is forced.
fn gain_committed_labels(engine: &Ouroboros, root: &mut ComboVal, standard_root: &ComboVal) {
    let _paused = crate::ReadsPaused::new();
    for _ in 0..64 {
        let mut fresh: Vec<(u8, String, Value)> = Vec::new();
        {
            let ctx = crate::EvalContext::new_shared(std::sync::Arc::new(root.clone()))
                .with_standard_root(standard_root.clone());
            for a in [0u8, 5u8] {
                for (k, v0) in axis_map(root, a).iter() {
                    let mut v = v0.clone();
                    raise_thunk_effects(engine, &ctx, &mut v);
                    if sig_of(&v) != sig_of(v0) {
                        fresh.push((a, k.clone(), v));
                    }
                }
            }
        }
        if fresh.is_empty() {
            return;
        }
        for (a, k, v) in fresh {
            axis_map_mut(root, a).insert(k, v);
        }
        *root.cache_id.write().unwrap() = None;
        *root.cycle_frame_id.write().unwrap() = None;
    }
}

/// Q-185 (Q-179's rule below the root): for each open record on the data axis,
/// a tag the record HEAD holds at that path carried because its fields did,
/// and that the fields here no longer carry, is dropped. Only drops.
fn drop_stale_labels(c: &mut ComboVal, head: Option<&ComboVal>) {
    let is_record = |x: &ComboVal| !x.closed && !x.meta.contains_key("morphism") && x.get_field("%closure").is_none();
    for (k, v) in c.data.iter_mut() {
        let Value::Combo(child) = v else { continue };
        if !is_record(child) {
            continue;
        }
        let h = head.and_then(|h| match h.data.get(k) {
            Some(Value::Combo(x)) if is_record(x) => Some(x),
            _ => None,
        });
        drop_stale_labels(child, h);
        let Some(h) = h else { continue };
        let (parent, before) = (own_effect(h), fields_effect(h));
        let after = fields_effect(child);
        let own = own_effect(child);
        let mut e = EffectTag::Pure;
        for t in [EffectTag::IO, EffectTag::NonDet, EffectTag::State, EffectTag::Cached] {
            let stale = parent.contains(t) && before.contains(t) && !after.contains(t);
            if own.contains(t) && !stale {
                e = e.union(t);
            }
        }
        if e != own {
            child.effect = e;
            if e.is_pure() {
                child.meta.shift_remove("effect");
            } else {
                child.meta.insert("effect".to_string(), crate::value::effect_tag_value(e));
            }
            *child.cache_id.write().unwrap() = None;
        }
    }
}

fn refresh_combo_thunks(engine: &Ouroboros, ctx: &crate::EvalContext, c: &mut ComboVal) {
    let _scope = PassScope::enter();
    for v in c
        .data
        .values_mut()
        .chain(c.types.values_mut())
        .chain(c.rules.values_mut())
        .chain(c.meta.values_mut())
        .chain(c.system.values_mut())
        .chain(c.local.values_mut())
    {
        refresh_thunk_effects(engine, ctx, v);
    }
    for v in &mut c.pending_spreads {
        refresh_thunk_effects(engine, ctx, v);
    }
}

fn refresh_thunk_effects(engine: &Ouroboros, ctx: &crate::EvalContext, val: &mut Value) {
    let _scope = PassScope::enter();
    match val {
        Value::Thunk { expr, effect, closure, .. } => {
            let now = engine.predict_effect(expr, ctx);
            // Q-132: the frame it carries, whether or not its own label moved.
            in_frames(2, closure, |v| refresh_thunk_effects(engine, ctx, v));
            // Q-152: a meet left for the node does what its sides do; its
            // label is theirs, not the prediction of the two names it reads.
            let sides = closure.first().filter(|f| crate::value::is_meet_frame(f))
                .map_or(EffectTag::Pure, |f| f.local.values().fold(EffectTag::Pure, |e, v| e.union(v.effect())));
            *effect = now.union(sides);
        }
        Value::Combo(c) => {
            let q129_before = fields_effect(c);
            for v in c
                .data
                .values_mut()
                .chain(c.types.values_mut())
                .chain(c.rules.values_mut())
                .chain(c.meta.values_mut())
                .chain(c.system.values_mut())
                .chain(c.local.values_mut())
            {
                refresh_thunk_effects(engine, ctx, v);
            }
            for v in &mut c.pending_spreads {
                refresh_thunk_effects(engine, ctx, v);
            }
            // Q-129: a record's own label is its fields' (as when it is built,
            // `eval.rs` record literal): it gains what they now carry, and
            // loses what they carried and no longer do (R-1). A cocoon keeps
            // its own (GUIDE_03 §4.2.1 Shield: the wall stops it).
            if !c.closed {
                c.effect = relabel_record(c.effect, q129_before, fields_effect(c));
            }
            // Q-132 R-1: a function value is labelled from its code.
            relabel_function(c, &|_, body| engine.predict_effect(body, ctx), false);
        }
        Value::Union(branches) => {
            for b in branches {
                refresh_thunk_effects(engine, ctx, b);
            }
        }
        Value::Range { start, end, step } => {
            refresh_thunk_effects(engine, ctx, start);
            refresh_thunk_effects(engine, ctx, end);
            if let Some(s) = step {
                refresh_thunk_effects(engine, ctx, s);
            }
        }
        Value::Complement { within, without } => {
            refresh_thunk_effects(engine, ctx, within);
            refresh_thunk_effects(engine, ctx, without);
        }
        _ => {}
    }
}

/// True only for the literal open-world hole `_` (not e.g. `a + 1` → Top).
fn is_literal_top(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Atom(AtomKind::Top) => true,
        ExprKind::Path(p) => {
            p.anchor == PathAnchor::Bare && p.segments.len() == 1 && p.segments[0].trim() == "_"
        }
        _ => false,
    }
}

#[derive(Clone)]
pub struct Universe {
    pub head: Option<ContentHash>,
    pub root: std::sync::Arc<ComboVal>,
    /// The table named by the loaded root.  New universes keep it separate
    /// from user content from their first write onward.
    pub standard_root: ComboVal,
    pub staged: std::sync::Arc<ComboVal>,
    pub is_dirty: bool,
    /// Request flag for this evolve session (`oo evolve --pin`). Capability
    /// alone must not set this — two-step like runPure.
    pub pin_mode: bool,
    /// Some staged injection carries pin intent; next commit is
    /// `CommitKind::Pin` with root/workset replace-merge. Layout 4 persists
    /// this in each immutable injection; layout <= 3 used `pin_pending`.
    pub pin_pending: bool,
    /// ACCEPTANCE REPAIR: exactly which coordinates were written under `--pin`.
    /// Replace-merge at commit applies to THESE ONLY; every other staged
    /// coordinate still meets the root normally. Without this, a pin anywhere
    /// in a staging session silently gave replace semantics to every ordinary
    /// write in the same commit — a privileged operation changing the meaning
    /// of unprivileged ones (work order §3 C.3: pin acts only on its own
    /// fields).
    pub pin_coords: std::collections::BTreeSet<String>,
    /// D128: the leaves the pins in the working set write (`pin_leaves`).
    /// The commit overwrites these; every other coordinate meets, the
    /// siblings of a pinned leaf included.
    pub pin_leaves: std::collections::BTreeSet<PinPath>,
    /// Q-125 R-1: top coordinates `bottoms_as_read` leaves out — the fields
    /// of the write being evolved that observe and have not landed yet.
    pub read_mask: Vec<String>,
    /// The members' leaves, as loaded (this session's are added on top).
    loaded_pin_leaves: std::collections::BTreeSet<PinPath>,
    /// Intent: the active effect tags a `runPure` in the staged content
    /// actually DISCHARGED. Layout 5 persists each member's set on that
    /// member and this field is the union; layout ≤ 4 used `.oo/effect_pending`.
    /// `None` = no discharge.
    /// **Not authorization** — commit must re-present a capability that
    /// COVERS these tags (SPEC_08 §6.2 授權時點 / 意圖≠授權).
    ///
    /// ACCEPTOR REPAIR: was a `bool`, which cannot express what the commit
    /// gate has to check.
    pub effect_pending: Option<crate::value::EffectTag>,
    /// Incoming combo(s) of this CLI process, not the fold. Written as one
    /// immutable injection at `save_staged`. Empty unless an evolve succeeded.
    session_delta: ComboVal,
    session_has_delta: bool,
    /// Q-117: `Some(Some(reads))` when coordinates can be added to the
    /// working set in place and its values read the names `reads`;
    /// `Some(None)` when they cannot; `None` when not yet looked.
    fast_state: Option<Option<FastIndex>>,
    /// D110 is a rule about what a definition stores. A one-shot question
    /// (`oo eval`) is never stored: it is answered where it is asked, so
    /// reading a stored atom stays a read of data (SPEC_10, D91).
    pub answer_in_place: bool,
    /// IDs present when this evolve process loaded the immutable workset.
    injection_ids: std::collections::BTreeSet<String>,
    /// Paths of the members this process folded. Commit unlinks exactly these
    /// (S1). Process-local: not a shared on-disk list (Q4 / D48).
    injection_sources: Vec<std::path::PathBuf>,
    /// Injections whose content is already at HEAD's position (D84 (i)).
    /// Not proposals: not folded, not a pin, not a discharge. A commit that
    /// lands unlinks them; a commit that does not run leaves the files.
    held_sources: Vec<std::path::PathBuf>,
    /// Held members that carry committable content. `v: _` and a
    /// `~%Config`-only member are held and are not in this list. Process-local.
    held_committable: Vec<(ComboVal, std::collections::BTreeSet<String>)>,
    /// Pin metadata for the one injection this evolve process will mint.
    session_pin_coords: std::collections::BTreeSet<String>,
    session_absorbs: std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
    /// Discharge tags of the one injection this evolve process will mint.
    /// The gate reads the union (`effect_pending`); the member stores only
    /// what this writer discharged, so two concurrent discharges both survive.
    session_effect_tags: crate::value::EffectTag,
    /// A layout <= 3 pin sidecar read for compatibility. New pin intent never
    /// writes this shared cell.
    legacy_pin_pending: bool,
    /// D49: the on-disk injection set jointly meets to ⊥. The files stay;
    /// this is the leaf the fold reported. Not a ComboVal — ⊥ is not a combo.
    pub workset_bottom: Option<crate::value::BottomDetail>,
    /// Top-level spreads whose source is not defined yet in this session.
    /// A source may be written later in the file (SPEC_03 §3.1).
    deferred_spreads: Vec<Field>,
    in_spread_retry: bool,
    /// D112: landing the root's spread rows again after an evolve.
    relanding: bool,
    /// Q-127: the whole write's working set (scratch, observed answers in):
    /// each field of the write is evaluated against it, its own coordinate out.
    pub lookahead: Option<std::sync::Arc<ComboVal>>,
}
impl Universe {
    pub fn new(head: Option<ContentHash>, root: ComboVal) -> Self {
        Self::new_with_standard(head, root, ComboVal::default())
    }

    pub fn new_with_standard(
        head: Option<ContentHash>,
        root: ComboVal,
        standard_root: ComboVal,
    ) -> Self {
        Self {
            head,
            root: root.into(),
            standard_root,
            staged: ComboVal::default().into(),
            is_dirty: false,
            pin_mode: false,
            pin_pending: false,
            pin_coords: std::collections::BTreeSet::new(),
            pin_leaves: std::collections::BTreeSet::new(),
            read_mask: Vec::new(),
            loaded_pin_leaves: std::collections::BTreeSet::new(),
            effect_pending: None,
            session_delta: ComboVal::default(),
            session_has_delta: false,
            fast_state: None,
            answer_in_place: false,
            injection_ids: std::collections::BTreeSet::new(),
            injection_sources: Vec::new(),
            held_sources: Vec::new(),
            held_committable: Vec::new(),
            session_pin_coords: std::collections::BTreeSet::new(),
            session_absorbs: std::collections::BTreeMap::new(),
            session_effect_tags: crate::value::EffectTag::Pure,
            legacy_pin_pending: false,
            workset_bottom: None,
            deferred_spreads: Vec::new(),
            in_spread_retry: false,
            relanding: false,
            lookahead: None,
        }
    }

    /// Commit body under `#pin`: pinned coordinates OVERWRITE the root; all
    /// other staged coordinates take the ordinary lattice meet. Returns `None`
    /// if the ordinary part conflicts (that path must still fail loudly —
    /// privilege was granted for the pinned coordinates, not for the rest).
    /// D128 (`SPEC_10` §2.2.3): the pinned leaves overwrite the root; the
    /// rest of `staged` meets it, the siblings of a pinned leaf included.
    fn pin_commit_merge(
        engine: &Ouroboros,
        root: &ComboVal,
        staged: &ComboVal,
        leaves: &std::collections::BTreeSet<PinPath>,
    ) -> Option<ComboVal> {
        // 1. ordinary part = staged minus the pinned leaves
        let ordinary = remove_leaves(engine, staged, leaves);
        let met = match engine.unify_universe_in_write(root.clone(), ordinary) {
            Value::Combo(m) => m,
            _ => return None,
        };
        // 2. pinned leaves overwrite on top
        Some(overwrite_leaves(engine, &met, staged, leaves))
    }

    /// D128: one pin write — the fields of one evolve command, one member —
    /// is a set like any write: its fields meet each other, and two that
    /// collide are refused as without `--pin` (`SYNTAX_03` §2 #1, #3). The
    /// pin overwrites what was there before the write, and only at the
    /// leaves its value writes.
    fn pin_write(
        &mut self,
        engine: &Ouroboros,
        incoming: &ComboVal,
        coords: &[String],
    ) -> std::result::Result<(), crate::value::BottomDetail> {
        let one: std::collections::BTreeSet<String> = coords.iter().cloned().collect();
        let leaves = pin_leaves(engine, incoming, &one);
        // D143: every leaf the working set pinned already, this write's own
        // included, stands in place of what is below it in HEAD.
        for held in [&*self.staged, &*self.root] {
            let over = if std::ptr::eq(held, &*self.root) { Some(&self.pin_leaves) } else { None };
            if let Some(d) = pin_below(engine, held, &leaves, over) {
                return Err(d);
            }
        }
        if !self.session_has_delta {
            self.session_delta = incoming.clone();
            self.session_has_delta = true;
        } else if leaves.iter().any(|p| touches(engine, &self.session_delta, p)) {
            // A coordinate this write already wrote: the two definitions meet.
            let before = Value::Combo(self.session_delta.clone());
            let inc = Value::Combo(incoming.clone());
            match engine.unify_universe(before.clone(), inc.clone()) {
                Value::Combo(m) => {
                    if let Some(d) =
                        crate::unify::conflict_made(&[&before, &inc], &Value::Combo(m.clone()))
                    {
                        return Err(d);
                    }
                    self.session_delta = m;
                }
                Value::Bottom(d) => return Err(*d),
                _ => {
                    return Err(crate::value::BottomDetail {
                        cause: BottomCause::Conflict,
                        ..Default::default()
                    })
                }
            }
        } else {
            // Disjoint from what this write wrote: its leaves go in as they are.
            overwrite_node(engine, &mut self.session_delta, incoming, &trie_of(&leaves));
            self.session_delta.effect = self.session_delta.effect.union(incoming.effect);
            fresh_cache(&mut self.session_delta);
        }
        // What was there before the write is overwritten at these leaves only;
        // the write's other leaves are already in.
        let staged = std::sync::Arc::make_mut(&mut self.staged);
        overwrite_node(engine, staged, &self.session_delta, &trie_of(&leaves));
        staged.effect = staged.effect.union(self.session_delta.effect);
        fresh_cache(staged);
        self.pin_leaves.extend(leaves);
        Ok(())
    }

    /// Overlay `incoming` fields onto `base` by replace (not lattice meet).
    /// Used by `#pin` so incompatible rebinding lands rather than ⊥.
    fn replace_merge(base: &ComboVal, incoming: &ComboVal) -> ComboVal {
        let mut out = base.clone();
        for (k, v) in incoming.all_fields_iter() {
            out.insert_field(&k, v);
        }
        for (k, v) in &incoming.local {
            out.local.insert(k.clone(), v.clone());
        }
        // Carry effect union conservatively (does not taint CAID of values).
        out.effect = out.effect.union(incoming.effect);
        out.spread_rows.extend(incoming.spread_rows.iter().cloned());
        out
    }
    pub fn load(engine: &Ouroboros, base_dir: &std::path::Path) -> Result<Self> {
        engine.clear_force_memo();
        let head = engine.store.get_head(base_dir)?;
        match head {
            Some(h) => {
                let commit = engine.store.get_commit(&h)?;
                let root = engine
                    .store
                    .get_root(&commit.root, &engine.standard_roots)?;
                let standard_root = standard_for_root(engine, &commit.root)?;
                Ok(Self::new_with_standard(Some(h), root, standard_root))
            }
            None => Ok(Self::new_with_standard(
                None,
                ComboVal::default(),
                engine.root_with_system(),
            )),
        }
    }

    fn note_session_incoming(&mut self, engine: &Ouroboros, incoming: &ComboVal) {
        if self.pin_mode && engine.privilege.pin {
            if !self.session_has_delta {
                self.session_delta = incoming.clone();
                self.session_has_delta = true;
            } else {
                self.session_delta = Self::replace_merge(&self.session_delta, incoming);
            }
            return;
        }
        if !self.session_has_delta {
            self.session_delta = ComboVal::default();
            self.session_has_delta = true;
        }
        // P2d (store form): this write's own fields meet as the working set
        // meets them -- a landing, judged in the write.
        let landing = crate::LANDING.with(|c| c.replace(true));
        let seat = crate::WriteSeat { root: self.root.clone(), staged: Some(self.staged.clone()) };
        let before = self.session_delta.clone();
        let res = crate::in_write(seat, || {
            engine.unify_universe(Value::Combo(before), Value::Combo(incoming.clone()))
        });
        crate::LANDING.with(|c| c.set(landing));
        if let Value::Combo(m) = res {
            self.session_delta = m;
        }
    }

    pub fn evolve(
        &mut self,
        engine: &Ouroboros,
        field: &Field,
    ) -> std::result::Result<(), crate::value::BottomDetail> {
        // Q-134: a new coordinate makes stale what read its name; a meet on
        // one the working set holds, or a spread, changes what was read.
        let top = write_top(field);
        let held = top.as_ref().is_some_and(|t| {
            let bare = t.trim_start_matches(['/', '@', '~', '%']);
            ["", "/", "@", "~", "~%"].iter().any(|p| {
                let n = format!("{p}{bare}");
                self.staged.get_field(&n).is_some() || self.staged.get_local_field(&n).is_some()
            })
        });
        let r = self.evolve_field(engine, field);
        match top {
            Some(t) if !held => crate::landed_new(&t),
            _ => crate::bump_world(),
        }
        if r.is_ok() && !self.in_spread_retry && !self.deferred_spreads.is_empty() {
            self.in_spread_retry = true;
            let out = self.retry_deferred_spreads(engine);
            self.in_spread_retry = false;
            out?;
        }
        r
    }

    fn retry_deferred_spreads(
        &mut self,
        engine: &Ouroboros,
    ) -> std::result::Result<(), crate::value::BottomDetail> {
        loop {
            let waiting = std::mem::take(&mut self.deferred_spreads);
            let before = waiting.len();
            for f in &waiting {
                self.evolve_field(engine, f)?;
            }
            if self.deferred_spreads.len() >= before {
                return Ok(());
            }
        }
    }

    fn evolve_field(
        &mut self,
        engine: &Ouroboros,
        field: &Field,
    ) -> std::result::Result<(), crate::value::BottomDetail> {
        if let Some(d) = &self.workset_bottom {
            return Err(d.clone());
        }
        // SPEC_09 ownership: user LHS on `~%` is illegal (except root
        // ~%Config.<bare> horizon family). Loud at evolve boundary — same
        // family as G2-S Evolution Conflict (CLI exit 1).
        // BottomDetail (not bare BottomCause) so conflict coordinates survive
        // the boundary (where_the_conflict_is / W3'-a).
        if is_system_axis_lhs_forbidden(&field.key) {
            return Err(crate::value::BottomDetail {
                cause: BottomCause::SystemReserved,
                ..Default::default()
            });
        }
        // Dotted keys are the nested combo, before this function's
        // one-segment write. `~%` is not expanded (checked above).
        if let Some(expanded) = expand_dotted_field(field) {
            return self.evolve(engine, &expanded);
        }

        let mut ctx =
            crate::EvalContext::new_shared(self.root.clone()).with_standard_root(self.standard_root.clone());
        ctx.staged = Some(self.staged.clone());
        // Q-127: the write is a set (SYNTAX_03 §2 #1): a field reads the whole
        // write, its own coordinate as it was before the write.
        ctx.lookahead = self.lookahead.clone();
        ctx.lookahead_skip = field_coords(&field.key);
        // O42: no clock salt — blur identity is CHS (budgets + partial).
        // EvalContext keeps a fixed disc tie-break salt from ::new only.
        ctx.privilege = engine.privilege;
        // User-staged horizon knobs govern evolve-time evaluation too. A field
        // may complete a pipe, application, merge, or cocoon force before the
        // final observe call; leaving fuel out here made that real work free at
        // the only boundary which can still represent it. The fixed horizon
        // parameters flow into any resulting blur's CHS just as they do at
        // observe (REAL_01 §9 / meter_reads_two).
        if let Some(Value::Combo(ref staged_cfg)) = self.staged.get_field("~%Config") {
            if let Some(eff) = effective_config(&self.root, &self.standard_root, Some(&self.staged))
            {
                let apply_timeout = staged_cfg.get_field("timeout").is_some();
                ctx.apply_horizon_config(&eff, true, apply_timeout);
            }
        }
        // forward_spread acceptance repair: cocoon literals force_recursive
        // at construction (GUIDE_03 §11.5) — during evolve a forward source
        // is open-miss Top only because it is not defined YET; mark the
        // phase so expansion re-queues instead of consuming (cocoon face:
        // {{...later, b: 1}} with later defined below).
        ctx.in_evolve = true;
        // Q-127: who observes is not predicted; in a write (the scratch, the
        // real pass) `_.` reads the working set as a bare name does, in every
        // definition. A question (`oo eval`) is not a write.
        ctx.observing = crate::KNOWN.with(|c| c.get()) || crate::NO_EFFECTS.with(|c| c.get()) > 0;

        // `@{expr}` is a real definition inside a combo. The top is the same
        // container: build that one-field combo and land it. Doing it before
        // the eager value eval keeps the thunk the combo literal stores.
        if matches!(&field.key, FieldKey::Pattern(_)) {
            return self.evolve_pattern_field(engine, field, &mut ctx);
        }

        if is_spread_field(field) {
            return self.evolve_spread(engine, field, ctx);
        }

        // Coordinate(s) this field will occupy — marked in-flight during eval
        // so self-ref (`a: a + 1`) is ⊥ #divergent, not open-miss Top (L2-17).
        let coords = field_coords(&field.key);
        for c in &coords {
            ctx.computing.insert(c.clone());
            ctx.entry_hops.insert(c.clone(), ctx.taint_hops);
        }
        // SPEC_07 §4.2 P3: an open term is stored as itself — its syntax,
        // with no binding. Reading it is reading the definition: it binds
        // where it is forced, exactly as the same definition written in
        // place does.
        // SYNTAX_07 §2 #4: a computation over a live reference is stored as
        // what it says (a bare `<<path>>` is the reference itself).
        let live = !matches!(field.value.kind, ExprKind::Structural(_) | ExprKind::Combo { .. })
            && crate::eval::has_live_ref(&field.value);
        let mut read_world = false;
        // Q-127 step 19: the labels of what it read.
        let mut seen_label = EffectTag::Pure;
        // Q-126: did evaluating this definition do an effect?
        let mut ran = false;
        // Q-127: did it apply anything?
        let applications_before = crate::applications();
        // The answer evolve computed, before it is swapped for its recipe.
        let mut answer: Option<Value> = None;
        let mut val = if ctx.context_value.is_none() && (is_open_term(&field.value) || live) {
            Value::Thunk {
                expr: std::sync::Arc::new(field.value.clone()),
                closure: ctx.scopes.clone(),
                context: None,
                effect: engine.predict_effect(&field.value, &ctx),
            }
        } else {
            // D110: did this definition's answer read the universe?
            let outer = crate::READ_WORLD.with(|c| c.replace(false));
            // Step 19: and did what it read carry a label?
            let outer_seen = crate::SEEN_LABEL.with(|c| c.replace(Some(EffectTag::Pure)));
            let outer_depth = crate::SEEN_DEPTH.with(|c| c.replace(crate::NO_EFFECTS.with(|d| d.get())));
            // D129: the working set is lazy. A definition that reads a field
            // of a record (here, in the working set or HEAD) which does an
            // effect when forced stays its recipe; the commit observes both.
            // Q-127: an answer observed against the whole write is taken as is.
            let preset = crate::PRESET_ANSWER.with(|c| c.borrow_mut().take());
            // Q-127: evolve tries every definition with effects answered `_`.
            // One that reaches an effect stays its recipe here (D129: a lazy
            // field's, for the commit; its own, observed in the second pass).
            let quiet = crate::NO_EFFECTS.with(|c| c.get()) > 0;
            let recipe = crate::PRESET_RECIPE.with(|c| c.replace(false));
            let known = crate::KNOWN.with(|c| c.get());
            let lazy = preset.is_none() && !quiet && (recipe || !known) && (recipe || crate::DEFER_LAZY.with(|c| c.get())) && (recipe || {
                let mut probe = ctx.clone();
                let skipped = crate::EFFECTS_SKIPPED.with(|c| c.get());
                crate::LAZY_PROBE.with(|c| c.set(c.get() + 1));
                crate::LAZY_HIT.with(|c| c.set(false));
                let _ = crate::bookkeeping(|| engine.eval(&field.value, &mut probe));
                crate::LAZY_PROBE.with(|c| c.set(c.get() - 1));
                let hit = crate::LAZY_HIT.with(|c| c.replace(false));
                hit || crate::EFFECTS_SKIPPED.with(|c| c.get()) != skipped
            });
            let before = crate::effects_run();
            let observed = preset.is_some();
            let quiet_skipped = crate::EFFECTS_SKIPPED.with(|c| c.get());
            if quiet {
                crate::LAZY_PROBE.with(|c| c.set(c.get() + 1));
                crate::LAZY_HIT.with(|c| c.set(false));
            }
            let v = if let Some(p) = preset {
                p
            } else if lazy {
                Value::Thunk {
                    expr: std::sync::Arc::new(field.value.clone()),
                    closure: ctx.scopes.clone(),
                    context: ctx.context_value.clone(),
                    effect: engine.predict_effect(&field.value, &ctx),
                }
            } else {
                match engine.eval(&field.value, &mut ctx) {
                    // Q-143 (D129): what it read is a lazy field that does an
                    // effect when forced (or its value holds one); the
                    // definition stays its own recipe, not that field's.
                    v if crate::DEFER_LAZY.with(|c| c.get())
                        && !is_own_syntax_literal(&field.value)
                        && holds_an_effect_recipe(&v) =>
                    {
                        Value::Thunk {
                        expr: std::sync::Arc::new(field.value.clone()),
                        closure: ctx.scopes.clone(),
                        context: ctx.context_value.clone(),
                        effect: engine.predict_effect(&field.value, &ctx),
                        }
                    }
                    v => v,
                }
            };
            // Q-127: in the scratch write (effects answered `_`) one evaluation
            // is its own try: one that reached an effect becomes its recipe.
            let v = if quiet {
                crate::LAZY_PROBE.with(|c| c.set(c.get() - 1));
                let hit = crate::LAZY_HIT.with(|c| c.replace(false));
                if hit || crate::EFFECTS_SKIPPED.with(|c| c.get()) != quiet_skipped {
                    crate::EFFECT_RECIPES.with(|r| r.borrow_mut().extend(coords.iter().cloned()));
                    Value::Thunk {
                        expr: std::sync::Arc::new(field.value.clone()),
                        closure: ctx.scopes.clone(),
                        context: ctx.context_value.clone(),
                        effect: engine.predict_effect(&field.value, &ctx),
                    }
                } else {
                    v
                }
            } else {
                v
            };
            ran = crate::effects_run() != before || observed;
            // Q-092: a record's spread reads lazily (at landing); read it now so
            // a spread of the universe is seen as a reading (D110).
            if let Value::Combo(c) = &v {
                if !c.pending_spreads.is_empty() {
                    let _ = crate::bookkeeping(|| engine.expand_combo_pending(c.clone(), &mut ctx));
                    // R-2: what a spread lands may be a record a call built.
                    for s in c.pending_spreads.iter().filter(|s| s.effect().is_pure()) {
                        if crate::READ_WORLD.with(|c| c.get()) {
                            break;
                        }
                        // Q-120: looking is bookkeeping; each cell its own budget.
                        let _ = crate::bookkeeping(|| engine.force_each_cell(s.clone(), &mut ctx));
                    }
                }
            }
            // Q-092 R-2: a record that a function or a pipe built keeps its
            // fields lazy, bound to the call's names (and so does a field
            // taken from one); reading it in full may read the universe. A
            // record literal's fields are its own syntax and stay as they are.
            // Q-127 step 15: a value carrying a label is looked at too; under
            // bookkeeping no effect runs, so the look only records what it read.
            if matches!(v, Value::Combo(_) | Value::Thunk { .. })
                && !is_own_syntax_literal(&field.value)
                && !crate::READ_WORLD.with(|c| c.get())
            {
                // Q-120 / D113: whether it read the universe must not depend on
                // how many fields it holds; each cell gets its own budget.
                let _ = crate::bookkeeping(|| engine.force_each_cell(v.clone(), &mut ctx));
            }
            let read = crate::READ_WORLD.with(|c| c.get());
            crate::READ_WORLD.with(|c| c.set(outer || read));
            read_world = read && !self.answer_in_place;
            let seen = crate::SEEN_LABEL.with(|c| c.get()).unwrap_or(EffectTag::Pure);
            crate::SEEN_LABEL.with(|c| c.set(outer_seen.map(|o| o.union(seen))));
            crate::SEEN_DEPTH.with(|c| c.set(outer_depth));
            seen_label = seen;
            v
        };
        for c in &coords {
            ctx.computing.remove(c);
            crate::drop_idle_hops(&mut ctx, c);
        }

        // Forward / mutual refs evaluate to open-miss Top under sequential
        // evolve (ctx.root is the *committed* root; staged siblings are not
        // visible yet). Reify as a Thunk so later observation can force once
        // both bindings exist — and so mutual cycles hit force_coord /
        // in_flight. Ruling C: open-miss is now caused Top `#no_coordinate`
        // (diagnostic), not bare Top — both faces are forward-miss signals
        // here. Static-cycle TopCaused stays concrete (real answer). Literal
        // `_` stays bare Top (open-world hole). Stage 3 live-Ref results are
        // concrete (not Top) and pass through unchanged.
        let is_forward_open_miss = matches!(val, Value::Top)
            || matches!(
                &val,
                Value::TopCaused { cause, .. } if cause == "no_coordinate"
            );
        // Q-126: an answer that observed an effect is what was observed, `_` too.
        if is_forward_open_miss && !ran && !is_literal_top(&field.value) {
            val = Value::Thunk {
                expr: std::sync::Arc::new(field.value.clone()),
                closure: ctx.scopes.clone(),
                context: ctx.context_value.clone(),
                effect: engine.predict_effect(&field.value, &ctx),
            };
        } else if !is_root_config_field_write(&field.key) {
            answer = Some(val.clone());
            let applied = crate::applications() != applications_before;
            val = recipe_instead_of_pure_answer(engine, &field.value, val, &ctx, read_world, ran, applied, seen_label);
        }
        // D143: which leaves a pin writes is read from its member again at the
        // commit; a record this text does not write field by field is held as
        // its recipe, or its fields would be read as so many leaves.
        if self.pin_mode
            && engine.privilege.pin
            && !ran
            && matches!(&val, Value::Combo(m) if !m.closed && !m.meta.contains_key("kind"))
            && val.effect().is_pure()
            && !written_by_field(&field.value)
        {
            val = Value::Thunk {
                expr: std::sync::Arc::new(field.value.clone()),
                closure: ctx.scopes.clone(),
                context: ctx.context_value.clone(),
                effect: engine.predict_effect(&field.value, &ctx),
            };
        }
        let val_effect = val.effect();

        let mut rf = IndexMap::new();
        let mut quoted_data: Option<(String, Value)> = None;
        let mut rl = IndexMap::new();
        // Stage 5 (§5b): collect field keys for per-coordinate invalidation.
        let mut evolved_coords: Vec<String> = Vec::new();

        // Resolve write coordinates first (needed for G2-S root check before
        // val is moved into the incoming combo).
        match &field.key {
            FieldKey::Named { name, prefix } => {
                let is_p = matches!(prefix, Some(Prefix::Private) | Some(Prefix::Local));
                let trimmed = name.trim().to_string();
                if is_p {
                    evolved_coords.push(trimmed);
                } else {
                    let p = match prefix {
                        Some(Prefix::Logic) => "/",
                        Some(Prefix::Type) => "@",
                        Some(Prefix::Meta) => "%",
                        Some(Prefix::System) => "~%",
                        _ => "",
                    };
                    let stored = format!("{}{}", p, trimmed);
                    // Stage 5 acceptance fix: dependency recording uses stored
                    // (prefixed) names, so invalidate by BOTH forms.
                    evolved_coords.push(stored);
                    evolved_coords.push(trimmed);
                }
            }
            FieldKey::Quoted(name) => {
                evolved_coords.push(name.trim().to_string());
            }
            FieldKey::Path(p) if p.segments.len() == 1 && p.anchor == PathAnchor::Bare => {
                evolved_coords.push(p.segments[0].trim().to_string());
            }
            // Root ~%Config.<bare>: stage an OPEN partial override. Lattice
            // meet cannot overwrite fuel 10000 with 50; observe overlays
            // staged Config fields onto the genesis module before unify.
            // SPEC_09 §6: closed knob family — name + evaluated type loud
            // at evolve (`InvalidConfig`); never silent accept.
            FieldKey::Path(p) if is_root_config_field_write(&field.key) => {
                let bare = p.segments[1].trim().to_string();
                // Name membership before type check (unknown never stages).
                if !is_known_config_knob(&bare) {
                    return Err(crate::value::BottomDetail {
                        cause: BottomCause::InvalidConfig,
                        ..Default::default()
                    });
                }
                // Type after eval — `fuel: 40 + 10` is lawful 50.
                validate_config_knob_value(&bare, &val).map_err(|c| {
                    crate::value::BottomDetail {
                        cause: c,
                        ..Default::default()
                    }
                })?;
                evolved_coords.push("~%Config".to_string());
                evolved_coords.push(format!("~%Config.{}", bare));
                let mut partial = match self.staged.get_field("~%Config").cloned() {
                    Some(Value::Combo(c)) => c,
                    _ => ComboVal::new(
                        IndexMap::new(),
                        false,
                        IndexMap::new(),
                        EffectTag::Pure,
                        vec![],
                    ),
                };
                partial.closed = false;
                partial.insert_field(&bare, val);
                rf.insert("~%Config".to_string(), Value::Combo(partial));
                let incoming_combo = ComboVal::new(rf, false, rl, val_effect, vec![]);
                if !evolved_coords.is_empty() {
                    engine.invalidate_coords(&evolved_coords);
                }
                // Merge open partials only (no root Config in the meet).
                let landing = crate::LANDING.with(|c| c.replace(true));
                let res = engine.unify_unmetered(
                    Value::Combo((*self.staged).clone()),
                    Value::Combo(incoming_combo.clone()),
                    &mut engine.eval_context(),
                );
                crate::LANDING.with(|c| c.set(landing));
                return match res {
                    Value::Combo(m) => {
                        if let Some(d) = crate::unify::conflict_made(
                            &[&Value::Combo((*self.staged).clone()), &Value::Combo(incoming_combo.clone())],
                            &Value::Combo(m.clone()),
                        ) {
                            return Err(d);
                        }
                        self.note_session_incoming(engine, &incoming_combo);
                        self.staged = std::sync::Arc::new(m);
                        self.fast_state = None;
                        self.is_dirty = true;
                        self.restamp_thunk_effects(engine);
                        Ok(())
                    }
                    Value::Bottom(d) => Err(*d),
                    _ => Err(crate::value::BottomDetail {
                        cause: BottomCause::Conflict,
                        ..Default::default()
                    }),
                };
            }
            _ => {
                self.is_dirty = true;
                return Ok(());
            }
        };

        // D110: a recipe meets a later write lazily, so a collision would be
        // found only when someone reads it. Evolve already has both answers;
        // the refusal stays where it was (`b: a` then `b: 3` is a conflict,
        // as `b: 1` then `b: 3` is). Q-092: a coordinate whose value reads
        // the universe anywhere below it (`r: { x: c }`, a nested spread) is
        // judged the same way, on both sides' full answers.
        if !(self.pin_mode && engine.privilege.pin) {
            let read_here = |v: &Value, ctx: &mut EvalContext| -> (Value, bool) {
                let outer = crate::READ_WORLD.with(|c| c.replace(false));
                // Q-120 / D113: the verdict is bookkeeping; each cell its own budget.
                // Q-147: and no effect is done in it (Q-126 clause 1).
                let got = crate::bookkeeping(|| engine.force_each_cell(v.clone(), ctx));
                let read = crate::READ_WORLD.with(|c| c.get());
                crate::READ_WORLD.with(|c| c.set(outer));
                (got, read)
            };
            let open = |v: &Value| {
                matches!(v, Value::Thunk { expr, context: None, .. }
                    if nlang_parser::tier::has_free_dollar(expr))
            };
            for c in &evolved_coords {
                let mut held = [
                    self.staged.get_field(c).cloned().or_else(|| self.staged.get_local_field(c).cloned()),
                    self.root.get_field(c).cloned().or_else(|| self.root.get_local_field(c).cloned()),
                ];
                // What each allows with the write, the three may not.
                let both_layers = held.iter().all(|h| h.is_some());
                let mut node: Option<crate::EvalContext> = None;
                let (mut read_the_node, mut read_our) = (false, false);
                // Q-191 R-1: what is staged beside a committed record is a
                // part of it, and reads that record's names; it is judged as
                // the node the two make.
                if let [Some(part), Some(whole)] = &held {
                    if matches!((part, whole), (Value::Combo(_), Value::Combo(_))) && (both_write(part, &val) || both_write(whole, &val)) {
                        let one = |v: &Value| {
                            let mut r = ComboVal::default();
                            r.insert_field(c, v.clone());
                            Value::Combo(r)
                        };
                        let seat = crate::WriteSeat { root: self.root.clone(), staged: Some(self.staged.clone()) };
                        let met = crate::in_write(seat, || {
                            crate::bookkeeping(|| engine.unify_universe(one(whole), one(part)))
                        });
                        if let Value::Combo(m) = met {
                            if let Some(v) = m.get_field(c) {
                                held[0] = Some(v.clone());
                                let mut staged = (*self.staged).clone();
                                staged.insert_field(c, v.clone());
                                *staged.cache_id.write().unwrap() = None;
                                *staged.cycle_frame_id.write().unwrap() = None;
                                let mut there = self.write_frame(engine);
                                there.staged = Some(std::sync::Arc::new(staged));
                                there.memo_enabled = false;
                                node = Some(there);
                            }
                        }
                    }
                }
                for (from_root, existing) in held
                    .into_iter()
                    .enumerate()
                    .filter_map(|(i, v)| v.map(|v| (i == 1, v)))
                {
                    if open(&existing) || open(&val) {
                        continue;
                    }
                    // The node the two make was judged; what is left is
                    // whether commit can keep the meet with the committed.
                    let whole = node.is_some();
                    let judged = from_root && whole;
                    let ctx = match &mut node {
                        Some(there) => there,
                        _ => &mut ctx,
                    };
                    let (theirs, read_theirs) =
                        if judged { (Value::Top, read_the_node) } else { read_here(&existing, ctx) };
                    read_the_node = read_theirs;
                    let (ours, read_ours) = match &answer {
                        _ if judged => (Value::Top, read_our),
                        Some(a) if !matches!(a, Value::Thunk { .. } | Value::Bottom(_)) => {
                            read_here(a, ctx)
                        }
                        _ => read_here(&val, ctx),
                    };
                    read_our = read_ours;
                    let recipe_side = read_theirs
                        || read_world
                        || read_ours
                        || matches!(existing, Value::Thunk { .. })
                        || matches!(val, Value::Thunk { .. });
                    // Q-191: a side that reads only names of its own node
                    // (`^.s`) is judged in the met node, not by the meet below.
                    let in_its_node = both_write(&existing, &val) && (both_layers || holds_a_recipe(&existing) || holds_a_recipe(&val));
                    if !recipe_side && !in_its_node {
                        continue;
                    }
                    // Q-092 R-2: the meet that observe and commit will make
                    // here. A committed answer that does not print back as
                    // what it reads (an older engine kept a record a call
                    // built) is refused now, where the write is, not at
                    // commit. What this engine staged prints back.
                    let kept = if from_root && recipe_side {
                        let outer = crate::DEFER_RECIPES.with(|c| c.replace(2));
                        // Q-180: commit makes this meet in the write's universe.
                        let seat = crate::WriteSeat { root: self.root.clone(), staged: Some(self.staged.clone()) };
                        let kept = crate::in_write(seat, || engine.unify(existing.clone(), val.clone()));
                        crate::DEFER_RECIPES.with(|c| c.set(outer));
                        kept
                    } else {
                        Value::Top
                    };
                    if let Value::Bottom(mut d) = kept {
                        if d.message.as_deref().is_some_and(|m| m.starts_with("cannot keep")) {
                            d.path = Some(c.clone());
                            return Err(*d);
                        }
                    }
                    if judged {
                        continue;
                    }
                    // D118: a field that reads the node's names reads it in
                    // the met node, where each side's own reading above does
                    // not look (`r: <<k>>`, then `k: 5, r: 6`).
                    let clash = if recipe_side { self.clash_of(engine, existing.clone(), val.clone()).1 } else { None };
                    if let Some(mut d) = clash {
                        let leaf = d.path.take().filter(|s| !s.is_empty());
                        d.path = Some(match leaf {
                            Some(p) if p == *c || p.starts_with(&format!("{c}.")) => p,
                            Some(p) => format!("{c}.{p}"),
                            None => c.clone(),
                        });
                        return Err(d);
                    }
                    // A side that cannot be read here (an open term with no
                    // frame reads as ⊥ #no_context) is not a collision.
                    if matches!(theirs, Value::Bottom(_) | Value::Thunk { .. })
                        || matches!(ours, Value::Bottom(_) | Value::Thunk { .. })
                        || !theirs.bottom_leaves().is_empty()
                    {
                        continue;
                    }
                    // Q-191: not each side read alone: a name of a node this
                    // write does not hold would be read outside of it.
                    if !both_write(&existing, &val) {
                        continue;
                    }
                    if let Some(mut d) = self.clash_when_met(engine, c, &val, (&existing, whole), &theirs, &ours) {
                        let leaf = d.path.take().filter(|s| !s.is_empty());
                        d.path = Some(match leaf {
                            Some(p) if p == *c || p.starts_with(&format!("{c}.")) => p,
                            Some(p) => format!("{c}.{p}"),
                            None => c.clone(),
                        });
                        return Err(d);
                    }
                }
            }
        }

        // G2-S: root coordinates evolve monotonically. If the incoming value
        // conflicts with an existing ROOT binding at any written coordinate,
        // fail at the evolve boundary (loud Evolution Conflict) instead of
        // poisoning the whole universe at observe-entry unify(root, staged).
        // Staged×staged conflicts stay on the existing unify path below.
        // `#pin` (SPEC_08 §6.2): privileged exception — skip the monotone check
        // when both request (`pin_mode`) and capability are present. Capability
        // alone never reaches here with pin_mode (CLI two-step gate).
        if !(self.pin_mode && engine.privilege.pin) {
            for c in &evolved_coords {
                if let Some(root_val) = self
                    .root
                    .get_field(c)
                    .cloned()
                    .or_else(|| self.root.get_local_field(c).cloned())
                {
                    if let (_, Some(mut d)) =
                        self.clash_of(engine, root_val, val.clone())
                    {
                        // unify ran on the *field value*, so `path` is relative
                        // to that coordinate. Absolute-ise for the operator
                        // (where_the_conflict_is R1/R3): `app` + `db.opts…`
                        // → `app.db.opts…`. Do not use f.key again at the CLI.
                        let leaf = d.path.take().filter(|s| !s.is_empty());
                        d.path = Some(match leaf {
                            Some(p) if p == *c || p.starts_with(&format!("{c}.")) => p,
                            Some(p) => format!("{c}.{p}"),
                            None => c.clone(),
                        });
                        return Err(d);
                    }
                }
            }
        }

        match &field.key {
            FieldKey::Named { name, prefix } => {
                let is_p = matches!(prefix, Some(Prefix::Private) | Some(Prefix::Local));
                let trimmed = name.trim().to_string();
                if is_p {
                    rl.insert(trimmed, val);
                } else {
                    let p = match prefix {
                        Some(Prefix::Logic) => "/",
                        Some(Prefix::Type) => "@",
                        Some(Prefix::Meta) => "%",
                        Some(Prefix::System) => "~%",
                        _ => "",
                    };
                    let stored = format!("{}{}", p, trimmed);
                    rf.insert(stored, val);
                }
            }
            FieldKey::Quoted(name) => {
                quoted_data = Some((name.trim().to_string(), val));
            }
            FieldKey::Path(p) if p.segments.len() == 1 && p.anchor == PathAnchor::Bare => {
                rf.insert(p.segments[0].trim().to_string(), val);
            }
            _ => unreachable!("coords already filtered non-writable keys"),
        };

        let mut incoming = ComboVal::new(rf, false, rl, val_effect, vec![]);
        if let Some((k, v)) = quoted_data {
            incoming.data.insert(k, v);
        }
        // Stage 5 (§5b): invalidate memo entries that depend on the evolved
        // coordinates. Called before the merge succeeds so entries reading
        // staged values are cleared.
        if !evolved_coords.is_empty() {
            engine.invalidate_coords(&evolved_coords);
        }
        // `#pin`: overwrite into staged (replace), not lattice meet — meet of
        // staged-vs-incoming would re-⊥ an earlier incompatible pin, and
        // staged-vs-root conflict is handled only at commit (also replace).
        // Capture discharge intent from this field's evaluation: the tags a
        // runPure actually overrode (Pure = nothing happened).
        let discharged = engine.take_privileged_discharge();
        if !discharged.is_pure() {
            self.effect_pending = Some(
                self.effect_pending
                    .unwrap_or(crate::value::EffectTag::Pure)
                    .union(discharged),
            );
            self.session_effect_tags = self.session_effect_tags.union(discharged);
        }
        if self.pin_mode && engine.privilege.pin {
            self.pin_write(engine, &incoming, &evolved_coords)?;
            self.fast_state = None;
            self.is_dirty = true;
            self.pin_pending = true;
            // ACCEPTANCE REPAIR: remember WHICH coordinates were pinned, so the
            // commit overwrites only these and every other staged coordinate
            // still meets normally.
            for c in &evolved_coords {
                self.pin_coords.insert(c.clone());
                self.session_pin_coords.insert(c.clone());
                self.session_absorbs
                    .entry(c.clone())
                    .or_default()
                    .extend(self.injection_ids.iter().cloned());
            }
            self.restamp_thunk_effects(engine);
            return Ok(());
        }
        // Q-117: coordinates the working set does not hold, that read none of
        // their own names and that nothing staged reads, are added in place —
        // a write of one coordinate costs that coordinate, not the working set.
        if self.fast_state.is_none() {
            let delta_top = self.session_has_delta
                && self
                    .session_delta
                    .data
                    .values()
                    .chain(self.session_delta.local.values())
                    .any(|v| matches!(v, Value::Top | Value::TopCaused { .. }));
            self.fast_state = Some(fast_index(&self.staged).map(|mut i| {
                i.delta_top = delta_top;
                i
            }));
        }
        let new_keys: Vec<(&str, &String)> = incoming
            .data
            .keys()
            .map(|k| ("", k))
            .chain(incoming.local.keys().map(|k| ("~", k)))
            .collect();
        let delta_fits = !self.session_has_delta
            || (fast_combo_shell(&self.session_delta));
        let mut new_reads = HashSet::new();
        let mut readers: Vec<(&'static str, String)> = Vec::new();
        let fits = matches!(&self.fast_state, Some(Some(_)))
            && delta_fits
            && fast_combo(&incoming)
            && !new_keys.is_empty()
            && incoming.data.keys().all(|k| !k.starts_with(['%', '/', '@', '~']))
            && incoming.data.values().chain(incoming.local.values()).all(fast_value)
            && new_keys.iter().all(|(_, k)| {
                self.staged.get_field(k).is_none()
                    && self.staged.get_local_field(k).is_none()
                    && (!self.session_has_delta
                        || (self.session_delta.get_field(k).is_none()
                            && self.session_delta.get_local_field(k).is_none()))
            })
            && {
                for v in incoming.data.values().chain(incoming.local.values()) {
                    collect_reads(v, &mut new_reads);
                }
                let Some(Some(index)) = &self.fast_state else { unreachable!() };
                // Q-128: a name the new value reads need not be there yet (a
                // forward reading): what it reads is read when it is read.
                // A coordinate that already reads a new name is read again
                // below; anything else that reads it goes the meet's way.
                let there = |n: &String| {
                    n.starts_with("~%")
                        || [&*self.staged, &*self.root].iter().any(|c| {
                            c.get_field(n).is_some()
                                || c.get_local_field(n.trim_start_matches('~')).is_some()
                        })
                };
                let forward = !new_reads.iter().all(there);
                let fits = new_keys.iter().all(|(p, k)| {
                    !crate::eval::captures(&new_reads, p, k)
                        && match index.readers_of(p, k) {
                            Some(rs) => {
                                for r in rs {
                                    if !readers.contains(&r) {
                                        readers.push(r);
                                    }
                                }
                                true
                            }
                            None => false,
                        }
                });
                // The meet drops a `_` from what this session wrote; a landing
                // Q-117 did not take goes that way while there is one.
                fits && !((forward || !readers.is_empty()) && index.delta_top)
            };
        if fits {
            drop(ctx);
            let shadow = std::env::var_os("OO_Q117_SHADOW").map(|_| {
                (self.staged.clone(), self.session_delta.clone(), self.session_has_delta)
            });
            // What restamp gives a new value: its effect read in the working
            // set (it reads none of the new names, so before or after the
            // insert is the same).
            let mut fresh = incoming.clone();
            {
                let mut rctx = crate::EvalContext::new_shared(self.root.clone())
                    .with_standard_root(self.standard_root.clone());
                rctx.staged = Some(self.staged.clone());
                for v in fresh.data.values_mut().chain(fresh.local.values_mut()) {
                    refresh_thunk_effects(engine, &rctx, v);
                }
            }
            let put = |target: &mut ComboVal| {
                for (k, v) in &fresh.data {
                    target.data.insert(k.clone(), v.clone());
                }
                for (k, v) in &fresh.local {
                    target.local.insert(k.clone(), v.clone());
                }
                target.effect = target.effect.union(incoming.effect);
                *target.cache_id.write().unwrap() = None;
                *target.cycle_frame_id.write().unwrap() = None;
            };
            put(std::sync::Arc::make_mut(&mut self.staged));
            if self.session_has_delta {
                put(&mut self.session_delta);
            } else {
                self.session_delta = fresh.clone();
                self.session_has_delta = true;
            }
            // Q-132: what the new values read is in the index before their
            // readers settle: on a cycle through a new name, the new value is a
            // reader of its readers and settles with them (as `restamp` finds it).
            if let Some(Some(index)) = &mut self.fast_state {
                for (p, k) in &new_keys {
                    let v = if p.is_empty() { fresh.data.get(k.as_str()) } else { fresh.local.get(k.as_str()) };
                    let mut reads = HashSet::new();
                    if let Some(v) = v {
                        collect_reads(v, &mut reads);
                    }
                    index.add(if p.is_empty() { "" } else { "~" }, k, &reads);
                }
            }
            // Q-128: the coordinates that read a new name read their effect
            // again, in the working set it is now in (what `restamp` gives
            // them; every other value reads nothing new).
            if !readers.is_empty() {
                let mut fresh_readers: Vec<(&'static str, String, Value)> = Vec::new();
                {
                    let mut rctx = crate::EvalContext::new_shared(self.root.clone())
                        .with_standard_root(self.standard_root.clone());
                    rctx.staged = Some(self.staged.clone());
                    for (p, k) in &readers {
                        let held = if p.is_empty() { self.staged.data.get(k) } else { self.staged.local.get(k) };
                        if let Some(v) = held {
                            let mut v = v.clone();
                            let _paused = crate::ReadsPaused::new();
                            refresh_thunk_effects(engine, &rctx, &mut v);
                            fresh_readers.push((p, k.clone(), v));
                        }
                    }
                }
                // The context is gone: the working set is not copied to be written.
                let staged = std::sync::Arc::make_mut(&mut self.staged);
                for (p, k, v) in fresh_readers {
                    if p.is_empty() {
                        staged.data.insert(k, v);
                    } else {
                        staged.local.insert(k, v);
                    }
                }
                *staged.cache_id.write().unwrap() = None;
                *staged.cycle_frame_id.write().unwrap() = None;
                // Q-129: the readers of these readers, and theirs, however
                // far (through the index; a reader on an axis that is not a
                // coordinate settles the whole working set).
                let changed: Vec<(u8, String)> =
                    readers.iter().map(|(p, k)| (if p.is_empty() { 0u8 } else { 5u8 }, k.clone())).collect();
                let touched = {
                    let Some(Some(index)) = &self.fast_state else { unreachable!() };
                    let ask = |n: &str| -> Option<Vec<(u8, String)>> {
                        if index.opaque.contains(n) {
                            return None;
                        }
                        Some(
                            index
                                .readers
                                .get(n)
                                .map(|rs| rs.iter().map(|(p, k)| (if p.is_empty() { 0u8 } else { 5u8 }, k.clone())).collect())
                                .unwrap_or_default(),
                        )
                    };
                    settle_labels(engine, &self.root, &self.standard_root, &mut self.staged, &changed, &ask)
                };
                let touched = match touched {
                    Some(t) => t,
                    None => {
                        let map = all_readers(&self.staged);
                        let ask = |n: &str| Some(map.get(n).cloned().unwrap_or_default());
                        settle_labels(engine, &self.root, &self.standard_root, &mut self.staged, &changed, &ask)
                            .unwrap_or_default()
                    }
                };
                let mut readers = readers.clone();
                let mut have: HashSet<(&'static str, String)> = readers.iter().cloned().collect();
                let mut others: Vec<(u8, String)> = Vec::new();
                for (a, k) in touched {
                    if a == 0 || a == 5 {
                        let r = (if a == 0 { "" } else { "~" }, k);
                        if have.insert(r.clone()) {
                            readers.push(r);
                        }
                    } else {
                        others.push((a, k));
                    }
                }
                // (An axis that is not a coordinate: what this session wrote follows it too.)
                // P2d (store form): the member keeps what it wrote (relabelled below).
                let _ = &others;
                // Q-098: what this session wrote holds the working set's value.
                if self.session_has_delta {
                    let mut rctx = crate::EvalContext::new_shared(self.root.clone())
                        .with_standard_root(self.standard_root.clone());
                    rctx.staged = Some(self.staged.clone());
                    refresh_combo_thunks(engine, &rctx, &mut self.session_delta);
                    *self.session_delta.cache_id.write().unwrap() = None;
                    *self.session_delta.cycle_frame_id.write().unwrap() = None;
                }
            }
            self.is_dirty = true;
            if let Some((s0, d0, h0)) = shadow {
                let slow = engine.unify_universe(Value::Combo((*s0).clone()), Value::Combo(incoming.clone()));
                let slow_delta = {
                    let landing = crate::LANDING.with(|c| c.replace(true));
                    let seat = crate::WriteSeat { root: self.root.clone(), staged: Some(s0.clone()) };
                    let d = if h0 { d0 } else { ComboVal::default() };
                    let r = crate::in_write(seat, || engine.unify_universe(Value::Combo(d), Value::Combo(incoming.clone())));
                    crate::LANDING.with(|c| c.set(landing));
                    r
                };
                let (Value::Combo(mut slow), Value::Combo(mut slow_delta)) = (slow, slow_delta) else {
                    panic!("Q-117 shadow: the meet is not a record for {:?}", incoming.data.keys().collect::<Vec<_>>());
                };
                let mut slow_arc = std::sync::Arc::new(std::mem::take(&mut slow));
                restamp(engine, &self.root, &self.standard_root, &mut slow_arc, Some(&mut slow_delta), None);
                let same = |fast: &ComboVal, slow: &ComboVal| {
                    // Not `==`: a NaN inside is never equal to itself.
                    slow.content_hash() == fast.content_hash()
                        && slow.data.keys().eq(fast.data.keys())
                        && slow.local.keys().eq(fast.local.keys())
                        && slow.effect == fast.effect
                        && slow.closed == fast.closed
                        && Value::Combo(slow.clone()).to_nlang(0) == Value::Combo(fast.clone()).to_nlang(0)
                };
                if !same(&self.staged, &slow_arc) || !same(&self.session_delta, &slow_delta) {
                    let show = |c: &ComboVal| Value::Combo(c.clone()).to_nlang(0).chars().take(300).collect::<String>();
                    panic!(
                        "Q-117 shadow: the in-place meet differs from unify_universe for {:?}\n fast {}\n slow {}\n fast delta {}\n slow delta {}",
                        incoming.data.keys().collect::<Vec<_>>(),
                        show(&self.staged), show(&slow_arc), show(&self.session_delta), show(&slow_delta)
                    );
                }
                if let Some(path) = std::env::var_os("OO_Q117_SHADOW").filter(|p| p != "1") {
                    use std::io::Write;
                    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                        let _ = writeln!(f, "hit");
                    }
                }
            }
            return Ok(());
        }
        self.fast_state = None;
        let landing = crate::LANDING.with(|c| c.replace(true));
        // Q-151: the field lands judged in the universe it is read in.
        let seat = crate::WriteSeat { root: self.root.clone(), staged: Some(self.staged.clone()) };
        let res = crate::in_write(seat, || {
            engine.unify_universe(Value::Combo((*self.staged).clone()), Value::Combo(incoming.clone()))
        });
        crate::LANDING.with(|c| c.set(landing));
        match res {
            Value::Combo(m) => {
                if let Some(d) = crate::unify::conflict_made(
                    &[&Value::Combo((*self.staged).clone()), &Value::Combo(incoming.clone())],
                    &Value::Combo(m.clone()),
                ) {
                    return Err(d);
                }
                self.note_session_incoming(engine, &incoming);
                self.staged = std::sync::Arc::new(m);
                self.fast_state = None;
                self.is_dirty = true;
                self.restamp_thunk_effects(engine);
                Ok(())
            }
            Value::Bottom(d) => Err(*d),
            _ => Err(crate::value::BottomDetail {
                cause: BottomCause::Conflict,
                ..Default::default()
            }),
        }
    }

    /// Top-level `@{expr}: v` uses the combo-literal rule for that one field
    /// and lands the resulting coordinates on the root.
    fn evolve_pattern_field(
        &mut self,
        engine: &Ouroboros,
        field: &Field,
        ctx: &mut EvalContext,
    ) -> std::result::Result<(), crate::value::BottomDetail> {
        let synthetic = Expr::new(
            ExprKind::Combo {
                fields: vec![field.clone()],
                relations: vec![],
                closed: false,
            },
            field.span,
        );
        let outer = crate::READ_WORLD.with(|c| c.replace(false));
        let built = engine.eval(&synthetic, ctx);
        let read = crate::READ_WORLD.with(|c| c.get());
        crate::READ_WORLD.with(|c| c.set(outer || read));
        // D110: a top-level pattern that read the universe (`@{ n }: …`) is
        // kept as what it says; dispatch forces `%pattern`, so the branch
        // reads the universe as it is when the root is applied.
        let built = match (built, &field.key) {
            (Value::Combo(mut c), FieldKey::Pattern(k)) if read && !self.answer_in_place => {
                if let Some(Value::Combo(mut rules)) = c.get_field("%rules").cloned() {
                    for (_, r) in rules.data.iter_mut() {
                        if let Value::Combo(rc) = r {
                            if rc.get_field("%pattern").is_some() {
                                rc.insert_field(
                                    "%pattern",
                                    Value::Thunk {
                                        expr: std::sync::Arc::new(k.clone()),
                                        closure: ctx.scopes.clone(),
                                        context: None,
                                        effect: engine.predict_effect(k, ctx),
                                    },
                                );
                                rc.cache_id = crate::value::default_cache_id();
                            }
                        }
                    }
                    rules.cache_id = crate::value::default_cache_id();
                    c.insert_field("%rules", Value::Combo(rules));
                    c.cache_id = crate::value::default_cache_id();
                }
                Value::Combo(c)
            }
            (other, _) => other,
        };
        let Value::Combo(incoming) = built else {
            return match built {
                Value::Bottom(d) => Err(*d),
                other => Err(crate::value::BottomDetail {
                    cause: BottomCause::Conflict,
                    message: Some(other.to_nlang(0)),
                    ..Default::default()
                }),
            };
        };
        let evolved_coords = incoming.field_keys();
        if !(self.pin_mode && engine.privilege.pin) {
            for c in &evolved_coords {
                let Some(root_val) = self
                    .root
                    .get_field(c)
                    .cloned()
                    .or_else(|| self.root.get_local_field(c).cloned())
                else {
                    continue;
                };
                let Some(val) = incoming.get_field(c).cloned() else {
                    continue;
                };
                if let (_, Some(mut d)) = self.clash_of(engine, root_val, val) {
                    let leaf = d.path.take().filter(|s| !s.is_empty());
                    d.path = Some(match leaf {
                        Some(p) if p == *c || p.starts_with(&format!("{c}.")) => p,
                        Some(p) => format!("{c}.{p}"),
                        None => c.clone(),
                    });
                    return Err(d);
                }
            }
        }
        if !evolved_coords.is_empty() {
            engine.invalidate_coords(&evolved_coords);
        }
        let discharged = engine.take_privileged_discharge();
        if !discharged.is_pure() {
            self.effect_pending = Some(
                self.effect_pending
                    .unwrap_or(crate::value::EffectTag::Pure)
                    .union(discharged),
            );
            self.session_effect_tags = self.session_effect_tags.union(discharged);
        }
        if self.pin_mode && engine.privilege.pin {
            self.pin_write(engine, &incoming, &evolved_coords)?;
            self.fast_state = None;
            self.is_dirty = true;
            self.pin_pending = true;
            for c in &evolved_coords {
                self.pin_coords.insert(c.clone());
                self.session_pin_coords.insert(c.clone());
                self.session_absorbs
                    .entry(c.clone())
                    .or_default()
                    .extend(self.injection_ids.iter().cloned());
            }
            self.restamp_thunk_effects(engine);
            return Ok(());
        }
        match engine.unify_universe(
            Value::Combo((*self.staged).clone()),
            Value::Combo(incoming.clone()),
        ) {
            Value::Combo(m) => {
                if let Some(d) = crate::unify::conflict_made(
                    &[&Value::Combo((*self.staged).clone()), &Value::Combo(incoming.clone())],
                    &Value::Combo(m.clone()),
                ) {
                    return Err(d);
                }
                self.note_session_incoming(engine, &incoming);
                self.staged = std::sync::Arc::new(m);
                self.fast_state = None;
                self.is_dirty = true;
                self.restamp_thunk_effects(engine);
                Ok(())
            }
            Value::Bottom(d) => Err(*d),
            _ => Err(crate::value::BottomDetail {
                cause: BottomCause::Conflict,
                ..Default::default()
            }),
        }
    }

    /// The clash two writes make; the fields of a spread that waits in a
    /// closed one are told in this universe (D144).
    fn clash_of(&self, engine: &Ouroboros, a: Value, b: Value) -> (Value, Option<crate::value::BottomDetail>) {
        let seat = crate::WriteSeat { root: self.root.clone(), staged: Some(self.staged.clone()) };
        let outer = crate::SPREAD_SEAT.with(|s| s.borrow_mut().replace(seat));
        let r = engine.meet_clash(a, b, &mut engine.eval_context());
        crate::SPREAD_SEAT.with(|s| *s.borrow_mut() = outer);
        r
    }

    /// Q-191 (I-437): the conflict a write makes at `c`, read in the met node
    /// as an observation of the universe after the write would read it.
    fn clash_when_met(
        &self,
        engine: &Ouroboros,
        c: &str,
        new: &Value,
        (held, whole): (&Value, bool),
        theirs: &Value,
        ours: &Value,
    ) -> Option<crate::value::BottomDetail> {
        let one = |v: &Value| {
            let mut r = ComboVal::default();
            r.insert_field(c, v.clone());
            Value::Combo(r)
        };
        // Both what is committed and what is staged are there: `held`, when
        // it is `whole`.
        let mut met = one(new);
        let layers = if whole { [Some(held), None] } else { [self.root.get_field(c), self.staged.get_field(c)] };
        for v in layers.into_iter().flatten() {
            let seat = crate::WriteSeat { root: self.root.clone(), staged: Some(self.staged.clone()) };
            met = crate::in_write(seat, || crate::bookkeeping(|| engine.unify_universe(one(v), met)));
        }
        let met = match met {
            Value::Combo(m) => m,
            Value::Bottom(d) => return Some(*d),
            _ => return None,
        };
        let met = met.get_field(c).cloned()?;
        let mut staged = (*self.staged).clone();
        staged.insert_field(c, met.clone());
        *staged.cache_id.write().unwrap() = None;
        *staged.cycle_frame_id.write().unwrap() = None;
        let staged = std::sync::Arc::new(staged);
        let mut ctx = self.write_frame(engine);
        ctx.staged = Some(staged.clone());
        ctx.memo_enabled = false;
        // An effect not done yet reads `_`: what only it can tell is the commit's.
        let seat = crate::WriteSeat { root: self.root.clone(), staged: Some(staged) };
        let read = crate::in_write(seat, || crate::bookkeeping(|| engine.force_each_cell(met, &mut ctx)));
        if let Some(path) = undeclared(theirs, ours, &read) {
            return Some(crate::value::BottomDetail {
                cause: BottomCause::MissingKey,
                path: Some(path.join(".")).filter(|p| !p.is_empty()),
                ..Default::default()
            });
        }
        crate::unify::conflict_made_in(&[&read_as_written(held, theirs), &fields_written(ours)], &read, true)
            .filter(|d| matches!(d.cause, BottomCause::Conflict | BottomCause::MissingKey))
    }

    /// Flatten a top-level `...X` into staged with the same laws Combo
    /// construction already applies (intersect on collision, private
    /// exclusion, Top no-op, ⊥ collapse). Nested spread is untouched.
    fn evolve_spread(
        &mut self,
        engine: &Ouroboros,
        field: &Field,
        mut ctx: EvalContext,
    ) -> std::result::Result<(), crate::value::BottomDetail> {
        let te = engine.predict_effect(&field.value, &mut ctx);
        let mut holder = ComboVal::default();
        holder.pending_spreads.push(Value::Thunk {
            expr: std::sync::Arc::new(field.value.clone()),
            closure: ctx.scopes.clone(),
            context: ctx.context_value.clone(),
            effect: te,
        });
        let outer = crate::READ_WORLD.with(|c| c.replace(false));
        let outer_spread = crate::ROOT_SPREAD.with(|c| c.replace(true));
        let expanded = engine.expand_combo_pending(holder, &mut ctx);
        crate::ROOT_SPREAD.with(|c| c.set(outer_spread));
        let read = crate::READ_WORLD.with(|c| c.get());
        crate::READ_WORLD.with(|c| c.set(outer || read));
        // D110: `...s` that read the universe lands each field as a reading
        // of the source (`j` as `s.j`), so a later narrowing of `s` is seen.
        let source = match &field.value.kind {
            ExprKind::Spread(inner) => &inner.kind,
            other => other,
        };
        let source_path = match source {
            ExprKind::Path(p) if read && !self.answer_in_place => Some(p.clone()),
            _ => None,
        };
        // D112: a spread of a universe name is a row of the root.
        let row = source_path
            .as_ref()
            .map(|p| Expr::new(ExprKind::Path(p.clone()), field.value.span).to_nlang(0));
        let frames = ctx.scopes.clone();
        let recipe_of = |k: &str| -> Option<Value> {
            let p = source_path.as_ref()?;
            // ACCEPTANCE REPAIR (Q-091 R-2): a field on another axis (`/f`,
            // `%m`, `@U`) is read through the same path segment; only the
            // name after its axis must be a plain name.
            let bare = k.strip_prefix(['/', '%', '@']).unwrap_or(k);
            if bare.is_empty() || !bare.chars().all(|ch| ch.is_alphanumeric() || ch == '_') {
                return None;
            }
            let mut q = p.clone();
            q.segments.push(k.to_string());
            let e = Expr::new(ExprKind::Path(q), field.value.span);
            Some(Value::Thunk {
                expr: std::sync::Arc::new(e),
                closure: frames.clone(),
                context: None,
                effect: crate::value::EffectTag::Pure,
            })
        };
        // D112: a spread lands only what is not yet its reading, so writing
        // `...c` again, or landing a row again, leaves the root as it was.
        let mut all_held = false;
        let expanded = match expanded {
            Value::Combo(mut incoming) => {
                let spelled = |v: &Value| match v {
                    Value::Thunk { expr, .. } => Some(expr.to_nlang(0)),
                    _ => None,
                };
                let before = incoming.field_keys().len();
                for k in incoming.field_keys() {
                    let reading = recipe_of(&k).as_ref().and_then(spelled);
                    let held = self
                        .staged
                        .get_field(&k)
                        .or_else(|| self.root.get_field(&k))
                        .and_then(spelled);
                    if reading.is_some() && reading == held {
                        incoming.remove_field(&k);
                        continue;
                    }
                    // R-1: landing a row again over a key that already holds
                    // something else (an answer the spread met, a pinned
                    // value, a horizon) checks agreement and lands nothing.
                    // R-2: the check reads the universe (a reading of another
                    // coordinate is forced where that coordinate is), and a
                    // disagreement is refused here, by key.
                    if self.relanding {
                        let present = self.staged.get_field(&k).or_else(|| self.root.get_field(&k)).cloned();
                        if let (Some(p), Some(v)) = (present, incoming.get_field(&k).cloned()) {
                            let both_there = !matches!(p, Value::Bottom(_)) && !matches!(v, Value::Bottom(_));
                            let clash = both_there && {
                                let m = engine.unify_unmetered(p.clone(), v.clone(), &mut ctx);
                                crate::unify::conflict_made(&[&p, &v], &m).is_some()
                            };
                            if clash {
                                return Err(crate::value::BottomDetail {
                                    cause: BottomCause::Conflict,
                                    path: Some(k.clone()),
                                    ..Default::default()
                                });
                            }
                            incoming.remove_field(&k);
                        }
                    }
                }
                if self.relanding {
                    incoming.local.clear();
                }
                all_held = before > 0
                    && incoming.field_keys().is_empty()
                    && (self.relanding || incoming.local.is_empty());
                if self.relanding && incoming.field_keys().is_empty() {
                    return Ok(());
                }
                Value::Combo(incoming)
            }
            _ if self.relanding => return Ok(()),
            other => other,
        };
        if let Some(r) = row.as_ref().filter(|_| !self.relanding) {
            if !self.staged.spread_rows.contains(r) && !self.root.spread_rows.contains(r) {
                let mut only = ComboVal::default();
                only.spread_rows.insert(r.clone());
                self.note_session_incoming(engine, &only);
                std::sync::Arc::make_mut(&mut self.staged).spread_rows.insert(r.clone());
                self.fast_state = None;
                self.is_dirty = true;
            }
        }
        if all_held {
            return Ok(());
        }
        match expanded {
            Value::Combo(incoming)
                if incoming.field_keys().is_empty()
                    && incoming.local.is_empty()
                    && incoming.pending_spreads.is_empty() =>
            {
                // Nothing landed: the source may be defined later.
                self.deferred_spreads.push(field.clone());
                Ok(())
            }
            Value::Combo(incoming) => {
                let evolved_coords: Vec<String> = incoming.field_keys();
                if !evolved_coords.is_empty() {
                    engine.invalidate_coords(&evolved_coords);
                }
                let discharged = engine.take_privileged_discharge();
                if !discharged.is_pure() {
                    self.effect_pending = Some(
                        self.effect_pending
                            .unwrap_or(crate::value::EffectTag::Pure)
                            .union(discharged),
                    );
                    self.session_effect_tags = self.session_effect_tags.union(discharged);
                }
                if self.pin_mode && engine.privilege.pin {
                    self.pin_write(engine, &incoming, &evolved_coords)?;
                    self.fast_state = None;
                    self.is_dirty = true;
                    self.pin_pending = true;
                    for c in &evolved_coords {
                        self.pin_coords.insert(c.clone());
                        self.session_pin_coords.insert(c.clone());
                        self.session_absorbs
                            .entry(c.clone())
                            .or_default()
                            .extend(self.injection_ids.iter().cloned());
                    }
                    self.restamp_thunk_effects(engine);
                    return Ok(());
                }
                // Same field lattice as Combo construction / expand_combo_pending:
                // a colliding key is the meet (⊥ when they disagree). Must not
                // unify the whole staged combo — that path promotes a field
                // clash to Evolution Conflict and drops every other member.
                // A spread at the top is its fields written there: a key
                // that meets to ⊥ is refused like `j: 7` then `j: 5`, and
                // nothing lands.
                // Root coordinates evolve monotonically (G2-S), as for a
                // field written at the top.
                if !(self.pin_mode && engine.privilege.pin) {
                    for (k, v) in incoming.fields() {
                        if let Some(root_val) = self.root.get_field(&k).cloned() {
                            // D110: judged where the universe is visible; a
                            // held reading reads what it reads, not `_`.
                            let m = engine.unify_unmetered(root_val.clone(), v.clone(), &mut ctx);
                            if let Some(mut d) = crate::unify::conflict_made(&[&root_val, &v], &m) {
                                let leaf = d.path.take().filter(|s| !s.is_empty());
                                d.path = Some(match leaf {
                                    Some(p) if p == k || p.starts_with(&format!("{k}.")) => p,
                                    Some(p) => format!("{k}.{p}"),
                                    None => k.clone(),
                                });
                                return Err(d);
                            }
                        }
                    }
                }
                let mut next = (*self.staged).clone();
                let clash = |existing: &Value, v: &Value, merged: &Value| {
                    !matches!(existing, Value::Bottom(_))
                        && !matches!(v, Value::Bottom(_))
                        && crate::unify::conflict_made(&[existing, v], merged).is_some()
                };
                for (k, v) in incoming.fields() {
                    if let Some(existing) = next.get_field(&k).cloned() {
                        let merged = engine.unify_unmetered(existing.clone(), v.clone(), &mut ctx);
                        if clash(&existing, &v, &merged) {
                            return Err(crate::value::BottomDetail {
                                cause: BottomCause::Conflict,
                                path: Some(k.clone()),
                                ..Default::default()
                            });
                        }
                        next.insert_field(&k, merged);
                    } else {
                        let landed = if v.effect().is_pure() {
                            recipe_of(&k).unwrap_or(v)
                        } else {
                            v
                        };
                        next.insert_field(&k, landed);
                    }
                }
                for (k, v) in incoming.local_fields() {
                    let bare = k.trim().trim_start_matches('~').to_string();
                    if let Some(existing) = next.local.get(&bare).cloned() {
                        let merged = engine.unify_internal(existing.clone(), v.clone(), &mut ctx);
                        if clash(&existing, &v, &merged) {
                            return Err(crate::value::BottomDetail {
                                cause: BottomCause::Conflict,
                                path: Some(k.clone()),
                                ..Default::default()
                            });
                        }
                        next.local.insert(bare, merged);
                    } else {
                        next.local.insert(bare, v);
                    }
                }
                // P2d (store form): the member holds what the spread landed.
                let mut own = incoming.clone();
                for (k, v) in incoming.fields() {
                    if self.staged.get_field(&k).is_none() && v.effect().is_pure() {
                        if let Some(r) = recipe_of(&k) {
                            own.insert_field(&k, r);
                        }
                    }
                }
                self.note_session_incoming(engine, &own);
                self.staged = std::sync::Arc::new(next);
                self.fast_state = None;
                if !self.staged.closed {
                    let e = self.staged.effect.union(incoming.effect);
                    std::sync::Arc::make_mut(&mut self.staged).effect = e;
                }
                std::sync::Arc::make_mut(&mut self.staged).pending_spreads.extend(incoming.pending_spreads);
                self.fast_state = None;
                self.is_dirty = true;
                self.restamp_thunk_effects(engine);
                Ok(())
            }
            Value::Bottom(d) => Err(*d),
            // Nested blur-spread absorbs the target combo. Staged is a
            // ComboVal face, not a Blur; absorbing the universe would be a
            // new lookup/overlay rule. Collision, not overwrite.
            Value::Blur(_) => Err(crate::value::BottomDetail {
                cause: BottomCause::Conflict,
                ..Default::default()
            }),
            _ => {
                self.is_dirty = true;
                Ok(())
            }
        }
    }

    /// Spreads written inside staged fields land while every field of this
    /// session is staged. Pending spreads are not stored on a member, and a
    /// source may be written after the field that spreads it.
    fn land_staged_spreads(&mut self, engine: &Ouroboros) {
        let pending = |v: &Value| matches!(v, Value::Combo(c) if !c.pending_spreads.is_empty());
        if !self.staged.all_fields_iter().any(|(_, v)| pending(&v))
            && !self.staged.local.values().any(pending)
        {
            return;
        }
        let mut ctx = crate::EvalContext::new_shared(self.root.clone())
            .with_standard_root(self.standard_root.clone());
        ctx.staged = Some(self.staged.clone());
        ctx.memo_enabled = false;
        ctx.root_is_short = true;
        let mut next = (*self.staged).clone();
        for (k, v) in self.staged.all_fields_iter() {
            if let Value::Combo(c) = v {
                if c.pending_spreads.iter().any(|v| !crate::unify::spread_reads_a_name(v)) {
                    let landed = engine.land_written_spreads(c, &mut ctx);
                    next.insert_field(&k, landed);
                }
            }
        }
        for (k, v) in self.staged.local.clone() {
            if let Value::Combo(c) = v {
                if c.pending_spreads.iter().any(|v| !crate::unify::spread_reads_a_name(v)) {
                    let landed = engine.land_written_spreads(c, &mut ctx);
                    next.local.insert(k, landed);
                }
            }
        }
        self.staged = std::sync::Arc::new(next);
        self.fast_state = None;
        self.restamp_thunk_effects(engine);
    }

    /// P2d (store form): a spread this evolve wrote lands in its member as
    /// it lands in the working set: a pending spread has no stored form.
    fn land_delta_spreads(&mut self, engine: &Ouroboros) {
        if !self.session_has_delta {
            return;
        }
        let pending = |v: &Value| matches!(v, Value::Combo(c) if !c.pending_spreads.is_empty());
        if !self.session_delta.all_fields_iter().any(|(_, v)| pending(&v))
            && !self.session_delta.local.values().any(pending)
        {
            return;
        }
        let mut ctx = crate::EvalContext::new_shared(self.root.clone())
            .with_standard_root(self.standard_root.clone());
        ctx.staged = Some(self.staged.clone());
        ctx.memo_enabled = false;
        ctx.root_is_short = true;
        let mut next = self.session_delta.clone();
        for (k, v) in self.session_delta.all_fields_iter() {
            if let Value::Combo(c) = v {
                if c.pending_spreads.iter().any(|v| !crate::unify::spread_reads_a_name(v)) {
                    let landed = engine.land_written_spreads(c, &mut ctx);
                    next.insert_field(&k, landed);
                }
            }
        }
        for (k, v) in self.session_delta.local.clone() {
            if let Value::Combo(c) = v {
                if c.pending_spreads.iter().any(|v| !crate::unify::spread_reads_a_name(v)) {
                    let landed = engine.land_written_spreads(c, &mut ctx);
                    next.local.insert(k, landed);
                }
            }
        }
        refresh_combo_thunks(engine, &ctx, &mut next);
        self.session_delta = next;
    }

    fn restamp_thunk_effects(&mut self, engine: &Ouroboros) {
        self.relabel(engine);
    }

    /// Q-127: refresh the working set's labels from the working set.
    pub fn relabel(&mut self, engine: &Ouroboros) {
        crate::bump_world();
        self.fast_state = None;
        let delta = if self.session_has_delta { Some(&mut self.session_delta) } else { None };
        let pin = Some(&self.session_pin_coords);
        restamp(engine, &self.root, &self.standard_root, &mut self.staged, delta, pin);
    }

    /// D112: a root's spread rows read the universe every time. After an
    /// evolve, land each row again: fields the source gained, or a source
    /// that arrived, land as readings; a clash is refused here, by key.
    /// Q-122: the coordinates whose reading is ⊥ in the universe this
    /// session would commit — the root met with the working set. Every
    /// shape a reader reads counts, not only the cells already stored as ⊥:
    /// a kept recipe, a list element, a field read in its node. Nothing that
    /// carries an effect is forced (evolve observes nothing, D46 ②).
    pub fn bottoms_as_read(&self, engine: &Ouroboros) -> BottomsRead {
        self.bottoms_read(engine, false)
    }

    /// Q-187 R-3: the same before a write, the readers of an effect's stored
    /// answer included: one that reads ⊥ already is not made ⊥ by the write.
    pub fn bottoms_before(&self, engine: &Ouroboros) -> BottomsRead {
        self.bottoms_read(engine, true)
    }

    fn bottoms_read(&self, engine: &Ouroboros, labelled: bool) -> BottomsRead {
        let mut staged = (*self.staged).clone();
        staged.remove_field("~%Config");
        // A pinned coordinate overwrites the root as the commit will
        // (`pin_commit_merge`); every other coordinate meets it.
        let mut view = if self.pin_leaves.is_empty() {
            match engine.unify_universe_in_write((*self.root).clone(), staged) {
                Value::Combo(m) => m,
                _ => return Default::default(),
            }
        } else {
            match Self::pin_commit_merge(engine, &self.root, &staged, &self.pin_leaves) {
                Some(m) => m,
                None => return Default::default(),
            }
        };
        for t in &self.read_mask {
            view.remove_field(t);
            view.remove_field(&format!("/{t}"));
        }
        read_bottoms_with(engine, &view, &self.standard_root, true, labelled).pairs
    }

    /// Q-122 (`SPEC_10` §2.3.1 D110 款「存語法不得讓衝突晚到」, Q-105 款「它做
    /// 出的相撞在演化時拒」; §2.2.1): a write that makes a definition it does
    /// not write read ⊥ is refused where the ⊥ falls. `before` is
    /// `bottoms_as_read` before the write's fields landed. What the write
    /// writes itself is judged as before (one definition that reads ⊥ is the
    /// writer's, D56); two of its definitions of one coordinate that meet to
    /// ⊥ are two writes, as `r: 5` and `r: 7` in one file are. A spread or a
    /// table row keeps its own rules (D111／D112, the table's rows).
    pub fn late_bottom(
        &self,
        engine: &Ouroboros,
        before: &BottomsRead,
        fields: &[Field],
    ) -> Option<crate::value::BottomDetail> {
        // `#pin` overwrites the coordinates it pins (SPEC_08 §6.2, SPEC_10
        // §2.2.3 特權座標); a definition it does not pin is judged as any
        // other write's would be.
        let after = self.bottoms_as_read(engine);
        let mut written: Vec<String> = Vec::new();
        let mut own_rules: Vec<String> = Vec::new();
        for f in fields {
            let mut mine = Vec::new();
            if is_spread_field(f) {
                // A spread at the root: a literal's keys are this write's
                // own; a name's keys come from the universe, and what they
                // make read ⊥ elsewhere is late like any other name.
                if let ExprKind::Spread(inner) = &f.value.kind {
                    if matches!(inner.kind, ExprKind::Combo { .. }) {
                        written_paths("", inner, &mut mine, &mut own_rules);
                    }
                }
            } else if let Some(at) = key_path(&f.key) {
                written_paths(&at, &f.value, &mut mine, &mut own_rules);
            } else {
                // A table row at the root keeps the table's own rules.
                own_rules.push(String::new());
            }
            mine.sort();
            mine.dedup();
            written.extend(mine);
        }
        let covers = |p: &str, c: &str| p.is_empty() || c == p || c.starts_with(&format!("{p}."));
        // A coordinate's prefixes, itself and the root included.
        fn prefixes(c: &str) -> impl Iterator<Item = &str> {
            std::iter::once("").chain(c.match_indices('.').map(move |(i, _)| &c[..i])).chain((!c.is_empty()).then_some(c))
        }
        let mut times: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for p in &written {
            *times.entry(p.as_str()).or_default() += 1;
        }
        let rules: std::collections::HashSet<&str> = own_rules.iter().map(|p| p.as_str()).collect();
        // coordinates some written coordinate reaches past
        let mut inside: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for p in written.iter().chain(own_rules.iter()) {
            inside.extend(prefixes(p).filter(|q| *q != p.as_str()));
        }
        // D132: a cell that reads a bottom it did not read before; the
        // coordinate it is read at says whose write it is.
        after.each_fresh(before, |cell, t, u| {
            // The coordinate starts with the cell's own; it is built only as
            // far as a written coordinate reaches past it.
            let c = after.coordinate_within(t, u, |at| inside.contains(at));
            let c = &c;
            if prefixes(c).any(|q| rules.contains(q)) {
                return None;
            }
            if prefixes(c).map(|q| times.get(q).copied().unwrap_or(0)).sum::<usize>() == 1 {
                return None;
            }
            // A table's row is the key it matches: a write under a node with
            // a table writes that table's branch (D117 Q2), as before.
            if let Some(i) = c.find("%rules") {
                let node = c[..i].trim_end_matches('.');
                if written.iter().any(|p| covers(node, p)) {
                    return None;
                }
            }
            let _ = cell;
            Some(crate::value::BottomDetail {
                cause: BottomCause::Conflict,
                path: Some(after.coordinate(t, u)),
                ..Default::default()
            })
        })
    }

    /// Q-134: whether [`Self::land_root_spreads`] has a row to land.
    pub fn has_root_spreads(&self) -> bool {
        !self.root.spread_rows.is_empty() || !self.staged.spread_rows.is_empty()
    }

    pub fn land_root_spreads(
        &mut self,
        engine: &Ouroboros,
    ) -> std::result::Result<(), crate::value::BottomDetail> {
        let rows: Vec<String> = self
            .root
            .spread_rows
            .union(&self.staged.spread_rows)
            .cloned()
            .collect();
        if rows.is_empty() {
            return Ok(());
        }
        self.relanding = true;
        let mut out = Ok(());
        for row in rows {
            let Ok(program) = nlang_parser::parse_program(&format!("...{row}")) else {
                continue;
            };
            for f in &program.fields {
                if let Err(e) = self.evolve_field(engine, f) {
                    out = Err(e);
                    break;
                }
            }
            if out.is_err() {
                break;
            }
        }
        self.relanding = false;
        out
    }

    fn unlink_legacy_staged(base_dir: &std::path::Path) -> Result<()> {
        Self::remove_durable(&base_dir.join(".oo").join("staged"))
    }

    /// Delete a durable file this command has already read. `NotFound` means
    /// it is already gone. Any other host error is the delete not landing.
    fn remove_durable(path: &std::path::Path) -> Result<()> {
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(anyhow::anyhow!(
                "cannot write {}: {}",
                path.display(),
                crate::operator_io_reason(&e)
            )),
        }
    }

    /// Put `HEAD` back where it was before this commit's `set_head`.
    fn restore_head(
        engine: &Ouroboros,
        base_dir: &std::path::Path,
        previous: Option<&ContentHash>,
    ) -> Result<()> {
        match previous {
            Some(h) => engine.store.set_head(base_dir, h),
            None => Self::remove_durable(&base_dir.join(".oo").join("HEAD")),
        }
    }

    /// Members whose meet with HEAD's root moves the position. The others
    /// are already held: recorded on `held_sources`, omitted from the fold.
    /// Same comparison as D80 ②, per member, with an empty working set on
    /// one side. No sole-tip shortcut: a reader decides by HEAD.
    fn proposals_at(
        &mut self,
        engine: &Ouroboros,
        base_dir: &std::path::Path,
        injections: Vec<crate::injections::Injection>,
    ) -> Result<Vec<crate::injections::Injection>> {
        self.held_sources.clear();
        self.held_committable.clear();
        if injections.is_empty() {
            return Ok(injections);
        }
        let root = Self::root_now(engine, base_dir)?;
        let head = Self::head_root_and_standard(engine, base_dir)?;
        // Q-092: "HEAD already holds it" is the same meet as the commit's;
        // a recipe on either side stays a recipe there too.
        let at_head = engine
            .unify_universe(
                Value::Combo(root.clone()),
                Value::Combo(ComboVal::default()),
            )
            .content_hash();
        let mut kept = Vec::with_capacity(injections.len());
        for injection in injections {
            let held = match &head {
                Some((root, standard)) if !injection.pin_coords.is_empty() => {
                    !Self::pin_moves(engine, root, standard, &injection.combo, &injection.pin_coords)
                }
                _ => {
                    let met = engine.unify_universe_in_write(root.clone(), injection.combo.clone());
                    met.content_hash() == at_head
                        // Q-187: or what the commit would store is HEAD's (only
                        // when HEAD has every key the member writes).
                        || match (&head, met) {
                            (Some((hroot, standard)), Value::Combo(m)) if !writes_a_new_key(&root, &injection.combo) => {
                                let a = Self::stored_as(engine, hroot, standard, m);
                                let b = Self::stored_as(engine, hroot, standard, root.clone());
                                a.is_some() && a == b
                            }
                            _ => false,
                        }
                }
            };
            if held {
                self.held_sources.push(injection.source);
                if injection_has_committable_content(engine, &injection.combo) {
                    self.held_committable.push((injection.combo, injection.pin_coords));
                }
            } else {
                kept.push(injection);
            }
        }
        Ok(kept)
    }

    /// Held members that are committable content. Empty when every held
    /// member is `v: _` or `~%Config` only.
    pub fn held_committable(&self) -> &[(ComboVal, std::collections::BTreeSet<String>)] {
        &self.held_committable
    }

    /// `Some(head)` when every combo meets HEAD's root at the same position
    /// as an empty working set (D84 (i)) and HEAD can be read. `Ok(None)`
    /// when one of them moves that position, or there is no HEAD. A read
    /// error is not a negative answer.
    pub fn head_if_it_holds(
        engine: &Ouroboros,
        base_dir: &std::path::Path,
        combos: &[(ComboVal, std::collections::BTreeSet<String>)],
    ) -> Result<Option<ContentHash>> {
        if combos.is_empty() {
            return Ok(None);
        }
        let root = Self::root_now(engine, base_dir)?;
        let head = Self::head_root_and_standard(engine, base_dir)?;
        let at_head = engine
            .unify(
                Value::Combo(root.clone()),
                Value::Combo(ComboVal::default()),
            )
            .content_hash();
        for (combo, pin_coords) in combos {
            // D84 (i): a member that pins is held when the root the commit
            // would store is HEAD's (Q-123).
            let held = match &head {
                Some((root, standard)) if !pin_coords.is_empty() => {
                    !Self::pin_moves(engine, root, standard, combo, pin_coords)
                }
                _ => {
                    engine
                        .unify(
                            Value::Combo(root.clone()),
                            Value::Combo(combo.clone()),
                        )
                        .content_hash()
                        == at_head
                }
            };
            if !held {
                return Ok(None);
            }
        }
        Ok(engine.store.get_head(base_dir)?)
    }

    /// Q-187: the root a commit of `m` would store, judged as bookkeeping
    /// (as `pin_moves` observes); `None` when storing it would do an effect.
    fn stored_as(engine: &Ouroboros, head_root: &ComboVal, standard: &ComboVal, m: ComboVal) -> Option<ContentHash> {
        let mut ctx = crate::EvalContext::new(m.clone()).with_standard_root(standard.clone());
        ctx.memo_enabled = false;
        ctx.root_is_short = true;
        ctx.preserve_refs = true;
        let skipped = crate::EFFECTS_SKIPPED.with(|c| c.get());
        let judging = crate::JUDGING.with(|c| c.replace(true));
        let out = crate::bookkeeping(|| engine.project_for_commit(Value::Combo(m), Some(&Value::Combo(head_root.clone())), &mut ctx));
        crate::JUDGING.with(|c| c.set(judging));
        let would = crate::EFFECTS_SKIPPED.with(|c| c.get()) != skipped;
        crate::EFFECTS_SKIPPED.with(|c| c.set(skipped));
        if would {
            return None;
        }
        match out {
            Value::Combo(r) => match crate::dispatch::canonical_bodies(Value::Combo(r)) {
                v @ Value::Combo(_) => Some(v.content_hash()),
                _ => None,
            },
            _ => None,
        }
    }

    /// HEAD's commit root and the standard root it was committed with.
    /// `None` when there is no HEAD.
    fn head_root_and_standard(
        engine: &Ouroboros,
        base_dir: &std::path::Path,
    ) -> Result<Option<(ComboVal, ComboVal)>> {
        match engine.store.get_head(base_dir)? {
            Some(head) => {
                let (_addr, commit) = engine.store.open_commit(&head)?;
                let root = engine.store.get_root(&commit.root, &engine.standard_roots)?;
                Ok(Some((root, standard_for_root(engine, &commit.root)?)))
            }
            None => Ok(None),
        }
    }

    /// D84 (i) 「不移動位置」 for a member that pins (Q-123): the position a
    /// pin puts the universe at is the root the commit would store — the
    /// overwrite (`pin_commit_merge`), observed as the commit observes it
    /// (`project_for_commit`, `canonical_bodies`) — not the meet. A pin over
    /// ⊥, over a narrower value, or over a record with more fields moves it;
    /// a pin of what HEAD stores does not.
    fn pin_moves(
        engine: &Ouroboros,
        root: &ComboVal,
        standard: &ComboVal,
        combo: &ComboVal,
        pin_coords: &std::collections::BTreeSet<String>,
    ) -> bool {
        // Q-139: judging whether a member is already held is bookkeeping
        // (Q-126): it does no effect. A pin whose overwrite would do one is
        // a proposal; the commit observes it, once.
        let observed = |m: ComboVal| -> Option<ContentHash> {
            let mut ctx = crate::EvalContext::new(m.clone()).with_standard_root(standard.clone());
            ctx.memo_enabled = false;
            ctx.root_is_short = true;
            ctx.preserve_refs = true;
            let skipped = crate::EFFECTS_SKIPPED.with(|c| c.get());
            let judging = crate::JUDGING.with(|c| c.replace(true));
            let out = crate::bookkeeping(|| engine.project_for_commit(Value::Combo(m), Some(&Value::Combo(root.clone())), &mut ctx));
            crate::JUDGING.with(|c| c.set(judging));
            let would = crate::EFFECTS_SKIPPED.with(|c| c.get()) != skipped;
            crate::EFFECTS_SKIPPED.with(|c| c.set(skipped));
            if would {
                return None;
            }
            match out {
                Value::Combo(r) => match crate::dispatch::canonical_bodies(Value::Combo(r)) {
                    v @ Value::Combo(_) => Some(v.content_hash()),
                    _ => None,
                },
                _ => None,
            }
        };
        let leaves = pin_leaves(engine, combo, pin_coords);
        let Some(merged) = Self::pin_commit_merge(engine, root, combo, &leaves) else {
            return true;
        };
        // D128: HEAD's side goes through the same leaf writes, with its own
        // values — a record written into is held as a met node on both
        // sides, so only what the pin writes can differ.
        let held = overwrite_leaves(engine, root, root, &leaves);
        match (observed(merged), observed(held)) {
            (Some(a), Some(b)) => a != b,
            _ => true,
        }
    }

    /// HEAD's commit root. No HEAD is the empty combo (there is no point).
    fn root_now(engine: &Ouroboros, base_dir: &std::path::Path) -> Result<ComboVal> {
        match engine.store.get_head(base_dir)? {
            Some(head) => {
                let (_addr, commit) = engine.store.open_commit(&head)?;
                engine.store.get_root(&commit.root, &engine.standard_roots)
            }
            None => Ok(ComboVal::default()),
        }
    }

    /// Whether `status` would list this session on a workspace with no
    /// HEAD and no prior members (D92). That is `proposals_at`'s comparison
    /// against an empty root, then the same `is_dirty` rule `load_staged`
    /// uses. A delta already at that position (`v: _`) is held, not listed.
    /// No delta means there is nothing to list.
    pub fn session_would_be_listed(&self, engine: &Ouroboros) -> bool {
        if !self.session_has_delta {
            return false;
        }
        let root = ComboVal::default();
        let at_head = engine
            .unify(
                Value::Combo(root.clone()),
                Value::Combo(ComboVal::default()),
            )
            .content_hash();
        let at = engine
            .unify(
                Value::Combo(root),
                Value::Combo(self.session_delta.clone()),
            )
            .content_hash();
        if at == at_head {
            return false;
        }
        match crate::injections::fold(
            engine,
            [crate::injections::Injection {
                id: String::new(),
                source: std::path::PathBuf::new(),
                combo: self.session_delta.clone(),
                pin_coords: self.session_pin_coords.clone(),
                absorbs: self.session_absorbs.clone(),
                effect_tags: self.session_effect_tags,
            }],
        ) {
            Ok(combo) => {
                staged_has_committable_content(&combo) || combo.get_field("~%Config").is_some()
            }
            Err(_) => true,
        }
    }

    /// D80 ②: both sides use the HEAD that exists now. `before` is the
    /// working set this injection read; `after` is the working set it
    /// leaves. T's recorded point is not an input. Two or more tips, or
    /// none, are not this comparison — the caller mints.
    fn injection_positions_equal(
        engine: &Ouroboros,
        base_dir: &std::path::Path,
        before: &ComboVal,
        after: &ComboVal,
    ) -> Result<bool> {
        if crate::savepoint::sole_tip(base_dir)?.is_none() {
            return Ok(false);
        }
        let root = Self::root_now(engine, base_dir)?;
        // Q-148: judging the position is bookkeeping; it does no effect.
        let before_at = crate::bookkeeping(|| engine.unify(Value::Combo(root.clone()), Value::Combo(before.clone())))
            .content_hash();
        let after_at = crate::bookkeeping(|| engine.unify(Value::Combo(root), Value::Combo(after.clone())))
            .content_hash();
        Ok(before_at == after_at)
    }

    fn refuse_lost_context(engine: &Ouroboros, base_dir: &std::path::Path) -> Result<()> {
        // The file is the point. `self.head` is still the previous point
        // while `commit` restages `~%Config`, and by then this commit's own
        // `commit:` note is already on disk.
        if engine.store.get_head(base_dir)?.is_none()
            && crate::savepoint::records_a_commit(base_dir)?
        {
            anyhow::bail!("{}", crate::savepoint::LOST_CONTEXT);
        }
        Ok(())
    }

    pub fn save_staged(
        &mut self,
        engine: &Ouroboros,
        base_dir: &std::path::Path,
        before: &ComboVal,
    ) -> Result<()> {
        // Before blur partials or the injection. A lost point is not a
        // place to stage.
        Self::refuse_lost_context(engine, base_dir)?;
        let declaration = crate::storage::read_layout_declaration(base_dir)?;
        let current = crate::storage::layout_has_layout5_frames(&declaration);
        if !self.session_pin_coords.is_empty()
            && !crate::storage::layout_writes_pin_frame(&declaration)
        {
            anyhow::bail!(
                "this store declares {declaration}; pinned injections require layout=4. \
                 Run `oo migrate --grant migrate` before evolving with --pin"
            );
        }
        // D60: `effect_tags` is only declared on the current layout. Refuse
        // before any member (or blur partial) is written.
        if !self.session_effect_tags.is_pure() && !current {
            anyhow::bail!(
                "this store declares {declaration}; a discharged injection cannot \
                 land until the layout is current. Run `oo migrate --grant migrate`"
            );
        }
        // O42 11.6.1 (i): write blur partial bodies into CAS before the
        // injection drops them (partial is CAID-only on disk). Uncommitted
        // bodies are unreachable after the next commit of a different root
        // and are local-GC fodder — same class as auto-cleared adverts.
        // D112: a spread row has no form below encoding 7.
        if !self.session_delta.spread_rows.is_empty()
            && engine.store.encoding_version() < crate::storage::SPREAD_ROW_ENCODING
        {
            let row = self.session_delta.spread_rows.iter().next().cloned().unwrap_or_default();
            anyhow::bail!(
                "this store declares encoding={}; a spread of a universe name at the top \
                 (`...{row}`) is kept as a row of the root, which needs encoding={}. \
                 Run `oo migrate --grant migrate`",
                engine.store.encoding_version(),
                crate::storage::SPREAD_ROW_ENCODING
            );
        }
        // D116: a complement has no form below encoding 10. Refuse before
        // the member is written.
        engine
            .store
            .refuse_complement(&Value::Combo(self.session_delta.clone()))?;
        // Q-185: no write into a store declaring less than the store form.
        engine.store.refuse_before_store_form()?;
        // Land spreads before the member is written: pending spreads do not
        // travel in the working set.
        self.land_staged_spreads(engine);
        self.land_delta_spreads(engine);
        Value::Combo((*self.staged).clone()).persist_blur_partials(&engine.store)?;
        let mut written_id: Option<String> = None;
        if self.session_has_delta {
            Value::Combo(self.session_delta.clone()).persist_blur_partials(&engine.store)?;
            written_id = Some(crate::injections::write(
                base_dir,
                &self.session_delta,
                &self.session_pin_coords,
                &self.session_absorbs,
                self.session_effect_tags,
            )?);
            self.session_delta = ComboVal::default();
            self.session_has_delta = false;
            self.session_pin_coords.clear();
            // D128: the member is written; its leaves are the working set's.
            self.loaded_pin_leaves = self.pin_leaves.clone();
            self.session_absorbs.clear();
            self.session_effect_tags = crate::value::EffectTag::Pure;
        }
        if let Err(e) = Self::unlink_legacy_staged(base_dir) {
            if let Some(id) = written_id.as_deref() {
                let member = crate::injections::dir(base_dir).join(id);
                if let Err(rm) = Self::remove_durable(&member) {
                    return Err(anyhow::anyhow!("{e}; the injection remains: {rm}"));
                }
            }
            return Err(e);
        }
        // ○ lives beside the working set, not in CAS. Unchanged this arc
        // (D48 split: Q-014b owns identity and order). Identical bodies do
        // not mint a new ○ (D47).
        // The member is already on disk. If the circle cannot be written,
        // remove that member: a staged injection with no ○ is the split
        // SPEC_10 §3.1 forbids, and the operator must not be told the
        // evolve landed. If that removal also fails, the error names both:
        // the circle is absent and the member is still there.
        // (a): HEAD's root ⊓ the working set this injection read, against
        // HEAD's root ⊓ the working set it leaves.
        // A failed comparison has not recorded this evolve. The member
        // already on disk would otherwise stay as a proposal (R-1).
        let positions_equal = match Self::injection_positions_equal(
            engine,
            base_dir,
            before,
            &self.staged,
        ) {
            Ok(eq) => eq,
            Err(e) => {
                if let Some(id) = written_id.as_deref() {
                    let member = crate::injections::dir(base_dir).join(id);
                    if let Err(rm) = Self::remove_durable(&member) {
                        return Err(anyhow::anyhow!("{e}; the injection remains: {rm}"));
                    }
                }
                return Err(e);
            }
        };
        if let Err(e) = crate::savepoint::record(base_dir, &self.staged, positions_equal) {
            if let Some(id) = written_id.as_deref() {
                let member = crate::injections::dir(base_dir).join(id);
                if let Err(rm) = Self::remove_durable(&member) {
                    return Err(anyhow::anyhow!("{e}; the injection remains: {rm}"));
                }
            }
            return Err(e);
        }
        // Layout 4 pin intent already travelled with session_delta in the
        // immutable injection. Preserve a layout <= 3 sidecar only while its
        // legacy injection remains pending; never create or rewrite the shared
        // cell from a new evolve.
        let pin_path = base_dir.join(".oo").join("pin_pending");
        if !self.legacy_pin_pending {
            Self::remove_durable(&pin_path)?;
        }
        // Layout 5 discharge intent travels with the member. A leftover
        // `.oo/effect_pending` is still read (Q4) and only cleared at commit;
        // rewriting it here would recreate the separable cell R2 deletes.
        // Layout ≤ 4 still writes the sidecar so a v0.43.0 leftover session
        // keeps today's gate (not looser) and ordinary continue still works.
        let effect_path = base_dir.join(".oo").join("effect_pending");
        if !current {
            if let Some(tags) = self.effect_pending {
                crate::storage::atomic_write(&effect_path, tags.to_bits().to_string().as_bytes())?;
            } else {
                Self::remove_durable(&effect_path)?;
            }
        }
        Ok(())
    }

    pub fn load_staged(&mut self, engine: &Ouroboros, base_dir: &std::path::Path) -> Result<()> {
        self.workset_bottom = None;
        self.session_delta = ComboVal::default();
        self.session_has_delta = false;
        self.injection_ids.clear();
        self.injection_sources.clear();
        self.held_sources.clear();
        self.held_committable.clear();
        self.session_pin_coords.clear();
        self.session_absorbs.clear();
        self.session_effect_tags = crate::value::EffectTag::Pure;
        let pin_path = base_dir.join(".oo").join("pin_pending");
        self.pin_coords.clear();
        self.pin_leaves.clear();
        self.loaded_pin_leaves.clear();
        match std::fs::read_to_string(&pin_path) {
            Ok(s) => {
                self.legacy_pin_pending = true;
                self.pin_pending = true;
                // A readable body that is not a coordinate list is "pinned,
                // coordinates unknown": the empty set, so no coordinate gets
                // replace semantics. An unreadable file is not that reading.
                self.pin_coords = serde_json::from_str::<Vec<String>>(&s)
                    .ok()
                    .map(|v| v.into_iter().collect())
                    .unwrap_or_default();
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.legacy_pin_pending = false;
                self.pin_pending = false;
            }
            Err(e) => {
                return Err(anyhow::anyhow!(
                    "cannot read {}: {}",
                    pin_path.display(),
                    crate::operator_io_reason(&e)
                ));
            }
        }
        let injections = crate::injections::load_all(base_dir)?;
        // D58/D128: a later pin takes its leaves from what it absorbed
        // before anything is judged held — a pin of HEAD's own value still
        // overwrites the earlier pin there.
        let (injections, replaced) = crate::injections::apply_absorbs(engine, injections);
        self.effect_pending = None;
        // D84 (i): an injection HEAD already holds is not a proposal. The
        // test is per member, against HEAD's root, before pin, discharge,
        // or the fold. The file stays until a commit that lands collects it.
        let proposals = self.proposals_at(engine, base_dir, injections)?;
        for injection in &proposals {
            self.injection_ids.insert(injection.id.clone());
            self.injection_sources.push(injection.source.clone());
            self.pin_coords.extend(injection.pin_coords.iter().cloned());
            if !injection.effect_tags.is_pure() {
                self.effect_pending = Some(
                    self.effect_pending
                        .unwrap_or(crate::value::EffectTag::Pure)
                        .union(injection.effect_tags),
                );
            }
        }
        if !self.pin_coords.is_empty() {
            self.pin_pending = true;
        }
        // D128: an absorbing pin takes the leaves it writes from what it
        // absorbed; the leaves left are what the commit overwrites.
        // A coordinate an absorbed member wrote as a non-record, which a
        // later pin writes under, was replaced whole by that pin: a leaf too.
        self.loaded_pin_leaves = proposals
            .iter()
            .flat_map(|i| pin_leaves(engine, &i.combo, &i.pin_coords))
            .chain(replaced)
            .collect();
        if !proposals.is_empty() {
            // P2i (store form): each member labelled in the write it is folded in.
            let mut names = ComboVal::default();
            for i in &proposals {
                for (k, v) in i.combo.all_fields_iter() {
                    names.insert_field(&k, v);
                }
                for (k, v) in &i.combo.local {
                    names.local.insert(k.clone(), v.clone());
                }
            }
            let mut lctx = crate::EvalContext::new_shared(self.root.clone())
                .with_standard_root(self.standard_root.clone());
            lctx.staged = Some(std::sync::Arc::new(names));
            lctx.memo_enabled = false;
            lctx.root_is_short = true;
            let mut proposals = proposals;
            for i in proposals.iter_mut() {
                refresh_combo_thunks(engine, &lctx, &mut i.combo);
            }
            match crate::injections::fold_over(engine, proposals, &self.root) {
                Ok(combo) => {
                    self.staged = std::sync::Arc::new(combo);
                    self.fast_state = None;
                    self.restamp_thunk_effects(engine);
                    self.is_dirty = staged_has_committable_content(&self.staged)
                        || self.staged.get_field("~%Config").is_some();
                }
                Err(d) => {
                    self.workset_bottom = Some(d);
                    self.staged = std::sync::Arc::new(ComboVal::default());
                    self.fast_state = None;
                    self.is_dirty = true;
                }
            }
        } else if self.held_sources.is_empty() {
            let staged_path = base_dir.join(".oo").join("staged");
            match std::fs::read_to_string(&staged_path) {
                Ok(json) => {
                    // O42 repair: blur carries partial as CAID only — staged stays
                    // shallow; default serde recursion limit is correct again.
                    self.staged = if crate::store_codec::is_framed(&json) {
                        crate::store_codec::decode_staged(&json)?.into()
                    } else {
                        serde_json::from_str(&json)?
                    };
                    self.is_dirty = true;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(anyhow::anyhow!(
                        "cannot read {}: {}",
                        staged_path.display(),
                        crate::operator_io_reason(&e)
                    ));
                }
            }
        } else {
            // Every member is already at HEAD. There is no proposal, and the
            // legacy staged file is not the working set while members exist.
            self.staged = std::sync::Arc::new(ComboVal::default());
            self.fast_state = None;
            self.is_dirty = false;
        }
        // D128: a v0.43.0 `pin_pending` names coordinates, not members; its
        // leaves are read off the working set.
        if self.legacy_pin_pending {
            let legacy = pin_leaves(engine, &self.staged, &self.pin_coords);
            self.loaded_pin_leaves.extend(legacy);
        }
        self.pin_leaves = self.loaded_pin_leaves.clone();
        // Q4: a v0.43.0 leftover sidecar still contributes to the gate on
        // layout ≤ 4 (and after migrate, until commit). A readable body that
        // does not parse stays ignored. An unreadable file is `cannot read`
        // (I1): absence is `NotFound` only. S2's content refusal stays on the
        // member; this cell's host error is the same class as `abandoned`.
        let effect_path = base_dir.join(".oo").join("effect_pending");
        match std::fs::read_to_string(&effect_path) {
            Ok(s) => {
                if let Some(t) = s
                    .trim()
                    .parse::<u8>()
                    .ok()
                    .map(crate::value::EffectTag::from_bits)
                    .filter(|t| !t.is_pure())
                {
                    self.effect_pending = Some(
                        self.effect_pending
                            .unwrap_or(crate::value::EffectTag::Pure)
                            .union(t),
                    );
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(anyhow::anyhow!(
                    "cannot read {}: {}",
                    effect_path.display(),
                    crate::operator_io_reason(&e)
                ));
            }
        }
        Ok(())
    }

    /// Outcome of a successful commit. `config_not_committed` is true when a
    /// staged `~%Config` was retained as session state (O37) and did not enter
    /// the committed root — the CLI must say so (never silent drop).
    pub fn commit(
        &mut self,
        engine: &Ouroboros,
        base_dir: &std::path::Path,
        meta: crate::value::CommitMeta,
    ) -> Result<(ContentHash, bool, Vec<(String, String)>)> {
        // Before any object or HEAD write. No note means an honest first commit.
        Self::refuse_lost_context(engine, base_dir)?;
        engine.clear_force_memo();
        if let Some(d) = &self.workset_bottom {
            let coord = d.path.as_deref().filter(|s| !s.is_empty()).unwrap_or("");
            return Err(anyhow::anyhow!(
                "Evolution Conflict: {}{}",
                match d.cause {
                    BottomCause::Conflict => "#conflict",
                    _ => "bottom",
                },
                if coord.is_empty() {
                    String::new()
                } else {
                    format!(" at {coord}")
                }
            ));
        }
        // D112: members written apart (two evolves that did not see each
        // other) may hold a row and its source; land the rows over the
        // working set this commit folds. A clash refuses the commit by key.
        if let Err(d) = self.land_root_spreads(engine) {
            let coord = d.path.as_deref().filter(|s| !s.is_empty()).unwrap_or("");
            return Err(anyhow::anyhow!(
                "Evolution Conflict: #conflict{}",
                if coord.is_empty() { String::new() } else { format!(" at {coord}") }
            ));
        }
        // O37: horizon parameters do not enter history. Strip `~%Config` from
        // the commit meet so ordinary writes beside a knob still land; keep
        // the override in staging as session state after the commit.
        let retained_config = self.staged.get_field("~%Config").cloned();
        let mut staged_for_commit = (*self.staged).clone();
        // Q-179: a `%effect` this write puts on the root, before it is met.
        let written_here = written_effect(&staged_for_commit);
        if retained_config.is_some() {
            staged_for_commit.remove_field("~%Config");
        }
        let (new_root, kind) = if self.pin_pending {
            // D143: judged again against the HEAD this commit lands on.
            if let Some(d) = pin_below(engine, &self.root, &self.pin_leaves, Some(&self.pin_leaves)) {
                return Err(anyhow::anyhow!(
                    "#{} at {}: {}",
                    d.cause.as_tag(),
                    d.path.unwrap_or_default(),
                    d.message.unwrap_or_default()
                ));
            }
            // ACCEPTANCE REPAIR: replace ONLY the pinned coordinates; everything
            // else staged still meets the root. Replacing the whole staged combo
            // let a pin on one coordinate silently give overwrite semantics to
            // ordinary writes sharing the commit (measured: a committed `y: 5`
            // was widened to `@int` by an unprivileged write, because `x` had
            // been pinned in the same session). Audit marker is CommitKind only
            // — the value structure is identical to a normal write of the same
            // payload, so its content hash is unchanged (§6.2).
            match Self::pin_commit_merge(engine, &self.root, &staged_for_commit, &self.pin_leaves) {
                Some(m) => (m, CommitKind::Pin),
                None => return Err(anyhow::anyhow!("Commit failed")),
            }
        } else {
            match engine.unify_universe_in_write((*self.root).clone(), staged_for_commit) {
                Value::Combo(m) => (m, CommitKind::Standard),
                _ => return Err(anyhow::anyhow!("Commit failed")),
            }
        };
        // Q-185: the labels a value committed before a name it reads would
        // carry now, before the projection chooses a stored form by them.
        let mut new_root = new_root;
        gain_committed_labels(engine, &mut new_root, &self.standard_root);
        // O35/O51: commit, not evolve, is the solidification boundary. The
        // staged workset remains lazy; history receives its observation.
        let mut commit_ctx = crate::EvalContext::new(new_root.clone())
            .with_standard_root(self.standard_root.clone());
        commit_ctx.memo_enabled = false;
        commit_ctx.root_is_short = true;
        commit_ctx.preserve_refs = true;
        let parent_root = Value::Combo((*self.root).clone());
        let new_root = match engine.project_for_commit(
            Value::Combo(new_root),
            Some(&parent_root),
            &mut commit_ctx,
        ) {
            Value::Combo(root) => match crate::dispatch::canonical_bodies(Value::Combo(root)) {
                Value::Combo(root) => root,
                _ => return Err(anyhow::anyhow!("Commit observation did not produce a root")),
            },
            _ => return Err(anyhow::anyhow!("Commit observation did not produce a root")),
        };
        // S1 / D56: bottoms of `c: c + 1` exist only after this projection.
        // Collect here, before put_commit, so the audit field can enter the
        // digest. Never read `message`.
        // Q-122: what a reader reads as ⊥, in every shape — a kept recipe
        // in a record or a list reads ⊥ without being stored as one.
        // P2f (store form, ruling 5 甲): a reader stored as code is named
        // where it reads a ⊥ (Q-167).
        let bottoms = read_bottoms_of(engine, &new_root, &self.standard_root, true);
        let mut reported = bottoms.own.clone();
        reported.extend(bottoms.pairs.readers_of_bottoms(&bottoms.own));
        reported.sort();
        reported.dedup();
        // S9 甲: a store that still declares a past layout must not receive
        // a commit whose digest includes `reported_bottoms` — v0.41.0 then
        // reports `#caid_mismatch` (false). Refuse before any write. Clean
        // commits on the same store still land. Not B1: the reason is the
        // container version, not the bottom.
        if !reported.is_empty() {
            let declaration = crate::storage::read_layout_declaration(base_dir)?;
            if !crate::storage::layout_has_layout5_frames(&declaration) {
                return Err(anyhow::anyhow!(
                    "this store declares {declaration}; a commit that reports a bottom \
                     cannot land until the layout is current. Run `oo migrate --grant migrate`"
                ));
            }
        }
        // O63: the container encoding selects the root-address rule.  An
        // encoding-3 store keeps the standard table it already names; a new
        // encoding-4 store begins with this engine's current table.
        let standard = if engine.store.encoding_version() < 4 {
            self.standard_root.clone()
        } else {
            engine.root_with_system()
        };
        // R1 / I1: read `.oo/abandoned` before any object or HEAD write.
        // `NotFound` is no record. Any other read error refuses; nothing
        // is written and the file is not deleted. D84 (ii)(iii): a note
        // already in HEAD's history, or naming HEAD or an ancestor, is
        // not recorded. An empty file does not walk.
        let mut meta = meta;
        if meta.abandoned.is_none() {
            let abs = Self::abandonments_still_to_record(engine, base_dir)?;
            if !abs.is_empty() {
                meta.abandoned = Some(abs);
            }
        }
        // The directory that holds the members this commit folds, and the
        // held members it collects, must accept a new file, or this commit
        // does not land. `clear` still returns a real unlink error; that
        // path restores the previous HEAD.
        if !self.injection_sources.is_empty() || !self.held_sources.is_empty() {
            crate::injections::ensure_directory_writable(&crate::injections::dir(base_dir))?;
        }
        // Q-179 / I-017: the root's effect is what its coordinates carry, and
        // what was written on it — here, or on the parent where the parent's
        // coordinates do not explain it (the store writes both as one field,
        // O61). A tag left only by a coordinate that no longer carries it (an
        // answer now a recipe; a value pinned to a pure one) is not the root's:
        // the same writes in one file never had it. Only drops, never adds.
        let mut new_root = new_root;
        if !new_root.closed {
            let (parent, before) = (own_effect(&self.root), fields_effect(&self.root));
            let after = fields_effect(&new_root);
            let own = own_effect(&new_root);
            let mut e = EffectTag::Pure;
            for t in [EffectTag::IO, EffectTag::NonDet, EffectTag::State, EffectTag::Cached] {
                let written = written_here.contains(t) || (parent.contains(t) && !before.contains(t));
                if own.contains(t) && (after.contains(t) || written) {
                    e = e.union(t);
                }
            }
            if e != own {
                new_root.effect = e;
                if e.is_pure() {
                    new_root.meta.shift_remove("effect");
                } else {
                    new_root.meta.insert("effect".to_string(), crate::value::effect_tag_value(e));
                }
            }
        }
        // Q-185: the same rule for each open record below the root.
        drop_stale_labels(&mut new_root, Some(&self.root));
        let root_hash = engine.store.put_root(&new_root, &standard)?;
        // SPEC_08 §6.2 `#privileged_effect`: mark only when a discharge fact
        // was staged (effect_pending), never merely because a grant was present.
        if self.effect_pending.is_some() {
            meta.privileged_effect = Some(true);
        }
        // S3 / S4: mark only when we actually reported a leaf. None stays
        // out of Debug, so clean commit CAIDs do not move (G1).
        if !reported.is_empty() {
            meta.reported_bottoms = Some(reported.clone());
        }
        let mut commit = crate::value::Commit::new(None, root_hash, meta);
        commit.kind = kind;
        let commit_hash = engine.store.put_commit(&commit)?;
        let previous_head = self.head.clone();
        // D84: the circle is in its final place before HEAD moves. A failure
        // here has not moved HEAD. Covering parent is the workset tip.
        // Ancestor is the previous HEAD's commit digest — a pre-arc HEAD
        // has no circle, so naming a circle id would dangle.
        let ancestor = previous_head.as_ref().map(|h| hex::encode(&h.digest));
        crate::savepoint::record_commit(base_dir, &commit_hash, None, ancestor.as_deref())?;
        engine.store.set_head(base_dir, &commit_hash)?;
        // After HEAD: collection only. A failure here puts HEAD back.
        let folded = crate::injections::clear(&self.held_sources)
            .and_then(|_| crate::injections::clear(&self.injection_sources))
            .and_then(|_| Self::unlink_legacy_staged(base_dir));
        if let Err(e) = folded {
            return Self::undo_landed_head(engine, base_dir, previous_head.as_ref(), &commit_hash, e);
        }
        // P2a' (store form, 甲): HEAD in memory is HEAD read back.
        let mut new_root = new_root;
        crate::value::frames_from_paths(&mut new_root);
        self.root = std::sync::Arc::new(new_root);
        self.standard_root = standard;
        // Workset injections are consumed. Config is session-scoped (O37):
        // write one Config-only injection back so a "clear the directory"
        // cannot drop the horizon (recon Q18, candidate 3).
        self.session_delta = ComboVal::default();
        self.session_has_delta = false;
        self.injection_ids.clear();
        self.injection_sources.clear();
        self.held_sources.clear();
        self.held_committable.clear();
        self.session_pin_coords.clear();
        self.session_absorbs.clear();
        self.session_effect_tags = crate::value::EffectTag::Pure;
        self.legacy_pin_pending = false;
        if let Some(cfg) = retained_config {
            let mut restaged = ComboVal::default();
            restaged.insert_field("~%Config", cfg);
            self.staged = std::sync::Arc::new(restaged.clone());
            self.fast_state = None;
            self.is_dirty = true;
            self.session_delta = restaged;
            self.session_has_delta = true;
            // Injections were just cleared. The config write reads an empty set.
            if let Err(e) = self.save_staged(engine, base_dir, &ComboVal::default()) {
                return Self::undo_landed_head(
                    engine,
                    base_dir,
                    previous_head.as_ref(),
                    &commit_hash,
                    e,
                );
            }
        } else {
            self.staged = std::sync::Arc::new(ComboVal::default());
            self.fast_state = None;
            self.is_dirty = false;
        }
        let config_not_committed = self.staged.get_field("~%Config").is_some();
        self.head = Some(commit_hash.clone());
        self.pin_pending = false;
        self.pin_coords.clear();
        self.pin_leaves.clear();
        self.loaded_pin_leaves.clear();
        self.effect_pending = None;
        let pin_path = base_dir.join(".oo").join("pin_pending");
        let effect_path = base_dir.join(".oo").join("effect_pending");
        let cleared = Self::remove_durable(&pin_path)
            .and_then(|_| Self::remove_durable(&effect_path))
            .and_then(|_| Self::remove_durable(&Self::abandoned_path(base_dir)));
        if let Err(e) = cleared {
            return Self::undo_landed_head(engine, base_dir, previous_head.as_ref(), &commit_hash, e);
        }
        Ok((commit_hash, config_not_committed, reported))
    }

    /// `set_head` already ran. Put it back. If that write also fails, the
    /// error names the digest HEAD stayed on.
    fn put_head_back(
        engine: &Ouroboros,
        base_dir: &std::path::Path,
        previous: Option<&ContentHash>,
        landed: &ContentHash,
        cause: anyhow::Error,
    ) -> anyhow::Error {
        match Self::restore_head(engine, base_dir, previous) {
            Ok(()) => cause,
            Err(restore) => anyhow::anyhow!("{cause}; HEAD stayed at {landed}: {restore}"),
        }
    }

    /// The commit object was written and HEAD moved, then a later durable
    /// step failed. Put HEAD back so the refusal is the whole story.
    fn undo_landed_head(
        engine: &Ouroboros,
        base_dir: &std::path::Path,
        previous: Option<&ContentHash>,
        landed: &ContentHash,
        consume: anyhow::Error,
    ) -> Result<(ContentHash, bool, Vec<(String, String)>)> {
        Err(Self::put_head_back(
            engine, base_dir, previous, landed, consume,
        ))
    }

    fn abandoned_path(base_dir: &std::path::Path) -> std::path::PathBuf {
        base_dir.join(".oo").join("abandoned")
    }

    /// `NotFound` is no record. Any other host error is named. `exists`
    /// reports a permission error as absence, so this reads the file.
    fn load_abandoned_file(base_dir: &std::path::Path) -> Result<Vec<String>> {
        let p = Self::abandoned_path(base_dir);
        let s = match std::fs::read_to_string(&p) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => {
                return Err(anyhow::anyhow!(
                    "cannot read {}: {}",
                    p.display(),
                    crate::operator_io_reason(&e)
                ))
            }
        };
        Ok(s.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|l| l.to_string())
            .collect())
    }

    /// Notes the next commit still has to record. An absent or empty file
    /// does not walk. A note already stored on a commit in HEAD's history
    /// is dropped (D84 (ii)). A note whose digest is HEAD or an ancestor
    /// is dropped (D84 (iii)).
    fn abandonments_still_to_record(
        engine: &Ouroboros,
        base_dir: &std::path::Path,
    ) -> Result<Vec<String>> {
        let notes = Self::load_abandoned_file(base_dir)?;
        if notes.is_empty() {
            return Ok(notes);
        }
        let (path, recorded) = Self::abandonment_history(engine, base_dir)?;
        Ok(notes
            .into_iter()
            .filter(|note| {
                let digest = note.rsplit(':').next().unwrap_or(note.as_str());
                !path.contains(digest) && !recorded.contains(note.as_str()) && !recorded.contains(digest)
            })
            .collect())
    }

    /// Digests from HEAD back to the first commit this engine can name,
    /// and every abandonment those commits already record (the note and
    /// its digest). `open_commit`: a 64-hex ancestor is a v1 wrapper over
    /// a value-addressed commit.
    fn abandonment_history(
        engine: &Ouroboros,
        base_dir: &std::path::Path,
    ) -> Result<(
        std::collections::HashSet<String>,
        std::collections::HashSet<String>,
    )> {
        let mut path = std::collections::HashSet::new();
        let mut recorded = std::collections::HashSet::new();
        let Some(mut curr) = engine.store.get_head(base_dir)? else {
            return Ok((path, recorded));
        };
        let nodes = crate::savepoint::load_circles(base_dir)?;
        let mut seen = std::collections::HashSet::new();
        loop {
            let d = hex::encode(&curr.digest);
            if !seen.insert(d.clone()) {
                break;
            }
            path.insert(d.clone());
            let (_addr, commit) = engine.store.open_commit(&curr)?;
            if let Some(abs) = &commit.meta.abandoned {
                for note in abs {
                    recorded.insert(note.clone());
                    if let Some(dig) = note.rsplit(':').next() {
                        recorded.insert(dig.to_string());
                    }
                }
            }
            match crate::savepoint::previous_commit_in(&nodes, &commit, &d) {
                Some(prev) => curr = prev,
                None => break,
            }
        }
        Ok((path, recorded))
    }

    fn append_abandoned_file(base_dir: &std::path::Path, caid: &ContentHash) -> Result<()> {
        let oo = base_dir.join(".oo");
        std::fs::create_dir_all(&oo).map_err(|e| {
            anyhow::anyhow!(
                "cannot write {}: {}",
                oo.display(),
                crate::operator_io_reason(&e)
            )
        })?;
        let p = Self::abandoned_path(base_dir);
        let mut existing = Self::load_abandoned_file(base_dir)?;
        let s = caid.to_string();
        if !existing.contains(&s) {
            existing.push(s);
        }
        crate::storage::atomic_write(&p, format!("{}\n", existing.join("\n")))?;
        Ok(())
    }

    /// `#rollback` (SPEC_08 §6.2): move HEAD to `target`, reload root.
    /// Does not create a commit. Records the abandoned former HEAD for the
    /// next commit's meta (R1). Objects stay in the store.
    pub fn rollback(
        &mut self,
        engine: &Ouroboros,
        base_dir: &std::path::Path,
        target: &ContentHash,
    ) -> Result<()> {
        if self.is_dirty {
            return Err(anyhow::anyhow!(
                "dirty worktree: commit or discard staged changes before rollback"
            ));
        }
        // Target must exist as a commit object (any historical commit).
        let target_commit = engine.store.get_commit(target)?;
        let new_root = engine
            .store
            .get_root(&target_commit.root, &engine.standard_roots)?;
        let standard_root = standard_for_root(engine, &target_commit.root)?;
        // Record the head we leave behind (if any and different from target).
        if let Some(ref old) = self.head {
            if old != target {
                Self::append_abandoned_file(base_dir, old)?;
            }
        }
        engine.store.set_head(base_dir, target)?;
        self.head = Some(target.clone());
        self.root = std::sync::Arc::new(new_root);
        self.standard_root = standard_root;
        self.staged = std::sync::Arc::new(ComboVal::default());
        self.fast_state = None;
        self.is_dirty = false;
        self.pin_pending = false;
        self.pin_coords.clear();
        self.pin_leaves.clear();
        self.loaded_pin_leaves.clear();
        engine.clear_force_memo();
        Ok(())
    }

    /// `#squash` (SPEC_08 §6.2): compress commits strictly after `base` up to
    /// HEAD into one commit with `parent = base`, `root = HEAD.root`, kind
    /// Squash. Drops parent-chain reachability of the range; abandoned edges
    /// on intermediate commits leave with them (R2: the Squash marker carries
    /// the fact of removal). Does not delete store objects.
    /// How many commits sit between `base` (exclusive) and HEAD (inclusive).
    /// ACCEPTANCE REPAIR: lets the squash audit message state what it removed,
    /// so the machine-set kind marker stays distinguishable from the message.
    pub fn commits_after(
        &self,
        engine: &Ouroboros,
        base_dir: &std::path::Path,
        base: &ContentHash,
    ) -> Result<usize> {
        let mut n = 0usize;
        let mut curr = self.head.clone();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        while let Some(h) = curr {
            if h.digest == base.digest {
                return Ok(n);
            }
            let d = hex::encode(&h.digest);
            if !seen.insert(d.clone()) {
                break;
            }
            n += 1;
            let (_resolved, commit) = engine.store.open_commit(&h)?;
            curr = crate::savepoint::previous_commit(base_dir, &commit, &d)?;
        }
        Err(anyhow::anyhow!("squash base is not an ancestor of HEAD"))
    }

    pub fn squash(
        &mut self,
        engine: &Ouroboros,
        base_dir: &std::path::Path,
        base: &ContentHash,
        meta: crate::value::CommitMeta,
    ) -> Result<ContentHash> {
        // A missing HEAD with a commit note is not "no history to squash".
        Self::refuse_lost_context(engine, base_dir)?;
        if self.is_dirty {
            return Err(anyhow::anyhow!(
                "dirty worktree: commit or discard staged changes before squash"
            ));
        }
        let head = self
            .head
            .clone()
            .ok_or_else(|| anyhow::anyhow!("no HEAD to squash"))?;
        if &head == base {
            return Err(anyhow::anyhow!(
                "squash range empty: HEAD is already the base"
            ));
        }
        // Verify base is an ancestor of HEAD (D50 DAG, dual walk).
        let head_commit = engine.store.get_commit(&head)?;
        if !crate::savepoint::commit_is_ancestor(base_dir, &engine.store, &head, base)? {
            return Err(anyhow::anyhow!("squash base is not an ancestor of HEAD"));
        }
        // Confirm base object exists.
        let _ = engine.store.get_commit(base)?;
        // The abandonment file is dropped after squash. Read it first, with
        // the same filter commit uses, so an unreadable record is refused
        // before any write. The lines are not copied into the squash commit
        // (R2). Squash does not start recording abandonments.
        let _abandoned = Self::abandonments_still_to_record(engine, base_dir)?;
        // New commit: parent=base, root unchanged from HEAD, kind Squash.
        // Intentionally does NOT copy abandoned meta from intermediates —
        // those edges leave with the range (R2: Squash marker is the fact).
        let mut commit = crate::value::Commit::new(None, head_commit.root.clone(), meta);
        commit.kind = CommitKind::Squash;
        let commit_hash = engine.store.put_commit(&commit)?;
        let previous_head = self.head.clone();
        // Circle before HEAD. A failure here has not moved HEAD.
        // Covering: unique tip (HEAD's commit-circle). Ancestor: the base
        // commit's digest, so log/squash skip the compressed range without
        // opening a hole. Name the commit, not a circle — the base may
        // predate this arc.
        let ancestor = hex::encode(&base.digest);
        crate::savepoint::record_commit(base_dir, &commit_hash, None, Some(&ancestor))?;
        engine.store.set_head(base_dir, &commit_hash)?;
        // Root value is the same as before; reload for consistency.
        self.root = std::sync::Arc::new(engine
            .store
            .get_root(&head_commit.root, &engine.standard_roots)?);
        self.standard_root = standard_for_root(engine, &head_commit.root)?;
        self.head = Some(commit_hash.clone());
        self.staged = std::sync::Arc::new(ComboVal::default());
        self.fast_state = None;
        self.is_dirty = false;
        // Pending abandonment file may point into the compressed range;
        // drop it — squash made those edges unreachable and marks itself.
        if let Err(e) = Self::remove_durable(&Self::abandoned_path(base_dir)) {
            match Self::restore_head(engine, base_dir, previous_head.as_ref()) {
                Ok(()) => return Err(e),
                Err(restore) => {
                    return Err(anyhow::anyhow!(
                        "{e}; HEAD stayed at {commit_hash}: {restore}"
                    ));
                }
            }
        }
        engine.clear_force_memo();
        Ok(commit_hash)
    }
    pub fn observe(&self, engine: &Ouroboros, path: &Path) -> Value {
        self.observe_with(engine, |engine, ctx| engine.resolve_path(path, ctx))
    }

    /// The observation frame shared by a path (`observe`) and a held value
    /// (`observe_field_apart`): `read` produces what is observed in it.
    fn observe_with(
        &self,
        engine: &Ouroboros,
        read: impl FnOnce(&Ouroboros, &mut EvalContext) -> Value,
    ) -> Value {
        // Overlay staged ~%Config field overrides onto root before unify so
        // lattice meet never conflicts genesis fuel with user override.
        // SPEC_09 §6 display: binding is the EFFECTIVE config (genesis ∧
        // overrides, all seven knobs) — not the staged fragment alone.
        let mut root_for_obs = (*self.root).clone();
        let mut staged_for_obs = (*self.staged).clone();
        if staged_for_obs.get_field("~%Config").is_some() {
            if let Some(eff) = effective_config(&self.root, &self.standard_root, Some(&self.staged))
            {
                root_for_obs.insert_field("~%Config", Value::Combo(eff));
            }
            // Strip Config from staged so unify does not re-meet overrides.
            staged_for_obs.insert_field("~%Config", Value::Top);
        }
        let current = engine.unify_universe(Value::Combo(root_for_obs), Value::Combo(staged_for_obs));
        if let Value::Combo(r) = current {
            let mut ctx =
                EvalContext::new(r.clone()).with_standard_root(self.standard_root.clone());
            ctx.privilege = engine.privilege;
            // Apply ~%Config horizon params from the observation root
            // (includes staged overrides — SPEC_08 §3.1). Timeout only when
            // the user stages a finite value: genesis is `timeout: #_`
            // (unbound), so ordinary observations carry no wall-clock limit.
            if let Some(Value::Combo(ref cfg)) = r.get_field("~%Config").cloned() {
                let apply_timeout = match self.staged.get_field("~%Config") {
                    Some(Value::Combo(sc)) => sc.get_field("timeout").is_some(),
                    _ => false,
                };
                ctx.apply_horizon_config(cfg, true, apply_timeout);
            }
            ctx.refine_map_active = true;
            // Stage 2 (§3.4): force_recursive on the *return value* — solidification
            // moved from evolve to observe (GUIDE_03 §11.5). REPL observes return
            // values, so interactive experience is unchanged; path-directed observe
            // (navigate_segments) forces only the path (§11.4).
            let res = read(engine, &mut ctx);
            // A path that stops on a held reference observes the reference:
            // one step only, so it is still a `Ref` below.
            let res = match res {
                Value::Thunk { .. } => engine.force_once(res, &mut ctx),
                other => other,
            };
            // G6 / SYNTAX_07 §4 #6: Ref-mediated observation = structural view
            // (full hybrid node). Non-path `<<…>>` carries a `%structural`
            // mark (payload in `%node`, not `%val`, so lattice collapse does
            // not erase it). Collapsed observation peels `%val` at the
            // projection layer — never inside to_nlang.
            let structural = matches!(&res, Value::Ref(_))
                || matches!(
                    &res,
                    Value::Combo(c) if crate::value::is_structural_view(c)
                );
            let forced = engine.force_recursive(res, &mut ctx);
            // Display projection: G6 value-context peel + SPEC_04 §3.1 #4
            // private-axis strip (collapsed and structural).
            if structural {
                crate::value::strip_local_axis(crate::value::unwrap_structural_view(forced))
            } else {
                match &forced {
                    Value::Combo(c) if crate::value::is_structural_view(c) => {
                        crate::value::strip_local_axis(crate::value::unwrap_structural_view(forced))
                    }
                    _ => crate::value::project_value_context(forced),
                }
            }
        } else {
            BottomCause::Conflict.into()
        }
    }

    /// A one-shot evaluation (`oo eval`) evolves its question as a field so
    /// it is evaluated like any definition, then observes that field's value
    /// with the field taken back out: `<<_.>>` and `_.` are the universe's
    /// root, not the root plus the question (SYNTAX_07 §2 #4).
    /// Q-127: the frame evolve reads a definition in (the root with the
    /// working set over it, so a pin replaces).
    fn write_frame(&self, engine: &Ouroboros) -> crate::EvalContext {
        let mut base = crate::EvalContext::new_shared(self.root.clone()).with_standard_root(self.standard_root.clone());
        base.staged = Some(self.staged.clone());
        base.privilege = engine.privilege;
        if let Some(Value::Combo(_)) = self.staged.get_field("~%Config") {
            if let Some(eff) = effective_config(&self.root, &self.standard_root, Some(&self.staged)) {
                base.apply_horizon_config(&eff, true, false);
            }
        }
        base.in_evolve = true;
        base.observing = true;
        base
    }

    /// Q-127: a write's top-level name, when it is one coordinate.
    fn top_name(f: &Field) -> Option<String> {
        match &f.key {
            FieldKey::Named { name, prefix: None } if !name.trim().contains('.') => Some(name.trim().to_string()),
            FieldKey::Path(p) if matches!(p.anchor, PathAnchor::Bare) && p.segments.len() == 1 => {
                Some(p.segments[0].trim().to_string())
            }
            _ => None,
        }
    }

    /// Q-127: try `f` with effects answered `_`: (did it leave an effect
    /// undone, through a lazy record field, the working-set names it read).
    fn try_field(engine: &Ouroboros, f: &Field, ctx: &crate::EvalContext) -> (bool, bool, bool, HashSet<String>) {
        let skipped = crate::EFFECTS_SKIPPED.with(|c| c.get());
        let other = crate::OTHER_SKIPPED.with(|c| c.get());
        crate::LAZY_PROBE.with(|c| c.set(c.get() + 1));
        crate::LAZY_HIT.with(|c| c.set(false));
        crate::WORK_READS.with(|r| *r.borrow_mut() = Some(HashSet::new()));
        let mut probe = ctx.clone();
        let _ = crate::bookkeeping(|| engine.eval(&f.value, &mut probe));
        let read = crate::WORK_READS.with(|r| r.borrow_mut().take()).unwrap_or_default();
        crate::LAZY_PROBE.with(|c| c.set(c.get() - 1));
        let hit = crate::LAZY_HIT.with(|c| c.replace(false));
        // Q-131: did it reach an effect of its own — not only inside another
        // recipe of the write it read?
        let all = crate::EFFECTS_SKIPPED.with(|c| c.get()) - skipped;
        let others = crate::OTHER_SKIPPED.with(|c| c.get()) - other;
        (all > 0, all > others, hit, read)
    }

    /// Q-127: observe `picked` fields once each, in one frame: a field after
    /// the picked fields its try read (what it read before reaching the
    /// effect is exact), a cycle in source order; each later one reads the
    /// answers before it. Evaluated as evolve evaluates a definition.
    fn observe_picked(
        engine: &Ouroboros,
        fields: &[&Field],
        picked: &[(usize, String, HashSet<String>, bool)],
        ctx: &mut crate::EvalContext,
    ) -> Vec<(usize, String, Value, bool)> {
        let names: Vec<Option<String>> = picked.iter().map(|(_, n, _, _)| Some(n.clone())).collect();
        let reads: Vec<HashSet<String>> = picked.iter().map(|(_, _, r, _)| r.clone()).collect();
        let own: Vec<bool> = picked.iter().map(|(_, _, _, o)| *o).collect();
        let order = crate::dependency_order(&reads, &names);
        let mut view = std::sync::Arc::new(ctx.staged.as_ref().map(|s| (**s).clone()).unwrap_or_default());
        // Q-131: the cells on one cycle with each other (each reads the other,
        // through any names of the write): strongly connected components.
        let at: std::collections::HashMap<&str, usize> = picked.iter().enumerate().map(|(k, (_, n, _, _))| (n.as_str(), k)).collect();
        let edges: Vec<Vec<usize>> = reads.iter().map(|r| r.iter().filter_map(|n| at.get(n.as_str()).copied()).collect()).collect();
        let component = {
            // Tarjan, iterative.
            let m = picked.len();
            let (mut index, mut low, mut on, mut comp) = (vec![usize::MAX; m], vec![0; m], vec![false; m], vec![usize::MAX; m]);
            let (mut next, mut ncomp, mut stack) = (0usize, 0usize, Vec::new());
            for root in 0..m {
                if index[root] != usize::MAX {
                    continue;
                }
                let mut work = vec![(root, 0usize)];
                index[root] = next; low[root] = next; next += 1; stack.push(root); on[root] = true;
                while let Some(&mut (v, ref mut e)) = work.last_mut() {
                    if *e < edges[v].len() {
                        let w = edges[v][*e];
                        *e += 1;
                        if index[w] == usize::MAX {
                            index[w] = next; low[w] = next; next += 1; stack.push(w); on[w] = true;
                            work.push((w, 0));
                        } else if on[w] {
                            low[v] = low[v].min(index[w]);
                        }
                    } else {
                        work.pop();
                        if let Some(&(u, _)) = work.last() {
                            low[u] = low[u].min(low[v]);
                        }
                        if low[v] == index[v] {
                            while let Some(w) = stack.pop() {
                                on[w] = false;
                                comp[w] = ncomp;
                                if w == v {
                                    break;
                                }
                            }
                            ncomp += 1;
                        }
                    }
                }
            }
            comp
        };
        let cycle = |j: usize, k: usize| component[j] == component[k];
        // Q-131: the cells with an effect of their own are observed first; one
        // that reaches an effect only through other recipes of the write,
        // after (it reads their answers; on a cycle there is no other order).
        let after = |j: usize| !own[j];
        let order: Vec<usize> = order.iter().copied().filter(|&j| !after(j)).chain(order.iter().copied().filter(|&j| after(j))).collect();
        let mut out = Vec::new();
        for j in order {
            let (i, n, _, _) = &picked[j];
            // Q-131: while it is observed, the field read again is the cycle
            // (SPEC_12 §2.2), as a pure `a: [a]` reads itself — not its
            // recipe evaluated once more (an effect done twice). So is every
            // cell with an effect of its own on a cycle with it: each is
            // observed from itself, its effect once, whatever the order.
            for k in 0..picked.len() {
                if k == j || (own[j] && own[k] && cycle(j, k)) {
                    std::sync::Arc::make_mut(&mut view).insert_field(&picked[k].1, crate::value::BottomCause::Divergent.into());
                }
            }
            ctx.staged = Some(view.clone());
            // Each definition its own budget, as evolve gives it (Q-120).
            ctx.fuel = ctx.fuel_budget;
            let before = crate::effects_run();
            let v = engine.eval(&fields[*i].value, ctx);
            let ran = crate::effects_run() != before;
            ctx.staged = None;
            std::sync::Arc::make_mut(&mut view).insert_field(n, v.clone());
            out.push((*i, n.clone(), v, ran));
        }
        ctx.staged = Some(view);
        out
    }

    /// Q-127: over the whole (scratch) write, in one frame: each top-level
    /// field is tried with effects answered `_`. One that left an effect
    /// undone directly is observed here (the answer, `Some`). One that did it
    /// through a lazy record field stays a recipe — in `oo evolve` for the
    /// commit (D129); elsewhere it is observed after the write lands
    /// (`late`), on the records the write made.
    pub fn observe_write(&self, engine: &Ouroboros, fields: &[&Field]) -> (Vec<Option<Value>>, Vec<bool>) {
        let mut ctx = self.write_frame(engine);
        let defer = crate::DEFER_LAZY.with(|c| c.get());
        let mut picked = Vec::new();
        let mut late = vec![false; fields.len()];
        crate::WRITE_NAMES.with(|w| *w.borrow_mut() = Some(fields.iter().filter_map(|f| Self::top_name(f)).collect()));
        for (i, f) in fields.iter().enumerate() {
            let Some(n) = Self::top_name(f) else { continue };
            if !matches!(self.staged.data.get(&n), Some(Value::Thunk { .. })) {
                continue;
            }
            let (skipped, own, hit, read) = Self::try_field(engine, f, &ctx);
            if skipped && !hit {
                picked.push((i, n, read, own));
            } else if skipped && hit && !defer {
                late[i] = true;
            }
        }
        crate::WRITE_NAMES.with(|w| *w.borrow_mut() = None);
        let mut out = vec![None; fields.len()];
        for (i, _, v, ran) in Self::observe_picked(engine, fields, &picked, &mut ctx) {
            // Step 17: pure all through, not only on its face (a cocoon).
            // Q-187 R-3: a ⊥ carries no label; one that did no effect here is
            // a reading of what it reads, and stays its recipe.
            if ran || !(label_inside(&v) || matches!(&v, Value::Bottom(d) if d.cause.may_heal())) {
                out[i] = Some(v);
            }
        }
        (out, late)
    }

    /// Q-127: the `late` fields, observed once the write has landed, on the
    /// records it made; the answers replace their recipes.
    pub fn observe_late(&mut self, engine: &Ouroboros, fields: &[&Field], late: &[bool]) {
        if !late.iter().any(|b| *b) {
            return;
        }
        let mut ctx = self.write_frame(engine);
        let mut picked = Vec::new();
        for (i, f) in fields.iter().enumerate() {
            if !late[i] {
                continue;
            }
            if let Some(n) = Self::top_name(f) {
                let (_, _, _, read) = Self::try_field(engine, f, &ctx);
                picked.push((i, n, read, true));
            }
        }
        for (_, n, v, _) in Self::observe_picked(engine, fields, &picked, &mut ctx) {
            if self.session_delta.data.contains_key(&n) {
                self.session_delta.data.insert(n.clone(), v.clone());
            }
            std::sync::Arc::make_mut(&mut self.staged).insert_field(&n, v);
        }
    }

    pub fn observe_field_apart(&mut self, engine: &Ouroboros, name: &str) -> Value {
        let held = std::sync::Arc::make_mut(&mut self.staged).data.shift_remove(name);
        let path = Path {
            anchor: PathAnchor::Bare,
            segments: vec![name.to_string()],
            span: nlang_parser::ast::Span { start: 0, end: 0 },
        };
        match held {
            // As `resolve_path` reads a field: a reference stays a reference
            // (a Ref-mediated observation is the structural view, SYNTAX_07
            // §4 #6); anything else is forced at its coordinate.
            Some(Value::Ref(r)) => self.observe_with(engine, |_, _| Value::Ref(r)),
            // One step, as `observe` takes a path's value: a held reference
            // is observed as the reference (SYNTAX_07 §4 #6).
            Some(v) => self.observe_with(engine, |engine, ctx| engine.force_once(v, ctx)),
            None => self.observe(engine, &path),
        }
    }

    /// Create a #refine Commit with geometric monotonicity verification.
    pub fn refine(
        &mut self,
        engine: &Ouroboros,
        base_dir: &std::path::Path,
        source_caids: Vec<ContentHash>,
        target_caids: Vec<ContentHash>,
        authority: Option<AuthorityInfo>,
        meta: crate::value::CommitMeta,
        signer: Option<&crate::value::Identity>,
    ) -> Result<ContentHash> {
        // Local refine installs a commit and moves HEAD. A lost point would
        // start a new chain. No commit note keeps the genesis refine path.
        Self::refuse_lost_context(engine, base_dir)?;
        engine.clear_force_memo();
        // Step 1: verify geometric monotonicity (new & old = new)
        //
        // ACCEPTANCE REPAIR (cas_integrity arc). This was `if let (Ok, Ok)`,
        // so ANY failure to load either operand silently skipped the check.
        // Skipping on ABSENCE is spec'd — REAL_03 §9.1 opaque mode covers a
        // CAID the engine cannot compute. Skipping on CORRUPTION is not:
        // §9.1 is about CAIDs we cannot evaluate, not about bytes that lie.
        //
        // Demonstrated before the repair, as a paired discriminator:
        //   untampered, monotonicity-violating direction
        //     → "new ⋢ old: refinement fails geometric monotonicity"
        //   SAME direction after editing the target object's bytes in place
        //     → passes step 1 entirely, stops only at authority
        // Tampering bought a skip of the geometric check. Detection existed
        // as of this arc; this call site was discarding it.
        for src in &source_caids {
            for tgt in &target_caids {
                let load = |h: &ContentHash| -> Result<Option<Value>> {
                    match engine.store.get_value(h) {
                        Ok(v) => Ok(Some(v)),
                        Err(e) => match e.downcast_ref::<crate::storage::StoreReadError>() {
                            // Not held locally — opaque, REAL_03 §9.1.
                            Some(crate::storage::StoreReadError::NotFound { .. }) | None => {
                                Ok(None)
                            }
                            Some(crate::storage::StoreReadError::StandardRootUnavailable {
                                ..
                            }) => Err(anyhow::anyhow!("refine operand cannot be opened: {}", e)),
                            Some(crate::storage::StoreReadError::Unreadable { .. }) => {
                                Err(anyhow::anyhow!("refine operand cannot be read: {}", e))
                            }
                            // Present and lying, or present and undecodable:
                            // the check cannot be performed, and pretending it
                            // passed is the fail-open this arc exists to close.
                            Some(other) => Err(anyhow::anyhow!(
                                "refine operand cannot be verified: {}",
                                other
                            )),
                        },
                    }
                };
                if let (Some(src_val), Some(tgt_val)) = (load(src)?, load(tgt)?) {
                    let meet = engine.unify_unmetered(tgt_val.clone(), src_val.clone(), &mut engine.eval_context());
                    if meet.content_hash() != tgt_val.content_hash() {
                        return Err(anyhow::anyhow!(
                            "new ⋢ old: refinement fails geometric monotonicity"
                        ));
                    }
                }
            }
        }

        // Step 1b: authority. Membership is decided here, before a
        // whole-commit signature exists, because the recorded word is part
        // of the value that signature covers.
        let architect_reg = engine
            .architect_registry
            .read()
            .map_err(|e| anyhow::anyhow!("{:?}", e))?;
        // Epoch judgment: exempt only in genesis state (no HEAD) or before any architect registered
        let bootstrap_exempt = self.head.is_none() || architect_reg.is_empty();
        let (authority, authority_status) = if engine.store.signs_the_commit() {
            let pk = if let Some(id) = signer {
                Some(hex::encode(&id.public_key))
            } else {
                authority.as_ref().map(|a| a.signer_pubkey_hex.clone())
            };
            if let Some(pk) = pk {
                let skip = bootstrap_exempt && architect_reg.is_empty();
                if !skip && !architect_reg.contains(&pk) {
                    return Err(anyhow::anyhow!(
                        "authority verification failed: signer {pk} not in architect_registry"
                    ));
                }
                let word = if skip { "unverified" } else { "verified" };
                (authority, Some(word.to_string()))
            } else if bootstrap_exempt {
                (None, Some("unverified".to_string()))
            } else {
                return Err(anyhow::anyhow!(
                    "authority verification failed: missing %authority on non-bootstrap refine"
                ));
            }
        } else {
            let payload = crate::authority::compute_refine_payload(&source_caids, &target_caids);
            let word = match crate::authority::verify_refine_authority(
                authority.as_ref(),
                &payload,
                &architect_reg,
                bootstrap_exempt,
            ) {
                crate::authority::AuthVerifyResult::Valid => "verified",
                crate::authority::AuthVerifyResult::Exempt => "unverified",
                crate::authority::AuthVerifyResult::Invalid(reason) => {
                    return Err(anyhow::anyhow!("authority verification failed: {}", reason));
                }
            };
            (authority, Some(word.to_string()))
        };

        // Step 1c: Shadow scan — identify historical commits that directly reference source CAIDs
        // REAL_03 §6.6: do not silently truncate on corruption (v0.2.43 refine
        // precedent). NotFound/opaque → current behaviour; CaidMismatch /
        // ObjectUndecodable → record incident, stop scan, flag incomplete.
        //
        // ACCEPTANCE REPAIR (peer-fetch arc). The delivery recorded the failure
        // with its true kind and then recorded a SECOND incident, for the same
        // address, whose kind was hard-coded `Mismatch`. Measured:
        //
        //   integrity #undecodable: requested <X> source=shadow-scan
        //   integrity #mismatch:    requested <X> source=shadow-scan-truncated
        //
        // One object, one address, two contradictory verdicts — and the second
        // one false. §6.6 條款三 exists so the three outcomes stay separable;
        // an audit line that asserts the wrong one is worse than a missing one.
        // Now a single incident carries the true kind and says it truncated.
        const SHADOW_SCAN_DEPTH: usize = 16;
        let mut shadow_affected: Vec<ContentHash> = Vec::new();
        {
            let mut current = self.head.clone();
            let mut depth = 0;
            while let Some(ref ch) = current.clone() {
                if depth >= SHADOW_SCAN_DEPTH {
                    break;
                }
                depth += 1;
                let (_resolved, commit) = match engine.store.open_commit(ch) {
                    Ok(c) => c,
                    Err(e) => match e.downcast_ref::<crate::storage::StoreReadError>() {
                        Some(crate::storage::StoreReadError::NotFound { .. }) | None => break,
                        Some(crate::storage::StoreReadError::StandardRootUnavailable {
                            ..
                        }) => {
                            return Err(anyhow::anyhow!(
                                "refine shadow scan cannot open commit {ch}: {}",
                                e
                            ));
                        }
                        Some(crate::storage::StoreReadError::Unreadable { .. }) => {
                            return Err(anyhow::anyhow!(
                                "refine shadow scan cannot read commit {ch}: {}",
                                e
                            ));
                        }
                        Some(other) => {
                            let kind = match other {
                                crate::storage::StoreReadError::CaidMismatch { .. } => {
                                    crate::IntegrityKind::Mismatch
                                }
                                crate::storage::StoreReadError::ObjectUndecodable { .. } => {
                                    crate::IntegrityKind::Undecodable
                                }
                                crate::storage::StoreReadError::NotFound { .. } => unreachable!(),
                                crate::storage::StoreReadError::StandardRootUnavailable {
                                    ..
                                } => {
                                    unreachable!("handled by the abort arm above")
                                }
                                crate::storage::StoreReadError::Unreadable { .. } => {
                                    unreachable!("handled by the abort arm above")
                                }
                            };
                            engine.record_integrity(ch, "shadow-scan-truncated", kind);
                            break;
                        }
                    },
                };
                let root_val = match engine.store.get_value(&commit.root) {
                    Ok(v) => v,
                    Err(e) => match e.downcast_ref::<crate::storage::StoreReadError>() {
                        Some(crate::storage::StoreReadError::NotFound { .. }) | None => {
                            let d = hex::encode(&ch.digest);
                            current = crate::savepoint::previous_commit(base_dir, &commit, &d)?;
                            continue;
                        }
                        Some(crate::storage::StoreReadError::StandardRootUnavailable {
                            ..
                        }) => {
                            return Err(anyhow::anyhow!(
                                "refine shadow scan cannot open root of commit {ch}: {}",
                                e
                            ));
                        }
                        Some(crate::storage::StoreReadError::Unreadable { .. }) => {
                            return Err(anyhow::anyhow!(
                                "refine shadow scan cannot read root of commit {ch}: {}",
                                e
                            ));
                        }
                        Some(other) => {
                            let kind = match other {
                                crate::storage::StoreReadError::CaidMismatch { .. } => {
                                    crate::IntegrityKind::Mismatch
                                }
                                crate::storage::StoreReadError::ObjectUndecodable { .. } => {
                                    crate::IntegrityKind::Undecodable
                                }
                                crate::storage::StoreReadError::NotFound { .. } => unreachable!(),
                                crate::storage::StoreReadError::StandardRootUnavailable {
                                    ..
                                } => {
                                    unreachable!("handled by the abort arm above")
                                }
                                crate::storage::StoreReadError::Unreadable { .. } => {
                                    unreachable!("handled by the abort arm above")
                                }
                            };
                            engine.record_integrity(
                                &commit.root,
                                &format!("shadow-scan-truncated (root of commit {ch})"),
                                kind,
                            );
                            break;
                        }
                    },
                };
                // ACCEPTANCE REPAIR (Q-079). This walked the public axis only.
                // From this arc a root `~` field reaches the root, and a commit
                // whose root holds the source there was not listed. Measured on
                // the delivery: `p: { z: 7 }` → `Shadow: 1 historical
                // commit(s)`; `~p: { z: 7 }` → no shadow. The local axis is an
                // axis of the root (REAL_03 §6); no root held one before this
                // arc, so no recorded `shadow` list moves.
                if let Value::Combo(ref cv) = root_val {
                    let fields = cv
                        .all_fields_iter()
                        .map(|(_, v)| v)
                        .chain(cv.local.values().cloned());
                    'field_scan: for fv in fields {
                        let fh = fv.content_hash();
                        for src in &source_caids {
                            if &fh == src {
                                shadow_affected.push(ch.clone());
                                break 'field_scan;
                            }
                        }
                    }
                }
                let d = hex::encode(&ch.digest);
                current = crate::savepoint::previous_commit(base_dir, &commit, &d)?;
            }
        }

        // Step 1d: cycle detection — reject if source→target would close a refine cycle
        {
            let map = engine
                .refine_map
                .read()
                .map_err(|e| anyhow::anyhow!("{:?}", e))?;
            for src in &source_caids {
                let src_str = src.to_string();
                for tgt in &target_caids {
                    if src == tgt {
                        continue;
                    }
                    let mut stack = vec![tgt.to_string()];
                    let mut seen = std::collections::HashSet::new();
                    while let Some(current) = stack.pop() {
                        if current == src_str {
                            return Err(anyhow::anyhow!(
                                "refine cycle detected: {} → {} would create a cycle",
                                src_str,
                                tgt
                            ));
                        }
                        if seen.insert(current.clone()) {
                            if let Some(nexts) = map.get(&current) {
                                stack.extend(nexts.iter().cloned());
                            }
                        }
                    }
                }
            }
        }

        // Step 2: build Refine Commit
        let current_root_hash = match &self.head {
            Some(h) => engine.store.get_commit(h)?.root.clone(),
            None => engine.store.put_value(&Value::Combo((*self.root).clone()))?,
        };
        let mut commit = Commit {
            parent: None,
            root: current_root_hash,
            meta,
            kind: CommitKind::Refine,
            refine_info: Some(RefineInfo {
                source_caids: source_caids.clone(),
                target_caids: target_caids.clone(),
                authority,
                shadow_affected,
                authority_status,
            }),
            cache_id: crate::value::default_cache_id(),
        };
        if engine.store.signs_the_commit() {
            let supplied = commit
                .refine_info
                .as_ref()
                .and_then(|info| info.authority.clone());
            if signer.is_some() || supplied.is_some() {
                let mut unsigned = commit.clone();
                if let Some(info) = unsigned.refine_info.as_mut() {
                    info.authority = None;
                }
                let body = crate::store_codec::commit_body(&unsigned);
                let caid = crate::store_codec::commit_body_address(&body)?;
                let payload = format!("refine-commit:v1:{caid}");
                if let Some(id) = signer {
                    let signed = crate::authority::sign_commit(&caid.to_string(), id)
                        .map_err(|e| anyhow::anyhow!("Signing failed: {e}"))?;
                    if let Some(info) = commit.refine_info.as_mut() {
                        info.authority = Some(signed);
                    }
                } else if let Some(auth) = supplied {
                    crate::authority::check_commit_signature(&auth, payload.as_bytes()).map_err(
                        |e| anyhow::anyhow!("authority verification failed: {e}"),
                    )?;
                }
            }
        }
        let commit_hash = engine.store.put_commit(&commit)?;
        let previous_head = self.head.clone();
        // Circle before HEAD. A failure here has not moved HEAD.
        let ancestor = previous_head.as_ref().map(|h| hex::encode(&h.digest));
        crate::savepoint::record_commit(base_dir, &commit_hash, None, ancestor.as_deref())?;
        engine.store.set_head(base_dir, &commit_hash)?;
        self.head = Some(commit_hash.clone());

        // Step 3: update RefineMap
        let mut map = engine
            .refine_map
            .write()
            .map_err(|e| anyhow::anyhow!("{:?}", e))?;
        for src in &source_caids {
            let targets: Vec<String> = target_caids.iter().map(|t| t.to_string()).collect();
            map.entry(src.to_string()).or_default().extend(targets);
        }

        Ok(commit_hash)
    }
}

/// D132: what each cell reads as ⊥. For each bottom, an array indexed by
/// cell: the next cell toward that bottom (the shortest way), or none. Two
/// walks are matched by coordinate: a cell is the first one at its
/// coordinate, which reaches what every cell there reaches.
#[derive(Default)]
pub struct BottomsRead {
    home: Vec<std::sync::Arc<str>>,
    /// per cell: (next cell, the segment it adds) for each of its edges
    succ: Vec<Vec<(u32, std::sync::Arc<str>)>>,
    /// the first cell at each coordinate
    first: std::collections::HashMap<std::sync::Arc<str>, u32>,
    /// the bottoms: their cell, and for each cell the next cell toward it
    tops: Vec<u32>,
    next: Vec<Vec<u32>>,
    /// a bottom by its coordinate
    top_at: std::collections::HashMap<std::sync::Arc<str>, u32>,
}

const NO_WAY: u32 = u32::MAX;

impl BottomsRead {
    /// P2f (store form): each cell that reads a ⊥ cell it does not hold,
    /// with that cell's cause (`own`: the ⊥ cells and their causes).
    pub(crate) fn readers_of_bottoms(&self, own: &[(String, String)]) -> Vec<(String, String)> {
        let cause: std::collections::HashMap<&str, &str> =
            own.iter().map(|(h, c)| (h.as_str(), c.as_str())).collect();
        let n = self.home.len();
        // edges that add no segment: the cell's reading is the next cell's
        let mut pred: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (u, out) in self.succ.iter().enumerate() {
            for (v, seg) in out {
                if seg.is_empty() {
                    pred[*v as usize].push(u);
                }
            }
        }
        let mut out = Vec::new();
        for &x in &self.tops {
            let x = x as usize;
            let Some(c) = cause.get(&*self.home[x]) else { continue };
            let mut seen = vec![false; n];
            seen[x] = true;
            let mut queue = std::collections::VecDeque::from([x]);
            while let Some(v) = queue.pop_front() {
                for &u in &pred[v] {
                    if !seen[u] {
                        seen[u] = true;
                        queue.push_back(u);
                        if !self.home[u].is_empty() && self.home[u] != self.home[x] {
                            out.push((self.home[u].to_string(), c.to_string()));
                        }
                    }
                }
            }
        }
        out
    }

    fn reads(&self, t: u32, u: u32) -> bool {
        self.tops[t as usize] == u || self.next[t as usize][u as usize] != NO_WAY
    }

    /// Each (cell, bottom) pair `self` has and `before` does not, in order of
    /// (cell, bottom) coordinates, until `f` answers.
    pub(crate) fn each_fresh<T>(&self, before: &BottomsRead, mut f: impl FnMut(&str, u32, u32) -> Option<T>) -> Option<T> {
        let mut cells: Vec<(&std::sync::Arc<str>, u32)> = self.first.iter().map(|(h, &u)| (h, u)).filter(|(h, _)| !h.is_empty()).collect();
        cells.sort();
        let mut tops: Vec<(&std::sync::Arc<str>, u32)> = self.top_at.iter().map(|(h, &t)| (h, t)).collect();
        tops.sort();
        let was: Vec<Option<u32>> = tops.iter().map(|(h, _)| before.top_at.get(*h).copied()).collect();
        for (cell, u) in cells {
            let had = before.first.get(cell).copied();
            for (k, &(_, t)) in tops.iter().enumerate() {
                if !self.reads(t, u) {
                    continue;
                }
                let old = matches!((had, was[k]), (Some(bu), Some(bt)) if before.reads(bt, bu));
                if old {
                    continue;
                }
                if let Some(out) = f(cell, t, u) {
                    return Some(out);
                }
            }
        }
        None
    }

    /// The coordinate a cell reads a bottom at, as far as `further` asks for
    /// another field: past that it only grows, and what a written coordinate
    /// covers is settled.
    pub(crate) fn coordinate_within(&self, t: u32, u: u32, further: impl Fn(&str) -> bool) -> String {
        let next = &self.next[t as usize];
        let mut at = self.home[u as usize].to_string();
        let mut w = u;
        while further(&at) && next[w as usize] != NO_WAY {
            let v = next[w as usize];
            let seg = self.succ[w as usize].iter().find(|(x, _)| *x == v).map(|(_, s)| s.clone()).unwrap_or_else(|| std::sync::Arc::from(""));
            if !seg.is_empty() {
                at = if at.is_empty() { seg.to_string() } else { format!("{at}.{seg}") };
            }
            w = v;
        }
        at
    }

    /// The coordinate a cell reads a bottom at: the cell's own, then the
    /// fields toward the bottom (the shortest way).
    pub(crate) fn coordinate(&self, t: u32, u: u32) -> String {
        self.coordinate_within(t, u, |_| true)
    }
}

/// Q-122 / D132: the bottoms of `c`. `pairs`: every cell that reads a bottom,
/// with that bottom's own cell, read at one coordinate (the shortest). `own`:
/// each bottom once, at its own cell, with its cause.
pub(crate) struct BottomReads {
    pub pairs: BottomsRead,
    pub own: Vec<(String, String)>,
}

/// Q-122 / D132: the coordinates of `c` whose reading is ⊥. A thunk is
/// forced one cell at a time on its own budget (Q-120); a thunk that carries
/// an effect, or waits for a context, is not forced. A name reads the cell it
/// names: the walk links it there and does not walk that cell again (Q-135
/// R-1) — what the walk costs is the cells written, however many ways lead
/// to them.
pub(crate) fn read_bottoms_of(engine: &Ouroboros, c: &ComboVal, standard: &ComboVal, pairs: bool) -> BottomReads {
    read_bottoms_with(engine, c, standard, pairs, false)
}

/// `labelled`: also force a thunk whose label is all in the cells it reads
/// (D131); it does no effect.
fn read_bottoms_with(engine: &Ouroboros, c: &ComboVal, standard: &ComboVal, pairs: bool, labelled: bool) -> BottomReads {
    let mut ctx = EvalContext::new(c.clone()).with_standard_root(standard.clone());
    ctx.memo_enabled = false;
    // Q-167: a bottom is reported where a reader reads one. A reader reads
    // through a live reference; with it kept, `<<_.b>> & 7` and `a + 1`
    // (`a: <<_.b>>`) met an unread reference and read as a conflict.
    ctx.preserve_refs = false;
    // Q-126: looking for ⊥ is bookkeeping; it does no effect.
    crate::bookkeeping(|| {
        crate::with_walk_kept(|| {
            let mut g = CellGraph { labelled, ..Default::default() };
            g.walk(engine, &Value::Combo(c.clone()), &mut ctx);
            g.reads(pairs)
        })
    })
}

/// How a thunk's cell comes to what it holds.
#[derive(Clone, Copy, PartialEq)]
enum Made {
    /// A record, list or tuple written there: its own cells.
    Written,
    /// A computation: what it makes there is its own, unless it is a record
    /// a cell already holds.
    Computed,
    /// A name: the cell it names.
    Named,
}

/// D132: cells, and which cells each reads.
#[derive(Default)]
struct CellGraph {
    home: Vec<String>,
    cause: Vec<Option<String>>,
    succ: Vec<Vec<(usize, String)>>,
    /// What a name or a computation may come to, and the cell holding it.
    known: std::collections::HashMap<ContentHash, usize>,
    computed: std::collections::VecDeque<(usize, Value, String, Made, bool)>,
    /// (cell, value, its coordinate, the name as written and the record it
    /// is written in, inside a record a call made)
    named: Vec<(usize, Option<Value>, Option<ContentHash>, String, Option<(Expr, String)>, bool)>,
    /// The first cell at each coordinate.
    at: std::collections::HashMap<String, usize>,
    /// The cell being walked is inside a record a call made.
    made_now: bool,
    /// Q-187 R-3: read what carries only the labels of what it reads.
    labelled: bool,
}

/// The fields or elements a record, list or tuple literal writes as a name.
fn names_written(v: &Value) -> Option<std::collections::HashMap<String, Expr>> {
    let Value::Thunk { expr, .. } = v else { return None };
    let is_name = |e: &Expr| matches!(e.kind, ExprKind::Path(_));
    match &expr.kind {
        ExprKind::Combo { fields, .. } => Some(
            fields
                .iter()
                .filter(|f| is_name(&f.value))
                .filter_map(|f| key_path(&f.key).map(|k| (k, f.value.clone())))
                .filter(|(k, _)| !k.contains('.'))
                .collect(),
        ),
        ExprKind::List(items) | ExprKind::Tuple(items) => {
            Some(items.iter().enumerate().filter(|(_, e)| is_name(e)).map(|(i, e)| (i.to_string(), e.clone())).collect())
        }
        _ => None,
    }
}

fn spelled_at(reads: &Option<&std::collections::HashMap<String, Expr>>, k: &str) -> Option<Expr> {
    reads.and_then(|r| r.get(k).cloned())
}

/// A made record nested past this many fields is past the horizon.
const CELL_DEPTH: usize = 256;

impl CellGraph {
    fn node(&mut self, home: &str) -> usize {
        self.at.entry(home.to_string()).or_insert(self.home.len());
        self.home.push(home.to_string());
        self.cause.push(None);
        self.succ.push(Vec::new());
        self.home.len() - 1
    }

    fn walk(&mut self, engine: &Ouroboros, root: &Value, ctx: &mut EvalContext) {
        self.cell(engine, root, "", false, None, ctx);
        loop {
            while let Some((n, v, path, made, in_made)) = self.computed.pop_front() {
                self.made_now = in_made || made == Made::Computed;
                let reads = names_written(&v);
                let forced = engine.force_cell(v, ctx);
                if let Some(m) = self.holds(engine, &forced, &path, made, reads.as_ref(), ctx) {
                    self.succ[n].push((m, String::new()));
                }
            }
            if self.named.is_empty() {
                break;
            }
            for (n, v, id, path, spelled, in_made) in std::mem::take(&mut self.named) {
                self.made_now = in_made;
                if let Some(m) = id.as_ref().and_then(|id| self.known.get(id).copied()) {
                    self.succ[n].push((m, String::new()));
                    continue;
                }
                if v.is_none() {
                    if let Some(m) = spelled.as_ref().and_then(|(expr, scope)| self.resolve(expr, scope)) {
                        self.succ[n].push((m, String::new()));
                    }
                    continue;
                }
                let v = v.expect("kept");
                let forced = if id.is_some() { v } else { engine.force_cell(v, ctx) };
                let placed = match (&forced, &spelled) {
                    (Value::Combo(c), Some((expr, scope))) if !in_made && !self.known.contains_key(&c.cycle_frame_digest()) => self.resolve(expr, scope),
                    _ => None,
                };
                if let Some(m) = placed {
                    self.succ[n].push((m, String::new()));
                    continue;
                }
                if let Some(m) = self.holds(engine, &forced, &path, Made::Named, None, ctx) {
                    self.succ[n].push((m, String::new()));
                }
            }
        }
    }

    /// What a thunk's cell came to: a cell already known (a name, or a
    /// computation that came to a record a cell holds), else cells of its own.
    fn holds(&mut self, engine: &Ouroboros, forced: &Value, path: &str, made: Made, reads: Option<&std::collections::HashMap<String, Expr>>, ctx: &mut EvalContext) -> Option<usize> {
        let id = match forced {
            Value::Thunk { .. } => return crate::walk_key(forced).and_then(|k| self.known.get(&k).copied()),
            Value::Combo(c) if made != Made::Written => Some(c.cycle_frame_digest()),
            Value::Bottom(_) if made == Made::Named => Some(forced.content_hash()),
            _ => None,
        };
        if let Some(m) = id.and_then(|id| self.known.get(&id).copied()) {
            return Some(m);
        }
        self.cell(engine, forced, path, true, reads, ctx)
    }

    /// `forced`: `v` is what `force_cell` gave. A record written as a value
    /// is passed through it first, so that a name reading it later (forced
    /// the same way) is known by the same digest.
    fn cell(&mut self, engine: &Ouroboros, v: &Value, path: &str, forced: bool, reads: Option<&std::collections::HashMap<String, Expr>>, ctx: &mut EvalContext) -> Option<usize> {
        if path.matches('.').count() >= CELL_DEPTH {
            return None;
        }
        // Q-137: a record already worked out is what forcing it gives; it is
        // read where it is, not copied (a copy is its whole subtree).
        if let (false, Value::Combo(c)) = (forced, v) {
            if !crate::solid_record(c) {
                let v = engine.force_cell(v.clone(), ctx);
                return self.cell(engine, &v, path, true, reads, ctx);
            }
        }
        match v {
            Value::Bottom(d) => {
                let coord = if path.is_empty() { d.path.clone().filter(|s| !s.is_empty()).unwrap_or_default() } else { path.to_string() };
                let n = self.node(&coord);
                self.cause[n] = Some(format!("#{}", d.cause.as_tag()));
                self.known.entry(v.content_hash()).or_insert(n);
                Some(n)
            }
            Value::Combo(c) => {
                // Q-136: inside a value a computation made, a record the
                // graph already holds is that cell; it is not walked again.
                let digest = c.cycle_frame_digest();
                if self.made_now {
                    if let Some(&m) = self.known.get(&digest) {
                        return Some(m);
                    }
                }
                let n = self.node(path);
                self.known.entry(digest).or_insert(n);
                // D118: a field of a met node is read in the met node; the fields
                // of one node share its views (one view per field is N²).
                let mut views = Vec::new();
                for (prefix, axis) in [("", &c.data), ("@", &c.types), ("/", &c.rules), ("%", &c.meta), ("~", &c.local)] {
                    for (k, val) in axis.iter() {
                        // Q-192 R-2: what a function closes over is a view of
                        // the node it is written in (`capture_of_node`), only
                        // the names its body reads: no coordinate, and read
                        // alone its names are not the node's. A clash in the
                        // node is read at the node, one the body makes where
                        // it is applied.
                        if prefix == "%" && k == "closure" && c.meta.contains_key("code") {
                            continue;
                        }
                        let seg = format!("{prefix}{k}");
                        let child = if path.is_empty() { seg.clone() } else { format!("{path}.{seg}") };
                        // Q-137: only a thunk is rebound; anything else is read in place.
                        let val: std::borrow::Cow<Value> = if matches!(val, Value::Thunk { .. }) {
                            std::borrow::Cow::Owned(crate::value::rebind_in(c, val.clone(), &mut views))
                        } else {
                            std::borrow::Cow::Borrowed(val)
                        };
                        // A field written as a name reads that cell, though
                        // evaluating the literal may have put its value here.
                        let c_expr_reads = reads;
                        if prefix.is_empty() && !matches!(*val, Value::Thunk { .. }) && reads.is_some_and(|r| r.contains_key(k.as_str())) {
                            let m = self.node(&child);
                            let spelled = spelled_at(&c_expr_reads, k).map(|e| (e, path.to_string()));
                            // Known by its digest now; the value is kept only
                            // where the walk may have to read it cell by cell.
                            let as_read = engine.force_cell(val.into_owned(), ctx);
                            let id = match &as_read {
                                Value::Combo(c) => Some(c.cycle_frame_digest()),
                                Value::Bottom(_) => Some(as_read.content_hash()),
                                _ => None,
                            };
                            let keep = if self.made_now || id.is_none() { Some(as_read) } else { None };
                            self.named.push((m, keep, id, child, spelled, self.made_now));
                            self.succ[n].push((m, seg));
                            continue;
                        }
                        if let Some(m) = self.cell(engine, &val, &child, false, None, ctx) {
                            self.succ[n].push((m, seg));
                        }
                    }
                }
                Some(n)
            }
            Value::Union(items) => {
                let n = self.node(path);
                for item in items {
                    if let Some(m) = self.cell(engine, item, path, false, None, ctx) {
                        self.succ[n].push((m, String::new()));
                    }
                }
                Some(n)
            }
            // Nothing that carries an effect is forced (evolve observes
            // nothing, D46 ②).
            Value::Thunk { effect, expr, closure, .. }
                if !effect.is_pure()
                    && !(self.labelled && {
                        let mut at = ctx.clone();
                        at.scopes = closure.clone();
                        engine.own_effect(expr, &at).is_pure()
                    }) =>
            {
                None
            }
            // An open term reads its input where it is used, not here.
            Value::Thunk { expr, .. } if nlang_parser::tier::has_free_dollar(expr) => None,
            Value::Thunk { expr, .. } => {
                let n = self.node(path);
                if let Some(k) = crate::walk_key(v) {
                    self.known.entry(k).or_insert(n);
                }
                let scope = path.rsplit_once('.').map(|(p, _)| p.to_string()).unwrap_or_default();
                match &expr.kind {
                    ExprKind::Path(_) => self.named.push((n, Some(v.clone()), None, path.to_string(), Some(((**expr).clone(), scope)), self.made_now)),
                    ExprKind::Combo { .. } | ExprKind::List(_) | ExprKind::Tuple(_) => {
                        self.computed.push_back((n, v.clone(), path.to_string(), Made::Written, self.made_now))
                    }
                    _ => self.computed.push_back((n, v.clone(), path.to_string(), Made::Computed, self.made_now)),
                }
                Some(n)
            }
            _ => None,
        }
    }

    /// A name as written in the universe's own records: the nearest
    /// enclosing record (or the root) that has its first segment, then the
    /// rest of it, if every step is a cell the walk has.
    fn resolve(&self, expr: &Expr, scope: &str) -> Option<usize> {
        let ExprKind::Path(p) = &expr.kind else { return None };
        let segs: Vec<&str> = p.segments.iter().map(|s| s.trim()).collect();
        let (first, rest) = segs.split_first()?;
        let tail = |head: String| rest.iter().fold(head, |a, s| format!("{a}.{s}"));
        match p.anchor {
            nlang_parser::ast::PathAnchor::Root => self.at.get(&tail(first.to_string())).copied(),
            nlang_parser::ast::PathAnchor::Bare => {
                let mut pre = scope.to_string();
                loop {
                    let head = if pre.is_empty() { first.to_string() } else { format!("{pre}.{first}") };
                    if self.at.contains_key(&head) {
                        return self.at.get(&tail(head)).copied();
                    }
                    if pre.is_empty() {
                        return None;
                    }
                    pre = pre.rsplit_once('.').map(|(p, _)| p.to_string()).unwrap_or_default();
                }
            }
            _ => None,
        }
    }

    /// For each bottom, the cells that reach it (one reverse walk each),
    /// read at the shortest coordinate.
    fn reads(&self, pairs: bool) -> BottomReads {
        let n = self.home.len();
        let mut own: Vec<(String, String)> =
            (0..n).filter_map(|x| self.cause[x].as_ref().map(|c| (self.home[x].clone(), c.clone()))).collect();
        own.sort();
        own.dedup();
        let mut read = BottomsRead::default();
        if !pairs {
            return BottomReads { pairs: read, own };
        }
        let mut pred: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (u, out) in self.succ.iter().enumerate() {
            for (v, _) in out {
                pred[*v].push(u);
            }
        }
        read.home = self.home.iter().map(|h| std::sync::Arc::from(h.as_str())).collect();
        read.succ = self.succ.iter().map(|out| out.iter().map(|(v, seg)| (*v as u32, std::sync::Arc::from(seg.as_str()))).collect()).collect();
        for (u, h) in read.home.iter().enumerate() {
            read.first.entry(h.clone()).or_insert(u as u32);
        }
        for x in 0..n {
            if self.cause[x].is_none() || read.top_at.contains_key(&read.home[x]) {
                continue;
            }
            let t = read.tops.len() as u32;
            read.tops.push(x as u32);
            read.top_at.insert(read.home[x].clone(), t);
            // the next cell from each cell toward x (shortest)
            let mut next = vec![NO_WAY; n];
            let mut queue = std::collections::VecDeque::from([x]);
            while let Some(v) = queue.pop_front() {
                for &u in &pred[v] {
                    if u == x || next[u] != NO_WAY {
                        continue;
                    }
                    next[u] = v as u32;
                    queue.push_back(u);
                }
            }
            read.next.push(next);
        }
        BottomReads { pairs: read, own }
    }
}

/// Q-122: the coordinate a field's key names (`r`, `@T`, `a.b`); `None` for
/// a pattern key (a table row).
fn key_path(key: &FieldKey) -> Option<String> {
    Some(match key {
        FieldKey::Named { name, prefix } => {
            let p = match prefix {
                Some(Prefix::Logic) => "/",
                Some(Prefix::Type) => "@",
                Some(Prefix::Meta) => "%",
                Some(Prefix::Private) | Some(Prefix::Local) => "~",
                _ => "",
            };
            format!("{p}{}", name.trim())
        }
        FieldKey::Quoted(n) => n.trim().to_string(),
        FieldKey::Path(p) => p.segments.iter().map(|s| s.trim()).collect::<Vec<_>>().join("."),
        FieldKey::Pattern(_) => return None,
    })
}

/// Q-122: the coordinates a definition writes — into a record literal, each
/// field; anything else, the coordinate itself. A literal with a spread or a
/// table row keeps its own rules there (`own_rules`).
fn written_paths(at: &str, e: &Expr, out: &mut Vec<String>, own_rules: &mut Vec<String>) {
    match &e.kind {
        ExprKind::Combo { fields, .. } => {
            let mut any = false;
            for f in fields {
                match key_path(&f.key) {
                    Some(k) if !is_spread_field(f) => {
                        any = true;
                        let child = if at.is_empty() { k } else { format!("{at}.{k}") };
                        written_paths(&child, &f.value, out, own_rules);
                    }
                    _ => own_rules.push(at.to_string()),
                }
            }
            if !any {
                out.push(at.to_string());
            }
        }
        _ => out.push(at.to_string()),
    }
}

/// D128: a coordinate as a path of (axis, key) segments — the axis is the
/// part of a record the key lives in (data, `/`, `@`, `%`, `~%`, `~`).
pub type PinPath = Vec<(u8, String)>;

fn axis_of(key: &str) -> (u8, String) {
    let k = key.trim();
    if let Some(n) = k.strip_prefix("~%") {
        (4, n.to_string())
    } else if let Some(n) = k.strip_prefix('/') {
        (1, n.to_string())
    } else if let Some(n) = k.strip_prefix('@') {
        (2, n.to_string())
    } else if let Some(n) = k.strip_prefix('%') {
        (3, n.to_string())
    } else if let Some(n) = k.strip_prefix('~') {
        (5, n.to_string())
    } else {
        (0, k.to_string())
    }
}

fn axis_map(m: &ComboVal, a: u8) -> &indexmap::IndexMap<String, Value> {
    match a {
        0 => &m.data,
        1 => &m.rules,
        2 => &m.types,
        3 => &m.meta,
        4 => &m.system,
        _ => &m.local,
    }
}

fn axis_map_mut(m: &mut ComboVal, a: u8) -> &mut indexmap::IndexMap<String, Value> {
    match a {
        0 => &mut m.data,
        1 => &mut m.rules,
        2 => &mut m.types,
        3 => &mut m.meta,
        4 => &mut m.system,
        _ => &mut m.local,
    }
}

fn open_record(m: &ComboVal) -> bool {
    !m.closed
        && m.pending_spreads.is_empty()
        && m.spread_rows.is_empty()
        && m.relations.is_empty()
        && !m.is_pure_wrapper()
}

/// An open record a pin writes into, field by field: a record, or a pure
/// record literal still held as written (building it reads nothing — its
/// fields stay as written). A closed record, a spread, a relation, any
/// other recipe is a leaf.
fn record_of<'a>(engine: &Ouroboros, v: &'a Value) -> Option<std::borrow::Cow<'a, ComboVal>> {
    match v {
        Value::Combo(m) if open_record(m) => Some(std::borrow::Cow::Borrowed(m)),
        // Two records met but not yet built — a field reads a name (D118's
        // frame), or two record literals kept as their recipe (Q-092) — are
        // a record, field by field.
        Value::Thunk { expr, closure, .. }
            if matches!(&expr.kind, nlang_parser::ast::ExprKind::Meet(..))
                && closure.first().is_some_and(|f| crate::value::is_meet_frame(f)) =>
        {
            let mut sides = closure[0].local.values();
            let (l, r) = (sides.next()?, sides.next()?);
            meet_record(engine, l, r).map(std::borrow::Cow::Owned)
        }
        Value::Thunk { expr, closure, context, effect } => match &expr.kind {
            nlang_parser::ast::ExprKind::Meet(a, b) => {
                let side = |e: &nlang_parser::ast::Expr| Value::Thunk {
                    expr: std::sync::Arc::new(e.clone()),
                    closure: closure.clone(),
                    context: context.clone(),
                    effect: *effect,
                };
                meet_record(engine, &side(a), &side(b)).map(std::borrow::Cow::Owned)
            }
            _ => literal_record(engine, v).map(std::borrow::Cow::Owned),
        },
        _ => None,
    }
}

/// D143: the elements a list literal writes, in order; a spread of another
/// list literal writes that one's. `None`: it spreads something else, and only
/// evaluating that tells how many elements there are.
fn written_elements<'a>(items: &'a [Expr], out: &mut Vec<&'a Expr>) -> Option<()> {
    for item in items {
        match &item.kind {
            ExprKind::Spread(inner) => match &inner.kind {
                ExprKind::List(more) => written_elements(more, out)?,
                _ => return None,
            },
            _ => out.push(item),
        }
    }
    Some(())
}

/// D143: a list literal as the record it writes. Unlike a record's fields,
/// its elements are evaluated with it, and here there is no root to read a
/// name from: where one reads a name, every element stays as written.
fn literal_list(engine: &Ouroboros, items: &[Expr], v: &Value) -> Option<ComboVal> {
    let Value::Thunk { closure, context, .. } = v else { return None };
    let mut written = Vec::new();
    written_elements(items, &mut written)?;
    let none = std::collections::HashSet::new();
    let reads: Vec<Expr> = written
        .iter()
        .filter(|e| !matches!(e.kind, ExprKind::Atom(_)))
        .flat_map(|e| crate::eval::paths_read(e, &none))
        .collect();
    if reads.is_empty() {
        return forced_literal(engine, v);
    }
    // `^` does not count the list it is written in; below a coordinate of
    // its own an element would read one level off. Such a list is one value.
    if reads.iter().any(|e| matches!(&e.kind, ExprKind::Path(p) if matches!(p.anchor, PathAnchor::Parent(_)))) {
        return None;
    }
    // As a record's field is read in the record, an element is read in the
    // list: the frames of its closure are the nodes above it (D118).
    let kind = Value::Atom(AtomKind::Tag("list".to_string()), EffectTag::Pure, None);
    let mut list = ComboVal::new(indexmap::IndexMap::new(), false, indexmap::IndexMap::new(), EffectTag::Pure, vec![]);
    list.meta.insert("kind".to_string(), kind);
    list.node_id = crate::value::fresh_node_id();
    let mut frames = closure.clone();
    frames.push(std::sync::Arc::new(list.clone()));
    for (i, item) in written.into_iter().enumerate() {
        let held = Value::Thunk {
            expr: std::sync::Arc::new(item.clone()),
            closure: frames.clone(),
            context: context.clone(),
            effect: EffectTag::Pure,
        };
        list.data.insert(i.to_string(), held);
    }
    fresh_cache(&mut list);
    Some(list)
}

/// A pure record literal still held as written (building it reads nothing).
pub(crate) fn literal_record(engine: &Ouroboros, v: &Value) -> Option<ComboVal> {
    let Value::Thunk { expr, effect, .. } = v else { return None };
    if !effect.is_pure() {
        return None;
    }
    match &expr.kind {
        ExprKind::Combo { closed: false, relations, .. } if relations.is_empty() => {}
        // D143: a list literal is as much a record held as written.
        ExprKind::List(items) => return literal_list(engine, items, v),
        _ => return None,
    }
    forced_literal(engine, v)
}

/// A literal that reads nothing when it is built.
fn forced_literal(engine: &Ouroboros, v: &Value) -> Option<ComboVal> {
    let mut ctx = crate::EvalContext::new(ComboVal::default());
    ctx.memo_enabled = false;
    ctx.root_is_short = true;
    match engine.force(v.clone(), &mut ctx) {
        Value::Combo(m) if open_record(&m) => Some(m),
        _ => None,
    }
}

/// Two records as one, field by field: a field one side writes is that
/// side's; a field both write waits as their meet. The record is the node
/// both were met into (D118): a field reading a sibling resolves there.
fn meet_record(engine: &Ouroboros, l: &Value, r: &Value) -> Option<ComboVal> {
    let (l, r) = (record_of(engine, l)?, record_of(engine, r)?);
    let mut m = l.as_ref().clone();
    for a in 0u8..6 {
        for (k, rv) in axis_map(&r, a) {
            let met = match axis_map(&m, a).get(k) {
                Some(lv) => crate::value::pending_meet(lv.clone(), rv.clone()),
                None => rv.clone(),
            };
            axis_map_mut(&mut m, a).insert(k.clone(), met);
        }
    }
    m.effect = m.effect.union(r.effect);
    mark_met(&mut m, &[(l.node_id, &l.merged_from[..]), (r.node_id, &r.merged_from[..])]);
    fresh_cache(&mut m);
    Some(m)
}

fn entries(m: &ComboVal) -> Vec<((u8, String), &Value)> {
    let mut out = Vec::new();
    for a in 0u8..6 {
        for (k, v) in axis_map(m, a) {
            out.push(((a, k.clone()), v));
        }
    }
    out
}

fn walk_leaves(
    engine: &Ouroboros,
    v: &Value,
    path: &mut PinPath,
    out: &mut std::collections::BTreeSet<PinPath>,
) {
    if let Some(m) = record_of(engine, v) {
        let es = entries(&m);
        if !es.is_empty() {
            for (seg, fv) in es {
                path.push(seg);
                walk_leaves(engine, fv, path, out);
                path.pop();
            }
            return;
        }
    }
    out.insert(path.clone());
}

/// D143: how the refusal of a pin below a definition that is not held as a
/// record starts; the operator is shown the message only for this one.
pub const PIN_BELOW: &str = "`--pin` cannot write one field of ";

/// D143 (`SPEC_10` §2.2.3): the first place where a leaf of `leaves` is below
/// a definition `held` does not hold as a record. Its other fields are not
/// known without evaluating it, so overwriting there would drop them. `over`:
/// leaves pinned already — what `held` has at one of them is overwritten.
fn pin_below(
    engine: &Ouroboros,
    held: &ComboVal,
    leaves: &std::collections::BTreeSet<PinPath>,
    over: Option<&std::collections::BTreeSet<PinPath>>,
) -> Option<crate::value::BottomDetail> {
    fn spelled(p: &[(u8, String)]) -> String {
        let part = |(a, k): &(u8, String)| format!("{}{}", ["", "/", "@", "%", "~%", "~"][*a as usize], k);
        p.iter().map(part).collect::<Vec<_>>().join(".")
    }
    fn walk(
        engine: &Ouroboros,
        m: &ComboVal,
        t: &LeafTrie,
        at: &mut PinPath,
        over: Option<&std::collections::BTreeSet<PinPath>>,
    ) -> Option<PinPath> {
        for (seg, kid) in &t.kids {
            if kid.leaf {
                continue;
            }
            let Some(v) = axis_map(m, seg.0).get(&seg.1) else { continue };
            // A list is one value: writing it (its `%kind` with it) over what
            // is no record writes the coordinate, unlike one of its elements.
            let whole = kid.kids.iter().any(|(s, _)| s.0 == 3 && s.1 == "kind");
            at.push(seg.clone());
            // Pinned already as a whole: a leaf here, or a list with its `%kind`.
            let pinned = over.is_some_and(|o| {
                let mut kind = at.clone();
                kind.push((3, "kind".to_string()));
                o.contains(at) || o.contains(&kind)
            });
            if !pinned {
                match record_of(engine, v) {
                    Some(r) => {
                        if let Some(p) = walk(engine, &r, kid, at, over) {
                            return Some(p);
                        }
                    }
                    None if !whole && may_have_fields(v) => return Some(at.clone()),
                    None => {}
                }
            }
            at.pop();
        }
        None
    }
    let p = walk(engine, held, &trie_of(leaves), &mut Vec::new(), over)?;
    let name = spelled(&p);
    Some(crate::value::BottomDetail {
        cause: BottomCause::Conflict,
        path: Some(name.clone()),
        message: Some(format!(
            "{PIN_BELOW}`{name}`: it is not written as an open record, and its other fields would be lost. Pin the field where it is written, or pin `{name}` as a whole (a name, a record with a spread, or a closed record)"
        )),
        ..Default::default()
    })
}

/// D143: a definition whose text alone says it is no record: an atom, a
/// range, a calculation, a comparison, a function.
fn never_a_record(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Atom(_)
        | ExprKind::Range { .. }
        | ExprKind::Morphism { .. }
        | ExprKind::Interpolated(_)
        | ExprKind::Add(..)
        | ExprKind::Sub(..)
        | ExprKind::Mul(..)
        | ExprKind::Div(..)
        | ExprKind::Rem(..)
        | ExprKind::Eq(..)
        | ExprKind::Ne(..)
        | ExprKind::Lt(..)
        | ExprKind::Gt(..)
        | ExprKind::Lte(..)
        | ExprKind::Gte(..)
        | ExprKind::LatticeEq(..)
        | ExprKind::Probe(..) => true,
        ExprKind::Path(p) => {
            p.anchor == PathAnchor::Bare
                && p.segments.len() == 1
                && p.segments[0].trim().strip_prefix('@').is_some_and(crate::type_constraint::TypeConstraint::is_builtin_type_name)
        }
        _ => false,
    }
}

/// D143: a value written field by field -- an open record literal without a
/// spread, a list, or two of them met. Any other text that turns out to be a
/// record is one value, and a pin of it writes the whole coordinate.
fn written_by_field(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Combo { fields, closed: false, .. } => !fields.iter().any(is_spread_field),
        ExprKind::Combo { .. } | ExprKind::List(_) | ExprKind::Tuple(_) => true,
        ExprKind::Meet(a, b) => written_by_field(a) && written_by_field(b),
        _ => false,
    }
}

/// D143: whether a value that is not held as an open record may have fields a
/// leaf written below it would drop. A recipe may: only evaluating it tells.
fn may_have_fields(v: &Value) -> bool {
    match v {
        Value::Thunk { expr, .. } => !never_a_record(expr),
        Value::Ref(_) => true,
        Value::Combo(m) => {
            !(m.data.is_empty() && m.rules.is_empty() && m.types.is_empty() && m.local.is_empty())
                || !m.pending_spreads.is_empty()
                || !m.spread_rows.is_empty()
                || !m.relations.is_empty()
        }
        Value::Union(vs) => vs.iter().any(may_have_fields),
        _ => false,
    }
}

/// D128: the leaves a pin writes at its coordinates.
pub fn pin_leaves(
    engine: &Ouroboros,
    combo: &ComboVal,
    pin_coords: &std::collections::BTreeSet<String>,
) -> std::collections::BTreeSet<PinPath> {
    let mut out = std::collections::BTreeSet::new();
    for c in pin_coords {
        let mut seg = axis_of(c);
        let v = match axis_map(combo, seg.0).get(&seg.1) {
            Some(v) => v,
            None => match combo.local.get(c.trim().trim_start_matches('~')) {
                Some(v) => {
                    seg = (5, c.trim().trim_start_matches('~').to_string());
                    v
                }
                None => continue,
            },
        };
        let mut p = vec![seg];
        walk_leaves(engine, v, &mut p, &mut out);
    }
    out
}

/// The leaves as a tree: each node is visited once, whatever the number
/// of leaves under it. A node that is a leaf is written (or removed) whole.
#[derive(Default)]
struct LeafTrie {
    leaf: bool,
    kids: std::collections::BTreeMap<(u8, String), LeafTrie>,
}

fn trie_of(leaves: &std::collections::BTreeSet<PinPath>) -> LeafTrie {
    let mut t = LeafTrie::default();
    for p in leaves {
        let mut n = &mut t;
        for seg in p {
            n = n.kids.entry(seg.clone()).or_default();
        }
        n.leaf = true;
    }
    t
}

fn no_entries(m: &ComboVal) -> bool {
    (0u8..6).all(|a| axis_map(m, a).is_empty())
}

/// D118: a record a leaf was written into is the node it was met with
/// the pin's node there — what its fields read resolves in it.
fn mark_met(child: &mut ComboVal, olds: &[(u64, &[u64])]) {
    let mut from: Vec<u64> = Vec::new();
    for (id, merged) in olds {
        from.extend(merged.iter().copied());
        if *id != 0 {
            from.push(*id);
        }
    }
    if !from.is_empty() {
        from.sort_unstable();
        from.dedup();
        child.node_id = crate::value::fresh_node_id();
        child.merged_from = from;
    }
}

/// A record changed in place holds no stale address.
fn fresh_cache(m: &mut ComboVal) {
    m.cache_id = crate::value::default_cache_id();
    m.cycle_frame_id = crate::value::default_cache_id();
}

fn overwrite_node(engine: &Ouroboros, base: &mut ComboVal, src: &ComboVal, t: &LeafTrie) {
    for (seg, kid) in &t.kids {
        let Some(sv) = axis_map(src, seg.0).get(&seg.1) else { continue };
        if kid.leaf {
            // An empty record writes no leaf: a record already there stays.
            let empty = record_of(engine, sv).is_some_and(|r| no_entries(&r));
            if empty && matches!(axis_map(base, seg.0).get(&seg.1), Some(Value::Combo(_))) {
                continue;
            }
            axis_map_mut(base, seg.0).insert(seg.1.clone(), sv.clone());
            continue;
        }
        let Some(src_child) = record_of(engine, sv) else { continue };
        // What the definitions beside the leaves met into ⊥ stays ⊥: a leaf
        // written below it does not make the conflict go away (Q-122).
        if matches!(axis_map(base, seg.0).get(&seg.1), Some(Value::Bottom(_))) {
            continue;
        }
        // A list literal over what is no record is the list as written: the
        // coordinate is stored in the one form a plain write gives it.
        if matches!(sv, Value::Thunk { .. })
            && kid.kids.iter().any(|(s, _)| s.0 == 3 && s.1 == "kind")
            && !axis_map(base, seg.0).get(&seg.1).is_some_and(|v| record_of(engine, v).is_some())
        {
            axis_map_mut(base, seg.0).insert(seg.1.clone(), sv.clone());
            continue;
        }
        let src_ids = (src_child.node_id, src_child.merged_from.clone());
        let in_place = matches!(axis_map(base, seg.0).get(&seg.1), Some(Value::Combo(c)) if open_record(c));
        if in_place {
            if let Some(Value::Combo(c)) = axis_map_mut(base, seg.0).get_mut(&seg.1) {
                let old_ids = (c.node_id, c.merged_from.clone());
                overwrite_node(engine, c, &src_child, kid);
                mark_met(c, &[(src_ids.0, &src_ids.1[..]), (old_ids.0, &old_ids.1[..])]);
                fresh_cache(c);
            }
            continue;
        }
        let old = axis_map(base, seg.0)
            .get(&seg.1)
            .and_then(|c| record_of(engine, c))
            .map(std::borrow::Cow::into_owned);
        let old_ids = old.as_ref().map(|o| (o.node_id, o.merged_from.clone()));
        let mut child = old.unwrap_or_default();
        overwrite_node(engine, &mut child, &src_child, kid);
        let mut olds: Vec<(u64, &[u64])> = vec![(src_ids.0, &src_ids.1[..])];
        if let Some((id, merged)) = &old_ids {
            olds.push((*id, &merged[..]));
        }
        mark_met(&mut child, &olds);
        axis_map_mut(base, seg.0).insert(seg.1.clone(), Value::Combo(child));
    }
}

/// Whether `m` already has something at `path` (or a non-record above it).
fn touches(engine: &Ouroboros, m: &ComboVal, path: &[(u8, String)]) -> bool {
    let Some((seg, rest)) = path.split_first() else { return false };
    let Some(v) = axis_map(m, seg.0).get(&seg.1) else { return false };
    if rest.is_empty() {
        return true;
    }
    match record_of(engine, v) {
        Some(c) => touches(engine, &c, rest),
        None => true,
    }
}

/// `base` with each leaf of `src` written over it; the rest of `base` stays.
fn overwrite_leaves(
    engine: &Ouroboros,
    base: &ComboVal,
    src: &ComboVal,
    leaves: &std::collections::BTreeSet<PinPath>,
) -> ComboVal {
    let mut out = base.clone();
    overwrite_node(engine, &mut out, src, &trie_of(leaves));
    out.effect = out.effect.union(src.effect);
    out
}

/// Remove the leaves under this node; a record left empty goes too, and a
/// non-record on the way is what a leaf below it replaces.
fn remove_node(
    engine: &Ouroboros,
    m: &mut ComboVal,
    t: &LeafTrie,
    at: &mut PinPath,
    replaced: &mut std::collections::BTreeSet<PinPath>,
) -> bool {
    // What is not there is not taken: a record nothing is taken from is
    // left as it is stored.
    let mut gone: [std::collections::HashSet<String>; 6] = Default::default();
    let mut changed = false;
    for (seg, kid) in &t.kids {
        let Some(v) = axis_map(m, seg.0).get(&seg.1) else { continue };
        if kid.leaf {
            gone[seg.0 as usize].insert(seg.1.clone());
            continue;
        }
        at.push(seg.clone());
        let stripped = strip_value(engine, v, kid, at, replaced);
        at.pop();
        match stripped {
            Strip::Same => {}
            Strip::Gone => {
                gone[seg.0 as usize].insert(seg.1.clone());
            }
            Strip::Now(nv) => {
                axis_map_mut(m, seg.0).insert(seg.1.clone(), nv);
                changed = true;
            }
            Strip::NotRecord => {
                // A leaf below a non-record replaces it whole.
                gone[seg.0 as usize].insert(seg.1.clone());
                let mut p = at.clone();
                p.push(seg.clone());
                replaced.insert(p);
            }
        }
    }
    let took_here = gone.iter().any(|g| !g.is_empty());
    for (a, keys) in gone.iter().enumerate() {
        if !keys.is_empty() {
            axis_map_mut(m, a as u8).retain(|k, _| !keys.contains(k));
        }
    }
    // D118: a field left reads its node through the literal it was written
    // in; that literal no longer has what was taken here.
    if took_here {
        // The literal it was written in is this node, or one it was met from.
        let nodes: Vec<u64> = std::iter::once(m.node_id).chain(m.merged_from.iter().copied()).filter(|n| *n != 0).collect();
        // The fields share their literal: each literal is cut once.
        let mut cut: std::collections::HashMap<*const ComboVal, std::sync::Arc<ComboVal>> = Default::default();
        for a in 0u8..6 {
            for v in axis_map_mut(m, a).values_mut() {
                if let Value::Thunk { closure, .. } = v {
                    for f in closure.iter_mut() {
                        if !nodes.contains(&f.node_id) {
                            continue;
                        }
                        let new = cut
                            .entry(std::sync::Arc::as_ptr(f))
                            .or_insert_with(|| {
                                let mut g = (**f).clone();
                                for (b, keys) in gone.iter().enumerate() {
                                    if !keys.is_empty() {
                                        axis_map_mut(&mut g, b as u8).retain(|k, _| !keys.contains(k));
                                    }
                                }
                                fresh_cache(&mut g);
                                std::sync::Arc::new(g)
                            })
                            .clone();
                        *f = new;
                    }
                }
            }
        }
    }
    if took_here {
        fresh_cache(m);
    }
    changed || took_here
}

/// What taking leaves out of a value left.
enum Strip {
    /// Nothing was there to take: the value as it is stored.
    Same,
    /// Everything was taken.
    Gone,
    Now(Value),
    /// Not a record: a leaf below it replaces it whole.
    NotRecord,
}

/// The leaves of `t` taken out of `v`: a record; two records waiting for
/// their node (D118), each side as it is stored; any other form of a record
/// as the record it is. What nothing is taken from stays as it is stored.
fn strip_value(
    engine: &Ouroboros,
    v: &Value,
    t: &LeafTrie,
    at: &mut PinPath,
    replaced: &mut std::collections::BTreeSet<PinPath>,
) -> Strip {
    match v {
        Value::Combo(c) if open_record(c) => {
            let mut child = c.clone();
            if !remove_node(engine, &mut child, t, at, replaced) {
                Strip::Same
            } else if no_entries(&child) {
                Strip::Gone
            } else {
                Strip::Now(Value::Combo(child))
            }
        }
        Value::Thunk { expr, closure, .. }
            if matches!(&expr.kind, nlang_parser::ast::ExprKind::Meet(..))
                && closure.first().is_some_and(|f| crate::value::is_meet_frame(f)) =>
        {
            let mut sides = closure[0].local.values();
            let (Some(l), Some(r)) = (sides.next(), sides.next()) else { return Strip::NotRecord };
            let (sl, sr) = (strip_value(engine, l, t, at, replaced), strip_value(engine, r, t, at, replaced));
            if matches!((&sl, &sr), (Strip::Same, Strip::Same)) {
                return Strip::Same;
            }
            let side = |orig: &Value, s: Strip| match s {
                Strip::Same => Ok(Some(orig.clone())),
                Strip::Gone => Ok(None),
                Strip::Now(x) => Ok(Some(x)),
                Strip::NotRecord => Err(()),
            };
            match (side(l, sl), side(r, sr)) {
                (Err(()), _) | (_, Err(())) => Strip::NotRecord,
                (Ok(None), Ok(None)) => Strip::Gone,
                (Ok(Some(x)), Ok(None)) | (Ok(None), Ok(Some(x))) => Strip::Now(x),
                (Ok(Some(x)), Ok(Some(y))) => Strip::Now(crate::value::pending_meet(x, y)),
            }
        }
        // Any other form of a record (a literal held as written, a meet of
        // literals): as the record it is.
        _ => match record_of(engine, v) {
            Some(c) => {
                let mut child = c.into_owned();
                if !remove_node(engine, &mut child, t, at, replaced) {
                    Strip::Same
                } else if no_entries(&child) {
                    Strip::Gone
                } else {
                    Strip::Now(Value::Combo(child))
                }
            }
            None => Strip::NotRecord,
        },
    }
}

pub(crate) fn remove_leaves(
    engine: &Ouroboros,
    m: &ComboVal,
    leaves: &std::collections::BTreeSet<PinPath>,
) -> ComboVal {
    remove_leaves_noting(engine, m, leaves, &mut std::collections::BTreeSet::new())
}

/// `remove_leaves`, noting each non-record a leaf below it replaced whole.
pub(crate) fn remove_leaves_noting(
    engine: &Ouroboros,
    m: &ComboVal,
    leaves: &std::collections::BTreeSet<PinPath>,
    replaced: &mut std::collections::BTreeSet<PinPath>,
) -> ComboVal {
    let mut out = m.clone();
    let _ = remove_node(engine, &mut out, &trie_of(leaves), &mut Vec::new(), replaced);
    out
}

/// Q-125: the top-level coordinate a field of a write defines, written as a
/// name is read (no logic slash).
pub fn write_top(field: &Field) -> Option<String> {
    if is_spread_field(field) {
        return None;
    }
    let p = key_path(&field.key)?;
    let top = p.split('.').next().unwrap_or("").trim_start_matches('/').to_string();
    (!top.is_empty()).then_some(top)
}

/// Q-125: the top-level names `field`'s definition reads, as `write_top`
/// spells them.
pub fn reads_tops(field: &Field) -> std::collections::HashSet<String> {
    crate::eval::names_read(&field.value, &Default::default())
        .into_iter()
        .map(|n| n.trim_start_matches('/').to_string())
        .collect()
}

/// Q-187: whether `w` writes a key `root` does not have, at any depth of records.
fn writes_a_new_key(root: &ComboVal, w: &ComboVal) -> bool {
    w.data.iter().any(|(k, v)| match root.data.get(k) {
        None => true,
        Some(Value::Combo(r)) => match v {
            Value::Combo(c) => writes_a_new_key(r, c),
            _ => false,
        },
        Some(_) => false,
    })
}
