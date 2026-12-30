// Q-192 R-2 (SPEC_10 2.2.1, 2.3.1, D110, D118): a definition outlives what it
// meets, and one field written once is one field. `{ q: e, e: @int }` met with
// `{ m: 1 } | { m: 2 }` was stored as `q: @int`: narrowing `e` later left `q`
// where it was, with no word. So were two list elements met before the name
// they read was written, and fields under `@z`, `~z`, `%z` once committed. A
// spread waiting in a node held as a meet read `{}`. And two writes were
// refused that agree: a field of HEAD met with itself read in a node without
// the later write, and what a function closes over was read as a coordinate.
//
// The oracle is absolute: the writes agree, so none is refused; `e` and `q` are
// 20, and the third record's own field is there.
//
// Every `oo` here runs under a 3 GB address-space cap and a kill inside
// the probe (90 s). The delivery may NOT edit this file.

#![allow(dead_code)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const KILL_AFTER: Duration = Duration::from_secs(90);

struct Ws {
    _scratch: nlang_interpreter::ScratchDir,
    root: PathBuf,
    ws: PathBuf,
}

impl Ws {
    fn new(tag: &str) -> Self {
        let scratch = nlang_interpreter::ScratchDir::new(&format!("outlives-{tag}"));
        let root = scratch.path().to_path_buf();
        let ws = root.join("ws");
        fs::create_dir_all(&ws).unwrap();
        Ws { _scratch: scratch, root, ws }
    }

    /// Run `oo` capped at 3 GB, killed after 90 s: (output, rc). A run
    /// that is killed or dies without a word says so.
    fn oo(&self, args: &[&str]) -> (String, i32) {
        let mut child = Command::new("sh")
            .arg("-c")
            .arg("ulimit -v 3000000; exec \"$0\" \"$@\"")
            .arg(env!("CARGO_BIN_EXE_oo"))
            .args(args)
            .current_dir(&self.ws)
            .env("OO_IDENTITY", self.root.join("identity"))
            .env("NLM", "env")
            .env("OO_NODE_HOME", self.root.join("node-home"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("oo runs");
        // Drain both pipes while waiting: a root printed past the pipe's
        // buffer would otherwise block the child until the kill.
        let drain = |r: Option<Box<dyn std::io::Read + Send>>| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                if let Some(mut r) = r {
                    let _ = r.read_to_end(&mut buf);
                }
                buf
            })
        };
        let out = drain(child.stdout.take().map(|r| Box::new(r) as Box<dyn std::io::Read + Send>));
        let err = drain(child.stderr.take().map(|r| Box::new(r) as Box<dyn std::io::Read + Send>));
        let start = Instant::now();
        let status = loop {
            if let Some(st) = child.try_wait().expect("wait") {
                break st;
            }
            if start.elapsed() > KILL_AFTER {
                let _ = child.kill();
                let _ = child.wait();
                return ("DID NOT RETURN".into(), -1);
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
        let text = format!("{}{}", String::from_utf8_lossy(&out), String::from_utf8_lossy(&err));
        let rc = status.code().unwrap_or(-1);
        if text.contains("panicked") {
            return ("PANIC".into(), rc);
        }
        if text.contains("stack overflow") || text.contains("memory allocation") || (rc != 0 && text.trim().is_empty()) {
            return ("CRASHED".into(), rc);
        }
        (text.trim().to_string(), rc)
    }

    /// Evolve `src`: the coordinate it is refused at, or `None` when taken.
    fn evolve(&self, src: &str) -> Option<String> {
        fs::write(self.ws.join("f.n"), src).unwrap();
        let (o, rc) = self.oo(&["evolve", "f.n"]);
        if rc == 0 {
            return None;
        }
        Some(match o.split("#conflict at ").nth(1) {
            Some(p) => p.split_whitespace().next().unwrap_or("").to_string(),
            None => format!("not a named conflict: {}", squash(&o)),
        })
    }

    fn commit(&self) -> i32 {
        self.oo(&["commit", "-m", "a"]).1
    }

    /// `path` read, on one line, with no comments.
    fn read(&self, path: &str) -> String {
        let (o, _) = self.oo(&["eval", "--", path]);
        squash(&o.lines().map(|l| l.split(";;").next().unwrap_or("")).collect::<Vec<_>>().join(" "))
    }

    /// Pin `src`; what it is refused for, if it is.
    fn pin(&self, src: &str) -> Option<String> {
        fs::write(self.ws.join("p.n"), src).unwrap();
        let (o, rc) = self.oo(&["evolve", "--pin", "--grant", "pin", "p.n"]);
        self.oo(&["commit", "-m", "p", "--grant", "pin"]);
        (rc != 0).then(|| squash(&o))
    }

    fn root(&self) -> String {
        let head = fs::read_to_string(self.ws.join(".oo/HEAD")).unwrap_or_default();
        let (o, _) = self.oo(&["inspect", head.trim()]);
        o.lines().find(|l| l.trim_start().starts_with("root:")).map(|l| l.trim().rsplit(':').next().unwrap_or("").to_string()).unwrap_or_default()
    }
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Every cell of `cells` judged by `f` on four threads; the wrong ones shown.
fn each<T: Sync + std::fmt::Debug>(name: &str, cells: &[T], f: impl Fn(usize, &T) -> Option<String> + Sync) {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let wrong = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let Some(c) = cells.get(i) else { break };
                if let Some(w) = f(i, c) {
                    wrong.lock().unwrap().push(format!("{c:?}\n      {w}"));
                }
            });
        }
    });
    let mut wrong = wrong.into_inner().unwrap();
    wrong.sort();
    assert!(wrong.is_empty(), "{name}: {} of {} wrong:\n  {}", wrong.len(), cells.len(), wrong.iter().take(12).cloned().collect::<Vec<_>>().join("\n  "));
}

