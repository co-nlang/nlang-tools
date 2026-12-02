// Q-149 probe: a value written again is the value history holds.
//
// REAL_03 §6.6 and D84: a value's identity is the value; D110: identity is
// syntax — two functions written alike are one function, and only applying
// one is an event. SPEC_10 §2.3.1, the Q-126 clause (2): a written field is
// one value in one observation, its effect done once. The Q-092 and Q-105
// clauses: any grouping of the same writes gives one reading and one root.
// So writing again what HEAD already holds changes nothing: the evolve
// leaves the root as it is ("already in HEAD", as a pure function written
// again does), an application of it does its effect once, and the root is
// the root of writing it once. O61 (SPEC_08 §4.1): the effect a value
// carries is part of its identity; history spells it as the value's
// `%effect` field. The value written now carries it as its tag.
//
// v0.148.0 (Inbox I-335, I-014): a function whose effect history spells as
// that field is not the function written again. The meet keeps both, so its
// branch holds two bodies keyed by two digests and an application does both:
// `g: (s -> ~%Io./append_file ("a.log", s))` committed, written again and
// committed, then `q: { a: g "x" }` appends twice. Writing it again moves
// HEAD and the root. The same for a method of a record, a table, a closure
// that reads a sibling, a function reading the environment (I-014), and
// `oo eval '_.g "x"'`. A pure function written again is "already in HEAD".
//
// r1 — applied once: a function written again, however grouped and wherever
//      it lives, then applied. Bytes after each step and the reading.
// r2 — already held: writing it again is "already in HEAD"; the effect
//      record a user wrote with `%effect`, and pure values, as v0.148.0.
// r3 — `oo eval` of a stored function written again.
// g1 — roots and readings: written again is written once; two bodies over
//      two commits are two bodies in one file.
//
// Not here (named in the order): a function written twice in one file in a
// record (`q: { a: (f 1), f: … }` and `q: { f: … }`) stores two closure
// frames and another root, pure or not (a new Inbox row); a reader written
// later into a record holding a function is refused (the I-126 family); a
// write already in HEAD evolved again over a record holding effect answers
// (I-330).

use std::fs;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const G: &str = "g: (s -> ~%Io./append_file (\"a.log\", s))";
const F: &str = "(s -> ~%Io./append_file (\"a.log\", s))";
const Q: &str = "q: { a: g \"x\" }";
const T: &str = "#true ;; %effect: #io";

