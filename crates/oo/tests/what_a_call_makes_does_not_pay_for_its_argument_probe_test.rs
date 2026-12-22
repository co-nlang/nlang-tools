// Q-172 probe: what a call makes does not pay for its argument. A record a
// function makes costs its fields, not its fields times the argument's size
// (D132: the cost of a judgement is the cells written; Q-117: writing a
// coordinate costs that coordinate).
//
// v0.171.0 (Inbox I-374): a call wraps its argument as the context of the
// thunks it makes, and every thunk made under it took its own copy of that
// value. A copy of a record forgets its hashes, so each thunk's identity
// hashed the whole argument again — in the walk that looks for bottoms, once
// per field of the answer. Handing a record of N fields to `g: (p -> { a0…
// a{N-1} })` cost N times the argument: at N = 4000 the file evolves in 14 s
// and commits in 26 s; with a one-field argument, 0.19 s and 0.31 s.
//
// r1 — cost: for each way of calling, a file whose argument and answer have
//      3000 fields evolves and commits each in at most twice the time of the
//      same answer written out, plus 0.35 s, and reads what it read. An answer
//      whose fields are records is one of the ways: a thunk made while a field
//      is worked out shares the call's context too.
// r2 — what is read, refused and stored is what it was: arguments read by
//      name and by `$`, the same and different arguments, answers that are
//      functions, draws in the answer and in the argument, pipes, tables,
//      private fields, defaults, unions, bottoms, arguments written or grown
//      later, calls in frames, curried and nested calls, `$` outside a call,
//      a recipe reading its own `$` read under another call's `$`, and calls
//      written in later evolves of one session.
// r3 — roots: the r1 files at 60 fields keep their roots.
//
// Not here: N calls each handed one big argument still pay the argument per
// call (I-375); past the depth horizon (I-370); a sibling holding an effect
// read by bare name (I-373).
//
// The delivery may NOT edit this file. `rustfmt` must not touch it.

use std::fs;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

struct Ws {
    _scratch: nlang_interpreter::ScratchDir,
    root: std::path::PathBuf,
    ws: std::path::PathBuf,
}

impl Ws {
    fn new(tag: &str) -> Self {
        let scratch = nlang_interpreter::ScratchDir::new(&format!("callarg-{tag}"));
        let root = scratch.path().to_path_buf();
        let ws = root.join("ws");
        fs::create_dir_all(&ws).unwrap();
        Ws { _scratch: scratch, root, ws }
    }

