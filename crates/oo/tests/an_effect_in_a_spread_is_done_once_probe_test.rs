// Q-145 probe: an effect written once in a spread is done once.
//
// SPEC_10 §2.3.1, the Q-126 clause, item 2: in one observation (a commit is
// one) a written field is one value — read by bare name, path, sibling,
// alias, meet, the body of a function or table, or `|>`, however often and
// in whatever order, its effect is done once and every reader reads that
// answer. Item 1 names a spread among the places an effect may sit. Item 3
// (D109): two applications, or two records written alike, are two.
//
// v0.144.0 (since at least v0.142.0, Inbox I-326): `q: { ...{ a: g "x" },
// m: a }` commits 2 bytes. The answer an effect gave is kept, for the rest of
// the observation, on the frame the field was found on; a field a spread
// brings in is found on its holder (`m` reads `a` in `q`) but written in its
// source, so the commit's walk forcing `q.a` itself looks on the source's
// frame, finds nothing, and does the effect again. Without the spread, or
// with the field read first by a path from outside, it is done once. The
// stored root is the same as the record written without the spread.
//
// r1 — each effect is done once in the commit: readers by name, by `^`-free
//      path, through an alias, in a list, an arrow; the source a literal, a
//      name, a call; nested, in a list, in a function body; two spreads.
//      Guards: two written alike, two applications (D109), and the shapes
//      v0.144.0 already does once.
// r2 — one value: `random` through the spread reads one answer.
// g1 — roots and readings: a record with a spread and a reader has the root
//      of the same record written without the spread.

use std::fs;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const GA: &str = "g: (s -> ~%Io./append_file (\"a.log\", s))";

