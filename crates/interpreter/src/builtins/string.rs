use crate::value::{BottomCause, BottomDetail, ComboVal, EffectTag, Value};
use crate::{BuiltinFn, EvalContext, Ouroboros};
use indexmap::IndexMap;
use nlang_parser::ast::AtomKind;
use num_bigint::BigInt;
use num_traits::ToPrimitive;
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Arc;

pub fn register_string_builtins(m: &mut HashMap<String, Arc<BuiltinFn>>) {
    m.insert("str.concat".to_string(), m.get("math.add").unwrap().clone());

    m.insert(
        "str.len".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            if let Value::Atom(AtomKind::Str(s), e, _) = oo.force_to_take(v, ctx).collapse() {
                // Q-161: characters, as `%len` (SPEC_09 §6).
                return Value::Atom(AtomKind::Int(num_bigint::BigInt::from(s.chars().count())), *e, None);
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "str.trim".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            if let Value::Atom(AtomKind::Str(s), e, _) = oo.force_to_take(v, ctx).collapse() {
                return Value::Atom(AtomKind::Str(s.trim().to_string()), *e, None);
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "str.split".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vsep), Some(vs)) = (c.get_field("0"), c.get_field("1")) {
                    let fsep = oo.force_to_take(vsep.clone(), ctx).collapse().clone();
                    let fs = oo.force_to_take(vs.clone(), ctx).collapse().clone();
                    if let (
                        Value::Atom(AtomKind::Str(sep), e1, _),
                        Value::Atom(AtomKind::Str(s), e2, _),
                    ) = (fsep, fs)
                    {
                        let mut res = IndexMap::new();
                        for (i, p) in s.split(&*sep).enumerate() {
                            res.insert(
                                i.to_string(),
                                Value::Atom(AtomKind::Str(p.to_string()), e1.union(e2), None),
                            );
                        }
                        res.insert(
                            "%kind".to_string(),
                            Value::Atom(AtomKind::Tag("list".to_string()), EffectTag::Pure, None),
                        );
                        return Value::Combo(ComboVal::new(
                            res,
                            false,
                            IndexMap::new(),
                            e1.union(e2),
                            vec![],
                        ));
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "str.join".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vsep), Some(vlist)) = (c.get_field("0"), c.get_field("1")) {
                    let fsep = oo.force_to_take(vsep.clone(), ctx).collapse().clone();
                    let flist = oo.force_to_take(vlist.clone(), ctx);
                    let lv = flist.collapse();
                    if let (Value::Atom(AtomKind::Str(sep), e1, _), Value::Combo(lc)) = (fsep, lv) {
                        let mut parts: Vec<String> = Vec::new();
                        let mut max_e = e1;
                        for (k, v) in &lc.fields() {
                            if k.parse::<usize>().is_ok() {
                                let Some(part) = super::value_of(oo, v.clone(), ctx) else {
                                    return Value::Top;
                                };
                                if let Value::Atom(AtomKind::Str(s), e, _) = part {
                                    parts.push(s.clone());
                                    max_e = max_e.union(e);
                                }
                            }
                        }
                        return Value::Atom(AtomKind::Str(parts.join(&sep)), max_e, None);
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "str.replace".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vpat), Some(vrep), Some(vs)) =
                    (c.get_field("0"), c.get_field("1"), c.get_field("2"))
                {
                    let fp = oo.force_to_take(vpat.clone(), ctx).collapse().clone();
                    let fr = oo.force_to_take(vrep.clone(), ctx).collapse().clone();
                    let fs = oo.force_to_take(vs.clone(), ctx).collapse().clone();
                    if let (
                        Value::Atom(AtomKind::Str(p), e1, _),
                        Value::Atom(AtomKind::Str(r), e2, _),
                        Value::Atom(AtomKind::Str(s), e3, _),
                    ) = (fp, fr, fs)
                    {
                        return Value::Atom(
                            AtomKind::Str(s.replace(&p, &r)),
                            e1.union(e2).union(e3),
                            None,
                        );
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "str.to_lower".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            if let Value::Atom(AtomKind::Str(s), e, _) = oo.force_to_take(v, ctx).collapse() {
                return Value::Atom(AtomKind::Str(s.to_lowercase()), *e, None);
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "str.to_upper".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            if let Value::Atom(AtomKind::Str(s), e, _) = oo.force_to_take(v, ctx).collapse() {
                return Value::Atom(AtomKind::Str(s.to_uppercase()), *e, None);
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "str.starts_with".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vpre), Some(vs)) = (c.get_field("0"), c.get_field("1")) {
                    let fp = oo.force_to_take(vpre.clone(), ctx).collapse().clone();
                    let fs = oo.force_to_take(vs.clone(), ctx).collapse().clone();
                    if let (
                        Value::Atom(AtomKind::Str(p), e1, _),
                        Value::Atom(AtomKind::Str(s), e2, _),
                    ) = (fp, fs)
                    {
                        return Value::Atom(
                            AtomKind::Tag(if s.starts_with(&p) {
                                "true".to_string()
                            } else {
                                "false".to_string()
                            }),
                            e1.union(e2),
                            None,
                        );
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "str.ends_with".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vsuf), Some(vs)) = (c.get_field("0"), c.get_field("1")) {
                    let fsf = oo.force_to_take(vsuf.clone(), ctx).collapse().clone();
                    let fs = oo.force_to_take(vs.clone(), ctx).collapse().clone();
                    if let (
                        Value::Atom(AtomKind::Str(sf), e1, _),
                        Value::Atom(AtomKind::Str(s), e2, _),
                    ) = (fsf, fs)
                    {
                        return Value::Atom(
                            AtomKind::Tag(if s.ends_with(&sf) {
                                "true".to_string()
                            } else {
                                "false".to_string()
                            }),
                            e1.union(e2),
                            None,
                        );
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "str.contains".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vpat), Some(vs)) = (c.get_field("0"), c.get_field("1")) {
                    let fp = oo.force_to_take(vpat.clone(), ctx).collapse().clone();
                    let fs = oo.force_to_take(vs.clone(), ctx).collapse().clone();
                    if let (
                        Value::Atom(AtomKind::Str(p), e1, _),
                        Value::Atom(AtomKind::Str(s), e2, _),
                    ) = (fp, fs)
                    {
                        return Value::Atom(
                            AtomKind::Tag(if s.contains(&p) {
                                "true".to_string()
                            } else {
                                "false".to_string()
                            }),
                            e1.union(e2),
                            None,
                        );
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // ── Phase 19: String conversions ─────────────────────────────

    m.insert(
        "str.parse_int".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            if let Value::Atom(AtomKind::Str(s), _, _) = oo.force_to_take(v, ctx).collapse() {
                match BigInt::from_str(s.trim()) {
                    Ok(n) => return Value::Atom(AtomKind::Int(n), EffectTag::Pure, None),
                    Err(_) => {
                        return Value::Bottom(Box::new(BottomDetail {
                            cause: BottomCause::Conflict,
                            message: Some(format!("parse_int: invalid integer {:?}", s)),
                            ..Default::default()
                        }))
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "str.from_int".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            let forced = oo.force_to_take(v, ctx);
            match forced.collapse() {
                Value::Atom(AtomKind::Int(n), e, _) => {
                    Value::Atom(AtomKind::Str(n.to_string()), *e, None)
                }
                Value::Atom(AtomKind::Float(f), e, _) => {
                    Value::Atom(AtomKind::Str(format!("{}", f)), *e, None)
                }
                other => Value::Atom(
                    AtomKind::Str(other.to_string_plain()),
                    EffectTag::Pure,
                    None,
                ),
            }
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "str.repeat".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vn), Some(vs)) = (c.get_field("0"), c.get_field("1")) {
                    let fn_v = oo.force_to_take(vn.clone(), ctx).collapse().clone();
                    let fs = oo.force_to_take(vs.clone(), ctx).collapse().clone();
                    if let (
                        Value::Atom(AtomKind::Int(n), _, _),
                        Value::Atom(AtomKind::Str(s), e, _),
                    ) = (fn_v, fs)
                    {
                        let units = super::units_of(&n).saturating_mul(s.chars().count() as u128);
                        if let Err(h) = super::bill_output(ctx, units) {
                            return h;
                        }
                        let count = if s.is_empty() { 0 } else { n.to_usize().unwrap_or(0) };
                        return Value::Atom(AtomKind::Str(s.repeat(count)), e, None);
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // ── Phase 21: str.format ──────────────────────────────────────

    m.insert(
        "str.format".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vfmt), Some(vlist)) = (c.get_field("0"), c.get_field("1")) {
                    let fmt_forced = oo.force_to_take(vfmt.clone(), ctx);
                    let list_forced = oo.force_to_take(vlist.clone(), ctx);

                    let fmt_str = match fmt_forced.collapse() {
                        Value::Atom(AtomKind::Str(s), _, _) => s.clone(),
                        _ => return Value::Top,
                    };

                    let args: Vec<String> = {
                        let mut items = Vec::new();
                        let mut i = 0usize;
                        loop {
                            match &list_forced {
                                Value::Combo(ref lc) => match lc.get_field(&i.to_string()) {
                                    Some(v) => {
                                        // G6: shown as interpolation shows it — a hybrid shows its `%val`.
                                        let Some(shown) = super::shown_of(oo, v.clone(), ctx) else {
                                            return Value::Top;
                                        };
                                        items.push(shown.to_string_plain());
                                        i += 1;
                                    }
                                    None => break,
                                },
                                _ => break,
                            }
                        }
                        items
                    };

                    let mut result = String::with_capacity(fmt_str.len());
                    let mut chars = fmt_str.chars().peekable();
                    let mut auto_idx = 0usize;

                    while let Some(ch) = chars.next() {
                        match ch {
                            '{' => match chars.peek() {
                                Some(&'{') => {
                                    chars.next();
                                    result.push('{');
                                }
                                Some(&'}') => {
                                    chars.next();
                                    result.push_str(
                                        args.get(auto_idx).map(|s| s.as_str()).unwrap_or(""),
                                    );
                                    auto_idx += 1;
                                }
                                _ => {
                                    let mut inner = String::new();
                                    loop {
                                        match chars.next() {
                                            Some('}') => break,
                                            Some(c) => inner.push(c),
                                            None => break,
                                        }
                                    }
                                    match inner.trim().parse::<usize>() {
                                        Ok(idx) => {
                                            result.push_str(
                                                args.get(idx).map(|s| s.as_str()).unwrap_or(""),
                                            );
                                        }
                                        Err(_) => {
                                            let name = inner.trim();
                                            if let Value::Combo(ref nc) = list_forced {
                                                if let Some(v) = nc.get_field(name) {
                                                    result.push_str(
                                                        &oo.read_value_context(v.clone(), ctx).to_string_plain(),
                                                    );
                                                } else {
                                                    result.push('{');
                                                    result.push_str(&inner);
                                                    result.push('}');
                                                }
                                            } else {
                                                result.push('{');
                                                result.push_str(&inner);
                                                result.push('}');
                                            }
                                        }
                                    }
                                }
                            },
                            '}' => {
                                if chars.peek() == Some(&'}') {
                                    chars.next();
                                    result.push('}');
                                } else {
                                    result.push('}');
                                }
                            }
                            other => result.push(other),
                        }
                    }

                    return Value::Atom(AtomKind::Str(result), EffectTag::Pure, None);
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // str.char_at: get nth Unicode character (0-indexed), Top if out of range
    m.insert(
        "str.char_at".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vi), Some(vs)) = (c.get_field("0"), c.get_field("1")) {
                    let fi = oo.force_to_take(vi.clone(), ctx);
                    let fs = oo.force_to_take(vs.clone(), ctx);
                    if let (
                        Value::Atom(AtomKind::Int(idx), _, _),
                        Value::Atom(AtomKind::Str(s), _, _),
                    ) = (fi.collapse(), fs.collapse())
                    {
                        if let Some(n) = idx.to_usize() {
                            if let Some(ch) = s.chars().nth(n) {
                                return Value::Atom(
                                    AtomKind::Str(ch.to_string()),
                                    EffectTag::Pure,
                                    None,
                                );
                            }
                        }
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // str.chars: split string into list of single-character strings
    m.insert(
        "str.chars".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            if let Value::Atom(AtomKind::Str(s), _, _) = oo.force_to_take(v, ctx).collapse() {
                let mut res = IndexMap::new();
                for (i, ch) in s.chars().enumerate() {
                    res.insert(
                        i.to_string(),
                        Value::Atom(AtomKind::Str(ch.to_string()), EffectTag::Pure, None),
                    );
                }
                res.insert(
                    "%kind".to_string(),
                    Value::Atom(AtomKind::Tag("list".to_string()), EffectTag::Pure, None),
                );
                return Value::Combo(ComboVal::new(
                    res,
                    false,
                    IndexMap::new(),
                    EffectTag::Pure,
                    vec![],
                ));
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // str.index_of: {0: needle, 1: haystack} → Int (char index) or #none
    m.insert(
        "str.index_of".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vn), Some(vh)) = (c.get_field("0"), c.get_field("1")) {
                    let needle = oo.force_to_take(vn.clone(), ctx);
                    let haystack = oo.force_to_take(vh.clone(), ctx);
                    if let (
                        Value::Atom(AtomKind::Str(n), _, _),
                        Value::Atom(AtomKind::Str(h), _, _),
                    ) = (needle.collapse(), haystack.collapse())
                    {
                        return match h.find(n.as_str()) {
                            None => Value::Atom(
                                AtomKind::Tag("none".to_string()),
                                EffectTag::Pure,
                                None,
                            ),
                            Some(byte_idx) => {
                                let char_idx = h[..byte_idx].chars().count();
                                Value::Atom(
                                    AtomKind::Int(BigInt::from(char_idx)),
                                    EffectTag::Pure,
                                    None,
                                )
                            }
                        };
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // str.pad_left: {0: width, 1: str} → Str (space-pad on left)
    m.insert(
        "str.pad_left".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vw), Some(vs)) = (c.get_field("0"), c.get_field("1")) {
                    let fw = oo.force_to_take(vw.clone(), ctx);
                    let fs = oo.force_to_take(vs.clone(), ctx);
                    if let (
                        Value::Atom(AtomKind::Int(w), _, _),
                        Value::Atom(AtomKind::Str(s), _, _),
                    ) = (fw.collapse(), fs.collapse())
                    {
                        let units = super::units_of(&(w - BigInt::from(s.chars().count())));
                        if let Err(h) = super::bill_output(ctx, units) {
                            return h;
                        }
                        if let Some(width) = w.to_usize() {
                            let char_count = s.chars().count();
                            if char_count >= width {
                                return Value::Atom(
                                    AtomKind::Str(s.clone()),
                                    EffectTag::Pure,
                                    None,
                                );
                            }
                            let pad = " ".repeat(width - char_count);
                            return Value::Atom(
                                AtomKind::Str(format!("{}{}", pad, s)),
                                EffectTag::Pure,
                                None,
                            );
                        }
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // str.pad_right: {0: width, 1: str} → Str (space-pad on right)
    m.insert(
        "str.pad_right".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vw), Some(vs)) = (c.get_field("0"), c.get_field("1")) {
                    let fw = oo.force_to_take(vw.clone(), ctx);
                    let fs = oo.force_to_take(vs.clone(), ctx);
                    if let (
                        Value::Atom(AtomKind::Int(w), _, _),
                        Value::Atom(AtomKind::Str(s), _, _),
                    ) = (fw.collapse(), fs.collapse())
                    {
                        let units = super::units_of(&(w - BigInt::from(s.chars().count())));
                        if let Err(h) = super::bill_output(ctx, units) {
                            return h;
                        }
                        if let Some(width) = w.to_usize() {
                            let char_count = s.chars().count();
                            if char_count >= width {
                                return Value::Atom(
                                    AtomKind::Str(s.clone()),
                                    EffectTag::Pure,
                                    None,
                                );
                            }
                            let pad = " ".repeat(width - char_count);
                            return Value::Atom(
                                AtomKind::Str(format!("{}{}", s, pad)),
                                EffectTag::Pure,
                                None,
                            );
                        }
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // str.trim_start: {0: str} → Str (remove leading whitespace)
    m.insert(
        "str.trim_start".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            if let Value::Atom(AtomKind::Str(s), _, _) = oo.force_to_take(v, ctx).collapse() {
                return Value::Atom(
                    AtomKind::Str(s.trim_start().to_string()),
                    EffectTag::Pure,
                    None,
                );
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // str.trim_end: {0: str} → Str (remove trailing whitespace)
    m.insert(
        "str.trim_end".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            if let Value::Atom(AtomKind::Str(s), _, _) = oo.force_to_take(v, ctx).collapse() {
                return Value::Atom(
                    AtomKind::Str(s.trim_end().to_string()),
                    EffectTag::Pure,
                    None,
                );
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // str.reverse: {0: str} → Str (Unicode-safe char reversal)
    m.insert(
        "str.reverse".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            if let Value::Atom(AtomKind::Str(s), _, _) = oo.force_to_take(v, ctx).collapse() {
                return Value::Atom(
                    AtomKind::Str(s.chars().rev().collect::<String>()),
                    EffectTag::Pure,
                    None,
                );
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // str.count: {0: needle, 1: haystack} → Int (non-overlapping occurrences)
    m.insert(
        "str.count".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vn), Some(vh)) = (c.get_field("0"), c.get_field("1")) {
                    let needle = oo.force_to_take(vn.clone(), ctx);
                    let haystack = oo.force_to_take(vh.clone(), ctx);
                    if let (
                        Value::Atom(AtomKind::Str(n), _, _),
                        Value::Atom(AtomKind::Str(h), _, _),
                    ) = (needle.collapse(), haystack.collapse())
                    {
                        let count = h.matches(n.as_str()).count();
                        return Value::Atom(
                            AtomKind::Int(BigInt::from(count)),
                            EffectTag::Pure,
                            None,
                        );
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // str.slice: {0: start, 1: end, 2: str} → Str (Unicode char indices, clamped)
    m.insert(
        "str.slice".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vs), Some(ve), Some(vstr)) =
                    (c.get_field("0"), c.get_field("1"), c.get_field("2"))
                {
                    let fs = oo.force_to_take(vs.clone(), ctx);
                    let fe = oo.force_to_take(ve.clone(), ctx);
                    let fst = oo.force_to_take(vstr.clone(), ctx);
                    if let (
                        Value::Atom(AtomKind::Int(s), _, _),
                        Value::Atom(AtomKind::Int(e), _, _),
                        Value::Atom(AtomKind::Str(st), _, _),
                    ) = (fs.collapse(), fe.collapse(), fst.collapse())
                    {
                        let chars: Vec<char> = st.chars().collect();
                        let len = chars.len();
                        let start = s.to_usize().unwrap_or(0).min(len);
                        let end = e.to_usize().unwrap_or(0).min(len);
                        let sliced: String = if start <= end {
                            chars[start..end].iter().collect()
                        } else {
                            String::new()
                        };
                        return Value::Atom(AtomKind::Str(sliced), EffectTag::Pure, None);
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // str.is_empty: {0: str} → #true | #false
    m.insert(
        "str.is_empty".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            if let Value::Atom(AtomKind::Str(s), _, _) = oo.force_to_take(v, ctx).collapse() {
                return Value::Atom(
                    AtomKind::Tag(if s.is_empty() {
                        "true".to_string()
                    } else {
                        "false".to_string()
                    }),
                    EffectTag::Pure,
                    None,
                );
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // str.parse_float: {0: str} → Float | Bottom (parse error)
    m.insert(
        "str.parse_float".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            if let Value::Atom(AtomKind::Str(s), _, _) = oo.force_to_take(v, ctx).collapse() {
                return match s.trim().parse::<f64>() {
                    Ok(f) => Value::Atom(AtomKind::Float(f), EffectTag::Pure, None),
                    Err(_) => Value::Bottom(Box::new(BottomDetail {
                        cause: BottomCause::Conflict,
                        message: Some(format!("parse_float: invalid float {:?}", s)),
                        ..Default::default()
                    })),
                };
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // str.lines: {0: str} → list of Str (split by line endings)
    m.insert(
        "str.lines".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            if let Value::Atom(AtomKind::Str(s), _, _) = oo.force_to_take(v, ctx).collapse() {
                let mut res = IndexMap::new();
                for (i, line) in s.lines().enumerate() {
                    res.insert(
                        i.to_string(),
                        Value::Atom(AtomKind::Str(line.to_string()), EffectTag::Pure, None),
                    );
                }
                res.insert(
                    "%kind".to_string(),
                    Value::Atom(AtomKind::Tag("list".to_string()), EffectTag::Pure, None),
                );
                return Value::Combo(ComboVal::new(
                    res,
                    false,
                    IndexMap::new(),
                    EffectTag::Pure,
                    vec![],
                ));
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // ── Phase 45: String extras ──────────────────────────────────

    // str.encode_uri: {0: str} → Str (percent-encode)
    m.insert(
        "str.encode_uri".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            if let Value::Atom(AtomKind::Str(s), _, _) = oo.force_to_take(v, ctx).collapse() {
                let mut result = String::new();
                for b in s.bytes() {
                    match b {
                        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                            result.push(b as char);
                        }
                        _ => result.push_str(&format!("%{:02X}", b)),
                    }
                }
                return Value::Atom(AtomKind::Str(result), EffectTag::Pure, None);
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // str.decode_uri: {0: str} → Str (percent-decode)
    m.insert(
        "str.decode_uri".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            if let Value::Atom(AtomKind::Str(s), _, _) = oo.force_to_take(v, ctx).collapse() {
                let mut bytes = Vec::new();
                let mut chars = s.chars();
                while let Some(c) = chars.next() {
                    if c == '%' {
                        let hex: String = chars.by_ref().take(2).collect();
                        if hex.len() == 2 {
                            bytes.push(u8::from_str_radix(&hex, 16).unwrap_or(b'%'));
                        } else {
                            bytes.push(b'%');
                            bytes.extend(hex.bytes());
                        }
                    } else {
                        let mut buf = [0u8; 4];
                        let encoded = c.encode_utf8(&mut buf);
                        bytes.extend_from_slice(encoded.as_bytes());
                    }
                }
                return Value::Atom(
                    AtomKind::Str(String::from_utf8_lossy(&bytes).to_string()),
                    EffectTag::Pure,
                    None,
                );
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // str.levenshtein: {0: a, 1: b} → Int
    m.insert(
        "str.levenshtein".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(va), Some(vb)) = (c.get_field("0"), c.get_field("1")) {
                    let fa = oo.force_to_take(va.clone(), ctx);
                    let fb = oo.force_to_take(vb.clone(), ctx);
                    if let (
                        Value::Atom(AtomKind::Str(a), _, _),
                        Value::Atom(AtomKind::Str(b), _, _),
                    ) = (fa.collapse(), fb.collapse())
                    {
                        let a_chars: Vec<char> = a.chars().collect();
                        let b_chars: Vec<char> = b.chars().collect();
                        let a_len = a_chars.len();
                        let b_len = b_chars.len();
                        let mut dp = vec![vec![0usize; b_len + 1]; a_len + 1];
                        for i in 0..=a_len {
                            dp[i][0] = i;
                        }
                        for j in 0..=b_len {
                            dp[0][j] = j;
                        }
                        for i in 1..=a_len {
                            for j in 1..=b_len {
                                let cost = if a_chars[i - 1] == b_chars[j - 1] {
                                    0
                                } else {
                                    1
                                };
                                dp[i][j] = (dp[i - 1][j] + 1)
                                    .min(dp[i][j - 1] + 1)
                                    .min(dp[i - 1][j - 1] + cost);
                            }
                        }
                        return Value::Atom(
                            AtomKind::Int(BigInt::from(dp[a_len][b_len])),
                            EffectTag::Pure,
                            None,
                        );
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // str.word_count: {0: str} → Int
    m.insert(
        "str.word_count".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            if let Value::Atom(AtomKind::Str(s), _, _) = oo.force_to_take(v, ctx).collapse() {
                let count = s.split_whitespace().count();
                return Value::Atom(AtomKind::Int(BigInt::from(count)), EffectTag::Pure, None);
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // str.title_case: {0: str} → Str (capitalize each word)
    m.insert(
        "str.title_case".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            if let Value::Atom(AtomKind::Str(s), _, _) = oo.force_to_take(v, ctx).collapse() {
                let result = s
                    .split_whitespace()
                    .map(|word| {
                        let mut chars = word.chars();
                        match chars.next() {
                            None => String::new(),
                            Some(c) => c.to_uppercase().to_string() + chars.as_str(),
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                return Value::Atom(AtomKind::Str(result), EffectTag::Pure, None);
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );
}