// A step is a file. It evolves and then commits ("e<rc>:<bytes>/c<rc>:<bytes>"),
// or, written "+…", only evolves ("e<rc>:<bytes>"). "{G}", "{F}" and "{Q}" in a
// step are the closure's definition, the closure, and its application.
// (label, steps, the reading, the steps' bytes, what the reading reads)
type Case = (&'static str, &'static [&'static str], &'static str, &'static str, &'static str);

// r1: applied once.
const APPLIED: &[Case] = &[
    ("written again after a commit", &["{G}", "{G}", "{Q}"], "_.q.a", "e0:0/c0:0 e0:0/c1:0 e0:0/c0:1", T),
    ("written again with its application", &["{G}", "{G}\n{Q}"], "_.q.a", "e0:0/c0:0 e0:0/c0:1", T),
    ("written again, evolved, then applied", &["{G}", "+{G}", "{Q}"], "_.q.a", "e0:0/c0:0 e0:0 e0:0/c0:1", T),
    ("written three times", &["{G}", "{G}", "{G}", "{Q}"], "_.q.a", "e0:0/c0:0 e0:0/c1:0 e0:0/c1:0 e0:0/c0:1", T),
    ("a method of a record written again", &["r: { f: {F} }", "r: { f: {F} }", "q: { a: _.r.f \"x\" }"], "_.q.a", "e0:0/c0:0 e0:0/c1:0 e0:0/c0:1", T),
    ("a method two deep written again (as v0.148.0)", &["p: { r: { f: {F} } }", "p: { r: { f: {F} } }", "q: { a: _.p.r.f \"x\" }"], "_.q.a", "e0:0/c0:0 e0:0/c1:0 e0:0/c0:1", T),
    ("a table written again", &["t: { @{ 0 }: ~%Io./append_file (\"a.log\", \"x\"), _: #false }", "t: { @{ 0 }: ~%Io./append_file (\"a.log\", \"x\"), _: #false }", "q: { a: t 0 }"], "_.q.a", "e0:0/c0:0 e0:0/c1:0 e0:0/c0:1", T),
    ("a closure that reads a sibling written again", &["p: \"a.log\"\nh: (s -> ~%Io./append_file (p, s))", "h: (s -> ~%Io./append_file (p, s))", "q: { a: h \"x\" }"], "_.q.a", "e0:0/c0:0 e0:0/c1:0 e0:0/c0:1", T),
    ("a function a call made, written again (as v0.148.0)", &["mk: (n -> (s -> ~%Io./append_file (\"a.log\", s)))\nh: mk 1", "h: mk 1", "q: { a: h \"x\" }"], "_.q.a", "e0:0/c0:0 e0:0/c1:0 e0:0/c0:1", T),
    ("a function in a list written again", &["l: [{F}]", "l: [{F}]","q: { a: _.l.0 \"x\" }"], "_.q.a", "e0:0/c0:0 e0:0/c1:0 e0:0/c0:1", T),
    // The other half.
    ("the whole file evolved again: its application is written twice (D51)", &["{G}\n{Q}", "{G}\n{Q}"], "_.q.a", "e0:0/c0:1 e0:1/c0:2", T),
    ("the whole file again with a new application: that one once", &["{G}\n{Q}", "{G}\n{Q}\nr: { a: g \"y\" }"], "_.r.a", "e0:0/c0:1 e0:1/c0:3", T),
    ("two bodies over two commits: both (as v0.148.0)", &["{G}", "g: (s -> ~%Io./append_file (\"a.log\", \"yy\"))", "{Q}"], "_.q.a", "e0:0/c0:0 e0:0/c0:0 e0:0/c0:3", T),
    ("written twice before a commit (as v0.148.0)", &["+{G}", "{G}", "{Q}"], "_.q.a", "e0:0 e0:0/c0:0 e0:0/c0:1", T),
    ("written twice in one file (as v0.148.0)", &["{G}\n{G}\n{Q}"], "_.q.a", "e0:0/c0:1", T),
];

// r2: already held. (label, steps, the steps' bytes) — the last commit prints "already in HEAD".
const HELD: &[(&str, &[&str], &str)] = &[
    ("a closure that appends", &["{G}", "{G}"], "e0:0/c0:0 e0:0/c1:0"),
    ("a function reading the environment (I-014; Q149_X=foo)", &["h: (n -> ~%Env.get \"Q149_X\")", "h: (n -> ~%Env.get \"Q149_X\")"], "e0:0/c0:0 e0:0/c1:0"),
    ("a method of a record", &["r: { f: {F} }", "r: { f: {F} }"], "e0:0/c0:0 e0:0/c1:0"),
    ("a record holding a closure and a value", &["r: { f: {F}, v: 1 }", "r: { f: {F}, v: 1 }"], "e0:0/c0:0 e0:0/c1:0"),
    ("a table", &["t: { @{ 0 }: ~%Io./append_file (\"a.log\", \"x\"), _: #false }", "t: { @{ 0 }: ~%Io./append_file (\"a.log\", \"x\"), _: #false }"], "e0:0/c0:0 e0:0/c1:0"),
    ("a closure written again beside a new pure name", &["{G}", "{G}\nk: 1"], "e0:0/c0:0 e0:0/c0:0"),
    // As v0.148.0.
    ("a pure function (as v0.148.0)", &["f: (x -> x + 1)", "f: (x -> x + 1)"], "e0:0/c0:0 e0:0/c1:0"),
    ("a record a user marked %effect: #io (as v0.148.0)", &["k: { %effect: #io, v: 1 }", "k: { %effect: #io, v: 1 }"], "e0:0/c0:0 e0:0/c1:0"),
    ("a record (as v0.148.0)", &["k: { v: 1 }", "k: { v: 1 }"], "e0:0/c0:0 e0:0/c1:0"),
];

// r3: oo eval after the steps. (label, steps, expression, bytes the expression adds, what it reads)
const EVAL: &[(&str, &[&str], &str, usize, &str)] = &[
    ("a closure written again, applied", &["{G}", "{G}"], "_.g \"x\"", 1, T),
    ("a method written again, applied", &["r: { f: {F} }", "r: { f: {F} }"], "_.r.f \"x\"", 1, T),
    ("a closure written once, applied (as v0.148.0)", &["{G}"], "_.g \"x\"", 1, T),
];

// g1: (label, steps, the reading); SAME names pairs whose roots and readings are one.
const SHAPES: &[(&str, &[&str], &str)] = &[
    ("g once, applied", &["{G}", "{Q}"], "_.q.a"),
    ("g again, applied", &["{G}", "{G}", "{Q}"], "_.q.a"),
    ("g again with its application", &["{G}", "{G}\n{Q}"], "_.q.a"),
    ("the whole file again", &["{G}\n{Q}", "{G}\n{Q}"], "_.q.a"),
    ("g once", &["{G}"], "_.g"),
    ("g again", &["{G}", "{G}"], "_.g"),
    ("g once, its effect", &["{G}"], "_.g.%effect"),
    ("g again, its effect", &["{G}", "{G}"], "_.g.%effect"),
    ("a method once", &["r: { f: {F} }", "q: { a: _.r.f \"x\" }"], "_.q.a"),
    ("a method again", &["r: { f: {F} }", "r: { f: {F} }", "q: { a: _.r.f \"x\" }"], "_.q.a"),
    ("a reader of a sibling once", &["p: \"a.log\"\nh: (s -> ~%Io./append_file (p, s))", "q: { a: h \"x\" }"], "_.q.a"),
    ("a reader of a sibling again", &["p: \"a.log\"\nh: (s -> ~%Io./append_file (p, s))", "h: (s -> ~%Io./append_file (p, s))", "q: { a: h \"x\" }"], "_.q.a"),
    ("an environment reader once", &["h: (n -> ~%Env.get \"Q149_X\")"], "_.h 1"),
    ("an environment reader again", &["h: (n -> ~%Env.get \"Q149_X\")", "h: (n -> ~%Env.get \"Q149_X\")"], "_.h 1"),
    ("two bodies in one file", &["{G}\ng: (s -> ~%Io./append_file (\"a.log\", \"yy\"))\n{Q}"], "_.q.a"),
    ("two bodies over two commits", &["{G}", "g: (s -> ~%Io./append_file (\"a.log\", \"yy\"))", "{Q}"], "_.q.a"),
];

const SAME: &[(&str, &str)] = &[
    ("g again, applied", "g once, applied"),
    ("g again with its application", "g once, applied"),
    ("the whole file again", "g once, applied"),
    ("g again", "g once"),
    ("g again, its effect", "g once, its effect"),
    ("a method again", "a method once"),
    ("a reader of a sibling again", "a reader of a sibling once"),
    ("an environment reader again", "an environment reader once"),
    ("two bodies over two commits", "two bodies in one file"),
];

struct Ws {
    _scratch: nlang_interpreter::ScratchDir,
    root: std::path::PathBuf,
    ws: std::path::PathBuf,
}

impl Ws {
    fn new(tag: &str) -> Self {
        let scratch = nlang_interpreter::ScratchDir::new(&format!("again-{tag}"));
        let root = scratch.path().to_path_buf();
        let ws = root.join("ws");
        fs::create_dir_all(&ws).unwrap();
        fs::write(ws.join("a.log"), "").unwrap();
        Ws { _scratch: scratch, root, ws }
    }

    /// Run `oo` capped at 3 GB, killed after 60 s: (output, rc). The output
    /// goes to a file, not a pipe.
    fn oo(&self, args: &[&str]) -> (String, i32) {
        let out_path = self.root.join("out.txt");
        let out = fs::File::create(&out_path).expect("output file");
        let err = out.try_clone().expect("output file");
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg("ulimit -v 3000000; exec \"$0\" \"$@\"")
            .arg(env!("CARGO_BIN_EXE_oo"))
            .args(args)
            .current_dir(&self.ws)
            .env("OO_IDENTITY", self.root.join("identity"))
            .env("OO_NODE_HOME", self.root.join("node-home"))
            .env_remove("OO_Q117_SHADOW")
            .env("Q149_X", "foo")
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err));
        let mut child = cmd.spawn().expect("oo runs");
        let start = Instant::now();
        loop {
            if child.try_wait().expect("wait").is_some() {
                break;
            }
            if start.elapsed() > Duration::from_secs(60) {
                let _ = child.kill();
                let _ = child.wait();
                return ("DID NOT RETURN".into(), -1);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let status = child.wait().expect("wait");
        let text = String::from_utf8_lossy(&fs::read(&out_path).unwrap_or_default()).to_string();
        let rc = status.code().unwrap_or(-1);
        if text.contains("panicked") {
            return ("PANIC".into(), rc);
        }
        if text.contains("stack overflow") || text.contains("memory allocation") || (rc != 0 && text.trim().is_empty()) {
            return ("CRASHED".into(), rc);
        }
        (text, rc)
    }

    fn file(&self, name: &str, src: &str) {
        fs::write(self.ws.join(name), format!("{src}\n")).unwrap();
    }

    /// Bytes the effects appended to `a.log`.
    fn bytes(&self) -> usize {
        fs::read(self.ws.join("a.log")).map(|b| b.len()).unwrap_or(0)
    }

    fn read(&self, q: &str) -> String {
        squash(&self.oo(&["eval", "--", q]).0)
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

    /// Each step evolved, and committed unless written "+…": the bytes after
    /// each, and what the last commit printed.
    fn steps(&self, steps: &[&str]) -> (String, String) {
        let mut out = Vec::new();
        let mut last = String::new();
        for (i, s) in steps.iter().enumerate() {
            let (only, s) = match s.strip_prefix('+') {
                Some(r) => (true, r),
                None => (false, *s),
            };
            let name = format!("s{i}.n");
            self.file(&name, &fill(s));
            let (_, er) = self.oo(&["evolve", &name]);
            let eb = self.bytes();
            if only {
                out.push(format!("e{er}:{eb}"));
                continue;
            }
            let (co, cr) = self.oo(&["commit", "-m", &format!("c{i}")]);
            let cb = self.bytes();
            last = co;
            out.push(format!("e{er}:{eb}/c{cr}:{cb}"));
        }
        (out.join(" "), last)
    }
}

fn fill(s: &str) -> String {
    s.replace("{G}", G).replace("{F}", F).replace("{Q}", Q)
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn check(bad: &mut Vec<String>, label: &str, got: String, want: &str) {
    if got != want {
        bad.push(format!("{label}\n      got:  {got}\n      want: {want}"));
    }
}

fn report(bad: Vec<String>, of: usize) {
    assert!(bad.is_empty(), "{} of {} wrong:\n{}", bad.len(), of, bad.join("\n"));
}

fn print() -> bool {
    std::env::var_os("Q149_PRINT").is_some()
}

/// The bytes after the last step, from "…:<bytes>".
fn last(st: &str) -> usize {
    st.rsplit(':').next().and_then(|b| b.parse().ok()).unwrap_or(0)
}

// ── r1 ── applied once ──

#[test]
fn r1_a_function_written_again_is_applied_once() {
    let mut bad = Vec::new();
    for (i, (label, steps, q, want_steps, want)) in APPLIED.iter().enumerate() {
        let w = Ws::new(&format!("r1-{i}"));
        let (st, _) = w.steps(steps);
        let x = w.read(q);
        let got = format!("{st} | read adds {} | {x}", w.bytes() - last(&st));
        if print() {
            println!("R1\t{label}\t{got}");
        }
        check(&mut bad, &format!("{label}: each step | bytes the reading adds | {q}"), got, &format!("{want_steps} | read adds 0 | {want}"));
    }
    report(bad, APPLIED.len());
}

// ── r2 ── already held ──

#[test]
fn r2_writing_again_what_head_holds_is_already_in_head() {
    let mut bad = Vec::new();
    for (i, (label, steps, want_steps)) in HELD.iter().enumerate() {
        let w = Ws::new(&format!("r2-{i}"));
        let (st, said) = w.steps(steps);
        let held = want_steps.rsplit(' ').next().map_or(false, |l| l.contains("/c1:"));
        let got = format!("{st} | already in HEAD: {}", said.contains("already in HEAD"));
        if print() {
            println!("R2\t{label}\t{got}");
        }
        check(&mut bad, &format!("{label}: each step | the last commit"), got, &format!("{want_steps} | already in HEAD: {held}"));
    }
    report(bad, HELD.len());
}

// ── r3 ── oo eval ──

#[test]
fn r3_oo_eval_of_a_function_written_again() {
    let mut bad = Vec::new();
    for (i, (label, steps, e, want_bytes, want)) in EVAL.iter().enumerate() {
        let w = Ws::new(&format!("r3-{i}"));
        let (st, _) = w.steps(steps);
        let before = w.bytes();
        let x = w.read(e);
        let got = format!("bytes {} | {x}", w.bytes() - before);
        if print() {
            println!("R3\t{label}\t{st} | {got}");
        }
        check(&mut bad, &format!("{label}: bytes the expression adds | the reading"), got, &format!("bytes {want_bytes} | {want}"));
    }
    report(bad, EVAL.len());
}

// ── g1 ── roots and readings ──

#[test]
fn g1_written_again_is_written_once() {
    let mut got = Vec::new();
    for (n, (label, steps, q)) in SHAPES.iter().enumerate() {
        let w = Ws::new(&format!("g1-{n}"));
        let (st, _) = w.steps(steps);
        got.push((label.to_string(), format!("{st} | {} | {}", w.root_tail(), w.read(q))));
    }
    if print() {
        for (l, g) in &got {
            println!("G1\t{l}\t{g}");
        }
    }
    let mut bad = Vec::new();
    for (l, g) in &got {
        if !g.split(" | ").next().unwrap_or("").split(' ').all(|s| s.starts_with("e0:")) {
            bad.push(format!("{l}: an evolve was refused\n      got:  {g}"));
        }
    }
    let root = |l: &str| got.iter().find(|(x, _)| x == l).map(|(_, g)| g.split(" | ").nth(1).unwrap_or("").to_string()).unwrap_or_default();
    let read = |l: &str| got.iter().find(|(x, _)| x == l).map(|(_, g)| g.split(" | ").nth(2).unwrap_or("").to_string()).unwrap_or_default();
    for (a, b) in SAME {
        check(&mut bad, &format!("the root and reading of \"{a}\" are those of \"{b}\""), format!("{} | {}", root(a), read(a)), &format!("{} | {}", root(b), read(b)));
    }
    report(bad, got.len() + SAME.len());
}