/// One case: the writes (`C` a commit), what is read, and what each branch of
/// it holds besides `e: 20 q: 20`.
#[derive(Debug, Clone)]
struct Case {
    writes: Vec<String>,
    read: String,
    also: Vec<&'static str>,
}

/// Every branch of `got` as its `e`, `q`, `m`, `k` fields, sorted.
fn branches(got: &str) -> Vec<String> {
    let mut out: Vec<String> = got
        .split(" | ")
        .map(|b| {
            let w: Vec<&str> = b.split(' ').collect();
            let mut f: Vec<String> = (0..w.len())
                .filter(|&i| ["e:", "q:", "m:", "k:"].contains(&w[i].trim_start_matches(['{', '['])))
                .map(|i| {
                    let v = w.get(i + 1).copied().unwrap_or("").trim_end_matches([',', '}', ']']);
                    format!("{} {v}", w[i].trim_start_matches(['{', '[']))
                })
                .collect();
            f.sort();
            f.join(" ")
        })
        .collect();
    out.sort();
    out
}

fn judge(tag: &str, c: &Case) -> Option<String> {
    let ws = Ws::new(tag);
    for w in &c.writes {
        if w == "C" {
            ws.commit();
        } else if let Some(at) = ws.evolve(w) {
            return Some(format!("refused at {at}: {w}"));
        }
    }
    // Nothing may be staged any more: that commit says so.
    ws.commit();
    let got = ws.read(&c.read);
    let mut want: Vec<String> = c
        .also
        .iter()
        .map(|a| {
            let mut f: Vec<&str> = vec!["e: 20", "q: 20"];
            if !a.is_empty() {
                f.push(a);
            }
            f.sort();
            f.join(" ")
        })
        .collect();
    want.sort();
    (branches(&got) != want).then(|| format!("want {want:?}\n      got  {got}"))
}

fn all(probe: &str, cases: Vec<Case>) {
    each(probe, &cases, |i, c| judge(&format!("{probe}-{i}"), c));
}

