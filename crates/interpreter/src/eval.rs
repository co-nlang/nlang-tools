use crate::observation::{handle_resource_exhausted, needs_partial_body};
use crate::type_constraint::{get_type_constraint_name, is_type_value_combo, TypeConstraint};
use crate::value::{
    normalize_union, primary_bottom_from_culled, BottomCause, BottomDetail, ComboVal, EffectTag,
    RelOp as ValRelOp, ValRelation, Value,
};
use crate::{mbu, CmpOp, EvalContext, Ouroboros};
use indexmap::IndexMap;
use nlang_parser::ast::{AtomKind, Expr, ExprKind, FieldKey, PathAnchor, Prefix};
use num_bigint::BigInt;
use num_traits::{ToPrimitive, Zero};
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Debug, Clone, Copy)]
enum MathOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

/// Q-174 / SPEC_07 §1.2: a `@{ P }` beside a binder on an arrow's left side
/// is the binder's pattern, as `x @(P)` is. The parser reads `x @{ 4.. }` as
/// a juxtaposition (`@{` is one token); on the left of `->` there is nothing
/// to apply, so it is read as the annotation it was written as.
fn annotation_of_param(param: &Expr) -> Option<(&Expr, &Expr)> {
    match &param.kind {
        ExprKind::TypeAnnotation(binder, ty) => Some((binder, ty)),
        ExprKind::Apply(binder, ty)
            if matches!(ty.kind, ExprKind::AnonSet(_))
                && (binder_name(binder).is_some() || matches!(binder.kind, ExprKind::Atom(AtomKind::Top))) =>
        {
            Some((binder, ty))
        }
        _ => None,
    }
}

/// A value that has settled and is neither `#true` nor `#false`: an atom
/// (number, string, other tag, unit) or a list (G6; D136 reads a list as a
/// value). `_`, `_|_`, a record with no `%val` and a union are not.
fn is_settled_non_bool(v: &Value) -> bool {
    match v {
        Value::Atom(AtomKind::Top | AtomKind::Bottom, _, _) => false,
        Value::Atom(..) => true,
        Value::Combo(c) => c
            .get_field("%kind")
            .map(|k| k.to_string_plain() == "#list")
            .unwrap_or(false),
        _ => false,
    }
}

/// Names bound by an arrow parameter. Only bare one-segment paths bind a
/// lexical name; all other parameter shapes are dispatch patterns.
fn morphism_parameter_names(param: &Expr) -> HashSet<String> {
    let mut names = HashSet::new();
    if let Some((inner, _)) = annotation_of_param(param) {
        // `x @T` binds `x`. The type side is the pattern, not a binder.
        names.extend(morphism_parameter_names(inner));
        return names;
    }
    match &param.kind {
        ExprKind::Path(p) if p.anchor == PathAnchor::Bare && p.segments.len() == 1 => {
            names.insert(p.segments[0].trim().to_string());
        }
        ExprKind::Tuple(items) => {
            for item in items {
                names.extend(morphism_parameter_names(item));
            }
        }
        _ => {}
    }
    names
}

/// A binder-only arrow (`x ->`, `_ ->`, `(a, b) ->`, and the curry of
/// `x y ->`) keeps the SPEC_07 §5.2 definition-1 bytes. A segment that
/// already carries a sigil is a pattern (`@int`, `#a`), not a binder.
fn binder_name(expr: &Expr) -> Option<String> {
    match &expr.kind {
        ExprKind::Path(p) if p.anchor == PathAnchor::Bare && p.segments.len() == 1 => {
            let name = p.segments[0].trim();
            if name.is_empty() || name.starts_with(['@', '/', '%', '~', '#']) {
                None
            } else {
                Some(name.to_string())
            }
        }
        _ => None,
    }
}

fn is_binder_only_morphism(param: &Expr) -> bool {
    if binder_name(param).is_some() {
        return true;
    }
    // `_` is the atom Top, not a path. It is still the binder-only arrow.
    if matches!(param.kind, ExprKind::Atom(AtomKind::Top)) {
        return true;
    }
    match &param.kind {
        ExprKind::Tuple(items) if !items.is_empty() => items.iter().all(|it| binder_name(it).is_some()),
        _ => false,
    }
}

/// `x @int` parses the type side as the bare path `int`. The pattern is
/// the type value `@int`. Any other type side (`@{ 4.. }`, `(1 | 2)`) is
/// evaluated as written.
fn pattern_expr_of_param(param: &Expr) -> (Expr, Option<String>) {
    match annotation_of_param(param) {
        Some((binder, ty)) => {
            let pattern = if let Some(name) = binder_name(ty) {
                if name == "_" {
                    ty.clone()
                } else {
                    let ExprKind::Path(path) = &ty.kind else {
                        return (ty.clone(), binder_name(binder));
                    };
                    let mut path = path.clone();
                    path.segments[0] = format!("@{name}");
                    Expr::new(ExprKind::Path(path), ty.span)
                }
            } else {
                ty.clone()
            };
            (pattern, binder_name(binder))
        }
        _ => (param.clone(), None),
    }
}

/// Lexically free bare names in an expression. Combo fields form a
/// simultaneous local scope, which preserves both self- and mutual recursion.
pub(crate) fn free_bare_names(expr: &Expr, bound: &HashSet<String>) -> HashSet<String> {
    fn walk(expr: &Expr, bound: &HashSet<String>, out: &mut HashSet<String>) {
        match &expr.kind {
            ExprKind::Path(p) if matches!(p.anchor, PathAnchor::Bare | PathAnchor::Parent(_)) => {
                if let Some(name) = p.segments.first() {
                    let name = name.trim();
                    if !bound.contains(name) {
                        out.insert(name.to_string());
                    }
                }
            }
            ExprKind::Morphism { param, body } => {
                let mut nested = bound.clone();
                nested.extend(morphism_parameter_names(param));
                // D118: the names a parameter pattern reads (`x @Pos ->`)
                // are free in the arrow, like the body's.
                walk(param, &nested, out);
                walk(body, &nested, out);
            }
            ExprKind::Combo { fields, .. } => {
                let mut nested = bound.clone();
                for field in fields {
                    if let FieldKey::Named { name, .. } = &field.key {
                        nested.insert(name.trim().to_string());
                    }
                }
                for field in fields {
                    // D118: a pattern key is a value read where it is written.
                    if let FieldKey::Pattern(pe) = &field.key {
                        walk(pe, &nested, out);
                    }
                    walk(&field.value, &nested, out);
                }
            }
            ExprKind::Apply(a, b) | ExprKind::Pipe(a, b) | ExprKind::Meet(a, b)
            | ExprKind::Join(a, b) | ExprKind::Diff(a, b) | ExprKind::Add(a, b)
            | ExprKind::Sub(a, b) | ExprKind::Mul(a, b) | ExprKind::Div(a, b)
            | ExprKind::Rem(a, b) | ExprKind::Eq(a, b) | ExprKind::Ne(a, b)
            | ExprKind::Lt(a, b) | ExprKind::Gt(a, b) | ExprKind::Lte(a, b)
            | ExprKind::Gte(a, b) | ExprKind::TypeAnnotation(a, b)
            | ExprKind::Lens(a, b) | ExprKind::LatticeEq(a, b) | ExprKind::Probe(a, b) => {
                walk(a, bound, out); walk(b, bound, out);
            }
            ExprKind::Ternary { cond, then_branch, else_branch } => {
                walk(cond, bound, out); walk(then_branch, bound, out); walk(else_branch, bound, out);
            }
            ExprKind::Unary { expr, .. } | ExprKind::AnonSet(expr) | ExprKind::Spread(expr)
            | ExprKind::Structural(expr) | ExprKind::Complement(expr) => walk(expr, bound, out),
            ExprKind::List(items) | ExprKind::Tuple(items) => for item in items { walk(item, bound, out); },
            ExprKind::Interpolated(parts) => for part in parts {
                if let nlang_parser::ast::StringPart::Interpolated(expr) = part { walk(expr, bound, out); }
            },
            ExprKind::Range { start, end, step } => {
                walk(start, bound, out); walk(end, bound, out);
                if let Some(step) = step { walk(step, bound, out); }
            }
            _ => {}
        }
    }
    let mut out = HashSet::new();
    walk(expr, bound, &mut out);
    out
}

/// Free names, with every key form of a Combo binding.
pub(crate) fn spread_free_names(expr: &Expr, bound: &HashSet<String>) -> HashSet<String> {
    fn walk(expr: &Expr, bound: &HashSet<String>, out: &mut HashSet<String>) {
        match &expr.kind {
            ExprKind::Path(p) if matches!(p.anchor, PathAnchor::Bare | PathAnchor::Parent(_)) => {
                if let Some(name) = p.segments.first() {
                    let name = name.trim();
                    if !bound.contains(name) {
                        out.insert(name.to_string());
                    }
                }
            }
            ExprKind::Morphism { param, body } => {
                let mut nested = bound.clone();
                nested.extend(morphism_parameter_names(param));
                walk(body, &nested, out);
            }
            ExprKind::Combo { fields, .. } => {
                let mut nested = bound.clone();
                for field in fields {
                    match &field.key {
                        FieldKey::Named { name, .. } | FieldKey::Quoted(name) => {
                            nested.insert(name.trim().to_string());
                        }
                        FieldKey::Path(p) => {
                            if let Some(first) = p.segments.first() {
                                nested.insert(first.trim().to_string());
                            }
                        }
                        _ => {}
                    }
                }
                for field in fields {
                    walk(&field.value, &nested, out);
                }
            }
            ExprKind::Apply(a, b)
            | ExprKind::Pipe(a, b)
            | ExprKind::Meet(a, b)
            | ExprKind::Join(a, b)
            | ExprKind::Diff(a, b)
            | ExprKind::Add(a, b)
            | ExprKind::Sub(a, b)
            | ExprKind::Mul(a, b)
            | ExprKind::Div(a, b)
            | ExprKind::Rem(a, b)
            | ExprKind::Eq(a, b)
            | ExprKind::Ne(a, b)
            | ExprKind::Lt(a, b)
            | ExprKind::Gt(a, b)
            | ExprKind::Lte(a, b)
            | ExprKind::Gte(a, b)
            | ExprKind::TypeAnnotation(a, b)
            | ExprKind::Lens(a, b)
            | ExprKind::LatticeEq(a, b)
            | ExprKind::Probe(a, b) => {
                walk(a, bound, out);
                walk(b, bound, out);
            }
            ExprKind::Ternary {
                cond,
                then_branch,
                else_branch,
            } => {
                walk(cond, bound, out);
                walk(then_branch, bound, out);
                walk(else_branch, bound, out);
            }
            ExprKind::Unary { expr, .. }
            | ExprKind::AnonSet(expr)
            | ExprKind::Spread(expr)
            | ExprKind::Structural(expr)
            | ExprKind::Complement(expr) => walk(expr, bound, out),
            ExprKind::List(items) | ExprKind::Tuple(items) => {
                for item in items {
                    walk(item, bound, out);
                }
            }
            ExprKind::Interpolated(parts) => {
                for part in parts {
                    if let nlang_parser::ast::StringPart::Interpolated(expr) = part {
                        walk(expr, bound, out);
                    }
                }
            }
            ExprKind::Range { start, end, step } => {
                walk(start, bound, out);
                walk(end, bound, out);
                if let Some(step) = step {
                    walk(step, bound, out);
                }
            }
            _ => {}
        }
    }
    let mut out = HashSet::new();
    walk(expr, bound, &mut out);
    out
}

/// Q-125: the names an expression reads — bare, parent, and `_.`-anchored —
/// as the first segment of each path, with every key form of a Combo binding.
pub(crate) fn names_read(expr: &Expr, bound: &HashSet<String>) -> HashSet<String> {
    paths_read(expr, bound)
        .into_iter()
        .filter_map(|e| match &e.kind {
            ExprKind::Path(p) => p.segments.first().map(|n| n.trim().to_string()),
            _ => None,
        })
        .collect()
}

/// Q-125 R-1: the paths of [`reads_at`] alone.
pub(crate) fn paths_read(expr: &Expr, bound: &HashSet<String>) -> Vec<Expr> {
    reads_at(expr, bound).into_iter().map(|(e, _, _)| e).collect()
}

/// Q-125 R-1: every path `expr` reads by name — bare, parent, `_.` and the
/// `~%` modules — morphism bodies included, less the names they bind; each
/// with the number of morphisms it is read inside (R-4: a depth, not only
/// inside or not), and the number of arguments applied to it there.
/// R-5: a record, a list, a tuple and a table are functions of their keys
/// (`{ a: 7 } "a"`, `[7, 8] 1`): what they hold is one deeper, and each
/// segment a path takes into a name is one argument (`h.f "x"` applies `h`
/// twice); an open term (a free `$`, bound where it meets `|>`) is a body,
/// and `|>` gives it no argument — it binds `$`.
pub(crate) fn reads_at(expr: &Expr, bound: &HashSet<String>) -> Vec<(Expr, u32, u32)> {
    let open = u32::from(nlang_parser::tier::has_free_dollar(expr));
    reads_at_from(expr, bound, open)
}

