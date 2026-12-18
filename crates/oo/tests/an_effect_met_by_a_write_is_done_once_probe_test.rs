// Q-147 probe: an effect field met by another write is done once; the universe's bookkeeping does none.
//
// SPEC_10 §2.3.1, the Q-126 clause: (1) when the universe forces a value for
// its own bookkeeping (is it ⊥, does it keep its recipe, does it read the
// universe) it does not observe — an effect builtin answers `_`; the Q-120
// addendum names judging whether a write clashes as bookkeeping; (2) in one
// observation a written field is one value, its effect done once; (3) two
// writes written alike are two. D129 (乙): the working set is lazy, the
// commit observes. The Q-092 clause: a recipe met by a write keeps both
// sides. D135 (2026-11-30, 甲): a clash that only the effect can tell is not
// judged at evolve; the commit observes the field once and, meeting ⊥, stops
// and reports at the coordinate (§8). A clash evolve can read without an
// effect is still refused there (D110).
//
// v0.146.0 (Inbox I-328, I-332): where two writes meet at a coordinate that
// holds an effect field, the evolve's collision check forces both sides'
// full answers and so does the effect; the commit, another process, does it
// again. `q: { a: g "x", b: 1 }` and `q: { m: 5 }` in one file write 2 bytes
// (1 written at once); a new effect field written later into a record, 2
// (the at-once write 1). A write that brings an effect field and reads the
// universe — `q: { c: g "y", m: b }` into a committed `q: { b: 1 }` — does
// the effect and is then refused (the effect done, nothing committed). Under
// the check's forcing, a staging meet that eats an effect recipe was hidden:
// `k: g "x"` and `k: #true` in one file stored `k: #true`.
//
// r1 — counts: bytes after each evolve and commit; the reading.
// r2 — a write refused at evolve does no effect.
// r3 — D135: a clash only the effect can tell is reported at commit.
// r4 — I-332: a later write that brings an effect and reads the universe is
//      taken; its reading is the one of the two writes in one file.
// g1 — roots: written later, in one file, and at once where Q-092 says so.
// r5 — R-1: the same, however the effect field is written. The first
//      delivery (= the reference dba3877) kept a field written with a
//      closure (`g "x"`) and did, at evolve, one written as a builtin
//      called in place, a lambda applied in place, a method of its own
//      record, or a builtin in a list or record: a walk deciding whether a
//      side reads the universe, and the meet of a recipe whose label does
//      not say it does an effect, forced it outside bookkeeping.

use std::fs;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const GA: &str = "g: (s -> ~%Io./append_file (\"a.log\", s))";