/// The holder of `y`, and the path it is read back by.
const HOLDERS: &[(&str, &str)] = &[
    ("w: { # }", "w"),
    ("w: { z: { # } }", "w.z"),
    ("w: { @z: { # } }", "w.@z"),
    ("w: { %z: { # } }", "w.%z"),
    ("w: { ~z: { # } }", "w.~z"),
    ("~w: { # }", "~w"),
];

/// `y` itself, a record in it, an element of a list in it.
const WRAPS: &[&str] = &["#", "{ d: # }", "{ l: [#] }"];

const ORDERS: &[[usize; 3]] = &[[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]];

/// Where the name `s` is written.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Name {
    First,
    Above,
    Last,
}

/// Three records written over one place under `h`, in `order`, with `reader`
/// beside the last; `cut`: 0 no commit, 1 after each write, 2 after the second.
fn three(h: usize, wrap: usize, name: Name, parts: [&str; 3], order: [usize; 3], reader: (&str, &str), cut: usize, also: &[&'static str]) -> Case {
    let (holder, at) = HOLDERS[h];
    let put = |x: &str| holder.replace('#', x);
    let mut ws: Vec<String> = order.iter().map(|&i| put(&format!("y: {}", WRAPS[wrap].replace('#', parts[i])))).collect();
    if !reader.0.is_empty() {
        let last = ws.last_mut().unwrap();
        let end = last.rfind(if holder.contains("{ #") && holder.matches('}').count() == 2 { " } }" } else { " }" }).unwrap();
        last.insert_str(end, &format!(", {}", reader.0));
    }
    match name {
        Name::First => ws.insert(0, put("s: 20")),
        Name::Above if holder.starts_with("w: {") && at != "w" => ws.insert(0, "w: { s: 20 }".to_string()),
        Name::Above => ws.insert(0, "s: 20".to_string()),
        Name::Last => ws.push(put("s: 20")),
    }
    let mut writes = Vec::new();
    for (i, w) in ws.iter().enumerate() {
        writes.push(w.clone());
        if cut == 1 || (cut == 2 && i == 1) {
            writes.push("C".to_string());
        }
    }
    let path = if reader.1.is_empty() { "y" } else { reader.1 };
    // What is private is read from inside.
    let read = match at {
        "~w" => {
            writes.push(format!("g: ~w.{path}"));
            "_.g".to_string()
        }
        "w.~z" => {
            writes.push(format!("w.g: ~z.{path}"));
            "_.w.g".to_string()
        }
        _ => format!("_.{at}.{path}"),
    };
    Case { writes, read, also: also.to_vec() }
}

const UNION: &str = "{ m: 1 } | { m: 2 }";

/// A record that reads its own field meets a union: `q: e` stays `q: e`.
#[test]
fn s1_a_reader_beside_a_union_stays_a_definition() {
    let mut cases = Vec::new();
    for h in 0..HOLDERS.len() {
        for wrap in 0..2 {
            for name in [Name::First, Name::Above, Name::Last] {
                for order in ORDERS {
                    for cut in 0..3 {
                        cases.push(three(h, wrap, name, ["{ q: e, e: @int }", "{ e: s }", UNION], *order, ("", ""), cut, &["m: 1", "m: 2"]));
                    }
                }
            }
        }
    }
    all("s1", cases);
}

/// The same record spelled otherwise, and who reads it.
#[test]
fn s2_however_it_is_spelled_and_read() {
    let mut cases = Vec::new();
    for h in [1, 3, 4] {
        for base in ["{ e: _, q: e }", "{ q: e & @int, e: @int }", "{ q: e + 0, e: @int }"] {
            for e in ["{ ...{ e: s } }", "{ e: s & @int }"] {
                for (u, also) in [("{ m: 1 } | { k: 2 }", vec!["m: 1", "k: 2"]), ("{ m: 1 }", vec!["m: 1"])] {
                    for reader in [("r: y", "r"), ("r: x -> y", "r 1"), ("r: { a: ^.y }", "r.a"), ("r: (x -> x) y", "r"), ("r: { ...y }", "r")] {
                        // `{ ...(a | b) }` is `{}` whatever is in it (I-118).
                        for wrap in 0..2 {
                            if reader.0.contains("...") && wrap == 0 && u.contains('|') {
                                continue;
                            }
                            for order in [[0, 2, 1], [2, 0, 1]] {
                                for cut in [0, 1] {
                                    cases.push(three(h, wrap, Name::Above, [base, e, u], order, reader, cut, &also));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    all("s2", cases);
}

/// Through a second name, a field of a record, another axis, a list; beside a
/// union, then narrowed.
#[test]
fn s7_what_is_read_may_still_narrow() {
    let mut cases = Vec::new();
    for (first, late) in [
        ("{ q: t, t: e, e: @int }", "{ e: s }"),
        ("{ q: n.v, n: { v: @int }, e: 20 }", "{ n: { v: s } }"),
        ("{ q: @T, @T: @int, e: 20 }", "{ @T: s }"),
        ("{ q: %t, %t: @int, e: 20 }", "{ %t: s }"),
        ("{ q: ~t, ~t: @int, e: 20 }", "{ ~t: s }"),
        ("{ q: e & @int, e: 19 | 20 }", "{ e: s }"),
        ("{ q: (x -> x) e, e: @int }", "{ e: s }"),
    ] {
        for h in [0, 1, 3] {
            for wrap in 0..2 {
                for order in [[0, 2, 1], [2, 0, 1], [0, 1, 2]] {
                    for cut in 0..3 {
                        cases.push(three(h, wrap, Name::Above, [first, late, UNION], order, ("", ""), cut, &["m: 1", "m: 2"]));
                    }
                }
            }
        }
    }
    all("s7", cases);
}

/// The record is an element of a list, a side of `&`, a branch of `|`; the union
/// is met beside it.
#[test]
fn s8_wherever_the_record_is_written() {
    let mut cases = Vec::new();
    for (first, late, union) in [
        ("{ l: [{ q: e, e: @int }] }", "{ l: [{ e: s }] }", UNION),
        ("{ l: [[{ q: e, e: @int }]] }", "{ l: [[{ e: s }]] }", UNION),
        ("{ l: { q: e, e: @int } & { z: 1 } }", "{ l: { e: s } }", UNION),
        ("{ l: { q: e, e: @int } }", "{ l: { e: s } }", UNION),
        ("{ z: 1, l: { v: { q: e, e: @int } } }", "{ l: { v: { e: s } } }", UNION),
        ("{ l: { q: e, e: @int } }", "{ l: { e: s } }", "{ m: 1, l: { z: 1 } } | { m: 2, l: { z: 2 } }"),
        ("{ q: e, e: @int } & { z: 1 }", "{ e: s }", UNION),
        ("{ q: e } & { e: @int }", "{ e: s }", UNION),
        ("{ z: 1 }", "{ e: s }", "({ q: e, e: @int } & { m: 1 }) | ({ q: e, e: @int } & { m: 2 })"),
        ("{ z: 1 }", "{ e: s }", "{ q: e, e: @int, m: 1 } | { q: e, e: @int, m: 2 }"),
        ("{ z: 1 }", "{ e: s }", "({ q: e } & { e: @int } & { m: 1 }) | ({ q: e } & { e: @int } & { m: 2 })"),
        ("{ l: { z: 1 } }", "{ l: { e: s } }", "{ l: ({ q: e } & { e: @int } & { m: 1 }) | ({ q: e } & { e: @int } & { m: 2 }) }"),
        ("{ z: 1 }", "{ e: s }", "{ q: e, e: @int } & ({ m: 1 } | { m: 2 })"),
    ] {
        for h in [0, 1, 3] {
            for wrap in 0..2 {
                for order in ORDERS {
                    for cut in 0..3 {
                        cases.push(three(h, wrap, Name::Above, [first, late, union], *order, ("", ""), cut, &["m: 1", "m: 2"]));
                    }
                }
            }
        }
    }
    all("s8", cases);
}

/// A write that is `{ .. } & { .. }` is one record: a field below it is met as
/// the same field of one literal is.
#[test]
fn s9_a_write_that_is_a_meet_of_records() {
    let mut cases = Vec::new();
    for (first, late, union) in [
        ("{ a: { q: e, e: @int } }", "{ a: { e: s } }", "{ a: { m: 1 } | { m: 2 } }"),
        ("{ a: { v: { q: e, e: @int } } }", "{ a: { v: { e: s } } }", "{ a: { m: 1 } | { m: 2 } }"),
        ("{ a: { l: [{ q: e, e: @int }] } }", "{ a: { l: [{ e: s }] } }", "{ a: { m: 1 } | { m: 2 } }"),
        ("{ q: e, e: @int }", "{ e: s }", UNION),
    ] {
        for (which, first, late) in [
            (0, format!("{first} & {{ z: 1 }}"), late.to_string()),
            (1, first.to_string(), format!("{late} & {{ z: 1 }}")),
            (2, format!("{first} & {{ z: 1 }}"), format!("{{ z: 1 }} & {late}")),
        ] {
            for (holder, at) in [("w: { # }", "w"), ("w: { @z: { # } }", "w.@z")] {
                for order in ORDERS {
                    for cut in 0..3 {
                        if which == 1 && cut == 2 {
                            continue;
                        }
                        let put = |x: &str| holder.replace('#', &format!("y: {x}"));
                        let parts = [put(&first), put(&late), put(union)];
                        let mut writes = vec![holder.replace('#', "s: 20")];
                        for (n, i) in order.iter().enumerate() {
                            if n == cut && cut > 0 {
                                writes.push("C".to_string());
                            }
                            writes.push(parts[*i].clone());
                        }
                        cases.push(Case { writes, read: format!("_.{at}.y"), also: vec!["m: 1", "m: 2"] });
                    }
                }
            }
        }
    }
    all("s9", cases);
}

/// Below any axis, committed while the record's names are all its own: a later
/// write narrows what is read.
#[test]
fn s10_committed_below_an_axis_before_the_name_narrows() {
    let mut cases = Vec::new();
    for z in ["z", "@z", "%z", "~z"] {
        for (first, late) in [
            ("{ l: [{ q: e, e: @int }] }", "{ l: [{ e: s }] }"),
            ("{ b: { l: [{ q: e, e: @int }] } }", "{ b: { l: [{ e: s }] } }"),
            ("{ l: { q: e, e: @int } }", "{ l: { e: s } }"),
            ("{ q: e, e: @int }", "{ e: s }"),
        ] {
            for before in ["", "{ c: 1 }"] {
                for beside in ["{ m: 1 }", UNION] {
                    for cut in 0..3 {
                        for last in [false, true] {
                            let put = |x: &str| format!("w: {{ {z}: {{ {x} }} }}");
                            let mut writes = Vec::new();
                            if !last {
                                writes.push(put("s: 20"));
                            }
                            for (n, x) in [before, first, late, beside].into_iter().enumerate() {
                                if x.is_empty() {
                                    continue;
                                }
                                writes.push(put(&format!("y: {x}")));
                                if n == 1 && cut > 0 || cut == 2 {
                                    writes.push("C".to_string());
                                }
                            }
                            if last {
                                writes.push(put("s: 20"));
                            }
                            // `~z` is read through a neighbour.
                            let read = if z == "~z" {
                                writes.push("w: { r: ~z.y }".to_string());
                                "_.w.r".to_string()
                            } else {
                                format!("_.w.{z}.y")
                            };
                            cases.push(Case { writes, read, also: if beside == UNION { vec!["m: 1", "m: 2"] } else { vec!["m: 1"] } });
                        }
                    }
                }
            }
        }
    }
    all("s10", cases);
}

/// Elements of a list met before the name they read is written.
#[test]
fn s3_elements_met_before_the_name_is_written() {
    let mut cases = Vec::new();
    for h in 0..HOLDERS.len() {
        for name in [Name::Above, Name::Last] {
            for base in ["{ e: _, q: e }", "{ q: e, e: @int }"] {
                for e in ["{ e: s & @int }", "{ e: s }"] {
                    for order in ORDERS {
                        for cut in 0..3 {
                            cases.push(three(h, 2, name, [base, e, "{ m: 1 }"], *order, ("r: y", "r"), cut, &["m: 1"]));
                        }
                    }
                }
            }
        }
    }
    all("s3", cases);
}

/// One field written once is not met with itself read in an older node: a
/// taker beside the record, a commit, the name narrowed, the record once more.
#[test]
fn s4_a_later_name_does_not_refuse_what_agrees() {
    let takers = [
        ("t: { ...y }", "t"),
        ("t: { ...y }, r: { a: ^.t }", "r.a"),
        ("r: { a: ^.y }", "r.a"),
        ("t: { ...y }, r: t", "r"),
        ("t: y, r: { a: ^.t }", "r.a"),
        ("t: { ...y }, r: { ...t }", "r"),
    ];
    let firsts: [&[&str]; 4] = [
        &["{ q: e & @int }", "{ e: s & @int, m: e }"],
        &["{ q: e }", "{ e: s, m: e }"],
        &["{ q: e, e: s, m: e }"],
        &["{ e: s }", "{ m: e, q: e & @int }"],
    ];
    let mut cases = Vec::new();
    for (holder, at) in [("w: { # }", "w"), ("w: { z: { # } }", "w.z"), ("w: { @Z: { # } }", "w.@Z")] {
        for (taker, path) in takers {
            for first in firsts {
                for last in ["{ ...{ m: e } }", "{ m: e }", "{ m: e & @int }", "{ e: s }"] {
                    for cut in 0..3 {
                        let put = |x: &str| holder.replace('#', &format!("y: {x}, {taker}"));
                        let mut writes = vec!["s: 1".to_string()];
                        writes.extend(first.iter().map(|x| put(x)));
                        if cut > 0 {
                            writes.push("C".to_string());
                        }
                        writes.push(holder.replace('#', "s: 20"));
                        if cut > 1 {
                            writes.push("C".to_string());
                        }
                        writes.push(put(last));
                        cases.push(Case { writes, read: format!("_.{at}.{path}"), also: vec!["m: 20"] });
                    }
                }
            }
        }
    }
    all("s4", cases);
}

/// What a function closes over is a view of the node, not a coordinate: a
/// write that agrees in the node is taken, and the call reads the node.
#[test]
fn s5_a_function_beside_the_record_refuses_nothing() {
    let mut cases = Vec::new();
    for y in ["y", "%y", "@y", "~y"] {
        for (f, call) in [("r: x -> #", "r 1"), ("r: x -> { a: # }", "c.a"), ("r: { f: x -> # }", "r.f 1")] {
            for first in ["{ m: 20, e: s | 7, q: e }", "{ m: 20, q: 20 }"] {
                for last in ["{ m: s, e: s & @int }", "{ ...{ m: e }, e: s }"] {
                    for cut in 0..3 {
                        for name in ["w: { s: 20 }", ""] {
                            let f = f.replace('#', y);
                            let mut writes = vec!["s: 1".to_string(), format!("w: {{ {y}: {first}, {f} }}")];
                            if cut > 0 {
                                writes.push("C".to_string());
                            }
                            if name.is_empty() {
                                writes.push(format!("w: {{ s: 20, {y}: {last} }}"));
                            } else {
                                writes.push(name.to_string());
                                if cut > 1 {
                                    writes.push("C".to_string());
                                }
                                writes.push(format!("w: {{ {y}: {last} }}"));
                            }
                            if call == "c.a" {
                                writes.push("w: { c: r 1 }".to_string());
                            }
                            cases.push(Case { writes, read: format!("_.w.{call}"), also: vec!["m: 20"] });
                        }
                    }
                }
            }
        }
    }
    all("s5", cases);
}

/// A spread of a name waits in a record held as a meet, below another one.
#[test]
fn s6_a_spread_waiting_in_a_node_held_as_a_meet() {
    let mut cases = Vec::new();
    for (holder, at) in [("w: { z: { # } }", "w.z"), ("w: { @z: { # } }", "w.@z"), ("w: { %z: { # } }", "w.%z"), ("w: { z: { v: { # } } }", "w.z.v")] {
        for (r, path) in [("r: { ...y }", "r"), ("r: { a: { ...^.y } }", "r.a"), ("r: { ...y, z: 1 }", "r"), ("t: { ...y }, r: { ...t }", "r")] {
            for (late, y) in [("t2: s", "{ q: e, e: 20 }"), ("y: { e: s }", "{ q: e, e: @int }"), ("y: { t: s }", "{ q: e, e: 20 }")] {
                for beside in [false, true] {
                    for cut in 0..3 {
                        let put = |x: &str| holder.replace('#', x);
                        let mut writes = vec!["w: { s: 20 }".to_string()];
                        if beside {
                            writes.push(put(&format!("y: {y}, {r}")));
                        } else {
                            writes.push(put(&format!("y: {y}")));
                            writes.push(put(r));
                        }
                        if cut > 0 {
                            writes.push("C".to_string());
                        }
                        writes.push(put(late));
                        if cut > 1 {
                            writes.push("C".to_string());
                            writes.push(put("t3: 1"));
                        }
                        cases.push(Case { writes, read: format!("_.{at}.{path}"), also: vec![""] });
                    }
                }
            }
        }
    }
    all("s6", cases);
}

/// What does not agree is refused as before, at the coordinate it clashes at.
#[test]
fn g1_what_clashes_is_still_refused() {
    let cells: &[(&[&str], &str)] = &[
        (&["w: { s: 21, y: { m: 20 }, r: x -> y }", "C", "w: { y: { m: s } }"], "w.y.m"),
        (&["w: { s: 21, y: { m: 20 }, r: x -> y }", "w: { y: { m: 21 } }"], "w.y.m"),
        (&["s: 1", "w: { %y: { m: 20 }, r: x -> %y }", "C", "w: { %y: { m: s } }"], "w.%y.m"),
        (&["w: { y: { q: e, e: 20 }, t: { ...y } }", "C", "w: { y: { q: 21 } }"], "w.y.q"),
        (&["w: { s: 20, z: { y: { q: e, e: @int } } }", "C", "w: { z: { y: { e: s } } }", "w: { z: { y: { q: 21 } } }"], "w.z.y.q"),
        (&["w: { z: { y: { e: 1 } } }", "w: { z: { r: { ...y } } }", "C", "w: { z: { y: { e: 2 } } }"], "w.z.y.e"),
    ];
    each("g1", cells, |i, (writes, at)| {
        let ws = Ws::new(&format!("g1-{i}"));
        let mut said = None;
        for w in *writes {
            if *w == "C" {
                ws.commit();
            } else {
                said = ws.evolve(w);
            }
        }
        (said.as_deref() != Some(at)).then(|| format!("want {at}, got {said:?}"))
    });
}

/// A wide record of readers beside a union costs what its fields cost.
#[test]
fn g2_a_wide_record_of_readers_beside_a_union() {
    let ws = Ws::new("g2");
    let fields: Vec<String> = (0..640).map(|i| format!("a{i}: 1, b{i}: a{i}")).collect();
    let start = Instant::now();
    assert_eq!(ws.evolve(&format!("w: {{ y: {{ {} }} }}", fields.join(", "))), None);
    assert_eq!(ws.commit(), 0);
    assert_eq!(ws.evolve(&format!("w: {{ y: {UNION} }}")), None);
    assert_eq!(ws.commit(), 0);
    let took = start.elapsed();
    assert_eq!(ws.read("_.w.y.b639"), "1");
    assert!(took < Duration::from_secs(40), "took {took:?}");
}