/// Q-125 R-5: [`reads_at`] from `depth`, without counting `expr` itself as
/// an open term (a stored function's or table branch's body binds its `$`).
pub(crate) fn reads_at_from(expr: &Expr, bound: &HashSet<String>, depth: u32) -> Vec<(Expr, u32, u32)> {
    fn walk(expr: &Expr, bound: &HashSet<String>, at: (u32, u32), out: &mut Vec<(Expr, u32, u32)>) {
        match &expr.kind {
            ExprKind::Path(p) if matches!(p.anchor, PathAnchor::Bare | PathAnchor::Parent(_) | PathAnchor::Root) => {
                if let Some(name) = p.segments.first() {
                    let name = name.trim();
                    if !bound.contains(name) {
                        let taken = if name.starts_with("~%") { 0 } else { p.segments.len() as u32 - 1 };
                        out.push((expr.clone(), at.0, at.1 + taken));
                    }
                }
            }
            ExprKind::Morphism { param, body } => {
                let mut nested = bound.clone();
                nested.extend(morphism_parameter_names(param));
                walk(body, &nested, (at.0 + 1, 0), out);
            }
            ExprKind::Combo { fields, .. } => {
                let mut nested = bound.clone();
                for field in fields {
                    match &field.key {
                        FieldKey::Named { name, .. } | FieldKey::Quoted(name) => {
                            nested.insert(name.trim().to_string());
                        }
                        FieldKey::Path(p) => {
                            if let Some(first) = p.segments.first() {
                                nested.insert(first.trim().to_string());
                            }
                        }
                        _ => {}
                    }
                }
                for field in fields {
                    if let FieldKey::Pattern(k) = &field.key {
                        walk(k, &nested, (at.0 + 1, 0), out);
                        walk(&field.value, &nested, (at.0 + 1, 0), out);
                    } else {
                        let open = u32::from(nlang_parser::tier::has_free_dollar(&field.value));
                        walk(&field.value, &nested, (at.0 + 1 + open, 0), out);
                    }
                }
            }
            ExprKind::Apply(a, b) => {
                walk(a, bound, (at.0, at.1 + 1), out);
                walk(b, bound, (at.0, 0), out);
            }
            ExprKind::Pipe(a, b) => {
                walk(a, bound, (at.0, 0), out);
                let given = u32::from(!nlang_parser::tier::has_free_dollar(b));
                walk(b, bound, (at.0, given), out);
            }
            ExprKind::Meet(a, b)
            | ExprKind::Join(a, b)
            | ExprKind::Diff(a, b)
            | ExprKind::Add(a, b)
            | ExprKind::Sub(a, b)
            | ExprKind::Mul(a, b)
            | ExprKind::Div(a, b)
            | ExprKind::Rem(a, b)
            | ExprKind::Eq(a, b)
            | ExprKind::Ne(a, b)
            | ExprKind::Lt(a, b)
            | ExprKind::Gt(a, b)
            | ExprKind::Lte(a, b)
            | ExprKind::Gte(a, b)
            | ExprKind::TypeAnnotation(a, b)
            | ExprKind::Lens(a, b)
            | ExprKind::LatticeEq(a, b)
            | ExprKind::Probe(a, b) => {
                walk(a, bound, (at.0, 0), out);
                walk(b, bound, (at.0, 0), out);
            }
            ExprKind::Ternary {
                cond,
                then_branch,
                else_branch,
            } => {
                walk(cond, bound, (at.0, 0), out);
                walk(then_branch, bound, (at.0, 0), out);
                walk(else_branch, bound, (at.0, 0), out);
            }
            ExprKind::Unary { expr, .. }
            | ExprKind::AnonSet(expr)
            | ExprKind::Spread(expr)
            | ExprKind::Structural(expr)
            | ExprKind::Complement(expr) => walk(expr, bound, (at.0, 0), out),
            ExprKind::List(items) | ExprKind::Tuple(items) => {
                for item in items {
                    walk(item, bound, (at.0 + 1, 0), out);
                }
            }
            ExprKind::Interpolated(parts) => {
                for part in parts {
                    if let nlang_parser::ast::StringPart::Interpolated(expr) = part {
                        walk(expr, bound, (at.0, 0), out);
                    }
                }
            }
            ExprKind::Range { start, end, step } => {
                walk(start, bound, (at.0, 0), out);
                walk(end, bound, (at.0, 0), out);
                if let Some(step) = step {
                    walk(step, bound, (at.0, 0), out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(expr, bound, (depth, 0), &mut out);
    out
}

fn is_bottom_value(v: &Value) -> bool {
    matches!(v, Value::Bottom(_) | Value::Atom(AtomKind::Bottom, _, _))
}

/// Q-188: the source reads a name (`_.n`, or a bare `n`) and neither the root
/// it is forced on nor the working set has it (a kept answer of that read
/// notes no miss).
fn root_name_absent(src: &Value, ctx: &EvalContext) -> bool {
    let Value::Thunk { expr, closure, .. } = src else { return false };
    if crate::unify::spreads_a_literal(expr) {
        return false;
    }
    let absent = |n: &String| {
        ctx.root.get_field(n).is_none() && !ctx.staged.as_ref().is_some_and(|s| s.get_field(n).is_some())
    };
    let mut names = HashSet::new();
    crate::universe::root_names(expr, &mut names);
    if names.iter().any(absent) {
        return true;
    }
    // R-1: so for a bare name no frame of the source holds. A second reading
    // of the same source is answered from memory and notes no miss.
    let held = |f: &ComboVal, n: &str| f.get_field(n).is_some() || f.local.contains_key(n) || f.local.contains_key(n.trim_start_matches('~'));
    spread_free_names(expr, &HashSet::new()).iter().any(|n| {
        !n.starts_with("~%")
            && n != "_"
            && !crate::type_constraint::TypeConstraint::is_builtin_type_name(n.trim_start_matches('@'))
            && !closure.iter().chain(ctx.scopes.iter()).any(|f| held(f, n))
            && absent(n)
    })
}

/// Q-188: does the source wait, given what forcing it came to? It does where
/// the root may lack names (`root_is_short`) and lacks one it reads: what came
/// out is not what it brings. A ⊥ is one whatever the name turns out to be.
fn source_waits(v: &Value, missed: bool, src: &Value, ctx: &EvalContext) -> bool {
    ctx.root_is_short && !is_bottom_value(v) && (missed || root_name_absent(src, ctx))
}

/// A spread source needs the container it is written in only when it names
/// something it does not define itself.
fn spread_source_reads_outside(expr: &Expr) -> bool {
    spread_free_names(expr, &HashSet::new())
        .iter()
        .any(|n| !n.starts_with("~%") && n != "_")
}

pub(crate) fn captures(free: &HashSet<String>, prefix: &str, name: &str) -> bool {
    free.contains(name) || free.contains(&format!("{prefix}{name}"))
}

fn value_dependencies(value: &Value) -> HashSet<String> {
    match value {
        // Q-192: a meet waiting for the node reads what its two sides read.
        Value::Thunk { closure, .. } if closure.first().is_some_and(|f| crate::value::is_meet_frame(f)) => {
            closure[0].local.values().flat_map(value_dependencies).collect()
        }
        Value::Thunk { expr, .. } => free_bare_names(expr, &HashSet::new()),
        Value::Code(expr) => free_bare_names(expr, &HashSet::new()),
        _ => HashSet::new(),
    }
}

/// P3: an open term in a value that reaches the right of `|>` binds to the
/// input there. A table body inside is bound too: choosing the branch
/// binds `$` to the matched input again (D109).
pub(crate) fn bind_open_terms(v: Value, input: &Value) -> Value {
    match v {
        Value::Thunk {
            expr,
            closure,
            context: None,
            effect,
        } if nlang_parser::tier::has_free_dollar(&expr) => Value::Thunk {
            expr,
            closure,
            context: Some(std::sync::Arc::new(input.clone())),
            effect,
        },
        Value::Combo(mut c) => {
            for axis in [
                &mut c.data,
                &mut c.types,
                &mut c.rules,
                &mut c.meta,
                &mut c.system,
                &mut c.local,
            ] {
                // Q-116: one pass in order (see `canonical_bodies`).
                *axis = std::mem::take(axis)
                    .into_iter()
                    .map(|(k, x)| (k, bind_open_terms(x, input)))
                    .collect();
            }
            Value::Combo(c)
        }
        Value::Union(items) => {
            Value::Union(items.into_iter().map(|x| bind_open_terms(x, input)).collect())
        }
        other => other,
    }
}

/// SYNTAX_07 §2 #4: a definition that computes over a live reference
/// (`<<path>>`) is live itself — what it means depends on what the
/// coordinate holds when it is observed. Arrow bodies are not scanned.
pub(crate) fn has_live_ref(e: &Expr) -> bool {
    use nlang_parser::ast::ExprKind as K;
    match &e.kind {
        K::Structural(inner) => matches!(inner.kind, K::Path(_)) || has_live_ref(inner),
        K::Morphism { .. } => false,
        K::Pipe(a, b)
        | K::Apply(a, b)
        | K::Meet(a, b)
        | K::Join(a, b)
        | K::Diff(a, b)
        | K::Add(a, b)
        | K::Sub(a, b)
        | K::Mul(a, b)
        | K::Div(a, b)
        | K::Rem(a, b)
        | K::Eq(a, b)
        | K::Ne(a, b)
        | K::Lt(a, b)
        | K::Gt(a, b)
        | K::Lte(a, b)
        | K::Gte(a, b)
        | K::LatticeEq(a, b)
        | K::Probe(a, b)
        | K::TypeAnnotation(a, b)
        | K::Lens(a, b) => has_live_ref(a) || has_live_ref(b),
        K::Combo { fields, .. } => fields.iter().any(|f| has_live_ref(&f.value)),
        K::List(items) | K::Tuple(items) => items.iter().any(has_live_ref),
        K::Unary { expr, .. } | K::AnonSet(expr) | K::Spread(expr) | K::Complement(expr) => {
            has_live_ref(expr)
        }
        K::Ternary { cond, then_branch, else_branch } => {
            has_live_ref(cond) || has_live_ref(then_branch) || has_live_ref(else_branch)
        }
        _ => false,
    }
}

/// Follow value dependencies to a fixed point before taking the frame slice:
/// a captured `e` whose recipe reads `d` is not usable unless `d` travels too.
/// D109: a deferred branch body is code, identified like an arrow body by
/// its expression and what it captures — not by every frame around it. Its
/// closure keeps each frame (position matters for `^`) but only the names
/// the body uses, and what those names use.
pub(crate) fn narrow_deferred_body(v: Value) -> Value {
    match v {
        Value::Thunk { expr, closure, context, effect } => {
            let mut free = free_bare_names(&expr, &HashSet::new());
            close_free_dependencies(&closure, &mut free);
            let closure = closure
                .iter()
                .map(|f| std::sync::Arc::new(capture_of_node(f, &free)))
                .collect();
            Value::Thunk { expr, closure, context, effect }
        }
        other => other,
    }
}

fn close_free_dependencies(scopes: &[std::sync::Arc<ComboVal>], free: &mut HashSet<String>) {
    loop {
        let before = free.len();
        for scope in scopes {
            for (name, value) in &scope.data {
                if captures(free, "", name) { free.extend(value_dependencies(value)); }
            }
            for (name, value) in &scope.types {
                if captures(free, "@", name) { free.extend(value_dependencies(value)); }
            }
            for (name, value) in &scope.rules {
                if captures(free, "/", name) { free.extend(value_dependencies(value)); }
            }
            for (name, value) in &scope.meta {
                if captures(free, "%", name) { free.extend(value_dependencies(value)); }
            }
            for (name, value) in &scope.system {
                if captures(free, "~%", name) { free.extend(value_dependencies(value)); }
            }
            for (name, value) in &scope.local {
                if captures(free, "~", name) { free.extend(value_dependencies(value)); }
            }
        }
        if free.len() == before { break; }
    }
}

fn capture_free_fields(scope: &ComboVal, free: &HashSet<String>) -> ComboVal {
    let mut captured = ComboVal::default();
    for (name, value) in &scope.data {
        if captures(free, "", name) {
            captured.data.insert(name.clone(), value.clone());
        }
    }
    for (target, source, prefix) in [
        (&mut captured.types, &scope.types, "@"), (&mut captured.rules, &scope.rules, "/"),
        (&mut captured.meta, &scope.meta, "%"), (&mut captured.system, &scope.system, "~%"),
        (&mut captured.local, &scope.local, "~"),
    ] {
        for (name, value) in source {
            if captures(free, prefix, name) { target.insert(name.clone(), value.clone()); }
        }
    }
    captured.closed = scope.closed;
    // P2g (store form): an open record's effect is its fields' (as the commit
    // projection labels it); a closed one keeps its own.
    captured.effect = if scope.closed {
        scope.effect
    } else {
        captured.all_fields_iter().fold(EffectTag::Pure, |e, (_, v)| e.union(v.effect()))
    };
    captured.relations = scope.relations.clone();
    captured.masa_ref = scope.masa_ref.clone();
    captured
}

/// Q-126: what a function closes over is a view of the node it was written
/// in: a name read in its body is that node's field. (A deferred branch
/// body's frames are that view too; the body itself is forced as an
/// application, `force_applied`.)
fn capture_of_node(scope: &ComboVal, free: &HashSet<String>) -> ComboVal {
    let mut captured = capture_free_fields(scope, free);
    captured.node_id = scope.node_id;
    // P2g (store form): the node's identity is its id and what it was met from.
    captured.merged_from = scope.merged_from.clone();
    captured
}

/// G1 #12 / G6: value-context operand (math, atomic `==`/`!=`).
/// Pure wrappers collapse; hybrid combos peel `%val` (recursively);
/// non-collapsible combos (no `%val`) → Err (caller → ⊥ #conflict).
/// Does not mutate `collapse()` itself (shared with Probe / set family).
fn value_context_operand(v: &Value) -> Result<Value, ()> {
    let c = v.collapse();
    match c {
        Value::Combo(cv) => {
            // Structural-view mark holds the full node in %node (not %val —
            // pure-wrapper collapse would erase the mark during lattice
            // unify). Peel the mark then continue so math still reads the
            // hybrid's %val.
            if crate::value::is_structural_view(cv) {
                if let Some(inner) = crate::value::structural_node(cv) {
                    return value_context_operand(inner);
                }
            }
            if let Some(inner) = cv.get_field("%val") {
                value_context_operand(inner)
            } else {
                Err(())
            }
        }
        other => Ok(other.clone()),
    }
}

/// D119: an operand that still refines (a type, a range, a complement)
/// is not yet a value; a value context answers `_` for it, not ⊥. D121: so
/// is a record without `%val` — met with a value it is a hybrid.
pub(crate) fn not_yet_a_value(v: &Value) -> bool {
    match v.collapse() {
        Value::Range { .. } | Value::Complement { .. } => true,
        Value::Combo(c) => {
            crate::type_constraint::is_type_value_combo(c)
                || (c.get_field("%val").is_none() && crate::value::carries_a_value(c))
        }
        _ => false,
    }
}

/// SPEC_03 §3.1 / SPEC_04 §3.1 #5: spread target is an *insider* when it
/// appears in the current evaluation scope chain (defining-combo frames
/// from `seal_defining_scope`). Full `PartialEq` first; if seal left a
/// pre-inject clone in the thunk closure while the live target has sealed
/// field thunks, fall back to same-axes-keys + equal `local` (privacy surface).
fn spread_target_is_insider(target: &ComboVal, ctx: &EvalContext) -> bool {
    ctx.scopes.iter().any(|frame| {
        let frame = frame.as_ref();
        if frame == target {
            return true;
        }
        frame.local == target.local
            && frame.closed == target.closed
            && frame.data.keys().eq(target.data.keys())
            && frame.types.keys().eq(target.types.keys())
            && frame.rules.keys().eq(target.rules.keys())
            && frame.meta.keys().eq(target.meta.keys())
            && frame.system.keys().eq(target.system.keys())
    })
}

/// C4 (SPEC_03 §3.1): direct-name circular spread — path first segment is a
/// coordinate under construction (`ctx.computing`, filled by evolve / force_coord).
/// Field spreads parse as `ExprKind::Spread(inner)` (value of `...` key); also
/// accept bare Path for robustness.
fn spread_path_is_under_construction(expr: &Expr, ctx: &EvalContext) -> bool {
    let core = match &expr.kind {
        ExprKind::Spread(inner) => inner.as_ref(),
        _ => expr,
    };
    match &core.kind {
        ExprKind::Path(p) if p.anchor == PathAnchor::Bare && !p.segments.is_empty() => {
            let first = p.segments[0].trim();
            ctx.computing.contains(first)
        }
        _ => false,
    }
}

/// C4 ancestor form at construction: `a: { b: { ...a } }` — nested combo whose
/// *only* fields are spreads of a name under construction. Distinct from the
/// insider pattern `c2: { ...p, rd: ~s }` which has additional fields and must
/// remain legal (spread-privacy pin).
fn expr_is_pure_circular_spread(expr: &Expr, ctx: &EvalContext) -> bool {
    if ctx.computing.is_empty() {
        return false;
    }
    match &expr.kind {
        ExprKind::Combo { fields, .. } if !fields.is_empty() => fields.iter().all(|f| {
            matches!(&f.key, FieldKey::Quoted(name) if name == "...")
                && spread_path_is_under_construction(&f.value, ctx)
        }),
        _ => false,
    }
}

/// Stage-2 combo fields are thunks of their **source**. An address path
/// `_{sha256:…}.k` therefore hashes as that spelling, not as the 7 it
/// names — so `identify { v: _{addr}.k }` ≠ `identify { v: 7 }` even when
/// both observe as `{ v: 7 }` (measured; `=` is `#true` and `engine.save`
/// writes the same object).
///
/// Resolution is pure (§4.3): once the address has been reached, a pure
/// atom is the same value as the literal. Re-quote it as that atom so the
/// enclosing combo's lazy identity does not move. Non-atoms (morphisms)
/// stay the resolved value — they are not a literal `7`.
/// P2j (ruling 6): the expression a lens `obj.key` reads, when it can be named
/// without evaluating: a path one segment longer, or a record literal's field
/// (a lens of a lens reduced first). None otherwise.
fn lens_field_expr(obj: &Expr, key: &Expr) -> Option<Expr> {
    let name = match &key.kind {
        ExprKind::Atom(AtomKind::Str(s)) => s.clone(),
        _ => return None,
    };
    let obj = match &obj.kind {
        ExprKind::Lens(o, k) => lens_field_expr(o, k)?,
        _ => obj.clone(),
    };
    match &obj.kind {
        ExprKind::Path(p) if !p.segments.is_empty() => {
            let mut q = p.clone();
            q.segments.push(name);
            Some(Expr::new(ExprKind::Path(q), obj.span))
        }
        ExprKind::Combo { fields, closed: false, .. } => {
            if fields.iter().any(|f| matches!(&f.key, FieldKey::Quoted(n) if n == "...")) {
                return None;
            }
            fields.iter().find_map(|f| match &f.key {
                FieldKey::Named { name: n, prefix: None } if n.trim() == name => Some(f.value.clone()),
                FieldKey::Path(p)
                    if p.anchor == PathAnchor::Bare && p.segments.len() == 1 && p.segments[0].trim() == name =>
                {
                    Some(f.value.clone())
                }
                _ => None,
            })
        }
        _ => None,
    }
}

fn combo_field_from_expr(oo: &Ouroboros, expr: &Expr, ctx: &mut EvalContext) -> Value {
    let te = oo.predict_effect(expr, ctx);
    if let ExprKind::Path(p) = &expr.kind {
        if matches!(p.anchor, PathAnchor::Address { .. }) {
            match oo.eval(expr, ctx) {
                Value::Atom(kind, e, _) => {
                    return Value::Thunk {
                        expr: std::sync::Arc::new(Expr::new(ExprKind::Atom(kind), expr.span)),
                        closure: ctx.scopes.clone(),
                        context: ctx.context_value.clone(),
                        effect: e,
                    };
                }
                other => return other,
            }
        }
    }
    Value::Thunk {
        expr: std::sync::Arc::new(expr.clone()),
        closure: ctx.scopes.clone(),
        context: ctx.context_value.clone(),
        effect: te,
    }
}

/// Atom-spread shell: `{%val: v}` plus a data-axis `_ : _` so evolve unify
/// does not peel the pure-wrapper (same anti-peel as ⊥ %cause cocoon).
/// Collapsed observation still projects via `%val` when appropriate.
fn atom_spread_shell(atom: Value) -> Value {
    let mut fields = IndexMap::new();
    fields.insert("%val".to_string(), atom);
    fields.insert("_".to_string(), Value::Top);
    Value::Combo(ComboVal::new(
        fields,
        false,
        IndexMap::new(),
        EffectTag::Pure,
        vec![],
    ))
}

/// G6: mark a value as structural-view (`<<non-path>>`) so observation
/// display preserves the full node. Payload is `%node`, **not** `%val`:
/// pure wrappers (`%val` + %-meta only) are peeled by `collapse()` during
/// lattice unify, which would erase the structural signal before observe.
/// SPEC_08 §4.3 Model A: true iff combo carries an explicit `%effect: #pure`
/// meta declaration (SYNTAX_08 writable meta purity assertion).
pub(crate) fn declared_pure_meta(cv: &ComboVal, oo: &Ouroboros, ctx: &mut EvalContext) -> bool {
    let Some(raw) = cv.get_field("%effect").cloned() else {
        return false;
    };
    let v = oo.force(raw, ctx);
    match v.collapse() {
        Value::Atom(AtomKind::Tag(t), _, _) => t.trim_start_matches('#') == "pure",
        _ => false,
    }
}

/// TAG_REGISTRY / O74 ②: a declared `#pure` contradicted by a non-zero
/// obstruction on the value. The criterion is the value's actual effect,
/// not whether construction could statically see it.
pub(crate) fn refuse_lying_pure(oo: &Ouroboros, val: Value, ctx: &mut EvalContext) -> Value {
    if let Value::Combo(ref cv) = val {
        if declared_pure_meta(cv, oo, ctx) && cv.effect.has_active() {
            return Value::Bottom(Box::new(BottomDetail {
                cause: BottomCause::EffectViolation,
                path: None,
                message: Some(format!("declared #pure but observes {}", cv.effect)),
                expected: None,
                found: None,
                involved: vec![],
                ..Default::default()
            }));
        }
    }
    val
}

fn mark_structural_view(inner: Value) -> Value {
    let mut fields = IndexMap::new();
    fields.insert(
        "%structural".to_string(),
        Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
    );
    fields.insert("%node".to_string(), inner);
    Value::Combo(ComboVal::new(
        fields,
        true,
        IndexMap::new(),
        EffectTag::Pure,
        vec![],
    ))
}

impl Ouroboros {
    /// G6: what a value context reads — forced, a hybrid's `%val` however it
    /// was written (`5 & { a: 1 }`, or `{ %val: 5, a: 1 }` whose `%val` is
    /// still lazy), a structural view's node.
    /// What it peels keeps its effect: reading `%val` does not discard an
    /// obstruction.
    pub(crate) fn read_value_context(&self, v: Value, ctx: &mut EvalContext) -> Value {
        let mut v = v;
        let mut e = crate::value::EffectTag::Pure;
        for _ in 0..64 {
            v = self.force(v, ctx);
            e = e.union(v.effect());
            let next = match v.collapse() {
                Value::Combo(cv) if crate::value::is_structural_view(cv) => {
                    crate::value::structural_node(cv).cloned()
                }
                Value::Combo(cv) => cv.get_field("%val").cloned(),
                t @ Value::Thunk { .. } => Some(t.clone()),
                _ => None,
            };
            match next {
                Some(n) => v = n,
                None => return v.collapse().clone().with_effect(e),
            }
        }
        v
    }

    /// SPEC_03 §3.1 / §1.1: collision-aware field write — key already present
    /// → force both sides and `unify_internal` (intersect `&`); absent → insert
    /// as-is (preserves Thunk laziness on non-colliding keys).
    /// Pattern keys become branch cocoons. Bodies of one pattern are a set.
    /// Plain data keys stay on the literal until after the scope frame is
    /// sealed, then `normalize_table` moves them — a moved thunk still sees
    /// its siblings. The holder is open so a later field can join a rule.
    fn install_dispatch_table(
        &self,
        rf: &mut IndexMap<String, Value>,
        _quoted_data: &mut IndexMap<String, Value>,
        pattern_rules: Vec<(Value, Value)>,
        ctx: &mut EvalContext,
    ) {
        let mut acc: IndexMap<String, Value> = IndexMap::new();
        for (pattern, body) in pattern_rules {
            let name = crate::dispatch::pattern_branch_name(&pattern);
            let coc = crate::dispatch::branch_cocoon(pattern, body);
            let v = match (acc.shift_remove(&name), coc) {
                (Some(Value::Combo(a)), Value::Combo(b)) => self.join_branches(a, b, ctx),
                (_, c) => c,
            };
            acc.insert(name, v);
        }
        let mut effect = EffectTag::Pure;
        for v in acc.values() {
            effect = effect.union(v.effect());
        }
        let rules = Value::Combo(ComboVal::new(acc, false, IndexMap::new(), effect, vec![]));
        self.merge_field_into(rf, "%rules".to_string(), rules, ctx);
        self.merge_field_into(
            rf,
            "%morphism".to_string(),
            Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
            ctx,
        );
    }

    /// Arrow whose left side is not only a binder. The pattern value is
    /// kept on the branch. `x @T` also stores the binder in `%param`.
    fn eval_pattern_morphism(&self, param: &Expr, body: &Expr, ctx: &mut EvalContext) -> Value {
        let (pattern_expr, param_name) = pattern_expr_of_param(param);
        let pattern = self.eval(&pattern_expr, ctx);
        let te = self.predict_effect(body, ctx);
        let mut rule_fields = IndexMap::new();
        rule_fields.insert("%code".to_string(), Value::Code(Box::new(body.clone())));
        rule_fields.insert("%pattern".to_string(), pattern.clone());
        if let Some(name) = param_name {
            rule_fields.insert(
                "%param".to_string(),
                Value::Atom(AtomKind::Str(name), EffectTag::Pure, None),
            );
        }
        let mut free = free_bare_names(body, &morphism_parameter_names(param));
        close_free_dependencies(&ctx.scopes, &mut free);
        let mut closure_fields = IndexMap::new();
        let current_scopes = ctx.scopes.clone();
        for (i, s) in current_scopes.iter().enumerate() {
            // P2a (store form): a path frame is the node it stands for, here.
            let s = &if crate::value::frame_path(s).is_some() { self.scope_view(s.clone(), ctx) } else { s.clone() };
            let captured = capture_of_node(s, &free);
            closure_fields.insert(i.to_string(), Value::Combo(captured));
        }
        rule_fields.insert(
            "%closure".to_string(),
            Value::Combo(ComboVal::new(
                closure_fields,
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );
        let mut rules = IndexMap::new();
        rules.insert(
            crate::dispatch::pattern_branch_name(&pattern),
            Value::Combo(ComboVal::new(
                rule_fields,
                true,
                IndexMap::new(),
                te,
                vec![],
            )),
        );
        let mut fields = IndexMap::new();
        fields.insert(
            "%morphism".to_string(),
            Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
        );
        fields.insert(
            "%kind".to_string(),
            Value::Atom(AtomKind::Tag("logic".to_string()), EffectTag::Pure, None),
        );
        fields.insert(
            "%rules".to_string(),
            Value::Combo(ComboVal::new(rules, false, IndexMap::new(), te, vec![])),
        );
        Value::Combo(ComboVal::new(fields, true, IndexMap::new(), te, vec![]))
    }

    /// D118: a key written twice in one literal meets in the literal, once it
    /// is whole — not before its other fields exist. A file's top literal is
    /// the root: its names read the root (D110), and the universe meets them
    /// there. Q-192: so does a key a spread brings.
    fn meet_in_a_literal(&self, existing: Value, incoming: Value, ctx: &mut EvalContext) -> Value {
        if existing != incoming
            && !crate::UNMETERED_MERGE.with(|c| c.get())
            && (crate::unify::reads_any_name(&existing) || crate::unify::reads_any_name(&incoming))
        {
            crate::value::pending_meet(existing, incoming)
        } else {
            self.unify_internal(existing, incoming, ctx)
        }
    }

    fn merge_field_into(
        &self,
        map: &mut IndexMap<String, Value>,
        key: String,
        incoming: Value,
        ctx: &mut EvalContext,
    ) {
        if let Some(existing) = map.get(&key) {
            let merged = self.meet_in_a_literal(existing.clone(), incoming, ctx);
            map.insert(key, merged);
        } else {
            map.insert(key, incoming);
        }
    }

    /// SYNTAX_06 §2.1: A <= B ⟺ (A & B) = A after solidify (G1 PartialEq).
    /// Atom shortcuts (numeric-by-value, singleton PartialEq) + general
    /// non-atom wiring (W3). Sets `union_absorb_fence` around the meet so
    /// absorption normalization cannot re-enter (union_absorption fixpoint).
    pub(crate) fn subset_lte(&self, a: &Value, b: &Value, ctx: &mut EvalContext) -> bool {
        self.subset_lte_inner(a, b, ctx, true)
    }

    /// Absorption uses `solidify=false`: raw-branch compare only — never
    /// force_recursive (recursive types like `@Tree | ()` would diverge).
    fn subset_lte_inner(
        &self,
        a: &Value,
        b: &Value,
        ctx: &mut EvalContext,
        solidify: bool,
    ) -> bool {
        // Numbers by value: 3 and 3.0 are one singleton.
        match (a, b) {
            (Value::Atom(AtomKind::Int(x), _, _), Value::Atom(AtomKind::Int(y), _, _)) => {
                return x == y;
            }
            (Value::Atom(AtomKind::Float(x), _, _), Value::Atom(AtomKind::Float(y), _, _)) => {
                return x == y;
            }
            // Q-115: by value, exactly — `2^53 + 1` is not `9007199254740992.0`.
            (Value::Atom(x @ AtomKind::Int(_), _, _), Value::Atom(y @ AtomKind::Float(_), _, _))
            | (Value::Atom(x @ AtomKind::Float(_), _, _), Value::Atom(y @ AtomKind::Int(_), _, _)) => {
                return crate::value::num_cmp(x, y) == Some(std::cmp::Ordering::Equal);
            }
            _ => {}
        }
        if matches!(a, Value::Atom(..)) && matches!(b, Value::Atom(..)) {
            return a == b;
        }
        // ACCEPTANCE REPAIR (2026-07-20): the absorption probe must not
        // leave evaluation state behind. Its meet forces thunks, and the
        // residue (taint / cycle chain / in-flight marks) made a later
        // static-cycle re-entry classify as transform → ⊥ #divergent →
        // culled: `w: {q: p.v | 9}` read `9` in-harness but `_` via CLI
        // — a force-order-dependent verdict (the disease the taint-scope
        // arc cured; SPEC_00 Invariant 1 convergence determinism).
        // Absorption is a QUERY: probe on an isolated context, charge the
        // fuel back so the horizon stays honest, discard the rest.
        // The solidify path (cmp家族, W3-shipped) keeps its own ctx.
        let meet = if solidify {
            let saved_fence = ctx.union_absorb_fence;
            ctx.union_absorb_fence = true;
            let m = self.unify_internal(a.clone(), b.clone(), ctx);
            ctx.union_absorb_fence = saved_fence;
            m
        } else {
            let mut probe = ctx.clone();
            probe.union_absorb_fence = true;
            // The probe must not publish through the engine-global force
            // memo either: a value forced under probe conditions would be
            // read back by the real evaluation (that is how the ⊥ verdict
            // reached the union and culled the static-cycle branch).
            probe.memo_enabled = false;
            let m = self.unify_internal(a.clone(), b.clone(), &mut probe);
            ctx.fuel = probe.fuel;
            m
        };
        match meet {
            Value::Bottom(_) => false,
            Value::Blur(_) => false,
            m => {
                if solidify {
                    let m = self.force_recursive(m, ctx);
                    let a_s = self.force_recursive(a.clone(), ctx);
                    if matches!(m, Value::Blur(_)) || matches!(a_s, Value::Blur(_)) {
                        return false;
                    }
                    // D117: `=` does not read a ⊥'s cause; neither does `<=`.
                    m.without_bottom_fibres() == a_s.without_bottom_fibres()
                } else {
                    // Raw-branch absorption: collapse only, no force.
                    m.collapse().without_bottom_fibres() == a.collapse().without_bottom_fibres()
                }
            }
        }
    }

    /// SPEC_01 §2.4.2 (+ ruling C): union normalize with absorption.
    /// Cull ⊥ → Top-family / diagnostic peel (BEFORE PartialEq dedupe) →
    /// absorb among non-diagnostics → reattach diagnostics.
    /// Diagnostic members (blur + caused Top): never absorb, never absorbed;
    /// a value containing a diagnostic at any depth may not act as absorber.
    /// Bare Top alone collapses non-diagnostic siblings. Fence: nested
    /// normalize stays pure dedupe.
    pub(crate) fn normalize_union_absorbing(
        &self,
        branches: impl IntoIterator<Item = Value>,
        ctx: &mut EvalContext,
    ) -> Value {
        if ctx.union_absorb_fence {
            return normalize_union(branches);
        }

        fn push_flat(v: Value, out: &mut Vec<Value>) {
            match v {
                Value::Union(inner) => {
                    for b in inner {
                        push_flat(b, out);
                    }
                }
                other => out.push(other),
            }
        }
        let mut flat = Vec::new();
        for b in branches {
            push_flat(b, &mut flat);
        }
        // Flattening may expose a union received through a path or a thunk,
        // whose cardinality is not bounded by this union expression's AST.
        // Bill each projected branch rather than the implementation's nested
        // representation depth.
        if let Err(e) = ctx.check_resources(flat.len() as u64 * mbu::SUBSPACE_EXPANSION) {
            let partial = if needs_partial_body(&e, ctx.strategy) {
                Some(Value::Union(flat))
            } else {
                None
            };
            return handle_resource_exhausted(e, ctx.strategy, &*ctx, partial, EffectTag::Pure);
        }
        // Cull ⊥ (G4).
        let mut culled: Vec<BottomDetail> = Vec::new();
        let mut non_bot: Vec<Value> = Vec::new();
        for b in flat {
            match b {
                Value::Bottom(d) => culled.push(*d),
                Value::Atom(AtomKind::Bottom, _, _) => culled.push(BottomDetail {
                    cause: BottomCause::Conflict,
                    path: None,
                    message: None,
                    expected: None,
                    found: None,
                    involved: vec![],
                    obstruction_degree: None,
                    holonomy: None,
                }),
                other => non_bot.push(other),
            }
        }
        if non_bot.is_empty() {
            return primary_bottom_from_culled(culled);
        }

        // Shallow-peel Thunks once so diagnostic Tops surface before
        // classification. Without this, `Thunk(p.v) | 9` lets the thunk
        // absorb 9 via unify (meet forces the cycle to TopCaused ≡ unit).
        // Isolated probe ctx: no memo pollution / taint write-back.
        let peeled: Vec<Value> = non_bot
            .into_iter()
            .map(|v| {
                let mut probe = ctx.clone();
                probe.union_absorb_fence = true;
                probe.memo_enabled = false;
                let mut v = v;
                let mut n = 0u32;
                while matches!(&v, Value::Thunk { .. }) && n < 8 {
                    v = self.force(v, &mut probe);
                    n += 1;
                }
                ctx.fuel = probe.fuel;
                v
            })
            .collect();

        // BEFORE PartialEq dedupe: peel diagnostics + bare Top so caused
        // and bare are never merged by first-wins equality (ruling C).
        let mut diagnostics: Vec<Value> = Vec::new();
        let mut bare_top = false;
        let mut others: Vec<Value> = Vec::new();
        for b in peeled {
            match b {
                Value::Blur(_) | Value::TopCaused { .. } => diagnostics.push(b),
                Value::Top => bare_top = true,
                other => others.push(other),
            }
        }

        // Dedupe non-diagnostic others (G1 PartialEq).
        let mut unique: Vec<Value> = Vec::new();
        for b in others {
            if !unique.iter().any(|u| u == &b) {
                unique.push(b);
            }
        }
        // Dedupe diagnostics left-first (PartialEq collapses equal Tops;
        // first-wins preserves leftmost cause when causes PartialEq-match).
        let mut diag_unique: Vec<Value> = Vec::new();
        for d in diagnostics {
            if !diag_unique.iter().any(|u| u == &d) {
                diag_unique.push(d);
            }
        }

        // D116 / SPEC_01 §2.5 axiom 3: `!c | x` is `_` when `c` is inside `x`.
        let bare_top = bare_top
            || unique.iter().enumerate().any(|(i, u)| match u {
                Value::Complement { within, without } if within.is_top() => unique
                    .iter()
                    .enumerate()
                    .any(|(j, v)| i != j && self.subset_lte_inner(without, v, ctx, false)),
                _ => false,
            });
        // Bare Top absorbs all non-diagnostic siblings (user said "anything").
        let rest = if bare_top {
            vec![Value::Top]
        } else {
            // Absorb among others: drop i if some j with i <= j AND j is a
            // lawful absorber (no diagnostic at any depth; residual Thunk
            // also disqualified — unknown content; Q-166: so is a value
            // holding a live reference, whose content is what its
            // coordinate holds when read — a probe that cannot see the
            // coordinate reads `_` and would absorb anything).
            const DIAG_DEPTH: u32 = 8;
            let n = unique.len();
            let mut keep = vec![true; n];
            let can_absorb: Vec<bool> = unique
                .iter()
                .map(|a| {
                    !matches!(a, Value::Thunk { .. })
                        && !crate::value::contains_diagnostic(a, DIAG_DEPTH)
                        && !crate::value::contains_ref(a)
                })
                .collect();
            for i in 0..n {
                if !keep[i] {
                    continue;
                }
                for j in 0..n {
                    if i == j || !keep[j] || !can_absorb[j] {
                        continue;
                    }
                    if self.subset_lte_inner(&unique[i], &unique[j], ctx, false) {
                        keep[i] = false;
                        break;
                    }
                }
            }
            unique
                .into_iter()
                .zip(keep)
                .filter_map(|(b, k)| if k { Some(b) } else { None })
                .collect()
        };

        let mut out = rest;
        out.extend(diag_unique);
        match out.len() {
            0 => primary_bottom_from_culled(culled),
            1 => out.into_iter().next().unwrap(),
            _ => Value::Union(out),
        }
    }

    /// SPEC_03 §3.1 timing (forward_spread): expand deferred spread sources
    /// at observation/force convergence. Applies the same laws as the former
    /// eager construction arm (intersect merge, ⊥ collapse, blur absorb,
    /// Top no-op, private exclusion, C4 under-construction guard).
    ///
    /// Engine-internal unify (`root_is_short`) runs against the
    /// pristine system root — open-miss Top there is *not* "never-defined",
    /// it is "binding not on this root". Re-queue those sources so evolve/
    /// observe-entry unify cannot silently consume forward spreads.
    /// Everything else (an observation, a union's probe in one, the walk that
    /// looks for ⊥) treats Top as true no-op.
    pub(crate) fn expand_combo_pending(&self, c: ComboVal, ctx: &mut EvalContext) -> Value {
        let literal: Option<std::collections::HashSet<String>> = if c.pending_spreads.is_empty() {
            None
        } else {
            let mut k: std::collections::HashSet<String> = c.field_keys().into_iter().collect();
            k.extend(c.local.keys().map(|x| format!("~{x}")));
            Some(k)
        };
        match self.expand_combo_pending_inner(c, ctx) {
            Value::Combo(mut c) => {
                // Q-188: a source that found nothing yet waits (re-queued).
                // The fields keep the frame that still waits for it: a frame
                // swapped in now would hold neither the names the source
                // brings nor the source.
                if let Some(lit) = literal.filter(|_| c.pending_spreads.is_empty()) {
                    crate::value::reseal_after_spreads(&mut c, &lit);
                }
                Value::Combo(self.normalize_table(c, ctx))
            }
            other => other,
        }
    }

    /// A spread source is written inside its holder, so it resolves names
    /// in the holder — including names other spreads bring in. Each source
    /// is forced once with the holder as its innermost frame; a source that
    /// finds nothing yet is retried against what has landed so far.
    fn expand_combo_pending_inner(&self, mut c: ComboVal, ctx: &mut EvalContext) -> Value {
        if c.pending_spreads.is_empty() {
            return Value::Combo(c);
        }
        // Q-192 R-1: a record read back from the store is a node as well: what
        // the sources bring reads in what it is met into (D118). The empty
        // holder of a spread written at the root is none: its fields land in
        // the root, and are stored as they are when written there.
        let at_the_root = crate::ROOT_SPREAD.with(|r| r.get()) && c.field_keys().is_empty() && c.local.is_empty();
        if c.node_id == 0 && !at_the_root {
            c.node_id = crate::value::fresh_node_id();
        }
        let spreads = c.pending_spreads.clone();
        let holder = std::sync::Arc::new(c.clone());
        let holder_id = std::sync::Arc::as_ptr(&holder) as usize;
        let mut base = c;
        base.pending_spreads = Vec::new();
        let push = |s: &Value, f: &std::sync::Arc<ComboVal>| -> Value {
            match s {
                Value::Thunk {
                    expr,
                    closure,
                    context,
                    effect,
                } => {
                    let mut cl = closure.clone();
                    cl.push(std::sync::Arc::clone(f));
                    Value::Thunk {
                        expr: expr.clone(),
                        closure: cl,
                        context: context.clone(),
                        effect: *effect,
                    }
                }
                other => other.clone(),
            }
        };
        // Each waiting source travels with the source as written, so a
        // re-queued source goes back unchanged.
        let mut waiting: Vec<(Value, Value)> = spreads
            .iter()
            .map(|s| match s {
                Value::Thunk { expr, .. } if !spread_source_reads_outside(expr) => {
                    (s.clone(), s.clone())
                }
                _ => (push(s, &holder), s.clone()),
            })
            .collect();
        let mut acc = Value::Combo(base);
        crate::EXPANDING_FRAMES.with(|s| s.borrow_mut().push(holder_id));
        loop {
            let Value::Combo(cur) = acc.clone() else {
                break;
            };
            let mut landed: Vec<Value> = Vec::new();
            let mut still: Vec<(Value, Value)> = Vec::new();
            for (src, orig) in waiting {
                let (forced, missed) = crate::noting_misses(|| self.force_spread_source(src.clone(), ctx));
                match forced {
                    // Q-188: this root is not the one the source is read in,
                    // and a name the source reads is not on it: what came out
                    // (`a & { y: 1 }` without `a`) is not what it brings.
                    // A ⊥ is one whatever the name turns out to be.
                    ref v if source_waits(v, missed, &src, ctx) => still.push((src, orig)),
                    Value::Top | Value::TopCaused { .. } => still.push((src, orig)),
                    // Q-153: what a name brings in is read there.
                    v => landed.push(readers_of_a_name(&orig, v)),
                }
            }
            if landed.is_empty() {
                // Nothing new can land: the rest are Top no-ops (or, during
                // evolve, re-queued by the expansion law — as written).
                let mut work = cur;
                work.pending_spreads = still.into_iter().map(|(_, o)| o).collect();
                acc = self.expand_combo_pending_once(work, ctx);
                break;
            }
            let mut work = cur;
            work.pending_spreads = landed;
            acc = self.expand_combo_pending_once(work, ctx);
            if still.is_empty() {
                break;
            }
            let Value::Combo(so_far) = &acc else {
                break;
            };
            let mut f = so_far.clone();
            f.pending_spreads = Vec::new();
            let f = std::sync::Arc::new(f);
            waiting = still
                .iter()
                .map(|(_, o)| match o {
                    Value::Thunk { expr, .. } if !spread_source_reads_outside(expr) => {
                        (o.clone(), o.clone())
                    }
                    _ => (push(o, &f), o.clone()),
                })
                .collect();
        }
        crate::EXPANDING_FRAMES.with(|s| {
            let mut v = s.borrow_mut();
            if let Some(p) = v.iter().rposition(|x| *x == holder_id) {
                v.remove(p);
            }
        });
        if let Value::Combo(ref mut rc) = acc {
            crate::value::swap_frame(rc, holder_id);
        }
        acc
    }

    /// Force one spread source, carrying what a source built with spreads
    /// brought in. A source met again while it is being spread is ⊥
    /// #divergent.
    fn force_spread_source(&self, src: Value, ctx: &mut EvalContext) -> Value {
        let src_id = match &src {
            Value::Thunk {
                expr,
                closure,
                context,
                effect,
            } => Some(crate::thunk_cycle_id(expr, closure, context, *effect)),
            _ => None,
        };
        if let Some(id) = &src_id {
            if SPREADING.with(|s| s.borrow().contains(id)) {
                return BottomCause::Divergent.into();
            }
            SPREADING.with(|s| s.borrow_mut().push(id.clone()));
        }
        let saved_taint = ctx.chain_transform_taint;
        let saved_hops = ctx.taint_hops;
        ctx.chain_transform_taint = true;
        ctx.taint_hops += 1;
        let mut val = self.force(src, ctx);
        if let Value::Combo(sc) = val {
            val = if sc.pending_spreads.is_empty() {
                Value::Combo(sc)
            } else {
                self.expand_combo_pending(sc, ctx)
            };
        }
        ctx.chain_transform_taint = saved_taint;
        ctx.taint_hops = saved_hops;
        if src_id.is_some() {
            SPREADING.with(|s| {
                s.borrow_mut().pop();
            });
        }
        val
    }

    fn expand_combo_pending_once(&self, mut c: ComboVal, ctx: &mut EvalContext) -> Value {
        if c.pending_spreads.is_empty() {
            return Value::Combo(c);
        }
        let spreads = std::mem::take(&mut c.pending_spreads);
        let mut blur_absorb: Option<crate::value::BlurDetail> = None;
        for src in spreads {
            // C4 re-check at expansion (cycle via alias detour).
            if let Value::Thunk { ref expr, .. } = src {
                if spread_path_is_under_construction(expr, ctx) {
                    return BottomCause::Divergent.into();
                }
            }
            // Keep original for re-queue (force consumes the Thunk).
            let src_for_requeue = src.clone();
            // Spread expansion is not a pure-ref hop: if forcing the source
            // re-enters the combo under construction (alias detour
            // `al: a; a: {...al}`), classify as #divergent not static Top.
            let saved_taint = ctx.chain_transform_taint;
            let saved_hops = ctx.taint_hops;
            ctx.chain_transform_taint = true;
            ctx.taint_hops += 1;
            let (val, missed) = crate::noting_misses(|| self.force(src, ctx));
            ctx.chain_transform_taint = saved_taint;
            ctx.taint_hops = saved_hops;
            // Q-188: see `expand_combo_pending_inner`.
            if source_waits(&val, missed, &src_for_requeue, ctx) {
                c.pending_spreads.push(src_for_requeue);
                continue;
            }
            if let Value::Bottom(d) = val {
                return Value::Bottom(d);
            }
            if matches!(val, Value::Atom(AtomKind::Bottom, _, _)) {
                return BottomCause::Conflict.into();
            }
            if let Value::Blur(bd) = val {
                c.effect = c.effect.union(bd.effect);
                blur_absorb = Some(match blur_absorb.take() {
                    None => bd,
                    Some(prev) => {
                        match self.unify_internal(Value::Blur(prev), Value::Blur(bd), ctx) {
                            Value::Blur(merged) => merged,
                            Value::Bottom(d) => return Value::Bottom(d),
                            other => {
                                if let Value::Blur(m) = other {
                                    m
                                } else {
                                    return other;
                                }
                            }
                        }
                    }
                });
                continue;
            }
            c.effect = c.effect.union(val.effect());
            match val {
                Value::Combo(ref cv) => {
                    let node = std::sync::Arc::new(cv.clone());
                    for (k, v) in cv.fields() {
                        let v = crate::value::rebind_shared(&node, v);
                        if let Some(existing) = c.get_field(&k).cloned() {
                            let merged = self.meet_in_a_literal(existing, v, ctx);
                            c.insert_field(&k, merged);
                        } else {
                            c.insert_field(&k, v);
                        }
                    }
                    if spread_target_is_insider(cv, ctx) {
                        for (k, v) in cv.local_fields() {
                            let bare = k.trim().trim_start_matches('~').to_string();
                            if let Some(existing) = c.local.get(&bare).cloned() {
                                let merged = self.meet_in_a_literal(existing, v, ctx);
                                c.local.insert(bare, merged);
                            } else {
                                c.local.insert(bare, v);
                            }
                        }
                    }
                    if !c.closed {
                        c.effect = c.effect.union(cv.effect);
                    }
                }
                Value::Top | Value::TopCaused { .. } => {
                    if ctx.root_is_short || (ctx.in_evolve && c.closed) {
                        // Engine-internal (system root): binding may not be on
                        // this root — requeue. Evolve-phase CLOSED combo: the
                        // cocoon construction force (GUIDE_03 §11.5) runs
                        // before later fields evolve — requeue so the sealed
                        // key set can still gain the forward source at
                        // observation. Open combos during evolve consume as
                        // no-op (baseline-preserving: evolve-time computed
                        // expressions over pending combos = pre-existing
                        // eager-computation debt, ledgered).
                        c.pending_spreads.push(src_for_requeue);
                    }
                    // Observation: Top no-op (never-defined / open hole).
                }
                Value::Atom(ak, ae, rank) => {
                    let shell = atom_spread_shell(Value::Atom(ak, ae, rank));
                    if let Value::Combo(cv) = shell {
                        for (k, v) in cv.fields() {
                            if let Some(existing) = c.get_field(&k).cloned() {
                                let merged = self.meet_in_a_literal(existing, v, ctx);
                                c.insert_field(&k, merged);
                            } else {
                                c.insert_field(&k, v);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(bd) = blur_absorb {
            return Value::Blur(bd);
        }
        Value::Combo(c)
    }

    /// D131: the effect a cell's own expression does — what it would do if
    /// every coordinate it reads (outside a call) were already observed.
    /// A cell whose effect is all in what it reads keeps its recipe at
    /// commit; the cells it reads store their answers (D46).
    pub(crate) fn own_effect(&self, expr: &Expr, ctx: &EvalContext) -> EffectTag {
        let outer = OWN_EFFECT.with(|c| c.replace(true));
        let e = self.predict_effect(expr, ctx);
        OWN_EFFECT.with(|c| c.set(outer));
        e
    }

    /// D131: inside a call every read counts (a name may be the function
    /// the call applies, or one it hands to a builtin).
    fn in_a_call(f: impl FnOnce() -> EffectTag) -> EffectTag {
        let outer = OWN_EFFECT.with(|c| c.replace(false));
        let e = f();
        OWN_EFFECT.with(|c| c.set(outer));
        e
    }

    /// D131: what applying `f` does: an arrow literal does what its body
    /// does (`predict_effect` labels the literal itself pure).
    pub(crate) fn called(&self, f: &Expr, ctx: &EvalContext) -> EffectTag {
        match &f.kind {
            ExprKind::Morphism { body, .. } => self.predict_effect(f, ctx).union(self.predict_effect(body, ctx)),
            _ => self.predict_effect(f, ctx),
        }
    }

    pub fn predict_effect(&self, expr: &Expr, ctx: &EvalContext) -> EffectTag {
        match &expr.kind {
            ExprKind::Atom(_) => EffectTag::Pure,
            ExprKind::Path(path) => {
                // SPEC_09 §4 effect table: read the *stored* effect on the
                // resolved value (modules/morphisms carry their own tags).
                // Do NOT blanket-tag `~%…` as IO — ~%Math is pure; ~%Env
                // morphisms are genuinely IO. Multi-segment walk required
                // so `~%Math.abs` / `~%Env.get` hit the leaf morphism tag,
                // not only the module shell (often Pure).
                if path.segments.is_empty() {
                    return EffectTag::Pure;
                }
                let first = path.segments[0].trim();
                // Q-127: a label reads the name too.
                crate::WORK_READS.with(|r| {
                    if let Some(r) = r.borrow_mut().as_mut() {
                        r.insert(first.to_string());
                    }
                });
                // Q-170: read by reference: a label of a path costs the path, not a
                // copy of every record it finds or walks through.
                let mut found: Option<&Value> = None;
                for scope in ctx.scopes.iter().rev() {
                    if let Some(v) = scope.get_field(first) {
                        found = Some(v);
                        break;
                    }
                    let ln = format!("/{}", first);
                    if let Some(v) = scope.get_field(&ln) {
                        found = Some(v);
                        break;
                    }
                }
                let in_scope = found.is_some();
                // D131: what a cell does itself does not count a coordinate
                // of the root it reads: that cell's own effect is stored
                // with it. A sibling in the cell's frame counts (the frame's
                // copy of it is its recipe).
                if OWN_EFFECT.with(|c| c.get()) && !in_scope && !first.starts_with("~%") {
                    return EffectTag::Pure;
                }
                if found.is_none() {
                    if let Some(v) = ctx.root.get_field(first) {
                        found = Some(v);
                    } else {
                        let ln = format!("/{}", first);
                        if let Some(v) = ctx.root.get_field(&ln) {
                            found = Some(v);
                        }
                    }
                }
                if found.is_none() {
                    if let Some(v) = ctx.standard_root.get_field(first) {
                        found = Some(v);
                    } else {
                        let ln = format!("/{}", first);
                        if let Some(v) = ctx.standard_root.get_field(&ln) {
                            found = Some(v);
                        }
                    }
                }
                if let Some(ref s) = ctx.staged {
                    if let Some(v) = s.get_field(first) {
                        found = Some(v);
                    } else {
                        let ln = format!("/{}", first);
                        if let Some(v) = s.get_field(&ln) {
                            found = Some(v);
                        }
                    }
                }
                // P2h: where the name is without this write's own version of it.
                let held: Option<&Value> = found;
                // Q-127: a name this write writes, not yet in the working set.
                if let Some(la) = &ctx.lookahead {
                    let ln = format!("/{}", first);
                    let in_staged = ctx
                        .staged
                        .as_ref()
                        .is_some_and(|s| s.get_field(first).is_some() || s.get_field(&ln).is_some());
                    if !in_staged && !ctx.lookahead_skip.iter().any(|c| c == first) {
                        if let Some(v) = la.get_field(first).or_else(|| la.get_field(&ln)) {
                            found = Some(v);
                        }
                    }
                }
                // Q-180: in a meet of the universe the context may not hold
                // the universe; the label is what the names say in the
                // write's universe (its working set, then its root).
                let seat_v: Option<Value>;
                if found.is_none() {
                    seat_v = crate::WRITE_SEAT.with(|w| {
                        w.borrow().as_ref().and_then(|seat| {
                            let ln = format!("/{}", first);
                            let at = |c: &crate::value::ComboVal| c.get_field(first).or_else(|| c.get_field(&ln)).cloned();
                            seat.staged.as_ref().and_then(|s| at(s)).or_else(|| at(&seat.root))
                        })
                    });
                    found = seat_v.as_ref();
                }
                let Some(start) = found else {
                    return EffectTag::Pure;
                };
                // P2h (甲): `.%effect` reads the tag, a pure atom (`effect_tag_atom`).
                if path.segments.len() > 1 && path.segments.last().is_some_and(|s| s.trim() == "%effect") {
                    return EffectTag::Pure;
                }
                // (value reached, whether a record on the way lacked the next step)
                fn walk<'v>(from: &'v Value, segments: &[String]) -> (&'v Value, bool) {
                    let mut cur = from;
                    for seg in segments.iter().skip(1) {
                        let seg = seg.trim();
                        match cur {
                            Value::Combo(c) => {
                                if let Some(v) = c
                                    .get_field(seg)
                                    .or_else(|| c.get_field(&format!("/{}", seg)))
                                    .or_else(|| c.get_field(&format!("@{}", seg)))
                                {
                                    cur = v;
                                } else {
                                    return (cur, true);
                                }
                            }
                            _ => return (cur, false),
                        }
                    }
                    (cur, false)
                }
                let (cur, missing) = walk(start, &path.segments);
                if missing {
                    let ln = format!("/{}", first);
                    let at = |c: &crate::value::ComboVal| c.get_field(first).or_else(|| c.get_field(&ln)).cloned();
                    let mut others: Vec<Value> = Vec::new();
                    if let Some(h) = held.filter(|h| !std::ptr::eq(*h, start)) {
                        others.push(h.clone());
                    }
                    if let Some(v) = at(&ctx.root) {
                        others.push(v);
                    }
                    crate::WRITE_SEAT.with(|w| {
                        if let Some(seat) = w.borrow().as_ref() {
                            if let Some(v) = seat.staged.as_ref().and_then(|s| at(s)) {
                                others.push(v);
                            }
                            if let Some(v) = at(&seat.root) {
                                others.push(v);
                            }
                        }
                    });
                    for o in &others {
                        let (c2, missing2) = walk(o, &path.segments);
                        if !missing2 {
                            return c2.effect();
                        }
                    }
                    return EffectTag::Pure;
                }
                // Q-181: a sibling still held as the arrow literal it was
                // written as is labelled as the arrow it builds: what its
                // body does.
                if path.segments.len() == 1 {
                    if let Value::Thunk { expr: te, effect, .. } = cur {
                        if let ExprKind::Morphism { body, .. } = &te.kind {
                            let key = std::sync::Arc::as_ptr(te) as usize;
                            let fresh = SIBLING_ARROWS.with(|s| s.borrow_mut().insert(key));
                            if !fresh {
                                return *effect;
                            }
                            let e = Self::in_a_call(|| self.predict_effect(body, ctx));
                            SIBLING_ARROWS.with(|s| s.borrow_mut().remove(&key));
                            return effect.union(e);
                        }
                    }
                }
                cur.effect()
            }
            ExprKind::Apply(f, arg) => {
                // Acceptance repair (arc 4): `~%Effect./runPure X` DISCHARGES
                // X's active effect — privileged → pure value, unprivileged →
                // ⊥ (itself pure-effect). Either way the arg's io must NOT
                // propagate into a container's predicted contagion, else
                // arc-3's static guard spuriously ⊥s a legitimate
                // `{ %effect: #pure, v: runPure(io) }`. Canonical `~%Effect`
                // callee detected syntactically; an aliased-morphism callee
                // stays conservative (ledgered — predict may over-report).
                if let ExprKind::Path(p) = &f.kind {
                    let last = p.segments.last().map(|s| s.trim_start_matches('/'));
                    let via_effect = p
                        .segments
                        .iter()
                        .any(|s| s.trim_start_matches('/') == "~%Effect");
                    if last == Some("runPure") && via_effect {
                        return EffectTag::Pure;
                    }
                }
                if OWN_EFFECT.with(|c| c.get()) {
                    return Self::in_a_call(|| self.called(f, ctx).union(self.predict_effect(arg, ctx)));
                }
                self.predict_effect(f, ctx)
                    .union(self.predict_effect(arg, ctx))
            }
            ExprKind::Pipe(l, r) if OWN_EFFECT.with(|c| c.get()) => {
                Self::in_a_call(|| self.predict_effect(l, ctx).union(self.called(r, ctx)))
            }
            ExprKind::Pipe(l, r) => self
                .predict_effect(l, ctx)
                .union(self.predict_effect(r, ctx)),
            ExprKind::Combo { fields, closed, .. } => {
                // §4.2.1 Shield: a cocoon literal predicts its OWN tag
                // (#pure) — contagion stops at the wall. Joining through
                // it leaked the interior into the parent's %effect
                // (literal/alias spelling divergence; acceptance repair).
                if *closed {
                    return EffectTag::Pure;
                }
                let mut e = EffectTag::Pure;
                for f in fields {
                    e = e.union(self.predict_effect(&f.value, ctx));
                }
                e
            }
            ExprKind::Meet(a, b)
            | ExprKind::Join(a, b)
            | ExprKind::Add(a, b)
            | ExprKind::Sub(a, b)
            | ExprKind::Mul(a, b)
            | ExprKind::Div(a, b)
            | ExprKind::Eq(a, b)
            | ExprKind::Ne(a, b) => self
                .predict_effect(a, ctx)
                .union(self.predict_effect(b, ctx)),
            // P2j (ruling 6): the field a lens reads, when it can be named.
            ExprKind::Lens(obj, key) => match lens_field_expr(obj, key) {
                Some(e) => self.predict_effect(&e, ctx),
                None => self.predict_effect(obj, ctx),
            },
            ExprKind::List(items) => {
                let mut e = EffectTag::Pure;
                for i in items {
                    e = e.union(self.predict_effect(i, ctx));
                }
                e
            }
            _ => EffectTag::Pure,
        }
    }

    pub fn eval(&self, expr: &Expr, ctx: &mut EvalContext) -> Value {
        ctx.depth += 1;
        crate::DEEPEST.with(|d| if ctx.depth > d.get() { d.set(ctx.depth) });
        let res = self.eval_internal(expr, ctx);
        ctx.depth -= 1;
        res
    }

    fn compute_ranks(&self, relations: &[ValRelation]) -> HashMap<String, i64> {
        let mut adj = HashMap::new();
        let mut nodes = HashSet::new();
        let mut eqs: Vec<(String, String)> = Vec::new();
        let mut has_incoming = HashSet::new();
        for r in relations {
            nodes.insert(r.left.clone());
            nodes.insert(r.right.clone());
            match r.op {
                ValRelOp::Lt | ValRelOp::Lte => {
                    adj.entry(r.left.clone())
                        .or_insert(Vec::new())
                        .push(r.right.clone());
                    has_incoming.insert(r.right.clone());
                }
                ValRelOp::Gt | ValRelOp::Gte => {
                    adj.entry(r.right.clone())
                        .or_insert(Vec::new())
                        .push(r.left.clone());
                    has_incoming.insert(r.left.clone());
                }
                ValRelOp::Eq => eqs.push((r.left.clone(), r.right.clone())),
            }
        }
        let mut ranks = HashMap::new();
        let start_node = "#_|_".to_string();
        let mut queue = VecDeque::new();
        if nodes.contains(&start_node) {
            queue.push_back((start_node.clone(), 0i64));
            ranks.insert(start_node, 0);
        } else {
            // implicit boxing (SYNTAX_10 §4.7): #_|_ <= every member — seed the sources at rank 1
            for n in &nodes {
                if !has_incoming.contains(n) {
                    queue.push_back((n.clone(), 1i64));
                    ranks.insert(n.clone(), 1);
                }
            }
        }
        while let Some((u, r)) = queue.pop_front() {
            if let Some(neighbors) = adj.get(&u) {
                for v in neighbors {
                    let new_r = r + 1;
                    let cur_r = ranks.entry(v.clone()).or_insert(new_r);
                    if new_r > *cur_r {
                        *cur_r = new_r;
                    }
                    queue.push_back((v.clone(), *cur_r));
                }
            }
        }
        // same-rank declarations (`=`): propagate known ranks across eq pairs
        let mut changed = true;
        while changed {
            changed = false;
            for (a, b) in &eqs {
                match (ranks.get(a).copied(), ranks.get(b).copied()) {
                    (Some(ra), None) => {
                        ranks.insert(b.clone(), ra);
                        changed = true;
                    }
                    (None, Some(rb)) => {
                        ranks.insert(a.clone(), rb);
                        changed = true;
                    }
                    _ => {}
                }
            }
        }
        ranks
    }

    // Element-position evaluation with spread splicing (ENGINE_SYNC #17;
    // SPEC_03 §3.1 / SYNTAX_04 §4.8): `[...xs, y]` splices the numeric-keyed
    // public fields of xs in index order, reindexed into the target. Unboxing
    // discards the shell and releases inner effect tags; values with no
    // numeric-keyed fields (atoms, Top — no shell to discard) contribute
    // nothing; a Bottom spread source collapses the whole container.
    fn eval_elements(
        &self,
        items: &[Expr],
        ctx: &mut EvalContext,
    ) -> std::result::Result<(IndexMap<String, Value>, EffectTag), Value> {
        let mut res = IndexMap::new();
        let mut me = EffectTag::Pure;
        let mut idx = 0usize;
        for item in items {
            if let ExprKind::Spread(inner) = &item.kind {
                let sv = self.force(self.eval(inner, ctx), ctx);
                // both bottom representations collapse the container:
                // runtime Value::Bottom (with cause) and the literal _|_ atom
                if matches!(sv, Value::Bottom(_))
                    || matches!(sv, Value::Atom(AtomKind::Bottom, _, _))
                {
                    return Err(sv);
                }
                me = me.union(sv.effect());
                if let Value::Combo(cv) = sv {
                    let mut keys: Vec<usize> = cv
                        .data
                        .keys()
                        .filter_map(|k| k.parse::<usize>().ok())
                        .collect();
                    keys.sort_unstable();
                    for k in keys {
                        if let Some(v) = cv.data.get(&k.to_string()) {
                            me = me.union(v.effect());
                            res.insert(idx.to_string(), v.clone());
                            idx += 1;
                        }
                    }
                }
                continue;
            }
            let val = self.eval(item, ctx);
            me = me.union(val.effect());
            res.insert(idx.to_string(), val);
            idx += 1;
        }
        Ok((res, me))
    }

    // One pipe step for a single (non-superposed) input value: binds $ := lv,
    // evaluates the RHS, then dispatches on its form — morphism application
    // (with list functor-lifting fallback), transformer merge, or passthrough.
    fn pipe_apply(&self, lv: Value, r: &Expr, ctx: &mut EvalContext) -> Value {
        if let Err(e) = ctx.check_resources(mbu::OPERATOR_APPLICATION) {
            let partial = if needs_partial_body(&e, ctx.strategy) {
                Some(lv.clone())
            } else {
                None
            };
            return handle_resource_exhausted(e, ctx.strategy, &*ctx, partial, lv.effect());
        }
        // Q-158: `$` is the input with its spreads landed. A literal record
        // holds its spreads pending (SPEC_03 §3.1 timing); bound as is, an
        // open term on the right keeps a record whose spread fields are not
        // there yet, and the store, which skips pending spreads, keeps none.
        let lv = match lv {
            Value::Combo(c) if !c.pending_spreads.is_empty() => self.expand_combo_pending(c, ctx),
            other => other,
        };
        let mut call_ctx = self.sub_context(ctx);
        call_ctx.context_value = Some(std::sync::Arc::new(lv.clone()));
        call_ctx.application = crate::next_application();
        // Solidify field *thunks* on multi-segment paths like `p.add`
        // (GUIDE_03 §11.4 leaves them unforced) so morphism judgment sees
        // the sealed combo. Do **not** force Refs — Stage 3 live-Ref late
        // binding requires the pipe RHS to stay symbolic until apply.
        let mut rv = self.eval(r, &mut call_ctx);
        while matches!(&rv, Value::Thunk { .. }) {
            rv = self.force(rv, &mut call_ctx);
        }
        // Whether the right side is a morphism is read after its spreads land.
        // A literal table still has `pending_spreads` here: eval does not
        // expand them, and the loop above only peels thunks.
        if let Value::Combo(c) = rv {
            rv = if c.pending_spreads.is_empty() {
                Value::Combo(c)
            } else {
                self.expand_combo_pending(c, &mut call_ctx)
            };
        }
        ctx.fuel = call_ctx.fuel;
        // D104: a union on the right distributes like application —
        // x |> (A|B) = (x|>A) | (x|>B).
        if let Value::Union(members) = rv {
            let results = members
                .into_iter()
                .map(|m| {
                    let value = !m.is_morphism();
                    let side = m.clone();
                    let res = self.pipe_apply_value(lv.clone(), m, &mut call_ctx, ctx);
                    let res = if value { self.settle_pending(res, ctx) } else { res };
                    // D117: into a value the pipe is a meet; a member it made a
                    // conflict with does not apply.
                    match crate::unify::conflict_made(&[&lv, &side], &res) {
                        Some(d) if value && !matches!(res, Value::Bottom(_)) => Value::Bottom(Box::new(d)),
                        _ => res,
                    }
                })
                .collect::<Vec<_>>();
            return self.union_of_results(results, ctx);
        }
        self.pipe_apply_value(lv, rv, &mut call_ctx, ctx)
    }

    fn pipe_apply_value(
        &self,
        lv: Value,
        rv: Value,
        call_ctx: &mut EvalContext,
        ctx: &mut EvalContext,
    ) -> Value {
        // P1 with a live reference on the right (SYNTAX_07 §2 #4): the
        // reference is read now, at this application, and what it holds is
        // this pipe's transformer — its open terms take this input below.
        let rv = match rv {
            Value::Ref(_) => {
                call_ctx.fuel = ctx.fuel;
                let read = self.force(rv, call_ctx);
                ctx.fuel = call_ctx.fuel;
                read
            }
            other => other,
        };
        // A union on the right is distributed member by member. Each member
        // is judged here, so a spread table inside the union lands first.
        let rv = match rv {
            Value::Combo(c) if !c.pending_spreads.is_empty() => {
                call_ctx.fuel = ctx.fuel;
                let landed = self.expand_combo_pending(c, call_ctx);
                ctx.fuel = call_ctx.fuel;
                landed
            }
            other => other,
        };
        // P1/P3: `|>` is where `$` binds. An open term in the right-hand
        // value binds to this input (GUIDE_03 §11.2 context slot). A
        // template read back from the store carries none. A morphism on
        // the right is application, not a merge, so its body is not
        // stamped here. A reference is left as stored.
        let rv = if matches!(rv, Value::Combo(_)) && !rv.is_morphism() {
            bind_open_terms(rv, &lv)
        } else {
            rv
        };
        if rv.is_morphism() {
            let res = self.apply_morphism(rv.clone(), lv.clone(), ctx);
            if matches!(res, Value::Bottom(_) | Value::Top) {
                if let Value::Combo(ref cv) = lv {
                    if self.is_list(&lv, ctx) {
                        if let Err(e) = ctx.check_resources(mbu::LIFTING_BASE) {
                            let partial = if needs_partial_body(&e, ctx.strategy) {
                                Some(lv.clone())
                            } else {
                                None
                            };
                            return handle_resource_exhausted(
                                e,
                                ctx.strategy,
                                &*ctx,
                                partial,
                                lv.effect(),
                            );
                        }
                        let mut res_fields = IndexMap::new();
                        let mut max_e = lv.effect();
                        let mut lifted = false;
                        for (k, v) in &cv.fields() {
                            if k.parse::<usize>().is_ok() {
                                if let Err(e) = ctx.check_resources(mbu::OPERATOR_APPLICATION) {
                                    return handle_resource_exhausted(
                                        e,
                                        ctx.strategy,
                                        &*ctx,
                                        None,
                                        lv.effect(),
                                    );
                                }
                                let item = self.force(v.clone(), ctx);
                                let item_res = self.apply_morphism(rv.clone(), item, ctx);
                                if !matches!(item_res, Value::Bottom(_)) {
                                    let solidified = self.force_recursive(item_res, ctx);
                                    max_e = max_e.union(solidified.effect());
                                    res_fields.insert(k.clone(), solidified);
                                    lifted = true;
                                }
                            } else {
                                res_fields.insert(k.clone(), v.clone());
                            }
                        }
                        if lifted {
                            res_fields.insert(
                                "%kind".to_string(),
                                Value::Atom(
                                    AtomKind::Tag("list".to_string()),
                                    EffectTag::Pure,
                                    None,
                                ),
                            );
                            return Value::Combo(ComboVal::new(
                                res_fields,
                                false,
                                IndexMap::new(),
                                max_e,
                                vec![],
                            ));
                        }
                    }
                }
            }
            res
        } else if let Value::Combo(rc) = rv {
            // Stage 2 (§3.3): the transformer arm must unify with call_ctx, not
            // the outer ctx. In the eager era this was immaterial; with lazy unify,
            // thunks forced mid-merge must bind `$` to the pipe input (P3: nearest
            // enclosing evolution), not the observer's context. call_ctx.context_value
            // was set to lv above (line 164).
            call_ctx.fuel = ctx.fuel;
            let res = self.unify_internal(lv, Value::Combo(rc), call_ctx);
            ctx.fuel = call_ctx.fuel;
            res
        } else {
            // atomic collapse (SPEC_07 §4.1 form 3): forced intersection with
            // the RHS value — was a passthrough that discarded the input
            // (`5 |> #ok` returned #ok instead of _|_; ENGINE_SYNC #18)
            self.unify_internal(lv, rv, ctx)
        }
    }

    fn eval_internal(&self, expr: &Expr, ctx: &mut EvalContext) -> Value {
        // Traversing the already-supplied AST is bounded by that AST's size;
        // it is therefore not an MBU operation.  Keep this resource check for
        // depth/stack/timeout enforcement, while charging only the semantic
        // operations selected below (REAL_01 §9.1; meter_reads_two §6.3).
        if let Err(e) = ctx.check_resources(0) {
            // O42 R-3: node_content for Blur only — never clone a deep AST
            // for stack_overflow / Strict (see needs_partial_body).
            let partial = if needs_partial_body(&e, ctx.strategy) {
                Some(Value::Code(Box::new(expr.clone().without_spans())))
            } else {
                None
            };
            return handle_resource_exhausted(e, ctx.strategy, &*ctx, partial, EffectTag::Pure);
        }
        match &expr.kind {
            ExprKind::Atom(kind) => match kind.clone() {
                // Dual of Top (04df5c4): lattice bottom is Value::Bottom, not
                // Atom(AtomKind::Bottom). Declared empty uses Conflict cause —
                // same object as empty AnonSet `@{}` (eval wildcard → Conflict).
                AtomKind::Top => Value::Top,
                AtomKind::Bottom => BottomCause::Conflict.into(),
                // D70: leftover MultilineStr (if any) is the same value as Str.
                AtomKind::MultilineStr(s) => {
                    Value::Atom(AtomKind::Str(s), EffectTag::Pure, None)
                }
                k => Value::Atom(k, EffectTag::Pure, None),
            },
            ExprKind::Combo {
                fields,
                relations,
                closed,
            } => {
                // Q-190 R-4: this literal's own; one inside it is worked out.
                let hold = crate::HOLD_COCOON.with(|h| h.replace(false)) || crate::ASKING.with(|a| a.get());
                // Literal construction is bounded by the supplied AST. Dynamic
                // spread expansion is charged later, at its semantic reads and
                // merges; this check remains for non-fuel horizon gates.
                if let Err(e) = ctx.check_resources(0) {
                    let partial = if needs_partial_body(&e, ctx.strategy) {
                        Some(Value::Code(Box::new(expr.clone().without_spans())))
                    } else {
                        None
                    };
                    return handle_resource_exhausted(
                        e,
                        ctx.strategy,
                        &*ctx,
                        partial,
                        EffectTag::Pure,
                    );
                }
                let mut rf = IndexMap::new();
                let mut quoted_data: IndexMap<String, Value> = IndexMap::new();
                let mut rl = IndexMap::new();
                // Pattern keys stay out of `rf` until the whole batch is one
                // `%rules` value. Field-by-field merge crushes a `%val` cocoon.
                let mut pattern_rules: Vec<(Value, Value)> = Vec::new();
                let mut me = EffectTag::Pure;
                let mut rv = Vec::new();
                // T1 (cause_canon): blur spread absorbs the target but does
                // NOT early-return — remaining sources/fields keep folding
                // through unify. ⊥ early-return stays lawful (⊥ absorbs
                // everything including blur). If we finish with a blur
                // absorb and no later ⊥, emit the blur snapshot (single-
                // source blur absorb law from blur_spread arc).
                let mut blur_absorb: Option<crate::value::BlurDetail> = None;
                // SPEC_03 §3.1 timing (forward_spread): defer source expansion
                // until observation convergence so forward-defined sources
                // participate. Eager construction made position change results.
                let mut pending_spreads: Vec<Value> = Vec::new();
                for r in relations {
                    let lt = Value::Atom(r.left.clone(), EffectTag::Pure, None).to_string_plain();
                    let rt = Value::Atom(r.right.clone(), EffectTag::Pure, None).to_string_plain();
                    rv.push(ValRelation {
                        left: lt.clone(),
                        op: match r.op {
                            nlang_parser::ast::RelOp::Lt => ValRelOp::Lt,
                            nlang_parser::ast::RelOp::Gt => ValRelOp::Gt,
                            nlang_parser::ast::RelOp::Lte => ValRelOp::Lte,
                            nlang_parser::ast::RelOp::Gte => ValRelOp::Gte,
                            nlang_parser::ast::RelOp::Eq => ValRelOp::Eq,
                        },
                        right: rt.clone(),
                    });
                    if !rf.contains_key(&lt) {
                        rf.insert(lt, Value::Atom(r.left.clone(), EffectTag::Pure, None));
                    }
                    if !rf.contains_key(&rt) {
                        rf.insert(rt, Value::Atom(r.right.clone(), EffectTag::Pure, None));
                    }
                }
                for f in fields {
                    // Same expansion `Universe::evolve` uses. The thunk
                    // stores the fully nested combo, so an unforced print
                    // is `{ b: { c: v } }` and `^` counts each container.
                    let expanded_field;
                    let f = if let Some(expanded) = crate::universe::expand_dotted_field(f) {
                        expanded_field = expanded;
                        &expanded_field
                    } else {
                        f
                    };
                    match &f.key {
                        FieldKey::Quoted(name) if name == "..." => {
                            // SPEC_03 §3.1: spread is lattice merge (intersect on
                            // key collision), not last-wins overwrite.
                            // C4: direct-name circular → ⊥ #divergent before eval
                            // (under-construction stack / force in_flight).
                            // Guard stays armed at construction AND re-checked at
                            // expansion (forward_spread cycle red gate).
                            if spread_path_is_under_construction(&f.value, ctx) {
                                return BottomCause::Divergent.into();
                            }
                            // Defer expansion: source as Thunk; expand at force /
                            // navigate convergence so forward-defined sources
                            // resolve (SPEC_03 §3.1 timing clause).
                            let te = self.predict_effect(&f.value, ctx);
                            pending_spreads.push(Value::Thunk {
                                expr: std::sync::Arc::new(f.value.clone()),
                                closure: ctx.scopes.clone(),
                                context: ctx.context_value.clone(),
                                effect: te,
                            });
                            if !*closed {
                                me = me.union(te);
                            }
                        }
                        FieldKey::Named { name, prefix } => {
                            let is_p = matches!(prefix, Some(Prefix::Private));
                            let te = self.predict_effect(&f.value, ctx);
                            // SPEC_09: combo-level `~%` definition keys mint ⊥.
                            let mut val = if matches!(prefix, Some(Prefix::System)) {
                                BottomCause::SystemReserved.into()
                            } else if expr_is_pure_circular_spread(&f.value, ctx) {
                                // C4 ancestor: pure re-spread of a name under
                                // construction → bind ⊥ #divergent at this field
                                // (avoids force_recursive runaway nesting).
                                BottomCause::Divergent.into()
                            } else {
                                combo_field_from_expr(self, &f.value, ctx)
                            };
                            if matches!(prefix, Some(Prefix::Logic)) {
                                val = Value::Combo(ComboVal::new(
                                    IndexMap::from_iter(vec![
                                        (
                                            "%morphism".to_string(),
                                            Value::Atom(
                                                AtomKind::Tag("true".to_string()),
                                                EffectTag::Pure,
                                                None,
                                            ),
                                        ),
                                        ("%val".to_string(), val),
                                    ]),
                                    false,
                                    IndexMap::new(),
                                    EffectTag::Pure,
                                    vec![],
                                ));
                            }
                            if !*closed {
                                me = me.union(te);
                            }
                            let key = match prefix {
                                Some(Prefix::Logic) => format!("/{}", name),
                                Some(Prefix::Type) => format!("@{}", name),
                                Some(Prefix::Meta) => format!("%{}", name),
                                Some(Prefix::System) => format!("~%{}", name),
                                _ => name.trim().to_string(),
                            };
                            // §1.1 repeated-key merge = intersect (same as spread).
                            if is_p {
                                self.merge_field_into(&mut rl, name.trim().to_string(), val, ctx);
                            } else {
                                self.merge_field_into(&mut rf, key, val, ctx);
                            }
                        }
                        FieldKey::Quoted(name) => {
                            let te = self.predict_effect(&f.value, ctx);
                            let thunk = Value::Thunk {
                                expr: std::sync::Arc::new(f.value.clone()),
                                closure: ctx.scopes.clone(),
                                context: ctx.context_value.clone(),
                                effect: te,
                            };
                            if !*closed {
                                me = me.union(te);
                            }
                            // Q1: quoted characters belong to the name, prefixes
                            // included. Must not pass through insert_field's
                            // sigil routing (data `@t` ≠ type-axis `t`).
                            self.merge_field_into(
                                &mut quoted_data,
                                name.trim().to_string(),
                                thunk,
                                ctx,
                            );
                        }
                        FieldKey::Pattern(pe) => {
                            let pattern = self.eval(pe, ctx);
                            let te = self.predict_effect(&f.value, ctx);
                            let body = Value::Thunk {
                                expr: std::sync::Arc::new(f.value.clone()),
                                closure: ctx.scopes.clone(),
                                context: ctx.context_value.clone(),
                                effect: te,
                            };
                            pattern_rules.push((pattern, body));
                        }
                        FieldKey::Path(p) => {
                            // Stage 2 (call-by-observation): build a Thunk carrying the
                            // current ctx.context_value (P1 binding) and scopes.
                            // Closed (cocoon) solidification is deferred until AFTER
                            // seal_defining_scope — force-at-build without a frame
                            // baked `_` into eigenstate (sibling / shadowing wrong).
                            // Bare single-segment path keys (`b: …`) parse as Path, not
                            // Named — C4 pure-ancestor check must run here too.
                            // SPEC_09: combo-level `~%…` definition keys mint
                            // ⊥ #system_reserved (no self-heal via lexical skip).
                            let te = self.predict_effect(&f.value, ctx);
                            let sys_reserved = p
                                .segments
                                .first()
                                .map(|s| s.trim().starts_with("~%"))
                                .unwrap_or(false);
                            let val = if sys_reserved {
                                BottomCause::SystemReserved.into()
                            } else if expr_is_pure_circular_spread(&f.value, ctx) {
                                BottomCause::Divergent.into()
                            } else {
                                combo_field_from_expr(self, &f.value, ctx)
                            };
                            // Effect: open tracks predicted; closed takes max after force.
                            if !*closed {
                                me = me.union(te);
                            } else if sys_reserved {
                                me = me.union(val.effect());
                            }
                            let mut tmp = ComboVal::new(
                                IndexMap::new(),
                                *closed,
                                IndexMap::new(),
                                EffectTag::Pure,
                                vec![],
                            );
                            // SPEC_09 ownership (acceptance repair): a forbidden
                            // path key must NOT materialize its intermediate
                            // nodes ({~%Math.add: 7} minting ~%Math: {add: ⊥}
                            // resurrects the silent shadow via the second
                            // spelling) — the WHOLE field collapses at the
                            // first segment.
                            if sys_reserved {
                                let _ = self.inject_path(&mut tmp, &p.segments[..1], val);
                            } else {
                                let _ = self.inject_path(&mut tmp, &p.segments, val);
                            }
                            // Path-key sibling merge: {a:{x:1}, a.y:2} → a merges.
                            for (k, v) in tmp.fields() {
                                self.merge_field_into(&mut rf, k, v, ctx);
                            }
                            for (k, v) in tmp.local_fields() {
                                self.merge_field_into(&mut rl, k, v, ctx);
                            }
                        }
                    }
                }
                // T1: if a blur source absorbed the target and no later ⊥
                // collapsed the fold, the combo is that #blur snapshot.
                // Plain fields interleaved after blur do not resurrect the
                // target (blur absorbs; same end-state as single-source law).
                // Note: blur absorb from *deferred* spreads is applied at
                // expand time, not here (construction no longer forces sources).
                if let Some(bd) = blur_absorb {
                    return Value::Blur(bd);
                }
                if !pattern_rules.is_empty() {
                    self.install_dispatch_table(&mut rf, &mut quoted_data, pattern_rules, ctx);
                }
                let ranks = self.compute_ranks(&rv);
                for (tag_name, rank) in ranks {
                    if let Some(v) = rf.get_mut(&tag_name) {
                        if let Value::Atom(ak, ae, _) = v.clone() {
                            rf.insert(tag_name, Value::Atom(ak, ae, Some(rank)));
                        }
                    }
                }
                let mut combo = ComboVal::new(rf, *closed, rl, me, rv);
                for (k, v) in quoted_data {
                    self.merge_field_into(&mut combo.data, k, v, ctx);
                }
                combo.pending_spreads = pending_spreads;
                // SPEC_04 §2.1 / §3.1: bare names resolve through the defining
                // combo as a scope frame (public + private).
                crate::value::seal_defining_scope(&mut combo);
                // After the frame is sealed, so a key moved into `%rules`
                // still resolves as a sibling inside a branch body.
                let combo = self.normalize_table(combo, ctx);
                let mut res = Value::Combo(combo);
                // GUIDE_03 §11.5: cocoon is a solidification boundary — force
                // after seal so siblings see the holder frame (inner-first).
                // O47: if solidification would immediately hit the depth
                // ceiling on a *flat* cocoon (no nested Combo), skip force so
                // `{{b:1}} & depth_blur` does not mint a co-horizon.
                // Nested cocoons still solidify (and mint blur when deep).
                // Where the universe's names may be absent, one that spreads a
                // literal that reads one waits whole, and so does one that
                // spreads a name not there yet, or a name that brings an open
                // record that may still be given a name.
                // Any other name it spreads is what the name is now.
                let mut hold = hold;
                if *closed && !hold && matches!(&res, Value::Combo(c) if !c.pending_spreads.is_empty()) {
                    if let Value::Combo(c) = &mut res {
                        let (wait, now): (Vec<Value>, Vec<Value>) =
                            std::mem::take(&mut c.pending_spreads)
                                .into_iter()
                                .partition(|v| {
                                    (ctx.root_is_short && crate::unify::spreads_a_reading_literal(v))
                                        || (!crate::unify::spreads_a_literal_in_place(v) && self.may_bring_more(v, ctx))
                                });
                        c.pending_spreads = now;
                        if !wait.is_empty() {
                            hold = true;
                            if !c.pending_spreads.is_empty() {
                                let own = crate::unify::before_a_name_lands(c);
                                res = self.expand_combo_pending(c.clone(), ctx);
                                if let Value::Combo(c) = &mut res {
                                    self.work_out_what_names_brought(c, own.as_ref(), ctx);
                                }
                            }
                            if let Value::Combo(c) = &mut res {
                                c.pending_spreads.extend(wait);
                                *c.cache_id.write().unwrap() = None;
                            }
                        }
                    }
                }
                if *closed && !hold {
                    let would_hit_ceiling =
                        (ctx.depth as u32).saturating_add(1) > ctx.max_unification_depth as u32;
                    // Flat = no nested structure in data (Combo, or Thunk of
                    // Combo/Meet). Bare path keys store atoms as Thunks — those
                    // are still flat. Deep cocoons store nested expr Thunks.
                    let flat = match &res {
                        Value::Combo(c) => c.data.values().all(|v| match v {
                            Value::Combo(_) => false,
                            Value::Thunk { expr, .. } => !matches!(
                                &expr.kind,
                                ExprKind::Combo { .. }
                                    | ExprKind::Meet(_, _)
                                    | ExprKind::Join(_, _)
                            ),
                            _ => true,
                        }),
                        _ => true,
                    };
                    if !(would_hit_ceiling && flat) {
                        // Q-127 step 16: its own fields, not a lazy coordinate it reads.
                        let node = match &res {
                            Value::Combo(c) => c.node_id,
                            _ => 0,
                        };
                        // D144: closed says which fields there are. One that
                        // reads this record reads the node it lands in (D118),
                        // as an open record's does: it is not worked out here.
                        crate::SOLIDIFYING.with(|s| s.borrow_mut().push(node));
                        // What a spread brings are fields of it like the rest,
                        // but those a name brings read where they were written:
                        // they are worked out here.
                        let own = match &res {
                            Value::Combo(c) => crate::unify::before_a_name_lands(c),
                            _ => None,
                        };
                        res = match res {
                            Value::Combo(c) if !c.pending_spreads.is_empty() => self.expand_combo_pending(c, ctx),
                            other => other,
                        };
                        let written = match &mut res {
                            Value::Combo(c) => {
                                let w = crate::unify::set_waiting_apart(c, own.as_ref());
                                self.set_open_records_apart(c, w, own.as_ref(), ctx)
                            }
                            _ => None,
                        };
                        res = self.force_recursive(res, ctx);
                        // One that reads a field that did an effect is worked
                        // out with it: read later, it would do it again.
                        let written = match (&mut res, written) {
                            (Value::Combo(c), Some(mut w)) => {
                                while let Some((k, f)) = crate::unify::next_beside_an_effect(c, &w) {
                                    let v = self.force_recursive(f, ctx);
                                    w.data.shift_remove(&k);
                                    c.data.insert(k, v);
                                }
                                Some(w)
                            }
                            (_, w) => w,
                        };
                        crate::SOLIDIFYING.with(|s| {
                            s.borrow_mut().pop();
                        });
                        me = me.union(res.effect());
                        if let Value::Combo(ref mut cv) = res {
                            cv.effect = me;
                            if let Some(w) = written {
                                crate::unify::put_waiting_back(cv, w);
                            }
                        }
                    }
                }
                if let Value::Combo(ref cv) = res {
                    if let Some(mode_v) = cv.fields().get("%eval_mode") {
                        let m = self.force(mode_v.clone(), ctx);
                        if m.to_string_plain().trim_start_matches('#') == "eager" {
                            res = self.force_recursive(res, ctx);
                        }
                    }
                }
                // O74 ②: the gate judges the value's obstruction, which
                // is only known after solidification. Construction-time
                // `me` is predict_effect (a morphism's declared tag, not
                // whether this application observed anything). Cocoons
                // stay exempt at force_recursive: closed force does not
                // union interior effects.
                res
            }
            ExprKind::Path(p) => {
                let v = self.resolve_path(p, ctx);
                // P3: a stored open term is its definition. Reading it here
                // evaluates it here, as a sibling name written in place is
                // (force_lexical_name): under this frame's `$`, or none.
                match v {
                    Value::Thunk { ref expr, context: None, .. }
                        if p.anchor == nlang_parser::ast::PathAnchor::Root
                            && nlang_parser::tier::has_free_dollar(expr) =>
                    {
                        self.force(v, ctx)
                    }
                    // D110: a stored recipe read inside a frame is read here.
                    // If it reaches an open term through a name (`w: t`),
                    // that term binds to this frame's `$`, as `_.t` does;
                    // carried out unforced it would be forced where no `$`
                    // is. One step: a reference it yields stays one.
                    Value::Thunk { context: None, .. } if ctx.context_value.is_some() => {
                        self.force_once(v, ctx)
                    }
                    // Q-155: a record read by a name says so.
                    other => crate::value::read_as_name(other, expr, &ctx.scopes),
                }
            }
            ExprKind::Apply(f, a) => {
                if let Err(e) = ctx.check_resources(mbu::OPERATOR_APPLICATION) {
                    let partial = if needs_partial_body(&e, ctx.strategy) {
                        Some(Value::Code(Box::new(expr.clone().without_spans())))
                    } else {
                        None
                    };
                    return handle_resource_exhausted(
                        e,
                        ctx.strategy,
                        &*ctx,
                        partial,
                        EffectTag::Pure,
                    );
                }
                let fv = self.eval(f, ctx);
                let av = self.eval(a, ctx);
                // G3 R1: Apply absorbs #blur before morphism dispatch
                // (apply_morphism has no Blur arm → would mint ⊥ #conflict).
                if let Value::Blur(bd) = &fv {
                    let mut bd = bd.clone();
                    bd.effect = bd.effect.union(av.effect());
                    return Value::Blur(bd);
                }
                if let Value::Blur(bd) = &av {
                    let mut bd = bd.clone();
                    bd.effect = bd.effect.union(fv.effect());
                    return Value::Blur(bd);
                }
                self.apply_morphism(fv.clone(), av.clone(), ctx)
            }
            ExprKind::Pipe(l, r) => {
                let lv = self.eval(l, ctx);
                if let Value::Bottom(_) = lv {
                    return lv;
                }
                // G3 R2: pipe argument carries #blur into the body; do not
                // re-mint at the pipe boundary (absorption happens in body
                // value contexts / apply). Pass Blur through when the RHS
                // never consumes it — apply_morphism already absorbs.
                // bind additivity (SPEC_07 §4 疊加態平等演化; ENGINE_SYNC #18):
                // a superposed input evolves branchwise with its OWN $ binding —
                // (A|B) |> f ≡ (A|>f) | (B|>f); ⊥ branches prune (| identity)
                if let Value::Union(branches) = lv {
                    let results = branches
                        .into_iter()
                        .map(|b| self.pipe_apply(b, r, ctx))
                        .collect::<Vec<_>>();
                    return self.union_of_results(results, ctx);
                }
                self.pipe_apply(lv, r, ctx)
            }
            ExprKind::Morphism { param, body } => {
                if !is_binder_only_morphism(param) {
                    return self.eval_pattern_morphism(param, body, ctx);
                }
                // G5: Tuple of bare single-segment paths → one rule + %params
                // (positional destructure). Nested/non-path tuples keep `_` key.
                let (pk, tuple_params) = match &param.kind {
                    ExprKind::Path(p) => {
                        let last = p
                            .segments
                            .last()
                            .cloned()
                            .unwrap_or_else(|| "_".to_string());
                        (
                            last.trim()
                                .trim_start_matches(|c| {
                                    c == '/' || c == '@' || c == '~' || c == '%'
                                })
                                .to_string(),
                            None,
                        )
                    }
                    ExprKind::Atom(AtomKind::Tag(t)) => (t.trim().to_string(), None),
                    ExprKind::Tuple(items) => {
                        let mut names = Vec::new();
                        let mut ok = !items.is_empty();
                        for it in items {
                            match &it.kind {
                                ExprKind::Path(p)
                                    if p.anchor == PathAnchor::Bare && p.segments.len() == 1 =>
                                {
                                    names.push(p.segments[0].trim().to_string());
                                }
                                _ => {
                                    ok = false;
                                    break;
                                }
                            }
                        }
                        if ok {
                            let key = format!("({})", names.join(", "));
                            (key, Some(names))
                        } else {
                            ("_".to_string(), None)
                        }
                    }
                    _ => ("_".to_string(), None),
                };
                let te = self.predict_effect(body, ctx);
                let mut rule_fields = IndexMap::new();
                rule_fields.insert("%code".to_string(), Value::Code(Box::new(*body.clone())));
                let mut free = free_bare_names(body, &morphism_parameter_names(param));
                close_free_dependencies(&ctx.scopes, &mut free);
                let mut closure_fields = IndexMap::new();
                let current_scopes = ctx.scopes.clone();
                for (i, s) in current_scopes.iter().enumerate() {
                    // P2a (store form): a path frame is the node it stands for, here.
                    let s = &if crate::value::frame_path(s).is_some() { self.scope_view(s.clone(), ctx) } else { s.clone() };
                    let captured = capture_of_node(s, &free);
                    // Frame position is semantic for `^` navigation. Keep an
                    // empty frame as an empty frame rather than compressing
                    // the chain and turning a parent reference into another
                    // coordinate.
                    closure_fields.insert(i.to_string(), Value::Combo(captured));
                }
                rule_fields.insert(
                    "%closure".to_string(),
                    Value::Combo(ComboVal::new(
                        closure_fields,
                        true,
                        IndexMap::new(),
                        EffectTag::Pure,
                        vec![],
                    )),
                );
                // G5 R-P: index → param name metadata (dispatch skips % keys).
                if let Some(names) = tuple_params {
                    let mut pf = IndexMap::new();
                    for (i, n) in names.into_iter().enumerate() {
                        pf.insert(
                            i.to_string(),
                            Value::Atom(AtomKind::Str(n), EffectTag::Pure, None),
                        );
                    }
                    rule_fields.insert(
                        "%params".to_string(),
                        Value::Combo(ComboVal::new(
                            pf,
                            true,
                            IndexMap::new(),
                            EffectTag::Pure,
                            vec![],
                        )),
                    );
                }
                let mut rules = IndexMap::new();
                rules.insert(
                    pk,
                    Value::Combo(ComboVal::new(
                        rule_fields,
                        true,
                        IndexMap::new(),
                        te,
                        vec![],
                    )),
                );
                let mut fields = IndexMap::new();
                fields.insert(
                    "%morphism".to_string(),
                    Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                );
                fields.insert(
                    "%kind".to_string(),
                    Value::Atom(AtomKind::Tag("logic".to_string()), EffectTag::Pure, None),
                );
                fields.insert(
                    "%rules".to_string(),
                    Value::Combo(ComboVal::new(rules, true, IndexMap::new(), te, vec![])),
                );
                Value::Combo(ComboVal::new(fields, true, IndexMap::new(), te, vec![]))
            }
            // $ rules P1-P5 (SPEC_07 §4.2, 2026-07-05): bound only at evolution
            // boundaries (pipe / morphism application); a free $ observed without
            // an enclosing evolution collapses to _|_ #no_context (P3)
            ExprKind::Context => match &ctx.context_value {
                Some(v) => {
                    crate::note_dollar_read();
                    (**v).clone()
                }
                None => Value::Bottom(Box::new(BottomDetail {
                    cause: BottomCause::NoContext,
                    message: Some(
                        "free `$` observed without an enclosing evolution (P3)".to_string(),
                    ),
                    ..Default::default()
                })),
            },
            ExprKind::Ternary {
                cond,
                then_branch,
                else_branch,
            } => {
                // G6: the condition is a value context — a hybrid gives its `%val`;
                // a union distributes and a horizon passes (Q-112).
                let cv = self.eval(cond, ctx);
                // D116: `? :` dispatches on `#true` / `#false` (SYNTAX_12 §3),
                // so a complement condition is its meet with `@bool` — which
                // may be the union `#true | #false`.
                let cv = match self.read_value_context(cv, ctx) {
                    Value::Complement { within, without } => self.meet_complement(
                        crate::complement::bool_members(),
                        *within,
                        *without,
                        ctx,
                    ),
                    other => other,
                };
                self.per_branch(cv, ctx, &mut |oo, cv, ctx| match cv {
                    Value::Atom(AtomKind::Tag(ref t), _, _)
                        if t.trim_start_matches('#') == "true" =>
                    {
                        oo.eval(then_branch, ctx).with_effect(cv.effect())
                    }
                    Value::Atom(AtomKind::Tag(ref t), _, _)
                        if t.trim_start_matches('#') == "false" =>
                    {
                        oo.eval(else_branch, ctx).with_effect(cv.effect())
                    }
                    Value::Bottom(d) => Value::Bottom(d),
                    // Q-174 / SYNTAX_12 §3 #3: `cond ? a : b` is the table
                    // `{ #true: a, #false: b, _: _|_ }` — a condition that is a
                    // value and is neither #true nor #false falls to `_|_`. One
                    // not yet a value (`_`, a record with no `%val`) stays `_`
                    // (D119, D121).
                    ref v if is_settled_non_bool(v) => Value::Bottom(Box::new(BottomDetail {
                        cause: BottomCause::Conflict,
                        message: Some(format!(
                            "`? :` condition is neither #true nor #false: {}",
                            v.to_nlang(0)
                        )),
                        ..Default::default()
                    })),
                    _ => Value::Top,
                })
            }
            ExprKind::TypeAnnotation(v, t) => {
                let vv = self.eval(v, ctx);
                let tv = self.eval(t, ctx);
                self.unify_internal(vv, tv, ctx)
            }
            ExprKind::Meet(a, b) => {
                let va = self.eval(a, ctx);
                let vb = self.eval(b, ctx);
                self.unify_internal(va, vb, ctx)
            }
            ExprKind::Join(a, b) => {
                // Join normally normalizes without passing through
                // `unify_internal`; bill its one semantic union here.  Any
                // runtime-sized absorption comparisons subsequently recurse
                // through `unify_internal` and bill there as well.
                if let Err(e) = ctx.check_resources(mbu::ORTHOGONAL_MERGE) {
                    return handle_resource_exhausted(
                        e,
                        ctx.strategy,
                        &*ctx,
                        None,
                        EffectTag::Pure,
                    );
                }
                let va = self.eval(a, ctx);
                let vb = self.eval(b, ctx);
                // SPEC_01 §2.4.2: absorb after dedupe (union_absorption).
                self.normalize_union_absorbing(vec![va, vb], ctx)
            }
            ExprKind::Diff(a, b) => {
                let va = self.eval(a, ctx);
                let vb = self.eval(b, ctx);
                let vb_complement = self.orthocomplement(vb, ctx);
                self.unify_internal(va, vb_complement, ctx)
            }
            ExprKind::Add(a, b) => self.eval_math(
                a,
                b,
                ctx,
                MathOp::Add,
                |x: &BigInt, y: &BigInt| x + y,
                |x: f64, y: f64| x + y,
                Some(|sx: &str, sy: &str| format!("{}{}", sx, sy)),
            ),
            ExprKind::Sub(a, b) => self.eval_math(
                a,
                b,
                ctx,
                MathOp::Sub,
                |x: &BigInt, y: &BigInt| x - y,
                |x: f64, y: f64| x - y,
                None::<fn(&str, &str) -> String>,
            ),
            ExprKind::Mul(a, b) => self.eval_math(
                a,
                b,
                ctx,
                MathOp::Mul,
                |x: &BigInt, y: &BigInt| x * y,
                |x: f64, y: f64| x * y,
                None::<fn(&str, &str) -> String>,
            ),
            ExprKind::Div(a, b) => self.eval_math(
                a,
                b,
                ctx,
                MathOp::Div,
                |x: &BigInt, y: &BigInt| if y.is_zero() { BigInt::zero() } else { x / y },
                |x: f64, y: f64| x / y,
                None::<fn(&str, &str) -> String>,
            ),
            ExprKind::Rem(a, b) => self.eval_math(
                a,
                b,
                ctx,
                MathOp::Rem,
                |x: &BigInt, y: &BigInt| if y.is_zero() { BigInt::zero() } else { x % y },
                |x: f64, y: f64| x % y,
                None::<fn(&str, &str) -> String>,
            ),
            ExprKind::Eq(a, b) => self.eval_binary_cmp(a, b, ctx, CmpOp::Eq),
            ExprKind::Ne(a, b) => self.eval_binary_cmp(a, b, ctx, CmpOp::Ne),
            ExprKind::Lt(a, b) => self.eval_binary_cmp(a, b, ctx, CmpOp::Lt),
            ExprKind::Gt(a, b) => self.eval_binary_cmp(a, b, ctx, CmpOp::Gt),
            ExprKind::Lte(a, b) => self.eval_binary_cmp(a, b, ctx, CmpOp::Lte),
            ExprKind::Gte(a, b) => self.eval_binary_cmp(a, b, ctx, CmpOp::Gte),
            ExprKind::List(items) => match self.eval_elements(items, ctx) {
                Err(bottom) => bottom,
                Ok((mut res, me)) => {
                    res.insert(
                        "%kind".to_string(),
                        Value::Atom(AtomKind::Tag("list".to_string()), EffectTag::Pure, None),
                    );
                    Value::Combo(ComboVal::new(res, false, IndexMap::new(), me, vec![]))
                }
            },
            ExprKind::Lens(obj, key) => {
                let ov = self.eval(obj, ctx);
                let kv = self.eval(key, ctx);
                let ks = kv.collapse().to_string_plain();
                self.navigate_segments(ov, &[ks], ctx, "")
            }
            ExprKind::Interpolated(parts) => {
                // Q-112: a union shown here distributes — one string per
                // combination of branches; a horizon is the answer (G3).
                let mut res = vec![String::new()];
                let mut max_e = EffectTag::Pure;
                for part in parts {
                    match part {
                        nlang_parser::ast::StringPart::Literal(s) => {
                            res.iter_mut().for_each(|r| r.push_str(s))
                        }
                        nlang_parser::ast::StringPart::Interpolated(expr) => {
                            let val = self.eval(expr, ctx);
                            let solidified = self.force_recursive(val, ctx);
                            max_e = max_e.union(solidified.effect());
                            // G6: interpolation shows the collapsed state, as
                            // observation does — a hybrid shows its `%val`.
                            let shown = self.per_branch(solidified, ctx, &mut |_, v, _| {
                                Value::Atom(AtomKind::Str(v.to_string_plain()), EffectTag::Pure, None)
                            });
                            let shown: Vec<String> = match shown {
                                Value::Blur(mut bd) => {
                                    bd.effect = bd.effect.union(max_e);
                                    return Value::Blur(bd);
                                }
                                Value::Union(bs) => bs.iter().map(|b| b.to_string_plain()).collect(),
                                Value::Atom(AtomKind::Str(s), _, _) => vec![s],
                                other => vec![other.to_string_plain()],
                            };
                            let mut next = Vec::with_capacity(res.len() * shown.len());
                            for r in &res {
                                for s in &shown {
                                    if let Err(h) = crate::builtins::bill_output(ctx, 0) {
                                        return h;
                                    }
                                    next.push(format!("{r}{s}"));
                                }
                            }
                            res = next;
                        }
                    }
                }
                let strs: Vec<Value> =
                    res.into_iter().map(|r| Value::Atom(AtomKind::Str(r), max_e, None)).collect();
                if strs.len() == 1 {
                    strs.into_iter().next().unwrap()
                } else {
                    self.union_of_results(strs, ctx)
                }
            }
            ExprKind::Structural(e) => {
                // Stage 3 (§3a): structural form <<path>> — symbolic reference.
                // The structural brackets are "this is a reference, don't evaluate
                // it yet." Non-path operands keep geometric body but mark
                // structural-view so G6 observation does not peel %val
                // (SYNTAX_07 §2.2 / §4 #6 duality).
                if let ExprKind::Path(p) = &e.kind {
                    // D118 / Q-104: the reference's names resolve where it is
                    // written. A root path (`_.x`) has no frames to keep.
                    let frames = match p.anchor {
                        nlang_parser::ast::PathAnchor::Root
                        | nlang_parser::ast::PathAnchor::Address { .. } => Vec::new(),
                        _ => ctx.scopes.clone(),
                    };
                    Value::Ref(crate::value::RefPath { path: p.clone(), frames })
                } else {
                    mark_structural_view(self.eval(e, ctx))
                }
            }
            ExprKind::Unary { op, expr } => {
                let v = self.eval(expr, ctx).collapse().clone();
                // G3 R1: unary value context absorbs #blur (do not mint #conflict).
                if let Value::Blur(_) = &v {
                    return v;
                }
                match op {
                    nlang_parser::ast::UnaryOp::Not => self.orthocomplement(v, ctx),
                    nlang_parser::ast::UnaryOp::Neg => {
                        self.negate(v)
                    }
                }
            }
            ExprKind::Spread(e) => self.eval(e, ctx),
            // Tuple (a, b): fixed-arity positional packet — closed combo with numeric keys.
            // The seal is the ARITY seal only (SYNTAX_04 §2.5): no new fields. Effect
            // shielding is Cocoon-exclusive — tuple effect = max over elements
            // (2026-07-06 ruling: decoupled from the cocoon analogy).
            ExprKind::Tuple(items) => {
                // Fixed tuple construction is AST-bounded (not an MBU row).
                if let Err(e) = ctx.check_resources(0) {
                    let partial = if needs_partial_body(&e, ctx.strategy) {
                        Some(Value::Code(Box::new(expr.clone().without_spans())))
                    } else {
                        None
                    };
                    return handle_resource_exhausted(
                        e,
                        ctx.strategy,
                        &*ctx,
                        partial,
                        EffectTag::Pure,
                    );
                }
                match self.eval_elements(items, ctx) {
                    Err(bottom) => bottom,
                    Ok((rf, me)) => {
                        Value::Combo(ComboVal::new(rf, true, IndexMap::new(), me, vec![]))
                    }
                }
            }
            // Poset literal #{ ... }: relation-only combo; members get ranks (SYNTAX_10)
            ExprKind::Poset(relations) => {
                // Rank derivation is over the literal's relation AST.  It is
                // not the REAL_01 spectral-calibration operation (which is no
                // language-level evaluator path in this engine yet).
                if let Err(e) = ctx.check_resources(0) {
                    let partial = if needs_partial_body(&e, ctx.strategy) {
                        Some(Value::Code(Box::new(expr.clone().without_spans())))
                    } else {
                        None
                    };
                    return handle_resource_exhausted(
                        e,
                        ctx.strategy,
                        &*ctx,
                        partial,
                        EffectTag::Pure,
                    );
                }
                let mut rf = IndexMap::new();
                let mut rv = Vec::new();
                for r in relations {
                    let lt = Value::Atom(r.left.clone(), EffectTag::Pure, None).to_string_plain();
                    let rt = Value::Atom(r.right.clone(), EffectTag::Pure, None).to_string_plain();
                    rv.push(ValRelation {
                        left: lt.clone(),
                        op: match r.op {
                            nlang_parser::ast::RelOp::Lt => ValRelOp::Lt,
                            nlang_parser::ast::RelOp::Gt => ValRelOp::Gt,
                            nlang_parser::ast::RelOp::Lte => ValRelOp::Lte,
                            nlang_parser::ast::RelOp::Gte => ValRelOp::Gte,
                            nlang_parser::ast::RelOp::Eq => ValRelOp::Eq,
                        },
                        right: rt.clone(),
                    });
                    if !rf.contains_key(&lt) {
                        rf.insert(lt, Value::Atom(r.left.clone(), EffectTag::Pure, None));
                    }
                    if !rf.contains_key(&rt) {
                        rf.insert(rt, Value::Atom(r.right.clone(), EffectTag::Pure, None));
                    }
                }
                let ranks = self.compute_ranks(&rv);
                for (tag_name, rank) in ranks {
                    if let Some(v) = rf.get_mut(&tag_name) {
                        if let Value::Atom(ak, ae, _) = v.clone() {
                            rf.insert(tag_name, Value::Atom(ak, ae, Some(rank)));
                        }
                    }
                }
                Value::Combo(ComboVal::new(
                    rf,
                    false,
                    IndexMap::new(),
                    EffectTag::Pure,
                    rv,
                ))
            }
            // Closed interval set [start, end] (SPEC_02 §3 / SYNTAX_04 §4.5).
            // Bounds evaluated at observation time (variable bounds free).
            ExprKind::Range { start, end, step } => {
                // G6: a bound is a value context — a hybrid bound gives its `%val`.
                let vs = self.eval(start, ctx);
                let vs = self.read_value_context(vs, ctx);
                if let Value::Bottom(_) = &vs {
                    return vs;
                }
                let ve = self.eval(end, ctx);
                let ve = self.read_value_context(ve, ctx);
                if let Value::Bottom(_) = &ve {
                    return ve;
                }
                let vst = match step {
                    Some(s) => {
                        let v = self.eval(s, ctx);
                        let v = self.read_value_context(v, ctx);
                        if let Value::Bottom(_) = &v {
                            return v;
                        }
                        Some(Box::new(v))
                    }
                    None => None,
                };
                // Q-112: a union bound distributes — one range per branch.
                let step = vst.map(|b| *b);
                self.per_branch(vs, ctx, &mut |oo, vs, ctx| {
                    oo.per_branch(ve.clone(), ctx, &mut |oo, ve, ctx| match step.clone() {
                        None => Value::Range { start: Box::new(vs.clone()), end: Box::new(ve), step: None },
                        Some(st) => oo.per_branch(st, ctx, &mut |_, st, _| Value::Range {
                            start: Box::new(vs.clone()),
                            end: Box::new(ve.clone()),
                            step: Some(Box::new(st)),
                        }),
                    })
                })
            }
            // `@{ e } ≡ e` (SYNTAX_04 §4.7); empty `@{}` is AnonSet(Bottom) → ⊥.
            ExprKind::AnonSet(inner) => self.eval(inner, ctx),
            // Lattice-family equality `=` (SYNTAX_06 §4 #11/#13): solidify
            // both sides, then one engine-wide PartialEq (span-blind Code/
            // Thunk; effect participates; field order free via IndexMap).
            // Set family does NOT absorb ⊥ as a return value: `_|_` is an
            // operand (empty set) → boolean verdict.
            // Blur boundary #6 (SPEC_08 §3.2.2): two-stage after solidify —
            // ⊥ first (unchanged), then Blur (same-CAID → #true; else absorb
            // left-priority — never silent #false).
            ExprKind::LatticeEq(a, b) => {
                let va = self.force_recursive(self.eval(a, ctx), ctx);
                let vb = self.force_recursive(self.eval(b, ctx), ctx);
                // Stage ⊥ (set-family operand semantics — not G3 value absorb).
                let eq_bottom = match (&va, &vb) {
                    (Value::Bottom(_), Value::Bottom(_)) => Some(true),
                    (Value::Bottom(_), _) | (_, Value::Bottom(_)) => Some(false),
                    _ => None,
                };
                if let Some(eq) = eq_bottom {
                    let res_e = va.effect().union(vb.effect());
                    return Value::Atom(
                        AtomKind::Tag(if eq {
                            "true".to_string()
                        } else {
                            "false".to_string()
                        }),
                        res_e,
                        None,
                    );
                }
                // Stage Blur (#6).
                match (&va, &vb) {
                    (Value::Blur(ba), Value::Blur(bb)) if ba.blur_caid() == bb.blur_caid() => {
                        let res_e = va.effect().union(vb.effect());
                        return Value::Atom(AtomKind::Tag("true".to_string()), res_e, None);
                    }
                    (Value::Blur(bd), _) => {
                        let mut bd = bd.clone();
                        bd.effect = bd.effect.union(vb.effect());
                        return Value::Blur(bd);
                    }
                    (_, Value::Blur(bd)) => {
                        let mut bd = bd.clone();
                        bd.effect = bd.effect.union(va.effect());
                        return Value::Blur(bd);
                    }
                    _ => {}
                }
                let res_e = va.effect().union(vb.effect());
                // D117 / D65: a ⊥'s cause is a fibre, not the value.
                let eq = va.without_bottom_fibres() == vb.without_bottom_fibres();
                Value::Atom(
                    AtomKind::Tag(if eq {
                        "true".to_string()
                    } else {
                        "false".to_string()
                    }),
                    res_e,
                    None,
                )
            }
            // Direction probe `<=>`: returns an order tag, never a boolean (SYNTAX_10 §2.3)
            ExprKind::Probe(a, b) => {
                let va = self.eval(a, ctx);
                if let Value::Bottom(_) = va {
                    return va;
                }
                let vb = self.eval(b, ctx);
                if let Value::Bottom(_) = vb {
                    return vb;
                }
                // G3 R1: Probe is a value-context consumer — absorb #blur
                // (measured same disease as math catch-all before this arm).
                if let Value::Blur(bd) = &va {
                    let mut bd = bd.clone();
                    bd.effect = bd.effect.union(vb.effect());
                    return Value::Blur(bd);
                }
                if let Value::Blur(bd) = &vb {
                    let mut bd = bd.clone();
                    bd.effect = bd.effect.union(va.effect());
                    return Value::Blur(bd);
                }
                let res_e = va.effect().union(vb.effect());
                let ca = va.collapse().clone();
                let cb = vb.collapse().clone();
                if ca.is_top() || cb.is_top() {
                    return Value::Top;
                }
                if let Value::Bottom(d) = ca {
                    return Value::Bottom(d);
                }
                if let Value::Bottom(d) = cb {
                    return Value::Bottom(d);
                }
                let dir_tag = |o: Option<std::cmp::Ordering>| -> Value {
                    match o {
                        Some(std::cmp::Ordering::Less) => {
                            Value::Atom(AtomKind::Tag("lt".to_string()), res_e, None)
                        }
                        Some(std::cmp::Ordering::Greater) => {
                            Value::Atom(AtomKind::Tag("gt".to_string()), res_e, None)
                        }
                        Some(std::cmp::Ordering::Equal) => {
                            Value::Atom(AtomKind::Tag("eq".to_string()), res_e, None)
                        }
                        None => Value::Atom(AtomKind::Tag("un".to_string()), res_e, None),
                    }
                };
                let is_num = |k: &AtomKind| matches!(k, AtomKind::Int(_) | AtomKind::Float(_));
                match (&ca, &cb) {
                    (Value::Atom(xk, _, rx), Value::Atom(yk, _, ry)) => {
                        // Q-115: by value, exactly — never through f64.
                        if is_num(xk) && is_num(yk) {
                            return dir_tag(crate::value::num_cmp(xk, yk));
                        }
                        if let (AtomKind::Str(x), AtomKind::Str(y)) = (xk, yk) {
                            return dir_tag(Some(x.cmp(y)));
                        }
                        let x_tagish =
                            matches!(xk, AtomKind::Tag(_) | AtomKind::TagStart | AtomKind::TagEnd);
                        let y_tagish =
                            matches!(yk, AtomKind::Tag(_) | AtomKind::TagStart | AtomKind::TagEnd);
                        if x_tagish && y_tagish {
                            if xk == yk {
                                return dir_tag(Some(std::cmp::Ordering::Equal));
                            }
                            if let (Some(x), Some(y)) = (rx, ry) {
                                return dir_tag(Some(x.cmp(y)));
                            }
                            return dir_tag(None); // no shared order info: incomparable
                        }
                        BottomCause::Conflict.into()
                    }
                    _ => BottomCause::Conflict.into(),
                }
            }
            _ => BottomCause::Conflict.into(),
        }
    }

    fn eval_math<FI, FF, FS>(
        &self,
        a: &Expr,
        b: &Expr,
        ctx: &mut EvalContext,
        op: MathOp,
        op_i: FI,
        op_f: FF,
        op_s: Option<FS>,
    ) -> Value
    where
        FI: Fn(&BigInt, &BigInt) -> BigInt,
        FF: Fn(f64, f64) -> f64,
        FS: Fn(&str, &str) -> String,
    {
        // Stage 2 (紀律 2): value-judgment point — force thunks before arithmetic.
        // `$.a + 1` inside a pipe transformer evals `$.a` to a Thunk (the field
        // is lazily stored); arithmetic needs the actual value.
        let va = self.force(self.eval(a, ctx), ctx);
        // ⊥ short-circuit first (G3 trap 2: order preserved vs Blur).
        if let Value::Bottom(_) = va {
            return va;
        }
        let vb = self.force(self.eval(b, ctx), ctx);
        if let Value::Bottom(_) = vb {
            return vb;
        }
        // G3 R1: whole-operand Blur short-circuit BEFORE Union distribute and
        // before value_context_operand — single-value `big + 1` absorbs.
        if let Value::Blur(bd) = &va {
            let mut bd = bd.clone();
            bd.effect = bd.effect.union(vb.effect());
            return Value::Blur(bd);
        }
        if let Value::Blur(bd) = &vb {
            let mut bd = bd.clone();
            bd.effect = bd.effect.union(va.effect());
            return Value::Blur(bd);
        }
        // SPEC_07 §4: Union distribution after operand-level ⊥/Blur, before
        // value-context peel (math_union arc).
        self.eval_math_values(va, vb, ctx, op, &op_i, &op_f, op_s.as_ref())
    }

    /// Value-level math kernel: Union distribute (left-major) then atom matrix.
    /// Recursive so branch results re-enter Blur/Top/⊥ single-value arms.
    fn eval_math_values<FI, FF, FS>(
        &self,
        va: Value,
        vb: Value,
        ctx: &mut EvalContext,
        op: MathOp,
        op_i: &FI,
        op_f: &FF,
        op_s: Option<&FS>,
    ) -> Value
    where
        FI: Fn(&BigInt, &BigInt) -> BigInt,
        FF: Fn(f64, f64) -> f64,
        FS: Fn(&str, &str) -> String,
    {
        // Force residual thunks (field projections may still be lazy) and
        // read a hybrid's `%val` (G6).
        let va = self.read_value_context(va, ctx);
        let vb = self.read_value_context(vb, ctx);

        // Branch-level ⊥ / Blur (same order as operand-level: ⊥ then Blur).
        if let Value::Bottom(_) = &va {
            return va;
        }
        if let Value::Bottom(_) = &vb {
            return vb;
        }
        if let Value::Blur(bd) = &va {
            let mut bd = bd.clone();
            bd.effect = bd.effect.union(vb.effect());
            return Value::Blur(bd);
        }
        if let Value::Blur(bd) = &vb {
            let mut bd = bd.clone();
            bd.effect = bd.effect.union(va.effect());
            return Value::Blur(bd);
        }

        // Union distribution — left-operand-major (SPEC_07 §4). Cull per-
        // branch ⊥ (union_cull law); all-⊥ → primary member verbatim.
        // Budget: same discipline as unify Union-distribution arm.
        if let Value::Union(branches) = va {
            return self
                .eval_math_distribute_branches(branches, true, vb, ctx, op, op_i, op_f, op_s);
        }
        if let Value::Union(branches) = vb {
            return self
                .eval_math_distribute_branches(branches, false, va, ctx, op, op_i, op_f, op_s);
        }

        // D119: an operand not yet a value answers `_`. An anchor is sealed
        // first (SPEC_01 §2.6), before a type operand would be refused as a
        // conflict (`#_ + @int`).
        if self.is_order_anchor(&va.collapse()) || self.is_order_anchor(&vb.collapse()) {
            let found = if self.is_order_anchor(&va.collapse()) {
                va.collapse()
            } else {
                vb.collapse()
            };
            return Value::Bottom(Box::new(BottomDetail {
                cause: BottomCause::ArithmeticOnAnchor,
                path: None,
                message: Some(
                    "Arithmetic operations on order anchors (#_, #_|_) are prohibited".to_string(),
                ),
                expected: None,
                found: Some(found.clone()),
                involved: vec![],
                ..Default::default()
            }));
        }
        if not_yet_a_value(&va) || not_yet_a_value(&vb) {
            return Value::Top;
        }
        // G6: value-context peels hybrid %val (and pure wrappers); plain
        // combos without %val stay on the Conflict path below.
        let va = match value_context_operand(&va) {
            Ok(v) => v,
            Err(()) => return BottomCause::Conflict.into(),
        };
        let vb = match value_context_operand(&vb) {
            Ok(v) => v,
            Err(()) => return BottomCause::Conflict.into(),
        };
        if let Value::Bottom(_) = va {
            return va;
        }
        if let Value::Bottom(_) = vb {
            return vb;
        }
        // Nested unions after peel (rare hybrid shells).
        if matches!(&va, Value::Union(_)) || matches!(&vb, Value::Union(_)) {
            return self.eval_math_values(va, vb, ctx, op, op_i, op_f, op_s);
        }

        let res_e = va.effect().union(vb.effect());
        let ca = va.collapse();
        let cb = vb.collapse();

        if self.is_order_anchor(&ca) || self.is_order_anchor(&cb) {
            return Value::Bottom(Box::new(BottomDetail {
                cause: BottomCause::ArithmeticOnAnchor,
                path: None,
                message: Some(
                    "Arithmetic operations on order anchors (#_, #_|_) are prohibited".to_string(),
                ),
                expected: None,
                found: Some(if self.is_order_anchor(&ca) {
                    ca.clone()
                } else {
                    cb.clone()
                }),
                involved: vec![],
                ..Default::default()
            }));
        }

        match (ca, cb) {
            (
                Value::Atom(AtomKind::Complex(r1, i1), _, _),
                Value::Atom(AtomKind::Complex(r2, i2), _, _),
            ) => self.eval_complex_math(*r1, *i1, *r2, *i2, op, res_e),
            (Value::Atom(AtomKind::Complex(r, i), _, _), Value::Atom(AtomKind::Int(y), _, _)) => {
                self.eval_complex_math(*r, *i, y.to_f64().unwrap_or(0.0), 0.0, op, res_e)
            }
            (Value::Atom(AtomKind::Complex(r, i), _, _), Value::Atom(AtomKind::Float(y), _, _)) => {
                self.eval_complex_math(*r, *i, *y, 0.0, op, res_e)
            }
            (Value::Atom(AtomKind::Int(x), _, _), Value::Atom(AtomKind::Complex(r, i), _, _)) => {
                self.eval_complex_math(x.to_f64().unwrap_or(0.0), 0.0, *r, *i, op, res_e)
            }
            (Value::Atom(AtomKind::Float(x), _, _), Value::Atom(AtomKind::Complex(r, i), _, _)) => {
                self.eval_complex_math(*x, 0.0, *r, *i, op, res_e)
            }
            (Value::Atom(AtomKind::Int(x), _, _), Value::Atom(AtomKind::Int(y), _, _)) => {
                // Integer div/rem by zero → ⊥ #numerical_error so union
                // branches can cull (math_union red gate). Float Inf/#_
                // path unchanged via sanitize_float_result.
                if matches!(op, MathOp::Div | MathOp::Rem) && y.is_zero() {
                    return Value::Bottom(Box::new(BottomDetail {
                        cause: BottomCause::NumericalError,
                        path: None,
                        message: Some("integer division by zero".to_string()),
                        expected: None,
                        found: None,
                        involved: vec![],
                        ..Default::default()
                    }));
                }
                let result = op_i(x, y);
                Value::Atom(AtomKind::Int(result), res_e, None)
            }
            (Value::Atom(AtomKind::Float(x), _, _), Value::Atom(AtomKind::Float(y), _, _)) => {
                self.sanitize_float_result(op_f(*x, *y), res_e)
            }
            (Value::Atom(AtomKind::Int(x), _, _), Value::Atom(AtomKind::Float(y), _, _)) => {
                self.sanitize_float_result(op_f(x.to_f64().unwrap_or(0.0), *y), res_e)
            }
            (Value::Atom(AtomKind::Float(x), _, _), Value::Atom(AtomKind::Int(y), _, _)) => {
                self.sanitize_float_result(op_f(*x, y.to_f64().unwrap_or(0.0)), res_e)
            }
            (Value::Atom(AtomKind::Str(x), _, _), Value::Atom(AtomKind::Str(y), _, _)) => {
                if let Some(f) = op_s {
                    Value::Atom(AtomKind::Str(f(x, y)), res_e, None)
                } else {
                    BottomCause::Conflict.into()
                }
            }
            (Value::Top | Value::TopCaused { .. }, _)
            | (_, Value::Top | Value::TopCaused { .. }) => Value::Top,
            _ => BottomCause::Conflict.into(),
        }
    }

    /// Distribute math over one Union side. `left_is_union` selects which
    /// operand is branched; the other is held fixed (left-major when both
    /// are unions via nested recursion on the right).
    fn eval_math_distribute_branches<FI, FF, FS>(
        &self,
        branches: Vec<Value>,
        left_is_union: bool,
        other: Value,
        ctx: &mut EvalContext,
        op: MathOp,
        op_i: &FI,
        op_f: &FF,
        op_s: Option<&FS>,
    ) -> Value
    where
        FI: Fn(&BigInt, &BigInt) -> BigInt,
        FF: Fn(f64, f64) -> f64,
        FS: Fn(&str, &str) -> String,
    {
        let max_branches = ctx.max_branches;
        let mut survivors: Vec<Value> = Vec::new();
        let mut culled: Vec<BottomDetail> = Vec::new();
        // Collect without early cap so structural dedupe can free capacity
        // (same budget discipline as unify Union-distribution).
        for b in branches
            .into_iter()
            .take(max_branches.saturating_mul(2).max(2))
        {
            let b = self.force(b, ctx);
            let r = if left_is_union {
                self.eval_math_values(b, other.clone(), ctx, op, op_i, op_f, op_s)
            } else {
                self.eval_math_values(other.clone(), b, ctx, op, op_i, op_f, op_s)
            };
            match r {
                Value::Bottom(d) => culled.push(*d),
                other_r => survivors.push(other_r),
            }
        }
        if survivors.is_empty() {
            return primary_bottom_from_culled(culled);
        }
        let deduped = self.normalize_union_absorbing(survivors, ctx);
        match deduped {
            Value::Union(mut bs) if bs.len() > max_branches => {
                bs.truncate(max_branches);
                Value::Union(bs)
            }
            other => other,
        }
    }

    fn eval_complex_math(
        &self,
        r1: f64,
        i1: f64,
        r2: f64,
        i2: f64,
        op: MathOp,
        effect: EffectTag,
    ) -> Value {
        match op {
            MathOp::Add => Value::Atom(AtomKind::Complex(r1 + r2, i1 + i2), effect, None),
            MathOp::Sub => Value::Atom(AtomKind::Complex(r1 - r2, i1 - i2), effect, None),
            MathOp::Mul => Value::Atom(
                AtomKind::Complex(r1 * r2 - i1 * i2, r1 * i2 + i1 * r2),
                effect,
                None,
            ),
            MathOp::Div => {
                let denom = r2 * r2 + i2 * i2;
                if denom == 0.0 {
                    return BottomCause::NumericalError.into();
                }
                let new_r = (r1 * r2 + i1 * i2) / denom;
                let new_i = (i1 * r2 - r1 * i2) / denom;
                Value::Atom(AtomKind::Complex(new_r, new_i), effect, None)
            }
            MathOp::Rem => BottomCause::Conflict.into(),
        }
    }

    fn is_order_anchor(&self, v: &Value) -> bool {
        matches!(
            v,
            Value::Atom(AtomKind::TagEnd, _, _) | Value::Atom(AtomKind::TagStart, _, _)
        )
    }

    fn sanitize_float_result(&self, result: f64, effect: EffectTag) -> Value {
        if result.is_nan() {
            return Value::Bottom(Box::new(BottomDetail {
                cause: BottomCause::NumericalError,
                path: None,
                message: Some("NaN result collapsed to _|_".to_string()),
                expected: None,
                found: None,
                involved: vec![],
                ..Default::default()
            }));
        }
        if result.is_infinite() {
            if result.is_sign_positive() {
                return Value::Atom(AtomKind::TagEnd, effect, None);
            } else {
                return Value::Atom(AtomKind::TagStart, effect, None);
            }
        }
        Value::Atom(AtomKind::Float(result), effect, None)
    }

    /// Unary minus on one value (D119: a value context).
    fn negate(&self, v: Value) -> Value {
        // D119: unary minus is a value context. `!` is the
        // complement, not this arm.
        if self.is_order_anchor(&v) {
            return Value::Bottom(Box::new(BottomDetail {
                cause: BottomCause::ArithmeticOnAnchor,
                path: None,
                message: Some(
                    "Arithmetic operations on order anchors (#_, #_|_) are prohibited"
                        .to_string(),
                ),
                expected: None,
                found: Some(v),
                involved: vec![],
                ..Default::default()
            }));
        }
        if v.is_top() || not_yet_a_value(&v) {
            return Value::Top;
        }
        match v {
            Value::Atom(AtomKind::Int(i), e, _) => {
                Value::Atom(AtomKind::Int(-i), e, None)
            }
            Value::Atom(AtomKind::Float(f), e, _) => {
                Value::Atom(AtomKind::Float(-f), e, None)
            }
            Value::Atom(AtomKind::Complex(r, i), e, _) => {
                Value::Atom(AtomKind::Complex(-r, -i), e, None)
            }
            _ => BottomCause::Conflict.into(),
        }
    }

    fn eval_binary_cmp(&self, a: &Expr, b: &Expr, ctx: &mut EvalContext, op: CmpOp) -> Value {
        // Stage 2 (紀律 2) + G1 #13: solidify before any comparison judgment.
        // Always evaluate both sides so set-family effect max is honest and
        // set-family never short-circuits on ⊥ (SYNTAX_06 §4.1/§4.2 two-family split).
        let va = self.force_recursive(self.eval(a, ctx), ctx);
        let vb = self.force_recursive(self.eval(b, ctx), ctx);
        self.cmp_values(va, vb, ctx, op)
    }

    fn cmp_values(&self, va: Value, vb: Value, ctx: &mut EvalContext, op: CmpOp) -> Value {

        // ── Atomic family (`==` / `!=`): absorbing ⊥/⊤ (SYNTAX_06 §4.1) ──
        // G6: both sides read in a value context (a hybrid gives its `%val`).
        let (va, vb) = if matches!(op, CmpOp::Eq | CmpOp::Ne) {
            (self.read_value_context(va, ctx), self.read_value_context(vb, ctx))
        } else {
            (va, vb)
        };
        // Policy unchanged from pre-split path: ⊥ before ⊤; return the lattice
        // extreme, never a clean boolean when either side is extreme.
        if matches!(op, CmpOp::Eq | CmpOp::Ne) {
            // ⊥ short-circuit first (order vs Blur preserved).
            if let Value::Bottom(_) = &va {
                return va;
            }
            if let Value::Bottom(_) = &vb {
                return vb;
            }
            // SPEC_08 §3.2.2 #6(a): both #blur and same CAID → definite boolean
            // (O42 makes this reachable). #6(b): different CAID → absorb left.
            // G3 R1: one side blur → absorb — never silent #false via PartialEq.
            let res_e = va.effect().union(vb.effect());
            match (&va, &vb) {
                (Value::Blur(ba), Value::Blur(bb)) if ba.blur_caid() == bb.blur_caid() => {
                    return Value::Atom(
                        AtomKind::Tag(
                            if matches!(op, CmpOp::Eq) {
                                "true"
                            } else {
                                "false"
                            }
                            .to_string(),
                        ),
                        res_e,
                        None,
                    );
                }
                (Value::Blur(bd), _) => {
                    let mut bd = bd.clone();
                    bd.effect = res_e;
                    return Value::Blur(bd);
                }
                (_, Value::Blur(bd)) => {
                    let mut bd = bd.clone();
                    bd.effect = res_e;
                    return Value::Blur(bd);
                }
                _ => {}
            }
            // D123 (Q-112): a union operand distributes, as in arithmetic —
            // `(1 | 2) == 1` is `#true | #false`.
            if matches!(va, Value::Union(_)) || matches!(vb, Value::Union(_)) {
                return self.per_branch(va, ctx, &mut |oo, a, ctx| {
                    oo.per_branch(vb.clone(), ctx, &mut |oo, b, ctx| oo.cmp_values(a.clone(), b, ctx, op))
                });
            }
            let res_e = va.effect().union(vb.effect());
            // D119: as in arithmetic. Equality has no anchor cause; a type
            // beside `#_` is still not yet a value (`@int == #_` is `_`).
            if not_yet_a_value(&va) || not_yet_a_value(&vb) {
                return Value::Top;
            }
            // G1 #12: peel hybrid %val into the atomic family; non-collapsible
            // combo (no %val) → ⊥ #conflict (never silent #false). Local to
            // this family — does not change collapse() used by Probe / set.
            let ca = match value_context_operand(&va) {
                Ok(v) => v,
                Err(()) => return BottomCause::Conflict.into(),
            };
            let cb = match value_context_operand(&vb) {
                Ok(v) => v,
                Err(()) => return BottomCause::Conflict.into(),
            };
            if ca.is_top() || cb.is_top() {
                return Value::Top;
            }
            if let Value::Bottom(d) = &ca {
                return Value::Bottom(d.clone());
            }
            if let Value::Bottom(d) = &cb {
                return Value::Bottom(d.clone());
            }

            // Q-115: numbers by value, exactly (SYNTAX_02 §1) — an integer
            // is never rounded to a float to be compared.
            if let (Value::Atom(x, _, _), Value::Atom(y, _, _)) = (&ca, &cb) {
                if matches!(x, AtomKind::Int(_) | AtomKind::Float(_))
                    && matches!(y, AtomKind::Int(_) | AtomKind::Float(_))
                {
                    let same = crate::value::num_cmp(x, y) == Some(std::cmp::Ordering::Equal);
                    let yes = match op {
                        CmpOp::Eq => same,
                        CmpOp::Ne => !same,
                        _ => unreachable!(),
                    };
                    return Value::Atom(
                        AtomKind::Tag(if yes { "true".into() } else { "false".into() }),
                        res_e,
                        None,
                    );
                }
            }
            return Value::Atom(
                AtomKind::Tag(if matches!(op, CmpOp::Eq) {
                    if ca == cb {
                        "true".into()
                    } else {
                        "false".into()
                    }
                } else if ca != cb {
                    "true".into()
                } else {
                    "false".into()
                }),
                res_e,
                None,
            );
        }

        // ── Set family (`<` `<=` `>` `>=`): clean boolean, NON-absorbing ──
        // SYNTAX_06 §4.2: ⊥ = empty set (⊆ everything), ⊤ = universe (⊇ everything).
        let res_e = va.effect().union(vb.effect());
        let ca = va.collapse().clone();
        let cb = vb.collapse().clone();

        let is_bot = |v: &Value| {
            matches!(v, Value::Bottom(_)) || matches!(v, Value::Atom(AtomKind::Bottom, _, _))
        };
        let is_top = |v: &Value| v.is_top() || matches!(v, Value::Atom(AtomKind::Top, _, _));
        // If Atom(Top)/Atom(Bottom) still appear here, they are dual-spelling
        // leftovers (complement path etc.); treated as extremes — not expanded.
        let bool_tag = |b: bool| {
            Value::Atom(
                AtomKind::Tag(if b { "true".into() } else { "false".into() }),
                res_e,
                None,
            )
        };
        // Lte truth table at extremes (handover §修法). Finite×finite falls through.
        let lte_extreme = |x: &Value, y: &Value| -> Option<bool> {
            let xb = is_bot(x);
            let xt = is_top(x);
            let yb = is_bot(y);
            let yt = is_top(y);
            if !(xb || xt || yb || yt) {
                return None;
            }
            // x = ⊥ → true; y = ⊤ → true; y = ⊥ → (x = ⊥); x = ⊤ → (y = ⊤)
            if xb {
                return Some(true);
            }
            if yt {
                return Some(true);
            }
            if yb {
                return Some(xb);
            }
            if xt {
                return Some(yt);
            }
            None
        };
        // Strict subset: ⊥ < y ⟺ y ≠ ⊥; x < ⊤ ⟺ x ≠ ⊤; never ⊤ < · or · < ⊥.
        let lt_extreme = |x: &Value, y: &Value| -> Option<bool> {
            let xb = is_bot(x);
            let xt = is_top(x);
            let yb = is_bot(y);
            let yt = is_top(y);
            if !(xb || xt || yb || yt) {
                return None;
            }
            if xb {
                return Some(!yb);
            }
            if yt {
                return Some(!xt);
            }
            if xt {
                return Some(false);
            }
            if yb {
                return Some(false);
            }
            None
        };

        match op {
            CmpOp::Lte => {
                if let Some(b) = lte_extreme(&ca, &cb) {
                    return bool_tag(b);
                }
            }
            CmpOp::Gte => {
                // x >= y ≡ y <= x
                if let Some(b) = lte_extreme(&cb, &ca) {
                    return bool_tag(b);
                }
            }
            CmpOp::Lt => {
                if let Some(b) = lt_extreme(&ca, &cb) {
                    return bool_tag(b);
                }
            }
            CmpOp::Gt => {
                if let Some(b) = lt_extreme(&cb, &ca) {
                    return bool_tag(b);
                }
            }
            CmpOp::Eq | CmpOp::Ne => unreachable!("atomic family handled above"),
        }

        // SYNTAX_06 §4 #13 (W3): order × #blur follows `=` two-stage law.
        // Before meet reduction (unify must not consume the horizon).
        // Same CAID → reflexive (<=/>= #true, </> #false); else absorb
        // left-priority (never #false / #conflict).
        match (&ca, &cb) {
            (Value::Blur(ba), Value::Blur(bb)) if ba.blur_caid() == bb.blur_caid() => {
                return bool_tag(match op {
                    CmpOp::Lte | CmpOp::Gte => true,
                    CmpOp::Lt | CmpOp::Gt => false,
                    CmpOp::Eq | CmpOp::Ne => unreachable!(),
                });
            }
            (Value::Blur(bd), _) => {
                let mut bd = bd.clone();
                bd.effect = bd.effect.union(cb.effect());
                return Value::Blur(bd);
            }
            (_, Value::Blur(bd)) => {
                let mut bd = bd.clone();
                bd.effect = bd.effect.union(ca.effect());
                return Value::Blur(bd);
            }
            _ => {}
        }

        // Poset tags with declared ranks (SYNTAX_10) — lattice order by rank.
        // Kept before atom-subset so #h1 < #h2 stays the real ≤.
        if let (Value::Atom(ak, _, rx), Value::Atom(bk, _, ry)) = (&ca, &cb) {
            if matches!(ak, AtomKind::Tag(_) | AtomKind::TagStart | AtomKind::TagEnd)
                && matches!(bk, AtomKind::Tag(_) | AtomKind::TagStart | AtomKind::TagEnd)
            {
                if let (Some(rx_val), Some(ry_val)) = (rx, ry) {
                    let x = *rx_val as f64;
                    let y = *ry_val as f64;
                    return bool_tag(match op {
                        CmpOp::Lt => x < y,
                        CmpOp::Gt => x > y,
                        CmpOp::Lte => x <= y,
                        CmpOp::Gte => x >= y,
                        CmpOp::Eq | CmpOp::Ne => unreachable!(),
                    });
                }
            }
        }

        // W2: atom order = subset, not magnitude. Distinct singletons never
        // contain each other → clean #false. Numbers by value (3 ≡ 3.0).
        if matches!((&ca, &cb), (Value::Atom(..), Value::Atom(..))) {
            let same = self.subset_lte(&ca, &cb, ctx);
            return bool_tag(match op {
                CmpOp::Lte | CmpOp::Gte => same,
                CmpOp::Lt | CmpOp::Gt => false,
                CmpOp::Eq | CmpOp::Ne => unreachable!(),
            });
        }

        let is_tc = |v: &Value| matches!(v, Value::Combo(c) if is_type_value_combo(c));

        // Type-marker ≤ via subtype table (pin @int <= @num).
        if let (Value::Combo(ac), Value::Combo(bc)) = (&ca, &cb) {
            if is_type_value_combo(ac) && is_type_value_combo(bc) {
                if let (Some(na), Some(nb)) =
                    (get_type_constraint_name(ac), get_type_constraint_name(bc))
                {
                    let ta = TypeConstraint::from_name(&na);
                    let tb = TypeConstraint::from_name(&nb);
                    let ab = self.check_subtype_relation(&ta, &tb) || na == nb;
                    let ba = self.check_subtype_relation(&tb, &ta) || na == nb;
                    return bool_tag(match op {
                        CmpOp::Lte => ab,
                        CmpOp::Gte => ba,
                        CmpOp::Lt => ab && !ba,
                        CmpOp::Gt => ba && !ab,
                        CmpOp::Eq | CmpOp::Ne => unreachable!(),
                    });
                }
            }
        }

        // Atom × type-constraint (or reverse): meet reduction.
        if (matches!(&ca, Value::Atom(..)) && is_tc(&cb))
            || (is_tc(&ca) && matches!(&cb, Value::Atom(..)))
        {
            let ab = self.subset_lte(&ca, &cb, ctx);
            let ba = self.subset_lte(&cb, &ca, ctx);
            return bool_tag(match op {
                CmpOp::Lte => ab,
                CmpOp::Gte => ba,
                CmpOp::Lt => ab && !ba,
                CmpOp::Gt => ba && !ab,
                CmpOp::Eq | CmpOp::Ne => unreachable!(),
            });
        }

        // W3: non-atom order via the same meet reduction (combo / union /
        // mixed). Bidirectional meets independent; proper = lte ∧ ¬gte.
        let ab = self.subset_lte(&ca, &cb, ctx);
        let ba = self.subset_lte(&cb, &ca, ctx);
        bool_tag(match op {
            CmpOp::Lte => ab,
            CmpOp::Gte => ba,
            CmpOp::Lt => ab && !ba,
            CmpOp::Gt => ba && !ab,
            CmpOp::Eq | CmpOp::Ne => unreachable!(),
        })
    }
}

thread_local! {
    static SPREADING: std::cell::RefCell<Vec<crate::value::ContentHash>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

thread_local! {
    /// D131: `own_effect` is predicting (names read outside a call are pure).
    static OWN_EFFECT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Q-181: the sibling arrow literals whose body a label is reading now.
    static SIBLING_ARROWS: std::cell::RefCell<std::collections::HashSet<usize>> = std::cell::RefCell::new(std::collections::HashSet::new());
}

/// Q-153: a spread of a name brings in that name's fields as readings of
/// them (Q-145: a field a spread brings in is written in its source and
/// read in its holder), as `q: r` holds a reading of `r`. Met and built into
/// a record, or spread at the root again, the holder keeps what its writes
/// wrote, not the name's own effect applications written again.
fn readers_of_a_name(orig: &Value, v: Value) -> Value {
    let Value::Thunk { expr, closure, .. } = orig else {
        return v;
    };
    let core = match &expr.kind {
        ExprKind::Spread(inner) => inner.as_ref(),
        _ => expr.as_ref(),
    };
    // Q-155: a record a name reads as brings in readings of that name's
    // fields, whatever the source is written as (`f r`; `h r` with
    // `h: (x -> { ...x })`, where `x` is bound in the spread's own scope).
    // A name written there and not bound in that scope reads as itself.
    let marked = match &v {
        Value::Combo(c) => c.read_as.clone(),
        _ => None,
    };
    let written = match &core.kind {
        ExprKind::Path(p) if p.anchor == PathAnchor::Bare && !p.segments.is_empty() => Some(p.clone()),
        _ => None,
    };
    let local = written.as_ref().is_some_and(|w| {
        let h = w.segments[0].trim();
        closure.iter().any(|f| f.data.contains_key(h) || f.local.contains_key(h))
    });
    // Q-156: a parameter written there with no name's mark is not read as
    // itself: the field stays the argument's own (each call's record is
    // its own write).
    let param = written.as_ref().is_some_and(|w| {
        let h = w.segments[0].trim();
        closure.iter().rev().find(|f| f.data.contains_key(h) || f.local.contains_key(h)).is_some_and(|f| f.node_id == 0)
    });
    if marked.is_none() && written.is_none() {
        return v;
    }
    let Value::Combo(mut c) = v else {
        return v;
    };
    let reader = |p: &nlang_parser::ast::Path, k: &str, cl: &Vec<std::sync::Arc<crate::value::ComboVal>>, e: crate::value::EffectTag| {
        let mut q = p.clone();
        q.segments.push(k.to_string());
        Value::Thunk {
            expr: std::sync::Arc::new(Expr { kind: ExprKind::Path(q), span: nlang_parser::ast::Span::unknown() }),
            closure: cl.clone(),
            context: None,
            effect: e,
        }
    };
    // P2f (store form): code that reads a frame holding an effect recipe.
    let reads_an_effect = |f: &Value| {
        matches!(f, Value::Thunk { closure, .. }
            if closure.iter().any(|fr| crate::universe::holds_an_effect_recipe(&Value::Combo((**fr).clone()))))
    };
    for (k, f) in c.data.iter_mut() {
        if (f.effect().is_pure() && !reads_an_effect(f)) || k.starts_with(['%', '/', '@', '~']) {
            continue;
        }
        let os = match (&marked, &written) {
            (_, Some(_)) if !local => Vec::new(),
            (Some(m), _) => m.of(k),
            _ => Vec::new(),
        };
        let e = f.effect();
        *f = if os.is_empty() {
            match &written {
                Some(_) if param => continue,
                Some(w) => reader(w, k, closure, e),
                None => continue,
            }
        } else {
            os.iter().map(|o| reader(&o.path, k, &o.scopes, e)).reduce(crate::value::pending_meet).expect("an origin")
        };
    }
    Value::Combo(c)
}
