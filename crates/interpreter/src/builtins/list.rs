use crate::value::{ComboVal, EffectTag, Value};
use crate::{BuiltinFn, EvalContext, Ouroboros};
use indexmap::IndexMap;
use nlang_parser::ast::AtomKind;
use num_bigint::BigInt;
use num_traits::ToPrimitive;
use std::collections::HashMap;
use std::sync::Arc;

pub fn register_list_builtins(m: &mut HashMap<String, Arc<BuiltinFn>>) {
    m.insert(
        "list.len".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let target = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            let flist = oo.force_to_take(target, ctx);
            if let Value::Combo(ref cv) = flist.collapse() {
                // Q-161: on a list or a tuple, the same count as `%len`
                // (SPEC_03 §5.5: up to the last element that is not ⊥).
                if let Some(n) = oo.derived_len(cv, ctx) {
                    return Value::Atom(AtomKind::Int(BigInt::from(n)), EffectTag::Pure, None);
                }
                let count = cv
                    .fields()
                    .keys()
                    .filter(|k| k.parse::<usize>().is_ok())
                    .count();
                return Value::Atom(AtomKind::Int(BigInt::from(count)), EffectTag::Pure, None);
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "list.at".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vidx), Some(vlist)) = (c.get_field("0"), c.get_field("1")) {
                    let fidx = oo.force_to_take(vidx.clone(), ctx).collapse().clone();
                    let flist = oo.force_to_take(vlist.clone(), ctx).collapse().clone();
                    if let (Value::Atom(AtomKind::Int(idx), _, _), Value::Combo(lc)) = (fidx, flist)
                    {
                        if let Some(v) = lc.get_field(&idx.to_string()) {
                            return v.clone();
                        }
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "list.concat".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(v0), Some(v1)) = (c.get_field("0"), c.get_field("1")) {
                    let f0 = oo.force_to_take(v0.clone(), ctx).collapse().clone();
                    let f1 = oo.force_to_take(v1.clone(), ctx).collapse().clone();
                    if let (Value::Combo(c0), Value::Combo(c1)) = (f0, f1) {
                        let mut res = IndexMap::new();
                        let mut count = 0;
                        for (_k, v) in &c0.fields() {
                            if _k.parse::<usize>().is_ok() {
                                res.insert(count.to_string(), v.clone());
                                count += 1;
                            }
                        }
                        for (_k, v) in &c1.fields() {
                            if _k.parse::<usize>().is_ok() {
                                res.insert(count.to_string(), v.clone());
                                count += 1;
                            }
                        }
                        res.insert(
                            "%kind".to_string(),
                            Value::Atom(AtomKind::Tag("list".to_string()), EffectTag::Pure, None),
                        );
                        return Value::Combo(ComboVal::new(
                            res,
                            false,
                            IndexMap::new(),
                            c0.effect.union(c1.effect),
                            vec![],
                        ));
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "list.reverse".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            let fv = oo.force_to_take(v, ctx).collapse().clone();
            if let Value::Combo(c) = fv {
                let mut items = Vec::new();
                let mut i = 0;
                while let Some(v) = c.get_field(&i.to_string()) {
                    items.push(v.clone());
                    i += 1;
                }
                items.reverse();
                let mut res = IndexMap::new();
                for (idx, v) in items.into_iter().enumerate() {
                    res.insert(idx.to_string(), v);
                }
                res.insert(
                    "%kind".to_string(),
                    Value::Atom(AtomKind::Tag("list".to_string()), EffectTag::Pure, None),
                );
                return Value::Combo(ComboVal::new(res, false, IndexMap::new(), c.effect, vec![]));
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "list.slice".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vstart), Some(vend), Some(vl)) =
                    (c.get_field("0"), c.get_field("1"), c.get_field("2"))
                {
                    let fs = oo.force_to_take(vstart.clone(), ctx).collapse().clone();
                    let fe = oo.force_to_take(vend.clone(), ctx).collapse().clone();
                    let fl = oo.force_to_take(vl.clone(), ctx).collapse().clone();
                    if let (
                        Value::Atom(AtomKind::Int(s), _, _),
                        Value::Atom(AtomKind::Int(e), _, _),
                        Value::Combo(lc),
                    ) = (fs, fe, fl)
                    {
                        let mut res = IndexMap::new();
                        let mut count = 0;
                        // The elements are the index keys inside the interval.
                        // Walking every integer up to a key that is itself
                        // huge does not return, and the missing ones are not
                        // elements. A key is an index only in canonical
                        // decimal (`i.to_string()`), which is how the walk
                        // used to look them up.
                        let lower = s.max(BigInt::from(0));
                        let mut idxs: Vec<BigInt> = lc
                            .data
                            .keys()
                            .filter_map(|k| {
                                let i = k.parse::<BigInt>().ok()?;
                                if i >= lower && i < e && k == &i.to_string() {
                                    Some(i)
                                } else {
                                    None
                                }
                            })
                            .collect();
                        idxs.sort();
                        for i in idxs {
                            if let Some(v) = lc.get_field(&i.to_string()) {
                                res.insert(count.to_string(), v.clone());
                                count += 1;
                            }
                        }
                        res.insert(
                            "%kind".to_string(),
                            Value::Atom(AtomKind::Tag("list".to_string()), EffectTag::Pure, None),
                        );
                        return Value::Combo(ComboVal::new(
                            res,
                            false,
                            IndexMap::new(),
                            lc.effect,
                            vec![],
                        ));
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "list.zip".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vl1), Some(vl2)) = (c.get_field("0"), c.get_field("1")) {
                    let fl1 = oo.force_to_take(vl1.clone(), ctx).collapse().clone();
                    let fl2 = oo.force_to_take(vl2.clone(), ctx).collapse().clone();
                    if let (Value::Combo(c1), Value::Combo(c2)) = (fl1, fl2) {
                        let mut res = IndexMap::new();
                        let mut i = 0;
                        while let (Some(v1), Some(v2)) =
                            (c1.get_field(&i.to_string()), c2.get_field(&i.to_string()))
                        {
                            let mut tuple = IndexMap::new();
                            tuple.insert("0".to_string(), v1.clone());
                            tuple.insert("1".to_string(), v2.clone());
                            res.insert(
                                i.to_string(),
                                Value::Combo(ComboVal::new(
                                    tuple,
                                    true,
                                    IndexMap::new(),
                                    v1.effect().union(v2.effect()),
                                    vec![],
                                )),
                            );
                            i += 1;
                        }
                        res.insert(
                            "%kind".to_string(),
                            Value::Atom(AtomKind::Tag("list".to_string()), EffectTag::Pure, None),
                        );
                        return Value::Combo(ComboVal::new(
                            res,
                            false,
                            IndexMap::new(),
                            c1.effect.union(c2.effect),
                            vec![],
                        ));
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "list.sort".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            let fv = oo.force_to_take(v, ctx).collapse().clone();
            if let Value::Combo(c) = fv {
                // G6: compared by the value each element reads as, kept whole.
                let mut items = Vec::new();
                let mut i = 0;
                while let Some(v) = c.get_field(&i.to_string()) {
                    let item = super::branch_of(oo, v.clone(), ctx);
                    let Some(key) = super::value_of(oo, item.clone(), ctx) else {
                        return Value::Top;
                    };
                    items.push((key, item));
                    i += 1;
                }
                // Q-157 (D136): by the values' order, stable.
                let keys: Vec<Value> = items.iter().map(|(k, _)| k.clone()).collect();
                if let Err(b) = ordered(&keys) {
                    return b;
                }
                items.sort_by(|a, b| order_cmp(&a.0, &b.0));
                let items: Vec<Value> = items.into_iter().map(|(_, v)| v).collect();
                let mut res = IndexMap::new();
                for (idx, v) in items.into_iter().enumerate() {
                    res.insert(idx.to_string(), v);
                }
                res.insert(
                    "%kind".to_string(),
                    Value::Atom(AtomKind::Tag("list".to_string()), EffectTag::Pure, None),
                );
                return Value::Combo(ComboVal::new(res, false, IndexMap::new(), c.effect, vec![]));
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "list.map".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(v0), Some(v1)) = (c.get_field("0"), c.get_field("1")) {
                    // Declared: 0 = morphism, 1 = list. No sniffing (O78).
                    let fv = oo.force_to_take(v0.clone(), ctx);
                    let lv = oo.force_to_take(v1.clone(), ctx);
                    if !oo.is_list(&lv, ctx) {
                        return Value::Top;
                    }

                    if let (Value::Combo(lc), f) = (lv.collapse().clone(), fv) {
                        let mut res = IndexMap::new();
                        let mut max_e = f.effect();
                        for (k, v) in &lc.fields() {
                            if k.parse::<usize>().is_ok() {
                                let item = oo.force_to_take(v.clone(), ctx);
                                let mapped = oo.apply_morphism(f.clone(), item, ctx);
                                let solidified = oo.force_recursive(mapped, ctx);
                                max_e = max_e.union(solidified.effect());
                                res.insert(k.clone(), solidified);
                            }
                        }
                        for (k, v) in &lc.fields() {
                            if !k.parse::<usize>().is_ok() {
                                res.insert(k.clone(), v.clone());
                            }
                        }
                        let mut out = lc.clone();
                        for (k, v) in res {
                            out.insert_field(&k, v);
                        }
                        out.effect = max_e;
                        return Value::Combo(out);
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "list.fold".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(v0), Some(v1)) = (c.get_field("0"), c.get_field("1")) {
                    // Declared: 0 = { %val: seed, %f: morphism }, 1 = list.
                    // Data last so `xs |> /fold { %val, %f }` fills slot 1.
                    let rec = oo.force_to_take(v0.clone(), ctx);
                    let lv = oo.force_to_take(v1.clone(), ctx);
                    if !oo.is_list(&lv, ctx) {
                        return Value::Top;
                    }

                    if let (Value::Combo(lc), Value::Combo(fc)) =
                        (lv.collapse().clone(), rec.clone())
                    {
                        let mut acc = fc.get_field("%val").cloned().unwrap_or(Value::Top);
                        acc = oo.force_to_take(acc, ctx);
                        let f = fc.get_field("%f").cloned().unwrap_or(Value::Top);
                        if f.is_top() {
                            return acc;
                        }
                        for (k, v) in &lc.fields() {
                            if k.parse::<usize>().is_ok() {
                                let item = oo.force_to_take(v.clone(), ctx);
                                let f_acc = oo.apply_morphism(f.clone(), acc, ctx);
                                let res = oo.apply_morphism(f_acc, item, ctx);
                                acc = oo.force_recursive(res, ctx);
                            }
                        }
                        return acc;
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "list.filter".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(v0), Some(v1)) = (c.get_field("0"), c.get_field("1")) {
                    // Declared: 0 = predicate, 1 = list. No sniffing (O78).
                    let fv = oo.force_to_take(v0.clone(), ctx);
                    let lv = oo.force_to_take(v1.clone(), ctx);
                    if !oo.is_list(&lv, ctx) {
                        return Value::Top;
                    }
                    if let (Value::Combo(lc), f) = (lv.collapse().clone(), fv) {
                        let mut res = IndexMap::new();
                        let mut count = 0;
                        let mut max_e = lc.effect.union(f.effect());
                        for (k, v) in &lc.fields() {
                            if k.parse::<usize>().is_ok() {
                                let item = oo.force_to_take(v.clone(), ctx);
                                let pred = oo.apply_morphism(f.clone(), item.clone(), ctx);
                                max_e = max_e.union(pred.effect());
                                match super::pred_is_true(oo, &pred, ctx) {
                                    Err(bottom) => return bottom,
                                    Ok(true) => {
                                        res.insert(count.to_string(), item);
                                        count += 1;
                                    }
                                    Ok(false) => {}
                                }
                            }
                        }
                        res.insert(
                            "%kind".to_string(),
                            Value::Atom(AtomKind::Tag("list".to_string()), EffectTag::Pure, None),
                        );
                        return Value::Combo(ComboVal::new(
                            res,
                            false,
                            IndexMap::new(),
                            max_e,
                            vec![],
                        ));
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // ── Phase 17: list.flat_map ───────────────────────────────────

    fn extract_list_items(list: &Value) -> Vec<Value> {
        let mut items = Vec::new();
        if let Value::Combo(ref lc) = list {
            // Q-161: a written `%len` is ignored (SPEC_08 §1.1); the items
            // are the numeric keys, as when none was written.
            let len = lc
                .fields()
                .keys()
                .filter_map(|k| k.parse::<usize>().ok())
                .count();
            for i in 0..len {
                if let Some(v) = lc.get_field(&i.to_string()) {
                    items.push(v.clone());
                }
            }
        }
        items
    }

    fn build_list_value(items: Vec<Value>) -> Value {
        let mut out = ComboVal::default();
        for (i, v) in items.iter().enumerate() {
            out.insert_field(&i.to_string(), v.clone());
        }
        out.insert_field(
            "%kind",
            Value::Atom(AtomKind::Tag("list".to_string()), EffectTag::Pure, None),
        );
        out.insert_field(
            "%len",
            Value::Atom(
                AtomKind::Int(BigInt::from(items.len())),
                EffectTag::Pure,
                None,
            ),
        );
        Value::Combo(out)
    }

    m.insert(
        "list.flat_map".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(f), Some(list_v)) = (c.get_field("0"), c.get_field("1")) {
                    let f = f.clone();
                    let list = oo.force_to_take(list_v.clone(), ctx);
                    if !oo.is_list(&list, ctx) {
                        return Value::Top;
                    }
                    let items = extract_list_items(&list);
                    let mut result: Vec<Value> = Vec::new();
                    for item in items {
                        let sub = oo.apply_morphism(f.clone(), item, ctx);
                        let sub_forced = oo.force_to_take(sub, ctx);
                        let sub_items = extract_list_items(&sub_forced);
                        result.extend(sub_items);
                    }
                    return build_list_value(result);
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // ── Phase 18: list.any ────────────────────────────────────────

    m.insert(
        "list.any".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(pred_f), Some(list_v)) = (c.get_field("0"), c.get_field("1")) {
                    let pred_f = pred_f.clone();
                    let list = oo.force_to_take(list_v.clone(), ctx);
                    if !oo.is_list(&list, ctx) {
                        return Value::Top;
                    }
                    let items = extract_list_items(&list);
                    for item in items {
                        let result = oo.apply_morphism(pred_f.clone(), item, ctx);
                        match super::pred_is_true(oo, &result, ctx) {
                            Err(bottom) => return bottom,
                            Ok(true) => {
                                return Value::Atom(
                                    AtomKind::Tag("true".to_string()),
                                    EffectTag::Pure,
                                    None,
                                );
                            }
                            Ok(false) => {}
                        }
                    }
                    return Value::Atom(AtomKind::Tag("false".to_string()), EffectTag::Pure, None);
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // ── Phase 18: list.all ────────────────────────────────────────

    m.insert(
        "list.all".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(pred_f), Some(list_v)) = (c.get_field("0"), c.get_field("1")) {
                    let pred_f = pred_f.clone();
                    let list = oo.force_to_take(list_v.clone(), ctx);
                    if !oo.is_list(&list, ctx) {
                        return Value::Top;
                    }
                    let items = extract_list_items(&list);
                    for item in items {
                        let result = oo.apply_morphism(pred_f.clone(), item, ctx);
                        match super::pred_is_true(oo, &result, ctx) {
                            Err(bottom) => return bottom,
                            Ok(true) => {}
                            Ok(false) => {
                                return Value::Atom(
                                    AtomKind::Tag("false".to_string()),
                                    EffectTag::Pure,
                                    None,
                                );
                            }
                        }
                    }
                    return Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None);
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // ── Phase 18: list.find ───────────────────────────────────────

    m.insert(
        "list.find".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let none_val = Value::Atom(AtomKind::Tag("none".to_string()), EffectTag::Pure, None);
            if let Value::Combo(ref c) = arg {
                if let (Some(pred_f), Some(list_v)) = (c.get_field("0"), c.get_field("1")) {
                    let pred_f = pred_f.clone();
                    let list = oo.force_to_take(list_v.clone(), ctx);
                    if !oo.is_list(&list, ctx) {
                        return Value::Top;
                    }
                    let items = extract_list_items(&list);
                    for item in items {
                        let result = oo.apply_morphism(pred_f.clone(), item.clone(), ctx);
                        match super::pred_is_true(oo, &result, ctx) {
                            Err(bottom) => return bottom,
                            Ok(true) => {
                                let mut fields = IndexMap::new();
                                fields.insert("%val".to_string(), item);
                                return Value::Combo(ComboVal::new(
                                    fields,
                                    false,
                                    IndexMap::new(),
                                    EffectTag::Pure,
                                    vec![],
                                ));
                            }
                            Ok(false) => {}
                        }
                    }
                    return none_val;
                }
            }
            none_val
        }) as Arc<BuiltinFn>,
    );

    // ── Phase 18: list.head ───────────────────────────────────────

    m.insert(
        "list.head".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let none_val = Value::Atom(AtomKind::Tag("none".to_string()), EffectTag::Pure, None);
            let list = if let Value::Combo(ref c) = arg {
                // If arg has %kind: #list, it IS the list. Otherwise check "0" field.
                if c.get_field("%kind")
                    .map(|k| k.to_string_plain().trim_start_matches('#') == "list")
                    .unwrap_or(false)
                {
                    oo.force_to_take(arg, ctx)
                } else {
                    oo.force_to_take(
                        c.get_field("0").cloned().unwrap_or_else(|| arg.clone()),
                        ctx,
                    )
                }
            } else {
                oo.force_to_take(arg, ctx)
            };
            let items = extract_list_items(&list);
            if items.is_empty() {
                return none_val;
            }
            let mut fields = IndexMap::new();
            fields.insert("%val".to_string(), items[0].clone());
            Value::Combo(ComboVal::new(
                fields,
                false,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            ))
        }) as Arc<BuiltinFn>,
    );

    // ── Phase 18: list.tail ───────────────────────────────────────

    m.insert(
        "list.tail".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let list = if let Value::Combo(ref c) = arg {
                if c.get_field("%kind")
                    .map(|k| k.to_string_plain().trim_start_matches('#') == "list")
                    .unwrap_or(false)
                {
                    oo.force_to_take(arg, ctx)
                } else {
                    oo.force_to_take(
                        c.get_field("0").cloned().unwrap_or_else(|| arg.clone()),
                        ctx,
                    )
                }
            } else {
                oo.force_to_take(arg, ctx)
            };
            let items = extract_list_items(&list);
            if items.len() <= 1 {
                return build_list_value(vec![]);
            }
            build_list_value(items[1..].to_vec())
        }) as Arc<BuiltinFn>,
    );

    // ── Phase 18: list.take ───────────────────────────────────────

    m.insert(
        "list.take".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vn), Some(vlist)) = (c.get_field("0"), c.get_field("1")) {
                    let n_forced = oo.force_to_take(vn.clone(), ctx);
                    let list = oo.force_to_take(vlist.clone(), ctx);
                    if let Value::Atom(AtomKind::Int(ref n), _, _) = n_forced {
                        let n = n.to_usize().unwrap_or(0);
                        let items = extract_list_items(&list);
                        let taken = items.into_iter().take(n).collect();
                        return build_list_value(taken);
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // ── Phase 18: list.drop ───────────────────────────────────────

    m.insert(
        "list.drop".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vn), Some(vlist)) = (c.get_field("0"), c.get_field("1")) {
                    let n_forced = oo.force_to_take(vn.clone(), ctx);
                    let list = oo.force_to_take(vlist.clone(), ctx);
                    if let Value::Atom(AtomKind::Int(ref n), _, _) = n_forced {
                        let n = n.to_usize().unwrap_or(0);
                        let items = extract_list_items(&list);
                        let dropped = items.into_iter().skip(n).collect();
                        return build_list_value(dropped);
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // ── Phase 19: List count ─────────────────────────────────────

    m.insert(
        "list.count".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(pred_f), Some(list_v)) = (c.get_field("0"), c.get_field("1")) {
                    let pred_f = pred_f.clone();
                    let list = oo.force_to_take(list_v.clone(), ctx);
                    if !oo.is_list(&list, ctx) {
                        return Value::Top;
                    }
                    let items = extract_list_items(&list);
                    let mut count: usize = 0;
                    for item in items {
                        let result = oo.apply_morphism(pred_f.clone(), item, ctx);
                        match super::pred_is_true(oo, &result, ctx) {
                            Err(bottom) => return bottom,
                            Ok(true) => count += 1,
                            Ok(false) => {}
                        }
                    }
                    return Value::Atom(AtomKind::Int(BigInt::from(count)), EffectTag::Pure, None);
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // ── Phase 19: List zip_with ──────────────────────────────────

    m.insert(
        "list.zip_with".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(f), Some(va), Some(vb)) =
                    (c.get_field("0"), c.get_field("1"), c.get_field("2"))
                {
                    let f = f.clone();
                    let list_a = oo.force_to_take(va.clone(), ctx);
                    let list_b = oo.force_to_take(vb.clone(), ctx);
                    let items_a = extract_list_items(&list_a);
                    let items_b = extract_list_items(&list_b);
                    let min_len = items_a.len().min(items_b.len());
                    let mut result: Vec<Value> = Vec::with_capacity(min_len);
                    for i in 0..min_len {
                        let mut pair_fields = IndexMap::new();
                        pair_fields.insert("0".to_string(), items_a[i].clone());
                        pair_fields.insert("1".to_string(), items_b[i].clone());
                        let pair = Value::Combo(ComboVal::new(
                            pair_fields,
                            false,
                            IndexMap::new(),
                            EffectTag::Pure,
                            vec![],
                        ));
                        let mapped = oo.apply_morphism(f.clone(), pair, ctx);
                        result.push(mapped);
                    }
                    return build_list_value(result);
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // ── Phase 22: List extras ─────────────────────────────────────

    m.insert(
        "list.partition".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(pred_f), Some(list_v)) = (c.get_field("0"), c.get_field("1")) {
                    let pred_f = pred_f.clone();
                    let list = oo.force_to_take(list_v.clone(), ctx);
                    if !oo.is_list(&list, ctx) {
                        return Value::Top;
                    }
                    let items = extract_list_items(&list);
                    let mut yes_items: Vec<Value> = Vec::new();
                    let mut no_items: Vec<Value> = Vec::new();
                    for item in items {
                        let result = oo.apply_morphism(pred_f.clone(), item.clone(), ctx);
                        match super::pred_is_true(oo, &result, ctx) {
                            Err(bottom) => return bottom,
                            Ok(true) => yes_items.push(item),
                            Ok(false) => no_items.push(item),
                        }
                    }
                    let mut out = ComboVal::default();
                    out.insert_field("yes", build_list_value(yes_items));
                    out.insert_field("no", build_list_value(no_items));
                    return Value::Combo(out);
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "list.flatten".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let outer = if let Value::Combo(ref c) = arg {
                if c.get_field("%kind")
                    .map(|k| k.to_string_plain().trim_start_matches('#') == "list")
                    .unwrap_or(false)
                {
                    oo.force_to_take(arg, ctx)
                } else {
                    oo.force_to_take(
                        c.get_field("0").cloned().unwrap_or_else(|| arg.clone()),
                        ctx,
                    )
                }
            } else {
                oo.force_to_take(arg, ctx)
            };
            let outer_items = extract_list_items(&outer);
            let mut result: Vec<Value> = Vec::new();
            for item in outer_items {
                let item_forced = oo.force_to_take(item.clone(), ctx);
                if oo.is_list(&item_forced, ctx) {
                    let inner = extract_list_items(&item_forced);
                    result.extend(inner);
                } else {
                    result.push(item_forced);
                }
            }
            build_list_value(result)
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "list.sum".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let list = if let Value::Combo(ref c) = arg {
                if c.get_field("%kind")
                    .map(|k| k.to_string_plain().trim_start_matches('#') == "list")
                    .unwrap_or(false)
                {
                    oo.force_to_take(arg, ctx)
                } else {
                    oo.force_to_take(
                        c.get_field("0").cloned().unwrap_or_else(|| arg.clone()),
                        ctx,
                    )
                }
            } else {
                oo.force_to_take(arg, ctx)
            };
            let items = extract_list_items(&list);
            let mut int_sum = BigInt::from(0i64);
            let mut float_sum: f64 = 0.0;
            let mut has_float = false;
            for item in items {
                let Some(item) = super::value_of(oo, item, ctx) else {
                    return Value::Top;
                };
                match item {
                    Value::Atom(AtomKind::Int(n), _, _) => {
                        if has_float {
                            float_sum += n.to_f64().unwrap_or(0.0);
                        } else {
                            int_sum += n;
                        }
                    }
                    Value::Atom(AtomKind::Float(f), _, _) => {
                        if !has_float {
                            float_sum = int_sum.to_f64().unwrap_or(0.0);
                            has_float = true;
                        }
                        float_sum += f;
                    }
                    _ => {}
                }
            }
            if has_float {
                Value::Atom(AtomKind::Float(float_sum), EffectTag::Pure, None)
            } else {
                Value::Atom(AtomKind::Int(int_sum), EffectTag::Pure, None)
            }
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "list.min_by".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(key_f), Some(list_v)) = (c.get_field("0"), c.get_field("1")) {
                    let key_f = key_f.clone();
                    let list = oo.force_to_take(list_v.clone(), ctx);
                    if !oo.is_list(&list, ctx) {
                        return Value::Top;
                    }
                    // Q-115: keys by value, exactly — never through f64.
                    // Q-157 (D136): in the values' order; the first best.
                    let mut keyed = Vec::new();
                    for item in extract_list_items(&list) {
                        let k = oo.apply_morphism(key_f.clone(), item.clone(), ctx);
                        let Some(k) = super::value_of(oo, k, ctx) else {
                            return Value::Top;
                        };
                        keyed.push((k, item));
                    }
                    let keys: Vec<Value> = keyed.iter().map(|(k, _)| k.clone()).collect();
                    if let Err(b) = ordered(&keys) {
                        return b;
                    }
                    let mut best: Option<(Value, Value)> = None;
                    for (k, item) in keyed {
                        if best.as_ref().is_none_or(|(bk, _)| order_cmp(&k, bk) == std::cmp::Ordering::Less) {
                            best = Some((k, item));
                        }
                    }
                    return best.map(|(_, v)| v).unwrap_or(Value::Top);
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    m.insert(
        "list.max_by".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(key_f), Some(list_v)) = (c.get_field("0"), c.get_field("1")) {
                    let key_f = key_f.clone();
                    let list = oo.force_to_take(list_v.clone(), ctx);
                    if !oo.is_list(&list, ctx) {
                        return Value::Top;
                    }
                    // Q-115: keys by value, exactly — never through f64.
                    // Q-157 (D136): in the values' order; the first best.
                    let mut keyed = Vec::new();
                    for item in extract_list_items(&list) {
                        let k = oo.apply_morphism(key_f.clone(), item.clone(), ctx);
                        let Some(k) = super::value_of(oo, k, ctx) else {
                            return Value::Top;
                        };
                        keyed.push((k, item));
                    }
                    let keys: Vec<Value> = keyed.iter().map(|(k, _)| k.clone()).collect();
                    if let Err(b) = ordered(&keys) {
                        return b;
                    }
                    let mut best: Option<(Value, Value)> = None;
                    for (k, item) in keyed {
                        if best.as_ref().is_none_or(|(bk, _)| order_cmp(&k, bk) == std::cmp::Ordering::Greater) {
                            best = Some((k, item));
                        }
                    }
                    return best.map(|(_, v)| v).unwrap_or(Value::Top);
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // list.unique: remove duplicates (first occurrence preserved)
    m.insert(
        "list.unique".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                if c.get_field("%kind")
                    .map(|k| k.to_string_plain().trim_start_matches('#') == "list")
                    .unwrap_or(false)
                {
                    oo.force_to_take(arg, ctx)
                } else {
                    oo.force_to_take(
                        c.get_field("0").cloned().unwrap_or_else(|| arg.clone()),
                        ctx,
                    )
                }
            } else {
                oo.force_to_take(arg, ctx)
            };
            let items = extract_list_items(&v);
            let mut seen = std::collections::HashSet::new();
            let mut out = Vec::new();
            for item in items {
                let forced = oo.force_to_take(item, ctx);
                let key = forced.to_nlang(0);
                if seen.insert(key) {
                    out.push(forced);
                }
            }
            build_list_value(out)
        }) as Arc<BuiltinFn>,
    );

    // list.range: [start, start+1, ..., end-1]
    m.insert(
        "list.range".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vs), Some(ve)) = (c.get_field("0"), c.get_field("1")) {
                    let fs = oo.force_to_take(vs.clone(), ctx);
                    let fe = oo.force_to_take(ve.clone(), ctx);
                    if let (
                        Value::Atom(AtomKind::Int(start), _, _),
                        Value::Atom(AtomKind::Int(end), _, _),
                    ) = (fs.collapse(), fe.collapse())
                    {
                        if let Err(h) = super::bill_output(ctx, super::units_of(&(end - start))) {
                            return h;
                        }
                        let mut items = Vec::new();
                        let mut i = start.clone();
                        while i < *end {
                            items.push(Value::Atom(
                                AtomKind::Int(i.clone()),
                                EffectTag::Pure,
                                None,
                            ));
                            i += 1;
                        }
                        return build_list_value(items);
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // list.reduce: fold with first element as initial accumulator
    m.insert(
        "list.reduce".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vf), Some(vl)) = (c.get_field("0"), c.get_field("1")) {
                    let func = vf.clone();
                    let list = oo.force_to_take(vl.clone(), ctx);
                    if !oo.is_list(&list, ctx) {
                        return Value::Top;
                    }
                    let items = extract_list_items(&list);
                    if items.is_empty() {
                        return Value::Top;
                    }
                    let mut acc = oo.force_to_take(items[0].clone(), ctx);
                    for item in items.into_iter().skip(1) {
                        let item_forced = oo.force_to_take(item, ctx);
                        let mut pair = IndexMap::new();
                        pair.insert("0".to_string(), acc);
                        pair.insert("1".to_string(), item_forced);
                        let pair_val = Value::Combo(ComboVal::new(
                            pair,
                            true,
                            IndexMap::new(),
                            EffectTag::Pure,
                            vec![],
                        ));
                        acc = oo.apply_morphism(func.clone(), pair_val, ctx);
                    }
                    // The function answered `_`: that is the answer, not a partial.
                    ctx.builtin_not_yet |= acc.is_top();
                    return acc;
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // list.group_by: {0: key_fn, 1: list} → Combo { key → list }
    m.insert(
        "list.group_by".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vf), Some(vl)) = (c.get_field("0"), c.get_field("1")) {
                    let key_fn = vf.clone();
                    let list = oo.force_to_take(vl.clone(), ctx);
                    if !oo.is_list(&list, ctx) {
                        return Value::Top;
                    }
                    let items = extract_list_items(&list);
                    let mut groups: IndexMap<String, Vec<Value>> = IndexMap::new();
                    for item in items {
                        let item_forced = oo.force_to_take(item, ctx);
                        let key = oo.apply_morphism(key_fn.clone(), item_forced.clone(), ctx);
                        // G6: a key is read as a value.
                        let Some(key) = super::value_of(oo, key, ctx) else {
                            return Value::Top;
                        };
                        let key_str = key.to_string_plain();
                        groups
                            .entry(key_str)
                            .or_insert_with(Vec::new)
                            .push(item_forced);
                    }
                    let mut out = ComboVal::default();
                    for (key, group_items) in groups {
                        out.insert_field(&key, build_list_value(group_items));
                    }
                    return Value::Combo(out);
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // list.chunk: {0: n, 1: list} → list of lists (each sub-list size n, last may be smaller)
    m.insert(
        "list.chunk".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vn), Some(vl)) = (c.get_field("0"), c.get_field("1")) {
                    let fn_ = oo.force_to_take(vn.clone(), ctx);
                    let list = oo.force_to_take(vl.clone(), ctx);
                    if let Value::Atom(AtomKind::Int(n), _, _) = fn_.collapse() {
                        let size = match n.to_usize() {
                            Some(s) if s > 0 => s,
                            _ => return Value::Top,
                        };
                        let items = extract_list_items(&list);
                        let chunks: Vec<Value> = items
                            .chunks(size)
                            .map(|chunk| build_list_value(chunk.to_vec()))
                            .collect();
                        return build_list_value(chunks);
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // list.window: {0: n, 1: list} → list of lists (sliding windows of size n)
    m.insert(
        "list.window".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vn), Some(vl)) = (c.get_field("0"), c.get_field("1")) {
                    let fn_ = oo.force_to_take(vn.clone(), ctx);
                    let list = oo.force_to_take(vl.clone(), ctx);
                    if let Value::Atom(AtomKind::Int(n), _, _) = fn_.collapse() {
                        let size = match n.to_usize() {
                            Some(s) if s > 0 => s,
                            _ => return Value::Top,
                        };
                        let items = extract_list_items(&list);
                        if items.len() < size {
                            return build_list_value(vec![]);
                        }
                        let windows: Vec<Value> = (0..=(items.len() - size))
                            .map(|i| build_list_value(items[i..i + size].to_vec()))
                            .collect();
                        return build_list_value(windows);
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // list.enumerate: {0: list} → list of {0: Int, 1: Value}
    m.insert(
        "list.enumerate".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            let list = oo.force_to_take(v, ctx);
            let items = extract_list_items(&list);
            let pairs: Vec<Value> = items
                .into_iter()
                .enumerate()
                .map(|(i, item)| {
                    let mut pair = IndexMap::new();
                    pair.insert(
                        "0".to_string(),
                        Value::Atom(AtomKind::Int(BigInt::from(i)), EffectTag::Pure, None),
                    );
                    pair.insert("1".to_string(), item);
                    Value::Combo(ComboVal::new(
                        pair,
                        false,
                        IndexMap::new(),
                        EffectTag::Pure,
                        vec![],
                    ))
                })
                .collect();
            build_list_value(pairs)
        }) as Arc<BuiltinFn>,
    );

    // list.sort_by: {0: key_fn, 1: list} → sorted list (stable sort).
    // Q-157 (D136): the callback gives each element's key, once; keys in
    // the values' order.
    m.insert(
        "list.sort_by".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vf), Some(vl)) = (c.get_field("0"), c.get_field("1")) {
                    let key_f = vf.clone();
                    let list = oo.force_to_take(vl.clone(), ctx);
                    if !oo.is_list(&list, ctx) {
                        return Value::Top;
                    }
                    let mut keyed = Vec::new();
                    for item in extract_list_items(&list) {
                        let k = oo.apply_morphism(key_f.clone(), item.clone(), ctx);
                        let Some(k) = super::value_of(oo, k, ctx) else {
                            return Value::Top;
                        };
                        keyed.push((k, item));
                    }
                    let keys: Vec<Value> = keyed.iter().map(|(k, _)| k.clone()).collect();
                    if let Err(b) = ordered(&keys) {
                        return b;
                    }
                    keyed.sort_by(|a, b| order_cmp(&a.0, &b.0));
                    return build_list_value(keyed.into_iter().map(|(_, v)| v).collect());
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // list.dedup: {0: list} → list (remove consecutive duplicates, stable)
    m.insert(
        "list.dedup".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            let list = oo.force_to_take(v, ctx);
            let items = extract_list_items(&list);
            let mut out: Vec<Value> = Vec::new();
            let mut last_key: Option<String> = None;
            for item in items {
                let forced = oo.force_to_take(item, ctx);
                let key = forced.to_nlang(0);
                if Some(&key) != last_key.as_ref() {
                    last_key = Some(key);
                    out.push(forced);
                }
            }
            build_list_value(out)
        }) as Arc<BuiltinFn>,
    );

    // list.intersperse: {0: sep, 1: list} → list with sep inserted between elements
    m.insert(
        "list.intersperse".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vs), Some(vl)) = (c.get_field("0"), c.get_field("1")) {
                    let sep = vs.clone();
                    let list = oo.force_to_take(vl.clone(), ctx);
                    let items = extract_list_items(&list);
                    if items.len() <= 1 {
                        return build_list_value(items);
                    }
                    let mut out = Vec::new();
                    for (i, item) in items.into_iter().enumerate() {
                        if i > 0 {
                            out.push(sep.clone());
                        }
                        out.push(item);
                    }
                    return build_list_value(out);
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // ── Phase 45: List extras 2 ────────────────────────────────────

    // list.scan: {0: f, 1: init, 2: list} → @list  (data last, O78 ③)
    m.insert(
        "list.scan".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vf), Some(vi), Some(vl)) =
                    (c.get_field("0"), c.get_field("1"), c.get_field("2"))
                {
                    let morph = vf.clone();
                    let mut acc = oo.force_to_take(vi.clone(), ctx);
                    let list = oo.force_to_take(vl.clone(), ctx);
                    if !oo.is_list(&list, ctx) {
                        return Value::Top;
                    }
                    let items = extract_list_items(&list);
                    let mut result: Vec<Value> = Vec::new();
                    for item in items {
                        let f_acc = oo.apply_morphism(morph.clone(), acc, ctx);
                        let new_acc = oo.apply_morphism(f_acc, item, ctx);
                        acc = oo.force_recursive(new_acc, ctx);
                        result.push(acc.clone());
                    }
                    return build_list_value(result);
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // list.take_while: {0: pred, 1: list} → @list  (data last, O78 ③)
    m.insert(
        "list.take_while".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vp), Some(vl)) = (c.get_field("0"), c.get_field("1")) {
                    let pred = vp.clone();
                    let list = oo.force_to_take(vl.clone(), ctx);
                    if !oo.is_list(&list, ctx) {
                        return Value::Top;
                    }
                    let items = extract_list_items(&list);
                    let mut result: Vec<Value> = Vec::new();
                    for item in items {
                        let p = oo.apply_morphism(pred.clone(), item.clone(), ctx);
                        match super::pred_is_true(oo, &p, ctx) {
                            Err(bottom) => return bottom,
                            Ok(true) => result.push(item),
                            Ok(false) => break,
                        }
                    }
                    return build_list_value(result);
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // list.drop_while: {0: pred, 1: list} → @list  (data last, O78 ③)
    m.insert(
        "list.drop_while".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vp), Some(vl)) = (c.get_field("0"), c.get_field("1")) {
                    let pred = vp.clone();
                    let list = oo.force_to_take(vl.clone(), ctx);
                    if !oo.is_list(&list, ctx) {
                        return Value::Top;
                    }
                    let items = extract_list_items(&list);
                    let mut dropping = true;
                    let mut result: Vec<Value> = Vec::new();
                    for item in items {
                        if dropping {
                            let p = oo.apply_morphism(pred.clone(), item.clone(), ctx);
                            match super::pred_is_true(oo, &p, ctx) {
                                Err(bottom) => return bottom,
                                Ok(true) => continue,
                                Ok(false) => dropping = false,
                            }
                        }
                        result.push(item);
                    }
                    return build_list_value(result);
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // list.product: {0: list} → Int/Float
    m.insert(
        "list.product".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let list = if let Value::Combo(ref c) = arg {
                if c.get_field("%kind")
                    .map(|k| k.to_string_plain().trim_start_matches('#') == "list")
                    .unwrap_or(false)
                {
                    oo.force_to_take(arg, ctx)
                } else {
                    oo.force_to_take(
                        c.get_field("0").cloned().unwrap_or_else(|| arg.clone()),
                        ctx,
                    )
                }
            } else {
                oo.force_to_take(arg, ctx)
            };
            let items = extract_list_items(&list);
            let mut int_prod = BigInt::from(1i64);
            let mut float_prod: f64 = 1.0;
            let mut has_float = false;
            for item in items {
                let Some(item) = super::value_of(oo, item, ctx) else {
                    return Value::Top;
                };
                match item {
                    Value::Atom(AtomKind::Int(n), _, _) => {
                        if has_float {
                            float_prod *= n.to_f64().unwrap_or(0.0);
                        } else {
                            int_prod *= n;
                        }
                    }
                    Value::Atom(AtomKind::Float(f), _, _) => {
                        if !has_float {
                            float_prod = int_prod.to_f64().unwrap_or(1.0);
                            has_float = true;
                        }
                        float_prod *= f;
                    }
                    _ => {}
                }
            }
            if has_float {
                Value::Atom(AtomKind::Float(float_prod), EffectTag::Pure, None)
            } else {
                Value::Atom(AtomKind::Int(int_prod), EffectTag::Pure, None)
            }
        }) as Arc<BuiltinFn>,
    );

    // list.transpose: {0: list} → @list of @list
    m.insert(
        "list.transpose".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let list_val = if let Value::Combo(ref c) = arg {
                if c.get_field("%kind")
                    .map(|k| k.to_string_plain().trim_start_matches('#') == "list")
                    .unwrap_or(false)
                {
                    oo.force_to_take(arg, ctx)
                } else {
                    oo.force_to_take(
                        c.get_field("0").cloned().unwrap_or_else(|| arg.clone()),
                        ctx,
                    )
                }
            } else {
                oo.force_to_take(arg, ctx)
            };
            let outer_items = extract_list_items(&list_val);
            if outer_items.is_empty() {
                return build_list_value(vec![]);
            }
            let mut rows: Vec<Vec<Value>> = Vec::new();
            for item in outer_items {
                let forced = oo.force_to_take(item, ctx);
                rows.push(extract_list_items(&forced));
            }
            if rows.is_empty() || rows.iter().any(|r| r.is_empty()) {
                return build_list_value(vec![]);
            }
            let min_cols = rows.iter().map(|r| r.len()).min().unwrap_or(0);
            let mut result: Vec<Value> = Vec::with_capacity(min_cols);
            for col in 0..min_cols {
                let mut col_items: Vec<Value> = Vec::with_capacity(rows.len());
                for row in &rows {
                    col_items.push(row[col].clone());
                }
                result.push(build_list_value(col_items));
            }
            build_list_value(result)
        }) as Arc<BuiltinFn>,
    );
}

/// Q-157 (D136): a list's values have an order when they are all numbers
/// (by value, exactly: Q-115) or all strings (by code point). A value that
/// is neither, or numbers and strings together, have none: ⊥ `#conflict`.
/// A key that is ⊥ is the answer.
fn ordered(keys: &[Value]) -> Result<(), Value> {
    let (mut num, mut text) = (false, false);
    for k in keys {
        match k {
            Value::Bottom(_) => return Err(k.clone()),
            Value::Atom(AtomKind::Int(_) | AtomKind::Float(_), _, _) => num = true,
            Value::Atom(AtomKind::Str(_) | AtomKind::MultilineStr(_), _, _) => text = true,
            _ => return Err(crate::value::BottomCause::Conflict.into()),
        }
    }
    if num && text {
        return Err(crate::value::BottomCause::Conflict.into());
    }
    Ok(())
}

/// Q-157 (D136): two values `ordered` accepted, in the values' order.
fn order_cmp(a: &Value, b: &Value) -> std::cmp::Ordering {
    match (a, b) {
        (Value::Atom(x, _, _), Value::Atom(y, _, _)) => match (x, y) {
            (
                AtomKind::Str(s) | AtomKind::MultilineStr(s),
                AtomKind::Str(t) | AtomKind::MultilineStr(t),
            ) => s.cmp(t),
            _ => crate::value::num_cmp(x, y).unwrap_or(std::cmp::Ordering::Equal),
        },
        _ => std::cmp::Ordering::Equal,
    }
}