// A step is a file evolved and committed; the first is written after GA.
// (label, steps, the reading, "e<rc>:<bytes>/c<rc>:<bytes>" for each step, what the reading reads)
type Case = (&'static str, &'static [&'static str], &'static str, &'static str, &'static str);

// r1: counts.
const COUNT: &[Case] = &[
    ("one file: an effect record and a field that reads nothing", &["q: { a: g \"x\", b: 1 }\nq: { m: 5 }"], "_.q.m", "e0:0/c0:1", "5"), // AMENDED 2026-12-18 for Q-185 (ruling 6): a field read carries its own effect
    ("one file, the other order", &["q: { m: 5 }\nq: { a: g \"x\", b: 1 }"], "_.q.m", "e0:0/c0:1", "5"), // AMENDED 2026-12-18 for Q-185 (ruling 6): a field read carries its own effect
    ("one file: a reader of the effect field", &["q: { a: g \"x\", b: 1 }\nq: { m: a }"], "_.q.m", "e0:0/c0:1", "#true ;; %effect: #io"),
    ("a new effect field written later", &["q: { a: g \"x\", b: 1 }", "q: { c: g \"y\" }"], "_.q.c", "e0:0/c0:1 e0:1/c0:2", "#true ;; %effect: #io"),
    ("a new effect field written later into a pure record", &["q: { b: 1 }", "q: { c: g \"y\" }"], "_.q.c", "e0:0/c0:0 e0:0/c0:1", "#true ;; %effect: #io"),
    ("one file: a pure record, then an effect field", &["q: { b: 1 }\nq: { c: g \"y\" }"], "_.q.c", "e0:0/c0:1", "#true ;; %effect: #io"),
    ("one file: the effect field a spread brings", &["q: { ...{ a: g \"x\" }, b: 1 }\nq: { m: 5 }"], "_.q.m", "e0:0/c0:1", "5"), // AMENDED 2026-12-18 for Q-185 (ruling 6): a field read carries its own effect
    ("one file: the record two deep", &["p: { q: { a: g \"x\" } }\np: { q: { m: 5 } }"], "_.p.q.m", "e0:0/c0:1", "5"), // AMENDED 2026-12-18 for Q-185 (ruling 6): a field read carries its own effect
    ("one file: the record in a list", &["l: [{ a: g \"x\" }]\nl: [{ m: 5 }]"], "_.l.0.m", "e0:0/c0:1", "5"), // AMENDED 2026-12-18 for Q-185 (ruling 6): a field read carries its own effect
    ("one file: a name at the root, written twice, one write of the effect (as v0.146.0; a meet that eats the recipe loses it)", &["k: g \"x\"\nk: #true"], "_.k", "e0:1/c0:1", "#true ;; %effect: #io"),
    ("one file: a list at the root, written twice (one write of the effect; v0.146.0 drops its mark)", &["k: [g \"x\"]\nk: [#true]"], "_.k", "e0:1/c0:1", "[#true ;; %effect: #io]"),
    ("one file: a list at the root that reads a name, written twice", &["z: \"x\"\nk: [g z]\nk: [#true]"], "_.k", "e0:1/c0:1", "[#true ;; %effect: #io]"),
    ("written at once (as v0.146.0)", &["q: { a: g \"x\", b: 1, m: 5 }"], "_.q.m", "e0:0/c0:1", "5"), // AMENDED 2026-12-18 for Q-185 (ruling 6): a field read carries its own effect
    ("a field that reads nothing written later (as v0.146.0)", &["q: { a: g \"x\", b: 1 }", "q: { m: 5 }"], "_.q.m", "e0:0/c0:1 e0:1/c0:1", "5"), // AMENDED 2026-12-18 for Q-185 (ruling 6): a field read carries its own effect
    ("a name at the root (as v0.146.0)", &["k: g \"x\""], "_.k", "e0:1/c0:1", "#true ;; %effect: #io"),
    ("a name at the root written twice alike, two writes (as v0.146.0)", &["k: g \"x\"\nk: g \"x\""], "_.k", "e0:2/c0:2", "#true ;; %effect: #io"),
    ("two alike in a list (as v0.146.0)", &["l: [g \"x\", g \"x\"]"], "_.l", "e0:2/c0:2", "[#true ;; %effect: #io, #true ;; %effect: #io]"),
];

// r2: refused at evolve, by name, and no effect done. (label, steps, the coordinate named, steps as in Case)
const REFUSED: &[(&str, &[&str], &str, &str)] = &[
    ("one file: a pure field of an effect record clashes", &["q: { a: g \"x\", b: 1 }\nq: { b: 2 }"], "q.b", "e1:0/c1:0"),
    ("one file: a pure field of a nested effect record clashes", &["p: { q: { a: g \"x\", b: 1 } }\np: { q: { b: 2 } }"], "p.q.b", "e1:0/c1:0"),
    ("later: a pure field clashes (as v0.146.0)", &["q: { a: g \"x\", b: 1 }", "q: { b: 2 }"], "q.b", "e0:0/c0:1 e1:1/c1:1"),
    ("later: the stored effect answer clashes (as v0.146.0)", &["q: { a: g \"x\" }", "q: { a: 5 }"], "q.a", "e0:0/c0:1 e1:1/c1:1"),
    ("one file: a name at the root clashes, observed at evolve (as v0.146.0)", &["k: g \"x\"\nk: 5"], "k", "e1:1/c1:1"),
    ("one file: a list at the root clashes, observed at evolve (as v0.146.0)", &["k: [g \"x\"]\nk: [5]"], "k.0", "e1:1/c1:1"),
];

// r3: D135. (label, steps, the coordinate the commit reports, steps as in Case, the reading)
const AT_COMMIT: &[(&str, &[&str], &str, &str, &str)] = &[
    ("one file: the effect field clashes with a value", &["q: { a: g \"x\" }\nq: { a: 5 }"], "q.a", "e0:0/c0:1", "_|_ ;; %cause: #conflict"),
    ("one file: the effect field clashes with #false", &["q: { a: g \"x\" }\nq: { a: #false }"], "q.a", "e0:0/c0:1", "_|_ ;; %cause: #conflict"),
    ("one file: its reader clashes", &["q: { a: g \"x\", m: a }\nq: { m: #false }"], "q.m", "e0:0/c0:1", "_|_ ;; %cause: #conflict"),
];

// r4: I-332. (label, steps, the reading, steps as in Case, what the reading reads)
const TAKEN: &[Case] = &[
    ("a pure sibling, later", &["z: 5\nq: { b: 1 }", "q: { c: g \"y\", m: b }"], "_.q.m", "e0:0/c0:0 e0:0/c0:1", "1"),
    ("a pure sibling, one file", &["z: 5\nq: { b: 1 }\nq: { c: g \"y\", m: b }"], "_.q.m", "e0:0/c0:1", "1"),
    ("a name at the root, later", &["z: 5\nq: { b: 1 }", "q: { c: g \"y\", m: z }"], "_.q.m", "e0:0/c0:0 e0:0/c0:1", "5"),
    ("a reference, later", &["z: 5\nq: { b: 1 }", "q: { c: g \"y\", m: <<z>> }"], "_.q.m", "e0:0/c0:0 e0:0/c0:1", "5"),
    ("the new effect field and a pure one, later", &["z: 5\nq: { b: 1 }", "q: { c: g \"y\", m: [b, c] }"], "_.q.m", "e0:0/c0:0 e0:0/c0:1", "[1, #true ;; %effect: #io]"),
    ("the stored effect answer, later", &["q: { a: g \"x\", b: 1 }", "q: { c: g \"y\", m: a }"], "_.q.m", "e0:0/c0:1 e0:1/c0:2", "#true ;; %effect: #io"),
    ("written at once (as v0.146.0)", &["z: 5\nq: { b: 1, c: g \"y\", m: b }"], "_.q.m", "e0:0/c0:1", "1"),
];

// r5: (label, steps, the reading, steps as in Case, the coordinate the evolve or commit names ("" none), what the reading reads)
const AP: &str = "~%Io./append_file (\"a.log\", \"x\")";
const WRITTEN: &[(&str, &str, &str, &str, &str, &str)] = &[
    ("a builtin called in place, met by a field that reads nothing", "q: { a: AP }\nq: { m: 5 }", "_.q.a", "e0:0/c0:1", "", "#true ;; %effect: #io"),
    ("a builtin called in place, met by its answer (v0.146.0 1, the first delivery 2)", "q: { a: AP }\nq: { a: #true }", "_.q.a", "e0:0/c0:1", "", "#true ;; %effect: #io"),
    ("a lambda applied in place, met by a field that reads nothing", "q: { a: (s -> ~%Io./append_file (\"a.log\", s)) \"x\" }\nq: { m: 5 }", "_.q.a", "e0:0/c0:1", "", "#true ;; %effect: #io"),
    ("a method of its own record, met by a field that reads nothing", "q: { a: (f \"x\"), f: (s -> ~%Io./append_file (\"a.log\", s)) }\nq: { m: 5 }", "_.q.a", "e0:0/c0:1", "", "#true ;; %effect: #io"),
    ("a builtin in a list, met by a field that reads nothing", "q: { a: [AP] }\nq: { m: 5 }", "_.q.a", "e0:0/c0:1", "", "[#true ;; %effect: #io]"),
    ("a builtin in a record, met by a field that reads nothing", "q: { a: { v: AP } }\nq: { m: 5 }", "_.q.a.v", "e0:0/c0:1", "", "#true ;; %effect: #io"),
    ("D135: a builtin called in place clashes", "q: { a: AP }\nq: { a: 5 }", "_.q.a", "e0:0/c0:1", "q.a", "_|_ ;; %cause: #conflict"),
    ("D135: a lambda applied in place clashes", "q: { a: (s -> ~%Io./append_file (\"a.log\", s)) \"x\" }\nq: { a: 5 }", "_.q.a", "e0:0/c0:1", "q.a", "_|_ ;; %cause: #conflict"),
    ("D135: a method of its own record clashes", "q: { a: (f \"x\"), f: (s -> ~%Io./append_file (\"a.log\", s)) }\nq: { a: 5 }", "_.q.a", "e0:0/c0:1", "q.a", "_|_ ;; %cause: #conflict"),
    ("D135: an environment read clashes (Q147_X=foo)", "q: { a: ~%Env.get \"Q147_X\" }\nq: { a: \"bar\" }", "_.q.a", "e0:0/c0:0", "q.a", "_|_ ;; %cause: #conflict"),
    ("a clash read without the effect is refused at evolve, no effect done", "q: { a: (g \"x\") = #true }\nq: { a: 5 }", "_.q.a", "e1:0/c1:0", "q.a", "_"),
];

// g1: (label, steps, the reading); SAME_ROOT names pairs.
const SHAPES: &[(&str, &[&str], &str)] = &[
    ("I-328 one file", &["q: { a: g \"x\", b: 1 }\nq: { m: 5 }"], "_.q"),
    ("I-328 at once", &["q: { a: g \"x\", b: 1, m: 5 }"], "_.q"),
    ("new effect field later", &["q: { a: g \"x\", b: 1 }", "q: { c: g \"y\" }"], "_.q"),
    ("new effect field at once", &["q: { a: g \"x\", b: 1, c: g \"y\" }"], "_.q"),
    ("I-332 m: b later", &["z: 5\nq: { b: 1 }", "q: { c: g \"y\", m: b }"], "_.q"),
    ("I-332 m: b one file", &["z: 5\nq: { b: 1 }\nq: { c: g \"y\", m: b }"], "_.q"),
    ("I-332 m: z later", &["z: 5\nq: { b: 1 }", "q: { c: g \"y\", m: z }"], "_.q"),
    ("I-332 m: z one file", &["z: 5\nq: { b: 1 }\nq: { c: g \"y\", m: z }"], "_.q"),
    ("I-332 m: c later", &["z: 5\nq: { b: 1 }", "q: { c: g \"y\", m: c }"], "_.q"),
    ("I-332 m: c one file", &["z: 5\nq: { b: 1 }\nq: { c: g \"y\", m: c }"], "_.q"),
    ("I-332 m: c at once", &["z: 5\nq: { b: 1, c: g \"y\", m: c }"], "_.q"),
    ("I-332 m: a later", &["q: { a: g \"x\", b: 1 }", "q: { c: g \"y\", m: a }"], "_.q"),
    ("I-332 m: a at once", &["q: { a: g \"x\", b: 1, c: g \"y\", m: a }"], "_.q"),
];

const SAME_ROOT: &[(&str, &str)] = &[
    ("I-328 one file", "I-328 at once"),
    ("new effect field later", "new effect field at once"),
    ("I-332 m: b later", "I-332 m: b one file"),
    ("I-332 m: z later", "I-332 m: z one file"),
    ("I-332 m: c later", "I-332 m: c one file"),
    ("I-332 m: c later", "I-332 m: c at once"),
    ("I-332 m: a later", "I-332 m: a at once"),
];

struct Ws {
    _scratch: nlang_interpreter::ScratchDir,
    root: std::path::PathBuf,
    ws: std::path::PathBuf,
}

impl Ws {
    fn new(tag: &str) -> Self {
        let scratch = nlang_interpreter::ScratchDir::new(&format!("met-{tag}"));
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
            .env("Q147_X", "foo")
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

    /// Evolve and commit each step: "e<rc>:<bytes>/c<rc>:<bytes>" for each,
    /// and what the evolves and commits printed.
    fn steps(&self, steps: &[&str]) -> (String, String) {
        let mut out = Vec::new();
        let mut said = String::new();
        for (i, s) in steps.iter().enumerate() {
            let name = format!("s{i}.n");
            if i == 0 {
                self.file(&name, &format!("{GA}\n{s}"));
            } else {
                self.file(&name, s);
            }
            let (eo, er) = self.oo(&["evolve", &name]);
            let eb = self.bytes();
            let (co, cr) = self.oo(&["commit", "-m", &format!("c{i}")]);
            let cb = self.bytes();
            said.push_str(&eo);
            said.push_str(&co);
            out.push(format!("e{er}:{eb}/c{cr}:{cb}"));
        }
        (out.join(" "), said)
    }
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
    std::env::var_os("Q147_PRINT").is_some()
}

// ── r1 ── counts ──

#[test]
fn r1_an_effect_met_by_a_write_is_done_once() {
    let mut bad = Vec::new();
    for (i, (label, steps, q, want_steps, want)) in COUNT.iter().enumerate() {
        let w = Ws::new(&format!("r1-{i}"));
        let (st, _) = w.steps(steps);
        let x = w.read(q);
        let after = w.bytes();
        let got = format!("{st} | read adds {} | {x}", after - w_last(&st));
        if print() {
            println!("R1\t{label}\t{got}");
        }
        check(&mut bad, &format!("{label}: each step | bytes reading adds | {q}"), got, &format!("{want_steps} | read adds 0 | {want}"));
    }
    report(bad, COUNT.len());
}

/// The bytes after the last commit, from "e..:..|c<rc>:<bytes>".
fn w_last(st: &str) -> usize {
    st.rsplit(':').next().and_then(|b| b.parse().ok()).unwrap_or(0)
}

// ── r2 ── a refused write does no effect ──

#[test]
fn r2_a_write_refused_at_evolve_does_no_effect() {
    let mut bad = Vec::new();
    for (i, (label, steps, at, want_steps)) in REFUSED.iter().enumerate() {
        let w = Ws::new(&format!("r2-{i}"));
        let (st, said) = w.steps(steps);
        let named = said.contains(&format!("#conflict at {at}"));
        let got = format!("{st} | names {at}: {named}");
        if print() {
            println!("R2\t{label}\t{got}");
        }
        check(&mut bad, &format!("{label}: each step | the refusal names the coordinate"), got, &format!("{want_steps} | names {at}: true"));
    }
    report(bad, REFUSED.len());
}

// ── r3 ── D135: a clash only the effect can tell is reported at commit ──

#[test]
fn r3_a_clash_only_the_effect_tells_is_reported_at_commit() {
    let mut bad = Vec::new();
    for (i, (label, steps, at, want_steps, want)) in AT_COMMIT.iter().enumerate() {
        let w = Ws::new(&format!("r3-{i}"));
        let (st, said) = w.steps(steps);
        let named = said.contains(&format!("#conflict at {at}"));
        let q = format!("_.{at}");
        let got = format!("{st} | reports {at}: {named} | {}", w.read(&q));
        if print() {
            println!("R3\t{label}\t{got}");
        }
        check(&mut bad, &format!("{label}: each step | the commit reports the coordinate | {q}"), got, &format!("{want_steps} | reports {at}: true | {want}"));
    }
    report(bad, AT_COMMIT.len());
}

// ── r4 ── I-332: a later write that brings an effect and reads the universe is taken ──

#[test]
fn r4_a_write_that_brings_an_effect_and_reads_is_taken() {
    let mut bad = Vec::new();
    for (i, (label, steps, q, want_steps, want)) in TAKEN.iter().enumerate() {
        let w = Ws::new(&format!("r4-{i}"));
        let (st, _) = w.steps(steps);
        let got = format!("{st} | {}", w.read(q));
        if print() {
            println!("R4\t{label}\t{got}");
        }
        check(&mut bad, &format!("{label}: each step | {q}"), got, &format!("{want_steps} | {want}"));
    }
    report(bad, TAKEN.len());
}

// ── g1 ── roots ──

#[test]
fn g1_the_same_writes_one_root() {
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
        if !g.split(" | ").next().unwrap_or("").split(' ').all(|s| s.starts_with("e0:") && s.contains("/c0:")) {
            bad.push(format!("{l}: a step was refused\n      got:  {g}"));
        }
    }
    let root = |l: &str| got.iter().find(|(x, _)| x == l).map(|(_, g)| g.split(" | ").nth(1).unwrap_or("").to_string()).unwrap_or_default();
    let read = |l: &str| got.iter().find(|(x, _)| x == l).map(|(_, g)| g.split(" | ").nth(2).unwrap_or("").to_string()).unwrap_or_default();
    for (a, b) in SAME_ROOT {
        check(&mut bad, &format!("the root and reading of \"{a}\" are those of \"{b}\""), format!("{} | {}", root(a), read(a)), &format!("{} | {}", root(b), read(b)));
    }
    report(bad, got.len() + SAME_ROOT.len());
}

// ── r5 ── R-1: however the effect field is written ──

#[test]
fn r5_an_effect_however_written_is_met_once() {
    let mut bad = Vec::new();
    for (i, (label, src, q, want_steps, at, want)) in WRITTEN.iter().enumerate() {
        let w = Ws::new(&format!("r5-{i}"));
        let src = src.replace("AP", AP);
        let (st, said) = w.steps(&[src.as_str()]);
        let names = if at.is_empty() { format!("conflict: {}", said.contains("#conflict")) } else { format!("names {at}: {}", said.contains(&format!("#conflict at {at}"))) };
        let want_names = if at.is_empty() { "conflict: false".to_string() } else { format!("names {at}: true") };
        let got = format!("{st} | {names} | {}", w.read(q));
        if print() {
            println!("R5\t{label}\t{got}");
        }
        check(&mut bad, &format!("{label}: the step | the conflict named | {q}"), got, &format!("{want_steps} | {want_names} | {want}"));
    }
    report(bad, WRITTEN.len());
}
