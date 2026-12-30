// Q-192 R-1 (SPEC_10 2.2.1, 2.3.1, D110, D118): whoever takes a record that
// several writes met in takes what the record reads. `y: { e: s } &
// { ...{ q: e } }` read `{ e: 20 q: 20 }`, and `{ ...y }` beside it read
// `{ e: 20 }`: a spread took the fields without the record they read in. The
// same record read back from the store lost what a later spread brought
// (`w.y: { e: s }`, commit, then `{ k: 1 }` and `{ ...{ m: e } }` in one set:
// `m` read `_`), and `^.%y` read outside the node. Nothing said so.
//
// The oracle needs no older engine: the same writes with the name replaced by
// its value read the same, and still do after the value is pinned.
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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("taken-{tag}"));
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

/// A field that reads `_` is or is not printed; two spellings of one reading.
fn shown(s: &str) -> String {
    let mut out = String::new();
    let words: Vec<&str> = s.split(' ').collect();
    let mut i = 0;
    while i < words.len() {
        if words[i].ends_with(':') && words.get(i + 1) == Some(&"_") {
            i += 2;
            continue;
        }
        out.push_str(words[i]);
        out.push(' ');
        i += 1;
    }
    out.trim().to_string()
}

/// One case: writes (`$` is the name `s`, `C` a commit), and what is read.
#[derive(Debug, Clone)]
struct Case {
    writes: Vec<String>,
    read: String,
    pin: Option<(String, &'static str)>,
}

fn run(tag: &str, case: &Case, name: &str) -> (Vec<Option<String>>, String) {
    let ws = Ws::new(tag);
    let mut said = Vec::new();
    for w in &case.writes {
        if w == "C" {
            ws.commit();
        } else {
            said.push(ws.evolve(&w.replace('$', name)));
        }
    }
    ws.commit();
    if let Some((holder, value)) = &case.pin {
        said.push(if name == "s" { ws.pin(&holder.replace('#', value)) } else { None });
    }
    (said, shown(&ws.read(&case.read)))
}

/// Each case reads, and is judged, as the same writes of the number.
fn as_the_number(probe: &str, cases: Vec<Case>) {
    each(probe, &cases, |i, case| {
        let mut literal = case.clone();
        let value = case.pin.as_ref().map_or("20", |p| p.1);
        // Where the holder itself is written the number is the pinned one.
        for w in literal.writes.iter_mut() {
            *w = w.replace("s: 20", &format!("s: {value}"));
        }
        let got = run(&format!("{probe}-{i}"), case, "s");
        let want = run(&format!("{probe}-{i}l"), &literal, value);
        (got != want).then(|| format!("want {:?} {}\n      got  {:?} {}", want.0, want.1, got.0, got.1))
    });
}

fn case(writes: &[String], read: &str) -> Case {
    Case { writes: writes.to_vec(), read: read.to_string(), pin: None }
}

/// The writes, each committed or all in one set.
fn apart(writes: &[String], apart: bool) -> Vec<String> {
    writes.iter().flat_map(|w| if apart { vec![w.clone(), "C".to_string()] } else { vec![w.clone()] }).collect()
}

/// `y` as one or two writes: a name in a literal, in a spread, on another
/// axis, below, in a list, in a closed record.
const YS: &[&[&str]] = &[
    &["{ e: $ } & { q: e }"],
    &["{ e: $ } & { ...{ q: e } }"],
    &["{ ...{ q: e } } & { e: $ }"],
    &["{ e: $ }", "{ ...{ q: e } }"],
    &["{ ...{ m: e } } & { m: e } & { e: 20 }"],
    &["{ e: $, n: { a: ^.e } }", "{ ...{ n: { b: ^.e } } }"],
    &["{ e: $ & @int, l: [e] }", "{ ...{ l: [@int] } }"],
    &["{ ...{ e: $ }, ~p: e, q: ~p }", "{ k: 1 }"],
    &["{ ...{ @T: e } } & { e: $, q: @T }"],
    &["{{ e: $, q: e }}"],
    &["{ e: $, f: x -> e, z: 1 }", "{ ...{ q: f 0 } }"],
];

/// Who takes it, and the path of what was taken. `#` is `y` where it lies.
const TAKERS: &[(&str, &str)] = &[
    ("{ ...# }", "r"),
    ("{ ...#, ~z: 1 }", "r"),
    ("{ ...# } & { k2: 1 }", "r"),
    ("{ e: 7 | 20, ...# }", "r"),
    ("{ a: { ...^.# } }", "r.a"),
    ("{ ...{ ...# } }", "r"),
    ("{ v: #.e, ...# }", "r"),
    ("(x -> { ...x }) #", "r"),
    ("x -> { ...# }", "r 0"),
    ("(x -> x) #", "r"),
];

/// Whoever takes the record takes what it reads, on every axis.
#[test]
fn s1_a_spread_takes_what_the_record_reads() {
    let mut cases = Vec::new();
    for ys in YS {
        for (taker, path) in TAKERS {
            for (w, y) in [("w", "y"), ("w", "%y"), ("w", "@y"), ("~w", "y"), ("@W", "y")] {
                for each_apart in [false, true] {
                    let mut ws = vec!["s: 1".to_string(), format!("{w}: {{ s: 20 }}")];
                    ws.extend(ys.iter().map(|t| format!("{w}: {{ {y}: {t} }}")));
                    ws.push(format!("{w}: {{ r: {} }}", taker.replace('#', y)));
                    // What a function is prints as it was written: read `q`.
                    let path = if ys[0].contains("f: x") {
                        if path.ends_with('0') {
                            continue;
                        }
                        format!("{path}.q")
                    } else {
                        path.to_string()
                    };
                    let read = if w == "~w" {
                        ws.push(format!("g: ~w.{path}"));
                        "_.g".to_string()
                    } else {
                        format!("_.{w}.{path}")
                    };
                    cases.push(case(&apart(&ws, each_apart), &read));
                }
            }
        }
    }
    as_the_number("s1", cases);
}

/// The record is in HEAD; what one set writes over it reads in it.
#[test]
fn s2_one_set_over_a_committed_record() {
    let mut cases = Vec::new();
    for more in [
        &["{ k: 1 }", "{ ...{ m: e } }"][..],
        &["{ ...{ m: e } }", "{ k: 1 }"],
        &["{ m: _ }", "{ ...{ m: e } }"],
        &["{ ...{ m: e } }", "{ m: _ }"],
        &["{ ...{ m: _ } }", "{ ...{ m: e } }"],
        &["{ m: @int }", "{ ...{ m: e + 0 } }"],
        &["{ ...{ m: e } } & { z: 1 }", "{ m: _ }"],
        &["{ m: _ }", "{ k: 1 }", "{ ...{ m: e } }"],
        &["{ n: _ }", "{ ...{ n: { m: ^.e } } }"],
        &["{ k: 1 }", "{ e: $ }"],
    ] {
        for (w, at) in [("w", "_.w"), ("~w", ""), ("@W", "_.@W"), ("w.z", "_.w.z")] {
            for (reader, path) in [("", "y"), ("r: y", "r"), ("r: { ...y }", "r"), ("r: { a: ^.y }", "r.a"), ("r: x -> y", "r 0")] {
                for (committed, pinned) in [(1, false), (2, false), (0, false), (1, true)] {
                    let mut ws = vec![format!("{w}: {{ s: 20 }}"), format!("{w}: {{ y: {{ e: $ }} }}")];
                    if !reader.is_empty() {
                        ws[1] = format!("{w}: {{ y: {{ e: $ }}, {reader} }}");
                    }
                    ws.push("C".to_string());
                    for (i, m) in more.iter().enumerate() {
                        ws.push(format!("{w}: {{ y: {m} }}"));
                        if committed == 2 || committed == 0 && i == 0 {
                            ws.push("C".to_string());
                        }
                    }
                    let read = if at.is_empty() {
                        ws.push(format!("g: ~w.{path}"));
                        "_.g".to_string()
                    } else {
                        format!("{at}.{path}")
                    };
                    let mut c = case(&ws, &read);
                    if pinned {
                        c.pin = Some((format!("{w}: {{ s: # }}"), "30"));
                    }
                    cases.push(c);
                }
            }
        }
    }
    as_the_number("s2", cases);
}

/// `^.` reaches the node's field on every axis a path may name, whatever
/// writes met in it, from any depth.
#[test]
fn s3_the_node_above_is_read_on_every_axis() {
    let mut cases = Vec::new();
    for ys in [
        &["{ e: $, q: e }", "{ ...{ q: $ + 0 } }"][..],
        &["{ e: $ & @int, q: e }", "{ q: $ + 0 }", "{ ...{ e: $ }, q: @int }"],
        &["{ ...{ e: $ } } & { e: $ } & { q: e }"],
        &["{ e: $, q: e & @int }", "{ m: 20 } | { m: $ }"],
    ] {
        for y in ["y", "@y", "%y"] {
            for (reader, path) in [
                ("{ a: ^.# }", "r.a"),
                ("{ a: ^.#.e }", "r.a"),
                ("{ a: { b: ^^.# } }", "r.a.b"),
                ("{ a: { b: ^^.#.e } }", "r.a.b"),
                ("x -> ^.#", "r 1"),
                ("{ a: ^.# & { z: 1 } }", "r.a"),
            ] {
                for w in ["w", "@W"] {
                    for each_apart in [false, true] {
                        let mut ws = vec!["s: 1".to_string(), format!("{w}: {{ s: 20 }}")];
                        ws.extend(ys.iter().map(|t| format!("{w}: {{ {y}: {t} }}")));
                        ws.push(format!("{w}: {{ r: {} }}", reader.replace('#', y)));
                        cases.push(case(&apart(&ws, each_apart), &format!("_.{w}.{path}")));
                    }
                }
            }
        }
    }
    as_the_number("s3", cases);
}

/// A write is not refused for what a neighbour that takes the record would
/// read outside it.
#[test]
fn s4_a_taker_does_not_refuse_the_write() {
    let mut cases = Vec::new();
    for (taker, path) in [
        ("{ ...y }", "t"),
        ("{ ...^.y }", "t"),
        ("{ a: { ...y } }", "t.a"),
        ("{ ...y } & { z: 1 }", "t"),
        ("(x -> { ...x }) y", "t"),
        ("y | { z: 9 }", "t"),
        ("[y]", "t"),
        ("y.e + 1", "t"),
    ] {
        for more in [
            &["{ k: 1 }", "{ e: $ }"][..],
            &["{ e: @int }", "{ e: $ }"],
            &["{ e: 20 }", "{ e: $ }"],
            &["{ e: @int }", "{ q: 1, ...{ e: $ } }"],
            &["{ m: $, e: @int }", "{ q: e, ...{ e: $ } }"],
            &["{ ...{ m: e } } & { q: 1 }", "{ m: _ }"],
        ] {
            for first in ["{ e: $ }", "{ q: e + 0, ...{ e: $ } }"] {
                for (between, outer) in [(false, true), (true, true), (false, false)] {
                    let mut ws = Vec::new();
                    if outer {
                        ws.push("s: 1".to_string());
                    }
                    ws.push("w.s: 20".to_string());
                    ws.push(format!("w: {{ y: {first}, t: {taker} }}"));
                    ws.push("C".to_string());
                    for m in more {
                        ws.push(format!("w.y: {m}"));
                        if between {
                            ws.push("C".to_string());
                        }
                    }
                    cases.push(case(&ws, &format!("_.w.{path}")));
                }
            }
        }
    }
    as_the_number("s4", cases);
}

/// A builtin, or a function, is handed the record and takes its fields one by
/// one. `#` is where the record, or a list in it, lies.
const RECORDS: &[&[&str]] = &[
    &["{ e: $ }", "{ ...{ q: e } }"],
    &["{ e: $ }", "{ ...{ q: e } }", "{ k: 1 }"],
    &["{ e: $ }", "{ ...{ n: { a: e } } }", "{ n: { b: ^.e } }"],
    &["{ e: $ } & { ...{ q: e } }"],
];
const LISTS: &[&[&str]] = &[&["{ e: $ }", "{ ...{ l: [e, 3] } }"], &["{ l: [e, 3] }", "{ ...{ e: $ } }"]];
const TABLES: &[&[&str]] = &[
    &["{ e: $ }", "{ ...{ l: [{ a: e, b: 1 }, { a: 3, b: 2 }] } }"],
    &["{ l: [{ a: e, b: 1 }, { a: 3, b: 2 }] }", "{ ...{ e: $ } }"],
];
const TAKE_A_RECORD: &[&str] = &[
    "(x -> x) #", "(x -> { ...x }) #", "(x -> { b: x }) #", "(x -> { ...x, z: 1 }) (# & _)", "# |> (x -> x)",
    "~%Json./stringify #", "~%Toml./stringify #", "~%Json./get (\"q\", #)",
    "~%Diff./diff (#, { e: 1 })", "~%Diff./diff ({ e: 1 }, #)",
    "~%Query./deep_merge (#, { z: 1 })", "~%Query./deep_merge ({ z: 1 }, #)", "~%Query./pluck ([#], \"q\")",
    "~%List./map ([#], x -> { ...x })", "{ @{ { q: 20 } }: 1, @{ { n: { a: 20 } } }: 3, _: 2 } #",
];
const TAKE_A_LIST: &[&str] = &[
    "~%List./sum #", "~%List./sort #", "~%List./map (#, x -> x + 1)", "~%List./reverse #", "~%List./at (#, 0)",
    "~%Set./from_list #", "~%Stat./mean #", "~%Json./stringify #", "~%Diff./diff (#, [1, 3])",
];
const TAKE_A_TABLE: &[&str] = &[
    "~%Csv./stringify #", "~%Json./stringify #", "~%Query./pluck (#, \"a\")", "~%Query./select (#, [\"a\"])",
    "~%List./map (#, x -> x.a)", "~%List./sort_by (#, x -> x.a)", "~%List./map (#, x -> { ...x })",
];

#[test]
fn s5_a_call_takes_what_the_record_reads() {
    let mut cases = Vec::new();
    for (forms, takers, at) in [(RECORDS, TAKE_A_RECORD, "y"), (LISTS, TAKE_A_LIST, "y.l"), (TABLES, TAKE_A_TABLE, "y.l")] {
        for form in forms {
            for taker in takers {
                for commits in [false, true] {
                    let mut writes = vec!["w.s: 20".to_string()];
                    writes.push(format!("w.y: {}", form[0]));
                    writes.push("C".to_string());
                    for f in &form[1..] {
                        writes.push(format!("w.y: {f}"));
                        if commits {
                            writes.push("C".to_string());
                        }
                    }
                    writes.push(format!("w.r: {}", taker.replace('#', at)));
                    cases.push(case(&writes, "_.w.r"));
                }
            }
        }
    }
    as_the_number("s5", cases);
}

/// The taker is written again with each write of the record, on every axis.
#[test]
fn s6_the_taker_is_written_beside_the_record() {
    let mut cases = Vec::new();
    for y in ["y", "@y", "%y"] {
        for (taker, path) in [
            ("{ ...# }", "t"),
            ("{ ...# } & { z: 1 }", "t"),
            ("{ a: { ...# } }", "t.a"),
            ("(x -> { ...x }) #", "t"),
            ("#", "t"),
            ("#.q", "t"),
        ] {
            for more in [
                &["{ q: $ }", "{ ...{ e: $ }, q: e }"][..],
                &["{ q: $ }", "{ e: $, q: e }"],
                &["{ ...{ q: $ & @int } }", "{ ...{ e: $ }, m: e, q: e & @int }"],
                &["{ e: $ }", "{ q: $ }", "{ ...{ e: $ }, q: e }"],
                &["{ e: $ }", "{ ...{ q: e } }", "{ q: _ }"],
                &["{ m: _ }", "{ e: $ } & { q: e & @int }", "{ q: $, ...{ m: e } }"],
            ] {
                for first_apart in [true, false] {
                    let mut ws = vec!["s: 1".to_string(), "w.s: 20".to_string()];
                    for (i, m) in more.iter().enumerate() {
                        ws.push(format!("w: {{ {y}: {m}, t: {} }}", taker.replace('#', y)));
                        if i == 0 || !first_apart {
                            ws.push("C".to_string());
                        }
                    }
                    cases.push(case(&ws, &format!("_.w.{path}")));
                }
            }
        }
    }
    as_the_number("s6", cases);
}

/// Many records that each take one: they share what they read in. A copy of
/// the holder for every taker passes the 3 GB cap here.
#[test]
fn g1_many_takers_of_one_record() {
    let ws = Ws::new("g1");
    let fields: Vec<String> = (0..40).map(|i| format!("a{i}: s")).collect();
    let takers: Vec<String> = (0..2400).map(|i| format!("r{i}: {{ ...y }}")).collect();
    assert_eq!(ws.evolve(&format!("w: {{ s: 1, y: {{ {} }} & {{ k: a1 }}, {} }}", fields.join(", "), takers.join(", "))), None);
    assert_eq!(ws.commit(), 0);
    assert_eq!(ws.evolve("w.y: { z: s }"), None);
    assert_eq!(ws.commit(), 0);
    assert_eq!(ws.read("_.w.r2399.k"), "1");
    assert_eq!(ws.read("_.w.r7.z"), "1");
}

/// What a spread at the root lands is stored as if it were written there: the
/// roots are v0.191.0's.
#[test]
fn g2_what_a_spread_lands_keeps_its_root() {
    let cells = [
        ("k3: 3\n...{ s: k3 }", "8168ede0535ce20120bb8b9a8ab8dc3a8d85302264e74e7b263b0166fb21f025"),
        ("...{ s: { a: 1, b: a }, t: s }", "ff3541a067542f5e8ee01678b4606cf6b311d39b0c033303926aee446bf7ab02"),
        ("k: 1\n...{ s: { a: k } & { b: a } }", "58bd9a21f88b9831f3c9096f8b5c85013476199fb28b07e6f50086c2b33cfa37"),
        ("w: { ...{ m: e }, e: 2 }\nr: { ...w }", "8e24ff3b428197307889d226bb8ed97a2ca20573923f582918654f8af9d7d8fa"),
        ("f: x -> { ...x, k: 1 }\nr: f { a: 1 }", "f6d681650bd4430d5d0621a76588dce490d3cc5eb097431303b3d0a2d525db96"),
    ];
    each("g2", &cells, |i, (src, want)| {
        let ws = Ws::new(&format!("g2-{i}"));
        ws.evolve(src);
        ws.commit();
        let got = ws.root();
        (got != *want).then(|| format!("want {want}\n      got  {got}"))
    });
}

/// Four thousand fields that all read the record are taken without four
/// thousand copies of it.
#[test]
fn g3_a_record_whose_fields_all_read_it() {
    let ws = Ws::new("g3");
    let fields: Vec<String> = (1..4000).map(|i| format!("a{i}: a0")).collect();
    assert_eq!(ws.evolve(&format!("w: {{ s: 1, y: {{ a0: s }} & {{ {} }}, r: {{ ...y }} }}", fields.join(", "))), None);
    assert_eq!(ws.commit(), 0);
    assert_eq!(ws.read("_.w.r.a3999"), "1");
}
