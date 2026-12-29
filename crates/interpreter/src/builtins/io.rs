use crate::builtins::fs_guard::{crosses_store_boundary, store_boundary_refusal};
use crate::value::{BottomCause, EffectTag, Value};
use crate::{BuiltinFn, EvalContext, Ouroboros};
use nlang_parser::ast::AtomKind;
use std::collections::HashMap;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;

/// D67: the host either answers existence, or it does not. `NotFound` and
/// `NotADirectory` are answers ("nothing is / can be there"). Permission,
/// loops, and every other `Err` are no answer — ⊤ plus a registered fibre.
/// Total: every `ErrorKind` lands in one of those two buckets.
enum HostObs {
    Absent,
    NoAnswer(&'static str),
}

fn host_obs(err: &io::Error) -> HostObs {
    use io::ErrorKind::*;
    // `NotADirectory` / `FilesystemLoop` are still unstable (`io_error_more`).
    // POSIX ENOTDIR is 20 on Linux and Darwin; ELOOP is 40 / 62.
    match err.kind() {
        NotFound => HostObs::Absent,
        PermissionDenied | TimedOut | Interrupted | UnexpectedEof => {
            HostObs::NoAnswer("unreadable")
        }
        _ => match err.raw_os_error() {
            Some(20) => HostObs::Absent,
            Some(40) | Some(62) => HostObs::NoAnswer("path_cycle"),
            _ => HostObs::NoAnswer("unreadable"),
        },
    }
}

fn no_answer_top(cause: &str) -> Value {
    Value::TopCaused {
        cause: cause.to_string(),
        members: Vec::new(),
    }
}

fn exists_atom(tag: &str) -> Value {
    Value::Atom(AtomKind::Tag(tag.to_string()), EffectTag::IO, None)
}

fn none_atom() -> Value {
    Value::Atom(AtomKind::Tag("none".to_string()), EffectTag::IO, None)
}

pub fn register_io_builtins(m: &mut HashMap<String, Arc<BuiltinFn>>) {
    // io.read_file: {0: path_str} → Str | #none  (IO)
    m.insert(
        "io.read_file".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            if let Value::Atom(AtomKind::Str(path), _, _) = oo.force_to_take(v, ctx).collapse() {
                if crosses_store_boundary(path.as_str()) {
                    return store_boundary_refusal(path.as_str());
                }
                return match std::fs::read_to_string(path.as_str()) {
                    Ok(content) => Value::Atom(AtomKind::Str(content), EffectTag::IO, None),
                    Err(e) => match host_obs(&e) {
                        HostObs::Absent => none_atom(),
                        HostObs::NoAnswer(cause) => no_answer_top(cause),
                    },
                };
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // io.write_file: {0: path_str, 1: content_str} → #true | #none  (IO)
    m.insert(
        "io.write_file".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vp), Some(vc)) = (c.get_field("0"), c.get_field("1")) {
                    let fp = oo.force_to_take(vp.clone(), ctx);
                    let fc = oo.force_to_take(vc.clone(), ctx);
                    if let (
                        Value::Atom(AtomKind::Str(path), _, _),
                        Value::Atom(AtomKind::Str(content), _, _),
                    ) = (fp.collapse(), fc.collapse())
                    {
                        if crosses_store_boundary(path.as_str()) {
                            return store_boundary_refusal(path.as_str());
                        }
                        return match std::fs::write(path.as_str(), content.as_bytes()) {
                            Ok(()) => {
                                Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::IO, None)
                            }
                            // D83: a refused write is not "nothing". `fs::write`
                            // is not atomic; the ⊥ does not claim the path is
                            // untouched.
                            Err(_) => BottomCause::Unwritable.into(),
                        };
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // io.exists: {0: path_str} → #true | #false  (IO)
    // Store paths refuse with #store_boundary (not #false — must be auditable).
    m.insert(
        "io.exists".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            let v = if let Value::Combo(ref c) = arg {
                c.get_field("0").cloned().unwrap_or(arg.clone())
            } else {
                arg.clone()
            };
            if let Value::Atom(AtomKind::Str(path), _, _) = oo.force_to_take(v, ctx).collapse() {
                if crosses_store_boundary(path.as_str()) {
                    return store_boundary_refusal(path.as_str());
                }
                return match Path::new(path.as_str()).try_exists() {
                    Ok(true) => exists_atom("true"),
                    Ok(false) => exists_atom("false"),
                    Err(e) => match host_obs(&e) {
                        HostObs::Absent => exists_atom("false"),
                        HostObs::NoAnswer(cause) => no_answer_top(cause),
                    },
                };
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );

    // io.append_file: {0: path_str, 1: content_str} → #true | #none  (IO)
    m.insert(
        "io.append_file".to_string(),
        Arc::new(|arg: Value, oo: &Ouroboros, ctx: &mut EvalContext| {
            if let Value::Combo(ref c) = arg {
                if let (Some(vp), Some(vc)) = (c.get_field("0"), c.get_field("1")) {
                    let fp = oo.force_to_take(vp.clone(), ctx);
                    let fc = oo.force_to_take(vc.clone(), ctx);
                    if let (
                        Value::Atom(AtomKind::Str(path), _, _),
                        Value::Atom(AtomKind::Str(content), _, _),
                    ) = (fp.collapse(), fc.collapse())
                    {
                        if crosses_store_boundary(path.as_str()) {
                            return store_boundary_refusal(path.as_str());
                        }
                        let result = std::fs::OpenOptions::new()
                            .append(true)
                            .create(true)
                            .open(path.as_str())
                            .and_then(|mut f| f.write_all(content.as_bytes()));
                        return match result {
                            Ok(()) => {
                                Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::IO, None)
                            }
                            Err(_) => BottomCause::Unwritable.into(),
                        };
                    }
                }
            }
            Value::Top
        }) as Arc<BuiltinFn>,
    );
}