    /// Run `oo` capped at 3 GB, killed after 150 s: (output, rc, seconds).
    fn oo(&self, args: &[&str]) -> (String, i32, f64) {
        let out_path = self.root.join("out.txt");
        let out = fs::File::create(&out_path).expect("output file");
        let err = out.try_clone().expect("output file");
        let mut child = Command::new("sh")
            .arg("-c")
            .arg("ulimit -v 3000000; exec \"$0\" \"$@\"")
            .arg(env!("CARGO_BIN_EXE_oo"))
            .args(args)
            .current_dir(&self.ws)
            .env("OO_IDENTITY", self.root.join("identity"))
            .env("OO_NODE_HOME", self.root.join("node-home"))
            .env_remove("OO_Q117_SHADOW")
            .env_remove("OO_Q170_SHADOW")
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err))
            .spawn()
            .expect("oo runs");
        let start = Instant::now();
        loop {
            if child.try_wait().expect("wait").is_some() {
                break;
            }
            if start.elapsed() > Duration::from_secs(150) {
                let _ = child.kill();
                let _ = child.wait();
                return ("DID NOT RETURN".into(), -1, start.elapsed().as_secs_f64());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let secs = start.elapsed().as_secs_f64();
        let status = child.wait().expect("wait");
        let text = String::from_utf8_lossy(&fs::read(&out_path).unwrap_or_default()).to_string();
        let rc = status.code().unwrap_or(-1);
        if text.contains("panicked") {
            return ("PANIC".into(), rc, secs);
        }
        if text.contains("stack overflow") || text.contains("memory allocation") || (rc != 0 && text.trim().is_empty()) {
            return ("CRASHED".into(), rc, secs);
        }
        (text, rc, secs)
    }

    fn read(&self, q: &str) -> String {
        let (o, _, _) = self.oo(&["eval", "--", q]);
        if o == "PANIC" { "PANIC".into() } else { squash(&o) }
    }

    fn write_files(&self, files: &[&str], n: &mut usize) -> Vec<String> {
        let mut args = vec!["evolve".to_string()];
        for src in files.iter() {
            let name = format!("f{n}.n");
            *n += 1;
            fs::write(self.ws.join(&name), format!("{src}\n")).unwrap();
            args.push(name);
        }
        args
    }

    fn evolve(&self, args: &[String]) -> String {
        let a: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (o, er, _) = self.oo(&a);
        if o == "PANIC" { "PANIC".into() } else { format!("e{er}") }
    }

    fn commit(&self) -> String {
        let (co, cr, _) = self.oo(&["commit", "-m", "c"]);
        if co == "PANIC" {
            return "PANIC".into();
        }
        let said = match co.find("Commit successful") {
            Some(i) => squash(&co[..i]),
            None => "no commit".into(),
        };
        format!("c{cr}[{said}]")
    }

    /// Each step: its files evolved together, then a commit.
    fn steps(&self, steps: &[Vec<&str>]) -> String {
        let mut st = Vec::new();
        let mut n = 0;
        for files in steps {
            let args = self.write_files(files, &mut n);
            st.push(format!("{}/{}", self.evolve(&args), self.commit()));
        }
        st.join(" ")
    }

    /// Each evolve: its files together; then one commit.
    fn session(&self, evolves: &[Vec<&str>]) -> String {
        let mut ev = Vec::new();
        let mut n = 0;
        for files in evolves {
            let args = self.write_files(files, &mut n);
            ev.push(self.evolve(&args));
        }
        format!("{} {}", ev.join("/"), self.commit())
    }

    /// The committed root's address, last 16 hex digits.
    fn root_tail(&self) -> String {
        let head = fs::read_to_string(self.ws.join(".oo").join("HEAD")).unwrap_or_default();
        let o = self.oo(&["inspect", head.trim()]).0;
        o.lines()
            .find(|l| l.contains("root:"))
            .and_then(|l| l.split_whitespace().last())
            .map(|r| r[r.len().saturating_sub(16)..].to_string())
            .unwrap_or_else(|| "-".into())
    }
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn print() -> bool {
    std::env::var_os("Q172_PRINT").is_some()
}

fn check(bad: &mut Vec<String>, label: &str, got: String, want: &str) {
    if got != want {
        bad.push(format!("{label}\n      got:  {got}\n      want: {want}"));
    }
}

fn report(bad: Vec<String>, of: usize) {
    assert!(bad.is_empty(), "{} of {} wrong:\n{}", bad.len(), of, bad.join("\n"));
}

/// Timed cells run one at a time: tests in this file run in parallel, and a
/// file weighed beside another is not weighed alone.
static WEIGH: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn each(n: usize, f: impl Fn(usize) -> String) -> String {
    (0..n).map(f).collect::<Vec<_>>().join(", ")
}

/// A file whose argument and answer have `n` fields: the source and what is read back.
fn shape(kind: &str, n: usize) -> (String, String) {
    let big = format!("r: {{ {} }}", each(n, |i| format!("k{i}: {i}")));
    let made = || format!("{{ {} }}", each(n, |i| format!("a{i}: {i} + 1")));
    let reads = || format!("{{ {} }}", each(n, |i| format!("a{i}: p.k{i} + 1")));
    let dollar = || format!("{{ {} }}", each(n, |i| format!("a{i}: $.k{i} + 1")));
    let last = format!("_.o.a{}", n - 1);
    let (lines, q): (Vec<String>, String) = match kind {
        "a call's record" => (vec![big, format!("g: (p -> {})", made()), "o: g r".into()], last),
        "a call's record reading its argument" => (vec![big, format!("g: (p -> {})", reads()), "o: g r".into()], last),
        "a call's record reading $" => (vec![big, format!("g: (p -> {})", dollar()), "o: g r".into()], last),
        "a call's record one deeper" => (vec![big, format!("g: (p -> {{ s: {} }})", made()), "o: g r".into()], format!("_.o.s.a{}", n - 1)),
        "a call's record spreading its argument" => (vec![big, format!("g: (p -> {{ ...p, {} }})", each(n, |i| format!("a{i}: {i} + 1"))), "o: g r".into()], last),
        "a function piped to" => (vec![big, format!("g: (p -> {})", made()), "o: r |> g".into()], last),
        "a function in a record" => (vec![big, format!("m: {{ f: (p -> {}) }}", made()), "o: m.f r".into()], last),
        "a call handing its argument on" => (vec![big, format!("h: (q -> {})", made()), "g: (p -> h p)".into(), "o: g r".into()], last),
        "a call's record of records" => (vec![big, format!("g: (p -> {{ {} }})", each(n, |i| format!("a{i}: {{ x: {i} + 1 }}"))), "o: g r".into()], format!("_.o.a{}.x", n - 1)),
        "the record written out" => (vec![big, format!("o: {}", made())], last),
        "the record written out, reading the argument" => (vec![big, format!("o: {{ {} }}", each(n, |i| format!("a{i}: r.k{i} + 1")))], last),
        "the record written out, one deeper" => (vec![big, format!("o: {{ s: {} }}", made())], format!("_.o.s.a{}", n - 1)),
        "the record written out, spreading the argument" => (vec![big, format!("o: {{ ...r, {} }}", each(n, |i| format!("a{i}: {i} + 1")))], last),
        "the records written out" => (vec![big, format!("o: {{ {} }}", each(n, |i| format!("a{i}: {{ x: {i} + 1 }}")))], format!("_.o.a{}.x", n - 1)),
        _ => unreachable!(),
    };
    (lines.join("\n") + "\n", q)
}

/// Evolve and commit one file: (rc of each, evolve and commit seconds, the reading).
fn weigh(kind: &str, n: usize) -> (String, f64, f64, String) {
    let w = Ws::new(&format!("w-{}", kind.replace(' ', "-").replace(',', "").replace('$', "d").replace('\'', "")));
    let (src, q) = shape(kind, n);
    fs::write(w.ws.join("f.n"), src).unwrap();
    let (_, er, te) = w.oo(&["evolve", "f.n"]);
    let (_, cr, tc) = w.oo(&["commit", "-m", "c"]);
    (format!("e{er}/c{cr}"), te, tc, w.read(&q))
}

const N: usize = 3000;

/// (shape, its control)
const PAIRS: &[(&str, &str)] = &[
    ("a call's record", "the record written out"),
    ("a call's record reading its argument", "the record written out, reading the argument"),
    ("a call's record reading $", "the record written out, reading the argument"),
    ("a call's record one deeper", "the record written out, one deeper"),
    ("a call's record spreading its argument", "the record written out, spreading the argument"),
    ("a function piped to", "the record written out"),
    ("a function in a record", "the record written out"),
    ("a call handing its argument on", "the record written out"),
    ("a call's record of records", "the records written out"),
];

#[test]
fn r1_what_a_call_makes_costs_its_fields_not_its_argument() {
    let _alone = WEIGH.lock().unwrap_or_else(|e| e.into_inner());
    let mut bad = Vec::new();
    let mut base = std::collections::HashMap::new();
    let mut n = 0;
    for (_, control) in PAIRS.iter() {
        if base.contains_key(control) {
            continue;
        }
        n += 1;
        let (st, te, tc, r) = weigh(control, N);
        if print() {
            println!("r1\t{control}\t{st} evolve {te:.2}s commit {tc:.2}s | {r}");
        }
        check(&mut bad, &format!("{control}, {N}"), format!("{st} | {r}"), &format!("e0/c0 | {N}"));
        base.insert(*control, (te, tc));
    }
    for (kind, control) in PAIRS.iter() {
        n += 1;
        let (be, bc) = base[control];
        let (st, te, tc, r) = weigh(kind, N);
        let within = |t: f64, b: f64| if t <= 2.0 * b + 0.35 { "within".to_string() } else { format!("{t:.2}s against {b:.2}s") };
        if print() {
            println!("r1\t{kind}\t{st} evolve {te:.2}s commit {tc:.2}s ({control}: {be:.2}s {bc:.2}s) | {r}");
        }
        let got = format!("{st} | {r} | evolve {} | commit {}", within(te, be), within(tc, bc));
        check(&mut bad, &format!("{kind}, {N}"), got, &format!("e0/c0 | {N} | evolve within | commit within"));
    }
    report(bad, n);
}

// (label, steps — each the files evolved together, then a commit; what
// evolve/commit said; the readings; the root, or "" for a cell with a draw)
type Cell = (&'static str, Vec<Vec<&'static str>>, &'static str, Vec<(&'static str, &'static str)>, &'static str);

const DRAW: &str = "~%Math./random ()";

fn cells() -> Vec<Cell> {
    vec![
        // The argument, read by name and by `$`.
        ("a call's record reading its argument by name and by $", vec![vec!["g: (p -> { a: p.x + 1, b: $.x + 2 })\no: g { x: 1 }"]], "e0/c0[]", vec![("_.o.a", "2"), ("_.o.b", "3"), ("_.o", "{ a: 2 b: 3 }")], "88389f3d6349d1f7"),
        ("two calls with different arguments", vec![vec!["g: (p -> { a: p.x })\no1: g { x: 1 }\no2: g { x: 2 }"]], "e0/c0[]", vec![("_.o1.a", "1"), ("_.o2.a", "2")], "ede64acb930172de"),
        ("two calls with the same argument", vec![vec!["r: { x: 5 }\ng: (p -> { a: p.x, b: $ })\no1: g r\no2: g r"]], "e0/c0[]", vec![("_.o1.a", "5"), ("_.o2.b", "{ x: 5 }"), ("_.o1 = _.o2", "#true")], "cf22f96929c9d2b4"),
        ("a call whose answer is a function over its argument", vec![vec!["g: (p -> (q -> p.x + q))\nh: g { x: 10 }\nk: h 1"]], "e0/c0[]", vec![("_.k", "11"), ("_.h 2", "12")], "7184d1fafdd0b291"),
        ("a call whose answer holds a function reading $", vec![vec!["g: (p -> { f: (q -> $.x + q) })\no: g { x: 10 }\nk: o.f 1"]], "e0/c0[]", vec![("_.k", "_"), ("_.o.f 2", "_")], "7d690ca43b5251bc"),
        // Effects.
        ("a draw in a call's record", vec![vec!["g: (p -> { d: DRAW, a: p.x })\no: g { x: 1 }\nk: o.d\nm: _.o.d"]], "e0/c0[]", vec![("_.o.a", "1"), ("_.k = _.m", "#true ;; %effect: #nondet")], ""), // AMENDED 2026-12-18 for Q-185 (ruling 6): a field read carries its own effect
        ("a draw in the argument, two calls", vec![vec!["r: { d: DRAW }\ng: (p -> { e: p.d })\no1: g r\no2: g r"]], "e0/c0[]", vec![("_.o1.e = _.o2.e", "#true ;; %effect: #nondet"), ("_.r.d = _.o1.e", "#true ;; %effect: #nondet")], ""),
        ("a draw in a call's record, two calls", vec![vec!["g: (p -> { d: DRAW })\no1: g { x: 1 }\no2: g { x: 1 }"]], "e0/c0[]", vec![("_.o1.d = _.o2.d", "#false ;; %effect: #nondet")], ""),
        // Pipes and tables.
        ("a pipe into a function reading $", vec![vec!["o: { x: 3 } |> (p -> { a: $.x + p.x })"]], "e0/c0[]", vec![("_.o.a", "6")], "1119bae3b1723772"),
        ("a pipe into a record reading $", vec![vec!["o: { x: 3 } |> { a: $.x }"]], "e0/c0[]", vec![("_.o", "{ a: 3 x: 3 }")], "8ef351c9858e32bd"), // Q-183: a record of several literals stores the whole record as the frame; was ccf244b438bf; AMENDED 2026-12-18 for Q-185 (the store form): was c250889735886dee
        ("a table branch reading $", vec![vec!["t: { @{ 1.. }: { a: $ + 1 } }\nk: t 5"]], "e0/c0[]", vec![("_.k", "{ a: 6 }")], "c09048da19f59d0e"),
        ("a table branch that is a function", vec![vec!["t: { @{ 4.. }: (x -> { a: x + 1 }) }\nk: t 5"]], "e0/c0[]", vec![("_.k", "{ a: 6 }")], "3d7356dfb700c1a0"),
        // What the argument holds.
        ("an argument with a private field", vec![vec!["g: (p -> { a: p.x })\nr: { ~h: 1, x: ~h + 1 }\no: g r"]], "e0/c0[]", vec![("_.o.a", "2"), ("_.r.~h", "_|_ ;; %cause: #private_access_violation")], "521572eed078e997"), // AMENDED 2026-12-18 for Q-185 (the store form): was dc02db3b2b4370a2
        ("an argument with a default", vec![vec!["g: (p -> { a: p.y, b: p.x })\nr: { x: 1, _: 9 }\no: g r"]], "e0/c0[]", vec![("_.o.a", "_"), ("_.o.b", "1")], "d48e1f26b5e1c294"),
        ("a union as the argument", vec![vec!["g: (p -> { a: p.x })\no: g ({ x: 1 } | { x: 2 })"]], "e0/c0[]", vec![("_.o.a", "1 | 2")], "1ea27c90bcdb5c54"),
        ("a bottom as the argument", vec![vec!["g: (p -> { a: p })\no: g (1 & 2)"]], "e0/c0[#conflict at o]", vec![("_.o.a", "_|_ ;; %cause: #conflict ;; Incompatible types: 1 vs 2")], "0383d4e492fb6dc9"), // AMENDED 2026-12-22 (Q-187 R-3, user): the definition is kept, was 8e7654bf8d5fc2b2
        ("an argument holding a reference", vec![vec!["z: 4\nr: { x: <<_.z>> }\ng: (p -> { a: p.x + 1 })\no: g r"]], "e0/c0[]", vec![("_.o.a", "5")], "478e57df5f54164c"), // AMENDED 2026-12-18 for Q-185 (the store form): was 71e3923c91daae4b
        // Written later.
        ("an argument written later", vec![vec!["g: (p -> { a: p.x })\no: g r"], vec!["r: { x: 4 }"]], "e0/c0[] e0/c0[]", vec![("_.o.a", "4")], "9249702563c8703c"),
        ("an argument grown later", vec![vec!["r: { x: 1 }\ng: (p -> { a: p.y })\no: g r"], vec!["r.y: 2"]], "e0/c0[] e0/c0[]", vec![("_.o.a", "2"), ("_.r", "{ x: 1 y: 2 }")], "466e43f326d1d5ba"),
        ("a call's record read in a later commit", vec![vec!["g: (p -> { a: p.x })\no: g { x: 6 }"], vec!["m: _.o.a + 1\nn: o.a + 2"]], "e0/c0[] e0/c0[]", vec![("_.m", "7"), ("_.n", "8")], "9d9b30374c68634d"),
        ("a call's record grown later", vec![vec!["g: (p -> { a: p.x })\no: g { x: 6 }"], vec!["o.b: 7"]], "e0/c0[] e0/c0[]", vec![("_.o", "{ a: 6 b: 7 }")], "f3246dff3c50cf0b"),
        // Where the call is.
        ("a call in a record frame", vec![vec!["s: { r: { x: 1 }, g: (p -> { a: p.x }), o: g r }"]], "e0/c0[]", vec![("_.s.o.a", "1")], "2889ee8f85a31e24"), // AMENDED 2026-12-18 for Q-185 (the store form): was d7ed968ba22c2c03
        ("a curried call", vec![vec!["g: (p -> (q -> { a: p.x + q }))\no: g { x: 1 } 2"]], "e0/c0[]", vec![("_.o.a", "3")], "458007b02c6bcad0"),
        ("a call inside a call's record", vec![vec!["h: (q -> q.x + 1)\ng: (p -> { a: h p, b: h $ })\no: g { x: 1 }"]], "e0/c0[]", vec![("_.o.a", "2"), ("_.o.b", "2")], "7ece63e59b1cb663"),
        ("a call handing $ on", vec![vec!["h: (q -> { a: q.x, b: $.x })\ng: (p -> h $)\no: g { x: 3 }"]], "e0/c0[]", vec![("_.o", "{ a: 3 b: 3 }")], "bd6f9e151ed60350"),
        ("a call's recipe reading $, read under another call", vec![vec!["g: (p -> { a: $.x + 10 })\no: g { x: 1 }\nh: (q -> o.a + q.x)\nk: h { x: 2 }"]], "e0/c0[]", vec![("_.k", "13")], "d2497af4a7de4b18"),
        ("$ outside a call", vec![vec!["k: $"]], "e0/c0[]", vec![("_.k", "_|_ ;; %cause: #no_context ;; free `$` observed without an enclosing evolution (P3)")], "bfe6474c686f8e87"),
        ("a call given its own answer", vec![vec!["g: (p -> { a: p.a })\no: g o"]], "e0/c0[#divergent at o]", vec![("_.o.a", "_|_ ;; %cause: #divergent")], "39d6565d84123428"),
        ("a call's record written twice", vec![vec!["g: (p -> { a: p.x })\no: g { x: 1 }\no: { b: 2 }"]], "e0/c0[]", vec![("_.o", "{ a: 1 b: 2 }")], "fdcd7f7c7f66bf04"),
    ]
}

#[test]
fn r2_what_a_call_reads_and_stores_is_what_it_was() {
    let mut bad = Vec::new();
    let mut n = 0;
    for (i, (label, steps, want_st, reads, root)) in cells().iter().enumerate() {
        n += 1;
        let w = Ws::new(&format!("r2-{i}"));
        let steps: Vec<Vec<String>> = steps.iter().map(|f| f.iter().map(|x| x.replace("DRAW", DRAW)).collect()).collect();
        let steps: Vec<Vec<&str>> = steps.iter().map(|f| f.iter().map(|x| x.as_str()).collect()).collect();
        let mut got = w.steps(&steps);
        let mut want = want_st.to_string();
        for (q, r) in reads.iter() {
            got.push_str(&format!(" | {q} => {}", w.read(q)));
            want.push_str(&format!(" | {q} => {r}"));
        }
        if !root.is_empty() {
            got.push_str(&format!(" | root {}", w.root_tail()));
            want.push_str(&format!(" | root {root}"));
        }
        if print() {
            println!("r2\t{label}\t{got}");
        }
        check(&mut bad, label, got, &want);
    }
    // Calls written in later evolves of one session (more evolves, then one commit).
    let s: Vec<(&str, Vec<Vec<&str>>, &str, Vec<(&str, &str)>)> = vec![
        ("a call, its argument in a later evolve", vec![vec!["g: (p -> { a: p.x, b: $.x })\no: g r"], vec!["r: { x: 5 }"]], "e0/e0 c0[]", vec![("_.o.a", "5"), ("_.o.b", "5")]),
        ("a call's record, a later evolve reads it", vec![vec!["g: (p -> { a: p.x })\no: g { x: 2 }"], vec!["m: o.a + 1"]], "e0/e0 c0[]", vec![("_.m", "3")]),
        ("a draw in the argument, a later evolve calls again", vec![vec!["r: { d: DRAW }\ng: (p -> { e: p.d })\no1: g r"], vec!["o2: g r"]], "e0/e0 c0[]", vec![("_.o1.e = _.o2.e", "#true ;; %effect: #nondet")]),
    ];
    for (i, (label, evolves, want_st, reads)) in s.iter().enumerate() {
        n += 1;
        let w = Ws::new(&format!("r2s-{i}"));
        let ev: Vec<Vec<String>> = evolves.iter().map(|f| f.iter().map(|x| x.replace("DRAW", DRAW)).collect()).collect();
        let ev: Vec<Vec<&str>> = ev.iter().map(|f| f.iter().map(|x| x.as_str()).collect()).collect();
        let mut got = w.session(&ev);
        let mut want = want_st.to_string();
        for (q, r) in reads.iter() {
            got.push_str(&format!(" | {q} => {}", w.read(q)));
            want.push_str(&format!(" | {q} => {r}"));
        }
        if print() {
            println!("r2\t{label}\t{got}");
        }
        check(&mut bad, label, got, &want);
    }
    report(bad, n);
}

#[test]
fn r3_files_of_calls_keep_their_roots() {
    let mut bad = Vec::new();
    let roots: &[(&str, &str)] = &[
        ("a call's record", "381ea1d17f49dac6"),
        ("a call's record reading its argument", "5f552f36fbc0a249"),
        ("a call's record reading $", "6832d96b2f06375e"),
        ("a call's record one deeper", "bca62c27b1f2ffb3"),
        ("a call's record spreading its argument", "f4e37ac37240bf11"),
        ("a function piped to", "155d81e98e85e6ae"),
        ("a function in a record", "f0e3de2972086734"),
        ("a call handing its argument on", "b1929566a7c41c7e"),
        ("a call's record of records", "4049c74355f8fc28"),
    ];
    for (kind, want) in roots.iter() {
        let w = Ws::new(&format!("r3-{}", kind.replace(' ', "-").replace('$', "d").replace('\'', "")));
        let (src, q) = shape(kind, 60);
        let src = src.trim_end().to_string();
        let st = w.steps(&[vec![src.as_str()]]);
        let got = format!("{st} | {} | {}", w.read(&q), w.root_tail());
        if print() {
            println!("r3\t{kind}\t{got}");
        }
        check(&mut bad, &format!("{kind}, 60"), got, &format!("e0/c0[] | 60 | {want}"));
    }
    report(bad, roots.len());
}
