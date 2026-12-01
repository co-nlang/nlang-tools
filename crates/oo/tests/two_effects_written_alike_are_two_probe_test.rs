// Q-148 probe: two applications written alike are two, however they are grouped; one written once is one.
//
// SPEC_10 §2.3.1, the Q-126 clause: (2) in one observation a written field is
// one value, its effect done once, however it is read (a name, a path, a
// sibling, an alias, a meet, a spread); (3) two applications are two (D109):
// two records written alike — directly, in a union or a list, at any depth,
// met or not — each do their effect. The Q-092 and Q-105 clauses: any
// grouping of the same writes (one file, one `&`, two evolves, two commits)
// gives one reading and one root. D51 (commit.md §1.11): the history does not
// inherit the value layer's idempotence; two evolves are two injections, two
// writes. D135: a clash only the effect can tell is taken at evolve and
// reported at commit — a later write too, however its effect is written.
//
// v0.147.0 (Inbox I-333): two alike effect records in one observation are met
// as one value — the meet's one-address early-out, D118's "the same written
// field", the observation's read-by-syntax, and the coordinate's syntax kept
// once per spelling each take one for both — so the effect is done once:
// `q: { a: g "x" }` twice in one file, as one `&`, called twice, in a list,
// over two evolves; `({ q: { a: g "x" } & { a: g "x" } }).q.a` in `oo eval`.
// An effect whose label is predicted pure (a lambda applied in place, a
// method of its own record) the same. A later write whose effect is written
// as a builtin (`~%Io./append_file`, `~%Env.get`, `random`) meeting a stored
// answer is judged at evolve outside bookkeeping: the effect is done, then
// the write refused (D135 was kept for the one-file and closure forms only).
//
// r1 — one observation: alike writes do the effect twice; one write read
//      many ways, once. Bytes after evolve and commit, and the reading.
// r2 — grouping: two and three evolves before a commit, a file written
//      twice then evolved again, a commit between, a reader written after.
// r3 — D135 for a later write: taken at evolve, no effect done there,
//      reported at commit; a clash read without an effect still refused.
// r4 — `oo eval`.
// g1 — roots: two alike writes, in any grouping, store what one write
//      stores (the answers are one value); the readings are the same.
//
// Not here (named in the order): a spread of a record literal that does an
// effect, written twice to the universe — two records `q: { ...{ a: g "x" } }`,
// over two evolves, or one record spreading the literal twice. The reference
// stores it once: the fields a spread brings carry no effect label at the
// universe's meet, and the bookkeeping probe there cannot read `g`; making
// every spread predict its source's effect broke the Q-145 probe. In `oo
// eval` (r4) it is two.

use std::fs;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const GA: &str = "g: (s -> ~%Io./append_file (\"a.log\", s))";
const AP: &str = "~%Io./append_file (\"a.log\", \"x\")";
const LA: &str = "(s -> ~%Io./append_file (\"a.log\", s)) \"x\"";
const ME: &str = "(f \"x\"), f: (s -> ~%Io./append_file (\"a.log\", s))";