// (label, written first, written in a second commit or "", pinned in a third or "", the reading, bytes the commits append)
type Case = (&'static str, &'static str, &'static str, &'static str, &'static str, usize);

// r1: the effects are done by the commit, once each, and reading does none.
const ONCE: &[Case] = &[
    ("a sibling reads it", "q: { ...{ a: g \"x\" }, m: a }", "", "", "_.q.m", 1),
    ("two siblings read it", "q: { ...{ a: g \"x\" }, m: a, n: a }", "", "", "[_.q.m, _.q.n]", 1),
    ("an arrow reads it", "q: { ...{ a: g \"x\" }, t: (y -> a) }", "", "", "_.q.t 1", 1),
    ("a list field reads it twice", "q: { ...{ a: g \"x\" }, l: [a, a] }", "", "", "_.q.l", 1),
    ("read through an alias", "q: { ...{ a: g \"x\" }, b: a, m: b }", "", "", "_.q.m", 1),
    ("two effect fields in the source", "q: { ...{ a: g \"x\", b: g \"y\" }, m: a }", "", "", "_.q.m", 2),
    ("two spreads", "q: { ...{ a: g \"x\" }, ...{ b: g \"y\" }, m: [a, b] }", "", "", "_.q.m", 2),
    ("a spread of a spread", "q: { ...{ ...{ a: g \"x\" } }, m: a }", "", "", "_.q.m", 1),
    ("the holder two deep", "p: { q: { ...{ a: g \"x\" }, m: a } }", "", "", "_.p.q.m", 1),
    ("the holder in a list", "l: [{ ...{ a: g \"x\" }, m: a }]", "", "", "_.l.0.m", 1),
    ("a named source", "s: { a: g \"x\" }\nq: { ...s, m: a }", "", "", "_.q.m", 1),
    ("a named source, two holders", "s: { a: g \"x\" }\nq1: { ...s, m: a }\nq2: { ...s, n: a }", "", "", "[_.q1.m, _.q2.n]", 1),
    ("a source a call makes", "mk: (s -> { a: g s })\nq: { ...(mk \"x\"), m: a }", "", "", "_.q.m", 1),
    ("a spread in a function body, two inputs", "f: (x -> { ...{ a: g x }, m: a })\nl: [f \"1\", f \"2\"]", "", "", "_.l", 2),
    ("a spread in a function body, one input twice", "f: (x -> { ...{ a: g x }, m: a })\nl: [f \"1\", f \"1\"]", "", "", "_.l", 2),
    ("read again from outside", "q: { ...{ a: g \"x\" }, m: a }\nk: q.m", "", "", "_.k", 1),
    ("two holders written alike (D109: two)", "q1: { ...{ a: g \"x\" }, m: a }\nq2: { ...{ a: g \"x\" }, m: a }", "", "", "[_.q1.m, _.q2.m]", 2),
    ("the source field pinned", "q: { ...{ a: g \"x\" }, m: a }", "", "q.a: 7", "_.q", 1),
    ("no reader (as v0.144.0)", "q: { ...{ a: g \"x\" } }", "", "", "_.q.a", 1),
    ("read first by a path from outside (as v0.144.0)", "q: { ...{ a: g \"x\" }, m: a }\nk: q.a", "", "", "_.k", 1),
    ("the source reads its own field (as v0.144.0)", "q: { ...{ a: g \"x\", b: a }, m: b }", "", "", "_.q.m", 1),
    ("the field met by a literal (as v0.144.0)", "q: { ...{ a: g \"x\" }, a: #true, m: a }", "", "", "_.q.m", 1),
    ("a spread on the root (as v0.144.0)", "...{ a: g \"x\" }\nm: a", "", "", "_.m", 1),
    ("a spread on the root, read in a record (as v0.144.0)", "...{ a: g \"x\" }\nq: { m: a }", "", "", "_.q.m", 1),
    ("a named source and its holder read by path (as v0.144.0)", "s: { a: g \"x\" }\nq: { ...s }\nk: [s.a, q.a]", "", "", "_.k", 1),
    ("a source a call makes, no reader (as v0.144.0)", "mk: (s -> { a: g s })\nq: { ...(mk \"x\") }", "", "", "_.q.a", 1),
    ("no spread (as v0.144.0)", "q: { a: g \"x\", m: a }", "", "", "_.q.m", 1),
    ("no spread, two written alike (as v0.144.0)", "q1: { a: g \"x\", m: a }\nq2: { a: g \"x\", m: a }", "", "", "[_.q1.m, _.q2.m]", 2),
    ("no spread, a function body, one input twice (as v0.144.0)", "f: (x -> { a: g x, m: a })\nl: [f \"1\", f \"1\"]", "", "", "_.l", 2),
];

// r2: (label, written, the reading, what it reads)
const ONE: &[(&str, &str, &str, &str)] = &[
    ("random, a sibling", "q: { ...{ a: ~%Math./random () }, m: a, e: a = m }", "_.q.e", "#true ;; %effect: #nondet"),
    ("random, a named source", "s: { a: ~%Math./random () }\nq: { ...s, m: a }\ne: s.a = q.m", "_.e", "#true ;; %effect: #nondet"),
    ("random, a function body", "f: (x -> { ...{ a: ~%Math./random () }, m: a, e: a = m })\nk: (f 1).e", "_.k", "#true ;; %effect: #nondet"),
];

// g1: (label, written, the reading); every one written with g
const SHAPES: &[(&str, &str, &str)] = &[
    ("a sibling reads it", "q: { ...{ a: g \"x\" }, m: a }", "_.q"),
    ("the same written without the spread", "q: { a: g \"x\", m: a }", "_.q"),
    ("a named source", "s: { a: g \"x\" }\nq: { ...s, m: a }", "_.q"),
    ("a source a call makes", "mk: (s -> { a: g s })\nq: { ...(mk \"x\"), m: a }", "_.q"),
    ("a spread in a function body, two inputs", "f: (x -> { ...{ a: g x }, m: a })\nl: [f \"1\", f \"2\"]", "_.l"),
    ("two spreads", "q: { ...{ a: g \"x\" }, ...{ b: g \"y\" }, m: [a, b] }", "_.q.m"),
];

// g1: what the reference answers (measured).
const WANT_G1: &[(&str, &str)] = &[
    ("a sibling reads it", r#"0 0 | 1 | 0eca3c3147ef594d | _.q={ %effect: #io a: #true ;; %effect: #io m: #true ;; %effect: #io } ;; %effect: #io"#),
    ("the same written without the spread", r#"0 0 | 1 | e4b261dd75647dbf | _.q={ %effect: #io a: #true ;; %effect: #io m: #true ;; %effect: #io } ;; %effect: #io"#), // AMENDED 2026-12-18 for Q-185 (ruling 7): a spread literal and the same fields written in place are two writings, two roots; was 0eca3c3147ef594d
    ("a named source", r#"0 0 | 1 | 1c5d1a905d516787 | _.q={ %effect: #io a: #true ;; %effect: #io m: #true ;; %effect: #io } ;; %effect: #io"#), // AMENDED 2026-12-18 for Q-185 (the store form): was dd20d81d34a208bf
    ("a source a call makes", r#"0 0 | 1 | dfffc501552e2862 | _.q={ %effect: #io a: #true ;; %effect: #io m: #true ;; %effect: #io } ;; %effect: #io"#),
    ("a spread in a function body, two inputs", r#"0 0 | 2 | c17a712310c9bfbd | _.l=[{ %effect: #io a: #true ;; %effect: #io m: #true ;; %effect: #io } ;; %effect: #io, { %effect: #io a: #true ;; %effect: #io m: #true ;; %effect: #io } ;; %effect: #io]"#),
    ("two spreads", r#"0 0 | 2 | f54c9d858ffa6690 | _.q.m=[#true ;; %effect: #io, #true ;; %effect: #io]"#),
];

struct Ws {
    _scratch: nlang_interpreter::ScratchDir,
    root: std::path::PathBuf,
    ws: std::path::PathBuf,
}

impl Ws {
    fn new(tag: &str) -> Self {
        let scratch = nlang_interpreter::ScratchDir::new(&format!("spread-{tag}"));
        let root = scratch.path().to_path_buf();
        let ws = root.join("ws");
        fs::create_dir_all(&ws).unwrap();
        fs::write(ws.join("a.log"), "").unwrap();
        Ws { _scratch: scratch, root, ws }
    }

    /// Run `oo` capped at 3 GB, killed after `kill`: (output, rc). The
    /// output goes to a file, not a pipe.
    fn oo(&self, args: &[&str], kill: Duration) -> (String, i32) {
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
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err));
        let mut child = cmd.spawn().expect("oo runs");
        let start = Instant::now();
        loop {
            if child.try_wait().expect("wait").is_some() {
                break;
            }
            if start.elapsed() > kill {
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

    fn run(&self, args: &[&str]) -> i32 {
        self.oo(args, Duration::from_secs(60)).1
    }

    fn file(&self, name: &str, src: &str) {
        fs::write(self.ws.join(name), format!("{src}\n")).unwrap();
    }

    /// Bytes an effect appended to `a.log`.
    fn bytes(&self) -> usize {
        fs::read(self.ws.join("a.log")).map(|b| b.len()).unwrap_or(0)
    }

    fn read(&self, q: &str) -> String {
        squash(&self.oo(&["eval", "--", q], Duration::from_secs(60)).0)
    }

    /// The committed root's address, last 16 hex digits.
    fn root_tail(&self) -> String {
        let head = fs::read_to_string(self.ws.join(".oo").join("HEAD")).unwrap_or_default();
        let o = self.oo(&["inspect", head.trim()], Duration::from_secs(60)).0;
        o.lines()
            .find(|l| l.contains("root:"))
            .and_then(|l| l.split_whitespace().last())
            .map(|r| r[r.len().saturating_sub(16)..].to_string())
            .unwrap_or_else(|| "-".into())
    }

    /// Evolve and commit `first`; then `second` the same way, and `pin` by a
    /// pin. The rc of each step.
    fn commits(&self, first: &str, second: &str, pin: &str) -> String {
        self.file("f.n", first);
        let mut rcs = vec![self.run(&["evolve", "f.n"]), self.run(&["commit", "-m", "a"])];
        if !second.is_empty() {
            self.file("p.n", second);
            rcs.push(self.run(&["evolve", "p.n"]));
            rcs.push(self.run(&["commit", "-m", "b"]));
        }
        if !pin.is_empty() {
            self.file("q.n", pin);
            rcs.push(self.run(&["evolve", "--pin", "--grant", "pin", "q.n"]));
            rcs.push(self.run(&["commit", "-m", "c", "--grant", "pin"]));
        }
        rcs.iter().map(|r| r.to_string()).collect::<Vec<_>>().join(" ")
    }
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn zeros(second: &str, pin: &str) -> String {
    let n = 2 + if second.is_empty() { 0 } else { 2 } + if pin.is_empty() { 0 } else { 2 };
    vec!["0"; n].join(" ")
}

fn check(bad: &mut Vec<String>, label: &str, got: String, want: &str) {
    if got != want {
        bad.push(format!("{label}\n      got:  {got}\n      want: {want}"));
    }
}

fn report(bad: Vec<String>, of: usize) {
    assert!(bad.is_empty(), "{} of {} wrong:\n{}", bad.len(), of, bad.join("\n"));
}

// ── r1 ── each effect is done once ──

#[test]
fn r1_an_effect_in_a_spread_is_done_once() {
    let mut bad = Vec::new();
    for (i, (label, first, second, pin, q, want)) in ONCE.iter().enumerate() {
        let w = Ws::new(&format!("r1-{i}"));
        let rcs = w.commits(&format!("{GA}\n{first}"), second, pin);
        let c = w.bytes();
        let _ = w.read(q);
        let r1 = w.bytes();
        let _ = w.read(q);
        let r2 = w.bytes();
        check(&mut bad, &format!("{label}: rc of each step | bytes after the commits, after reading {q} once, twice"),
            format!("{rcs} | {c} {r1} {r2}"), &format!("{} | {want} {want} {want}", zeros(second, pin)));
    }
    report(bad, ONCE.len());
}

// ── r2 ── one value ──

#[test]
fn r2_a_field_a_spread_brings_in_is_one_value() {
    let mut bad = Vec::new();
    for (i, (label, src, q, want)) in ONE.iter().enumerate() {
        let w = Ws::new(&format!("r2-{i}"));
        let rcs = w.commits(src, "", "");
        let got = format!("{rcs} | {}", w.read(q));
        if std::env::var_os("Q145_PRINT").is_some() {
            println!("R2\t{label}\t{got}");
        }
        check(&mut bad, &format!("{label}: rc of each step | {q}"), got, &format!("0 0 | {want}"));
    }
    report(bad, ONE.len());
}

// ── g1 ── roots and readings ──

fn g1_lines() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (n, (label, src, q)) in SHAPES.iter().enumerate() {
        let w = Ws::new(&format!("g1-{n}"));
        let rcs = w.commits(&format!("{GA}\n{src}"), "", "");
        out.push((label.to_string(), format!("{rcs} | {} | {} | {q}={}", w.bytes(), w.root_tail(), w.read(q))));
    }
    out
}

#[test]
fn g1_what_is_stored_and_read() {
    let got = g1_lines();
    if std::env::var_os("Q145_PRINT").is_some() {
        for (l, g) in &got {
            println!("G1\t{l}\t{g}");
        }
    }
    let mut bad = Vec::new();
    for (label, g) in &got {
        match WANT_G1.iter().find(|(l, _)| l == label) {
            Some((_, want)) => check(&mut bad, label, g.clone(), want),
            None => bad.push(format!("{label}: no expectation\n      got:  {g}")),
        }
    }
    // AMENDED 2026-12-18 for Q-185 (ruling 7): a spread literal has its own lexical scope, so a
    // record with a spread and a reader and the same fields written in place are two writings and
    // two roots (was: the same root). The readings above stay the same.
    let root = |l: &str| got.iter().find(|(x, _)| x == l).map(|(_, g)| g.split(" | ").nth(2).unwrap_or("").to_string());
    check(&mut bad, "the root with the spread is not the root without it", (root("a sibling reads it").unwrap_or_default()
        != root("the same written without the spread").unwrap_or_default()).to_string(), "true");
    report(bad, got.len() + 1);
}