// A step is a file; the first is written after GA. A step evolves and then
// commits ("e<rc>:<bytes>/c<rc>:<bytes>"), or, written "+…", only evolves
// ("e<rc>:<bytes>"); the next committed step commits both.
// (label, steps, the reading, the steps' bytes, what the reading reads)
type Case = (&'static str, &'static [&'static str], &'static str, &'static str, &'static str);

const T: &str = "#true ;; %effect: #io";

// r1: one observation.
const ONE: &[Case] = &[
    ("a record written twice", &["q: { a: g \"x\" }\nq: { a: g \"x\" }"], "_.q.a", "e0:0/c0:2", T),
    ("a record with a pure sibling written twice", &["q: { a: g \"x\", b: 1 }\nq: { a: g \"x\", b: 1 }"], "_.q.a", "e0:0/c0:2", T),
    ("two records that differ elsewhere", &["q: { a: g \"x\", b: 1 }\nq: { a: g \"x\", c: 2 }"], "_.q.a", "e0:0/c0:2", T),
    ("two deep", &["p: { q: { a: g \"x\" } }\np: { q: { a: g \"x\" } }"], "_.p.q.a", "e0:0/c0:2", T),
    ("a dotted write twice", &["q.a: g \"x\"\nq.a: g \"x\""], "_.q.a", "e0:0/c0:2", T),
    ("one `&` of two records", &["q: { a: g \"x\" } & { a: g \"x\" }"], "_.q.a", "e0:0/c0:2", T),
    ("a record a call made, called twice", &["mk: (s -> { a: g s })\nq: mk \"x\"\nq: mk \"x\""], "_.q.a", "e0:0/c0:2", T),
    ("a record in a list, written twice", &["l: [{ a: g \"x\" }]\nl: [{ a: g \"x\" }]"], "_.l.0.a", "e0:0/c0:2", T),
    ("a list in a record, written twice", &["q: { a: [g \"x\"] }\nq: { a: [g \"x\"] }"], "_.q.a", "e0:0/c0:2", "[#true ;; %effect: #io]"),
    ("a builtin called in place, written twice", &["q: { a: AP }\nq: { a: AP }"], "_.q.a", "e0:0/c0:2", T),
    ("a lambda applied in place, written twice", &["q: { a: LA }\nq: { a: LA }"], "_.q.a", "e0:0/c0:2", T),
    ("a method of its own record, written twice", &["q: { a: ME }\nq: { a: ME }"], "_.q.a", "e0:0/c0:2", T),
    ("a builtin in a record, written twice", &["q: { a: { v: AP } }\nq: { a: { v: AP } }"], "_.q.a.v", "e0:0/c0:2", T),
    ("a record written twice and a reader", &["q: { a: g \"x\" }\nq: { a: g \"x\" }\nq: { m: a }"], "_.q.m", "e0:0/c0:2", T),
    ("a record written twice and a reader of the universe", &["q: { a: g \"x\" }\nq: { a: g \"x\" }\nn: _.q.a"], "_.n", "e0:0/c0:2", T),
    // As v0.147.0: one written application, read many ways.
    ("one write: an alias met with it", &["q: { a: g \"x\" }\nr: q\ns: q & r"], "_.s.a", "e0:0/c0:1", T),
    ("one write: spread twice", &["q: { a: g \"x\" }\ns: { ...q, ...q }"], "_.s.a", "e0:0/c0:1", T),
    ("one write: twice in a list", &["q: { a: g \"x\" }\nl: [q, q]"], "_.l.1.a", "e0:0/c0:1", T),
    ("one write: a spread copy met with it", &["q: { a: g \"x\" }\nr: { ...q }\nt: q & r"], "_.t.a", "e0:0/c0:1", T),
    ("one write: two siblings read it", &["q: { a: g \"x\", m: a, n: a }"], "_.q.n", "e0:0/c0:1", T),
    ("one write: a reader written later in the file", &["q: { a: g \"x\" }\nq: { m: a }"], "_.q.m", "e0:0/c0:1", T),
    ("one write: a path met with itself", &["p: { q: { a: g \"x\" } }\nr: p.q & p.q"], "_.r.a", "e0:0/c0:1", T),
    ("one write: a record a call made, met with itself", &["mk: (s -> { a: g s })\nq: mk \"x\"\nr: q & q"], "_.r.a", "e0:0/c0:1", T),
    ("one write: a union of it with itself", &["q: { a: g \"x\" }\nu: q | q"], "_.u.a", "e0:0/c0:1", T),
    // As v0.147.0: two writes already done twice.
    ("a name at the root written twice", &["k: g \"x\"\nk: g \"x\""], "_.k", "e0:2/c0:2", T),
    ("two alike in a list", &["l: [g \"x\", g \"x\"]"], "_.l", "e0:2/c0:2", "[#true ;; %effect: #io, #true ;; %effect: #io]"),
    ("two alike met in a field", &["q: { a: g \"x\" & g \"x\" }"], "_.q.a", "e0:0/c0:2", T),
];

// r1: random — two writes give two answers; they clash at commit (D135).
const RANDOM: &[(&str, &[&str], &str, &str)] = &[
    ("random written twice in one file", &["q: { a: ~%Math./random () }\nq: { a: ~%Math./random () }"], "q.a", "e0:0/c0:0"),
    ("random written once, then again", &["q: { a: ~%Math./random () }", "q: { a: ~%Math./random () }"], "q.a", "e0:0/c0:0 e0:0/c0:0"),
];

// r2: grouping.
const GROUPED: &[Case] = &[
    ("two evolves, one commit", &["+q: { a: g \"x\" }", "q: { a: g \"x\" }"], "_.q.a", "e0:0 e0:0/c0:2", T),
    ("the same file evolved twice, one commit", &["+q: { a: g \"x\" }", "GA\nq: { a: g \"x\" }"], "_.q.a", "e0:0 e0:0/c0:2", T),
    ("three evolves, one commit", &["+q: { a: g \"x\" }", "+q: { a: g \"x\" }", "q: { a: g \"x\" }"], "_.q.a", "e0:0 e0:0 e0:0/c0:3", T),
    ("a file written twice, then evolved once more", &["+q: { a: g \"x\" }\nq: { a: g \"x\" }", "q: { a: g \"x\" }"], "_.q.a", "e0:0 e0:0/c0:3", T),
    ("a commit, then two evolves", &["q: { a: g \"x\" }", "+q: { a: g \"x\" }", "q: { a: g \"x\" }"], "_.q.a", "e0:0/c0:1 e0:1 e0:1/c0:3", T),
    ("two evolves and a reader", &["+q: { a: g \"x\" }", "+q: { a: g \"x\" }", "q: { m: a }"], "_.q.m", "e0:0 e0:0 e0:0/c0:2", T),
    ("two deep, two evolves", &["+p: { q: { a: g \"x\" } }", "p: { q: { a: g \"x\" } }"], "_.p.q.a", "e0:0 e0:0/c0:2", T),
    ("a method of its own record, two evolves", &["+q: { a: ME }", "q: { a: ME }"], "_.q.a", "e0:0 e0:0/c0:2", T),
    ("two commits (D109, as v0.147.0)", &["q: { a: g \"x\" }", "q: { a: g \"x\" }"], "_.q.a", "e0:0/c0:1 e0:1/c0:2", T),
    ("one write evolved, a reader later (as v0.147.0)", &["+q: { a: g \"x\" }", "q: { m: a }"], "_.q.m", "e0:0 e0:0/c0:1", T),
];

// r3: D135 for a later write. (label, steps, the coordinate, the steps' bytes, the reading)
const LATER: &[(&str, &[&str], &str, &str, &str)] = &[
    ("a builtin called in place over a stored value", &["q: { a: 5 }", "q: { a: AP }"], "q.a", "e0:0/c0:0 e0:0/c0:1", "_|_ ;; %cause: #conflict"),
    ("an environment read over a stored value (Q148_X=foo)", &["q: { a: \"zz\" }", "q: { a: ~%Env.get \"Q148_X\" }"], "q.a", "e0:0/c0:0 e0:0/c0:0", "_|_ ;; %cause: #conflict"),
    ("an environment read through a lambda over a stored value", &["q: { a: \"zz\" }", "q: { a: (s -> ~%Env.get s) \"Q148_X\" }"], "q.a", "e0:0/c0:0 e0:0/c0:0", "_|_ ;; %cause: #conflict"),
    ("random over a stored value", &["q: { a: 5 }", "q: { a: ~%Math./random () }"], "q.a", "e0:0/c0:0 e0:0/c0:0", "_|_ ;; %cause: #conflict"),
    ("a closure over a stored value (as v0.147.0)", &["q: { a: 5 }", "q: { a: g \"x\" }"], "q.a", "e0:0/c0:0 e0:0/c0:1", "_|_ ;; %cause: #conflict"),
];

// r3: still refused at evolve, no effect done. (label, steps, the coordinate, the steps' bytes)
const REFUSED: &[(&str, &[&str], &str, &str)] = &[
    ("a value over a stored environment answer (as v0.147.0)", &["q: { a: ~%Env.get \"Q148_X\" }", "q: { a: \"zz\" }"], "q.a", "e0:0/c0:0 e1:0/c1:0"),
    ("a value over a stored effect answer (as v0.147.0)", &["q: { a: g \"x\" }", "q: { a: 5 }"], "q.a", "e0:0/c0:1 e1:1/c1:1"),
    ("a clash read without the effect (as v0.147.0)", &["q: { a: (g \"x\") = #true }\nq: { a: 5 }"], "q.a", "e1:0/c1:0"),
];

// r4: oo eval. (label, expression, bytes, what it reads)
const EVAL: &[(&str, &str, usize, &str)] = &[
    ("two alike records met", "({ GA, q: { a: g \"x\" } & { a: g \"x\" } }).q.a", 2, T),
    ("two alike records, a lambda applied in place", "({ q: { a: LA } & { a: LA } }).q.a", 2, T),
    ("two alike records, a method of their own", "({ q: { a: ME } & { a: ME } }).q.a", 2, T),
    ("two alike records, a builtin called in place", "({ q: { a: AP } & { a: AP } }).q.a", 2, T),
    ("one record spreading a literal twice", "({ GA, q: { ...{ a: g \"x\" }, ...{ a: g \"x\" } } }).q.a", 2, T),
    ("one write met with an alias (as v0.147.0)", "({ GA, q: { a: g \"x\" }, r: q, s: q & r }).s.a", 1, T),
    ("two alike met in a field (as v0.147.0)", "({ GA, q: { a: g \"x\" & g \"x\" } }).q.a", 2, T),
];

// g1: (label, steps, the reading); SAME_ROOT names pairs whose roots and readings are one.
const SHAPES: &[(&str, &[&str], &str)] = &[
    ("once", &["q: { a: g \"x\" }"], "_.q.a"),
    ("twice in one file", &["q: { a: g \"x\" }\nq: { a: g \"x\" }"], "_.q.a"),
    ("one `&`", &["q: { a: g \"x\" } & { a: g \"x\" }"], "_.q.a"),
    ("two evolves", &["+q: { a: g \"x\" }", "q: { a: g \"x\" }"], "_.q.a"),
    ("a lambda applied in place once", &["q: { a: LA }"], "_.q.a"),
    ("a lambda applied in place twice", &["q: { a: LA }\nq: { a: LA }"], "_.q.a"),
    ("called once", &["mk: (s -> { a: g s })\nq: mk \"x\""], "_.q.a"),
    ("called twice", &["mk: (s -> { a: g s })\nq: mk \"x\"\nq: mk \"x\""], "_.q.a"),
    ("in a list once", &["l: [{ a: g \"x\" }]"], "_.l.0.a"),
    ("in a list twice", &["l: [{ a: g \"x\" }]\nl: [{ a: g \"x\" }]"], "_.l.0.a"),
    ("a reader, once", &["q: { a: g \"x\" }\nq: { m: a }"], "_.q.m"),
    ("a reader, twice", &["q: { a: g \"x\" }\nq: { a: g \"x\" }\nq: { m: a }"], "_.q.m"),
    ("a reader of the universe, once", &["q: { a: g \"x\" }\nn: _.q.a"], "_.n"),
    ("a reader of the universe, twice", &["q: { a: g \"x\" }\nq: { a: g \"x\" }\nn: _.q.a"], "_.n"),
];

const SAME_ROOT: &[(&str, &str)] = &[
    ("twice in one file", "once"),
    ("one `&`", "once"),
    ("two evolves", "once"),
    ("a lambda applied in place twice", "a lambda applied in place once"),
    ("called twice", "called once"),
    ("in a list twice", "in a list once"),
    ("a reader, twice", "a reader, once"),
    ("a reader of the universe, twice", "a reader of the universe, once"),
];

struct Ws {
    _scratch: nlang_interpreter::ScratchDir,
    root: std::path::PathBuf,
    ws: std::path::PathBuf,
}

impl Ws {
    fn new(tag: &str) -> Self {
        let scratch = nlang_interpreter::ScratchDir::new(&format!("alike-{tag}"));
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
            .env("Q148_X", "foo")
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
    /// each, and what the evolves and commits printed. "GA" in a step is the
    /// closure's definition.
    fn steps(&self, steps: &[&str]) -> (String, String) {
        let mut out = Vec::new();
        let mut said = String::new();
        for (i, s) in steps.iter().enumerate() {
            let (only, s) = match s.strip_prefix('+') {
                Some(r) => (true, r),
                None => (false, *s),
            };
            let s = fill(s);
            let name = format!("s{i}.n");
            if i == 0 {
                self.file(&name, &format!("{GA}\n{s}"));
            } else {
                self.file(&name, &s);
            }
            let (eo, er) = self.oo(&["evolve", &name]);
            let eb = self.bytes();
            said.push_str(&eo);
            if only {
                out.push(format!("e{er}:{eb}"));
                continue;
            }
            let (co, cr) = self.oo(&["commit", "-m", &format!("c{i}")]);
            let cb = self.bytes();
            said.push_str(&co);
            out.push(format!("e{er}:{eb}/c{cr}:{cb}"));
        }
        (out.join(" "), said)
    }
}

fn fill(s: &str) -> String {
    s.replace("GA", GA).replace("AP", AP).replace("LA", LA).replace("ME", ME)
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
    std::env::var_os("Q148_PRINT").is_some()
}

/// The bytes after the last step, from "…:<bytes>".
fn last(st: &str) -> usize {
    st.rsplit(':').next().and_then(|b| b.parse().ok()).unwrap_or(0)
}

fn counts(tag: &str, cases: &[Case]) {
    let mut bad = Vec::new();
    for (i, (label, steps, q, want_steps, want)) in cases.iter().enumerate() {
        let w = Ws::new(&format!("{tag}-{i}"));
        let (st, said) = w.steps(steps);
        let x = w.read(q);
        let got = format!("{st} | read adds {} | conflict: {} | {x}", w.bytes() - last(&st), said.contains("#conflict"));
        if print() {
            println!("{}\t{label}\t{got}", tag.to_uppercase());
        }
        check(&mut bad, &format!("{label}: each step | bytes the reading adds | a conflict printed | {q}"), got, &format!("{want_steps} | read adds 0 | conflict: false | {want}"));
    }
    report(bad, cases.len());
}

// ── r1 ── one observation ──

#[test]
fn r1_two_written_alike_are_two_one_read_many_ways_is_one() {
    counts("r1", ONE);
}

#[test]
fn r1_random_written_twice_gives_two_answers_that_clash_at_commit() {
    let mut bad = Vec::new();
    for (i, (label, steps, at, want_steps)) in RANDOM.iter().enumerate() {
        let w = Ws::new(&format!("r1r-{i}"));
        let (st, said) = w.steps(steps);
        let q = format!("_.{at}");
        let got = format!("{st} | reports {at}: {} | {}", said.contains(&format!("#conflict at {at}")), w.read(&q));
        if print() {
            println!("R1R\t{label}\t{got}");
        }
        check(&mut bad, &format!("{label}: each step | the commit reports | {q}"), got, &format!("{want_steps} | reports {at}: true | _|_ ;; %cause: #conflict"));
    }
    report(bad, RANDOM.len());
}

// ── r2 ── grouping ──

#[test]
fn r2_however_grouped() {
    counts("r2", GROUPED);
}

// ── r3 ── D135 for a later write ──

#[test]
fn r3_a_later_write_only_the_effect_can_tell_is_reported_at_commit() {
    let mut bad = Vec::new();
    for (i, (label, steps, at, want_steps, want)) in LATER.iter().enumerate() {
        let w = Ws::new(&format!("r3-{i}"));
        let (st, said) = w.steps(steps);
        let q = format!("_.{at}");
        let got = format!("{st} | reports {at}: {} | {}", said.contains(&format!("#conflict at {at}")), w.read(&q));
        if print() {
            println!("R3\t{label}\t{got}");
        }
        check(&mut bad, &format!("{label}: each step | the commit reports | {q}"), got, &format!("{want_steps} | reports {at}: true | {want}"));
    }
    report(bad, LATER.len());
}

#[test]
fn r3_a_clash_read_without_an_effect_is_refused_at_evolve() {
    let mut bad = Vec::new();
    for (i, (label, steps, at, want_steps)) in REFUSED.iter().enumerate() {
        let w = Ws::new(&format!("r3r-{i}"));
        let (st, said) = w.steps(steps);
        let got = format!("{st} | names {at}: {}", said.contains(&format!("#conflict at {at}")));
        if print() {
            println!("R3R\t{label}\t{got}");
        }
        check(&mut bad, &format!("{label}: each step | the refusal names the coordinate"), got, &format!("{want_steps} | names {at}: true"));
    }
    report(bad, REFUSED.len());
}

// ── r4 ── oo eval ──

#[test]
fn r4_oo_eval() {
    let mut bad = Vec::new();
    for (i, (label, e, want_bytes, want)) in EVAL.iter().enumerate() {
        let w = Ws::new(&format!("r4-{i}"));
        let x = w.read(&fill(e));
        let got = format!("bytes {} | {x}", w.bytes());
        if print() {
            println!("R4\t{label}\t{got}");
        }
        check(&mut bad, &format!("{label}: bytes | the reading"), got, &format!("bytes {want_bytes} | {want}"));
    }
    report(bad, EVAL.len());
}

// ── g1 ── roots ──

#[test]
fn g1_alike_writes_store_what_one_write_stores() {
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
        if !g.split(" | ").next().unwrap_or("").split(' ').all(|s| s.starts_with("e0:") && (!s.contains("/c") || s.contains("/c0:"))) {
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
