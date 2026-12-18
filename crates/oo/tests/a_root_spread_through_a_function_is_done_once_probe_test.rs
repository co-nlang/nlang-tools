// Q-156 probe: a spread at the root of what a function gives back is done
// once, by the commit. A record a call makes (`mk "x"`), or a name's record
// (`r`), given to a function and spread at the root (`...(f (mk "x"))`,
// `...(f r)`), is its fields written there: evolve does none of them, the
// commit does each once; two such spreads written alike are two writes.
//
// SPEC_10 §2.3.1, the Q-126 clause (2): one written field, however it is
// read, is done once; clause (3): two records written alike are done each
// (D109: an application is an event). D129: a record's fields are lazy, done
// by the commit (a field written at the root, `...{ a: g "x" }`, evolves 0).
// D112: a spread at the root is its fields written there. D51: two evolves
// are two injections.
//
// v0.155.0 (Inbox I-347; every version from v0.150.0): with
// `mk: (s -> { a: g s })` and `f: (x -> x)`, `...(f (mk "x"))` written once
// appends 1 at evolve and 2 by the commit (1); `...(f r)` 1 and 2 (1, r's
// own); written twice 2 and 3 (2; `...(f r)` 1). Evolve expands a root's
// spread at once, to land its keys; applying `f` forces a copy of the
// argument's named fields that only a builtin reads, with effects on, and
// keeps nothing of it; the fields the spread lands are done again by the
// commit. Two calls of `f` with alike arguments have alike frames: since
// Q-155 the spread's field was a reading of `f`'s parameter, and two such
// readings were met into one, done once.
//
// r1 — a record a call makes, through a function, spread at the root: once.
// r2 — two such spreads written alike are two.
// r3 — a name's record through a function, spread at the root, is read.
//
// Not here: a cell that does its own effect (`q: g "x"`, `q: w (g "x")`,
// `...(w (g "x"))` with `w: (s -> { a: s })`) is observed at evolve and its
// answer kept, as on every version (D131); applying a function to a record
// still forces its argument's fields outside a root's spread (I-052).

use std::fs;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const G: &str = "g: (s -> ~%Io./append_file (\"a.log\", s))";
const MK: &str = "mk: (s -> { a: g s })";
const F: &str = "f: (x -> x)";
const R: &str = "r: mk \"x\"\nf: (x -> x)";
const RN: &str = "mkr: (s -> { a: ~%Math./random (), t: s })\nr: mkr \"x\"\nf: (x -> x)";
const T: &str = "#true ;; %effect: #io";
const T2: &str = "[#true ;; %effect: #io, #true ;; %effect: #io]";
const TB: &str = "[#true ;; %effect: #io, 1]"; // AMENDED 2026-12-18 for Q-185 (ruling 6): a field read carries its own effect
const N: &str = "#true ;; %effect: #nondet";

// A step is a file. It evolves and then commits ("e<rc>:<bytes>/c<rc>:<bytes>"),
// or, written "+…", only evolves ("e<rc>:<bytes>"). "{G}" is the closure,
// "{MK}" a function that makes a record applying it ("x" appends 1), "{F}" a
// function giving back its argument, "{R}"
// a name holding such a record and a function giving back its argument,
// "{RN}" the same with a random field.
// (label, steps, the reading, the steps' bytes, what the reading reads)
type Case = (&'static str, &'static [&'static str], &'static str, &'static str, &'static str);

struct Ws {
    _scratch: nlang_interpreter::ScratchDir,
    root: std::path::PathBuf,
    ws: std::path::PathBuf,
}

impl Ws {
    fn new(tag: &str) -> Self {
        let scratch = nlang_interpreter::ScratchDir::new(&format!("rootspread-{tag}"));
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
    s.replace("{RN}", RN).replace("{R}", R).replace("{MK}", MK).replace("{F}", F).replace("{G}", G)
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
    std::env::var_os("Q156_PRINT").is_some()
}

/// The bytes after the last step, from "…:<bytes>".
fn last(st: &str) -> usize {
    st.rsplit(':').next().and_then(|b| b.parse().ok()).unwrap_or(0)
}

fn counts(cases: &[Case], tag: &str, print_tag: &str) -> Vec<String> {
    let mut bad = Vec::new();
    for (i, (label, steps, q, want_steps, want)) in cases.iter().enumerate() {
        let w = Ws::new(&format!("{tag}-{i}"));
        let (st, _) = w.steps(steps);
        let x = w.read(q);
        let got = format!("{st} | read adds {} | {x}", w.bytes() - last(&st));
        if print() {
            println!("{print_tag}\t{label}\t{got}");
        }
        check(&mut bad, &format!("{label}: each step | bytes the reading adds | {q}"), got, &format!("{want_steps} | read adds 0 | {want}"));
    }
    bad
}

// r1: a record a call makes, through a function, spread at the root: once.
const ONCE: &[Case] = &[
    ("through f", &["{G}\n{MK}\n{F}\n...(f (mk \"x\"))"], "_.a", "e0:0/c0:1", T),
    ("through f, then a sibling", &["{G}\n{MK}\n{F}\n...(f (mk \"x\"))\nb: 1"], "[_.a, _.b]", "e0:0/c0:1", TB),
    ("through f, then a reader", &["{G}\n{MK}\n{F}\n...(f (mk \"x\"))\nm: a"], "[_.a, _.m]", "e0:0/c0:1", T2),
    ("through f, evolved, then a sibling", &["+{G}\n{MK}\n{F}\n...(f (mk \"x\"))", "b: 1"], "[_.a, _.b]", "e0:0 e0:0/c0:1", TB),
    ("through f, committed, then a reader", &["{G}\n{MK}\n{F}\n...(f (mk \"x\"))", "m: a"], "[_.a, _.m]", "e0:0/c0:1 e0:1/c0:1", T2),
    ("through a function spreading its argument", &["{G}\n{MK}\nh: (x -> { ...x })\n...(h (mk \"x\"))"], "_.a", "e0:0/c0:1", T),
    ("through a lambda in place", &["{G}\n{MK}\n...((x -> x) (mk \"x\"))"], "_.a", "e0:0/c0:1", T),
    ("through a function applying f", &["{G}\n{MK}\n{F}\nf2: (x -> f x)\n...(f2 (mk \"x\"))"], "_.a", "e0:0/c0:1", T),
    ("met with a record, through f", &["{G}\n{MK}\n{F}\n...(f ((mk \"x\") & { b: 1 }))"], "[_.a, _.b]", "e0:0/c0:1", TB),
    ("through f, met with a record", &["{G}\n{MK}\n{F}\n...(f (mk \"x\") & { b: 1 })"], "[_.a, _.b]", "e0:0/c0:1", TB),
    ("two effect fields, through f", &["{G}\n{F}\nmk2: (s -> { a: g s, c: g (s + s) })\n...(f (mk2 \"x\"))"], "[_.a, _.c]", "e0:0/c0:3", T2),
    // As v0.155.0.
    ("a call spread at the root (as v0.155.0)", &["{G}\n{MK}\n...(mk \"x\")"], "_.a", "e0:0/c0:1", T),
    ("a literal spread at the root (as v0.155.0)", &["{G}\n...{ a: g \"x\" }"], "_.a", "e0:0/c0:1", T),
    ("a function making the call (as v0.155.0)", &["{G}\n{MK}\nk: (_ -> mk \"x\")\n...(k 0)"], "_.a", "e0:0/c0:1", T),
    ("through f, in a record (as v0.155.0)", &["{G}\n{MK}\n{F}\nq: { ...(f (mk \"x\")) }"], "_.q.a", "e0:0/c0:1", T),
    ("through f, not spread (as v0.155.0)", &["{G}\n{MK}\n{F}\nq: f (mk \"x\")"], "_.q.a", "e0:0/c0:1", T),
    ("an effect application as the argument (as v0.155.0)", &["{G}\nw: (s -> { a: s })\n...(w (g \"x\"))"], "_.a", "e0:1/c0:1", T),
];

// r2: two such spreads written alike are two.
const TWICE: &[Case] = &[
    ("through f, twice", &["{G}\n{MK}\n{F}\n...(f (mk \"x\"))\n...(f (mk \"x\"))"], "_.a", "e0:0/c0:2", T),
    ("through f, three times", &["{G}\n{MK}\n{F}\n...(f (mk \"x\"))\n...(f (mk \"x\"))\n...(f (mk \"x\"))"], "_.a", "e0:0/c0:3", T),
    ("through f, x and yy", &["{G}\n{MK}\n{F}\n...(f (mk \"x\"))\n...(f (mk \"yy\"))"], "_.a", "e0:0/c0:3", T),
    ("through a function spreading its argument, twice", &["{G}\n{MK}\nh: (x -> { ...x })\n...(h (mk \"x\"))\n...(h (mk \"x\"))"], "_.a", "e0:0/c0:2", T),
    ("through a lambda in place, twice", &["{G}\n{MK}\n...((x -> x) (mk \"x\"))\n...((x -> x) (mk \"x\"))"], "_.a", "e0:0/c0:2", T),
    ("through f, and the call spread", &["{G}\n{MK}\n{F}\n...(f (mk \"x\"))\n...(mk \"x\")"], "_.a", "e0:0/c0:2", T),
    ("through f, in two evolves", &["+{G}\n{MK}\n{F}\n...(f (mk \"x\"))", "...(f (mk \"x\"))"], "_.a", "e0:0 e0:0/c0:2", T),
    ("through f, committed, then again", &["{G}\n{MK}\n{F}\n...(f (mk \"x\"))", "...(f (mk \"x\"))"], "_.a", "e0:0/c0:1 e0:1/c0:2", T),
    ("through f, at the root and in a record", &["{G}\n{MK}\n{F}\n...(f (mk \"x\"))\nq: { ...(f (mk \"x\")) }"], "[_.a, _.q.a]", "e0:0/c0:2", T2),
    ("a function building a new record, twice", &["{G}\n{MK}\nfa: (x -> { a: x.a })\n...(fa (mk \"x\"))\n...(fa (mk \"x\"))"], "_.a", "e0:0/c0:2", T),
    // As v0.155.0.
    ("a call spread twice (as v0.155.0)", &["{G}\n{MK}\n...(mk \"x\")\n...(mk \"x\")"], "_.a", "e0:0/c0:2", T),
    ("a function making the call, twice (as v0.155.0)", &["{G}\n{MK}\nk: (_ -> mk \"x\")\n...(k 0)\n...(k 0)"], "_.a", "e0:0/c0:2", T),
    ("through f, twice in a record (as v0.155.0)", &["{G}\n{MK}\n{F}\nq: { ...(f (mk \"x\")) }\nq: { ...(f (mk \"x\")) }"], "_.q.a", "e0:0/c0:2", T),
];

// r3: a name's record through a function, spread at the root, is read.
const NAMES: &[Case] = &[
    ("(f r)", &["{G}\n{MK}\n{R}\n...(f r)"], "_.a", "e0:0/c0:1", T),
    ("(f r) twice", &["{G}\n{MK}\n{R}\n...(f r)\n...(f r)"], "_.a", "e0:0/c0:1", T),
    ("(f r), then a sibling", &["{G}\n{MK}\n{R}\n...(f r)\nb: 1"], "[_.a, _.b]", "e0:0/c0:1", TB),
    ("(f r), then a reader", &["{G}\n{MK}\n{R}\n...(f r)\nm: a"], "[_.a, _.m]", "e0:0/c0:1", T2),
    ("(h r), a function spreading its argument", &["{G}\n{MK}\n{R}\nh: (x -> { ...x })\n...(h r)"], "_.a", "e0:0/c0:1", T),
    ("(f l.0), a list element", &["{G}\n{MK}\n{F}\nl: [mk \"x\"]\n...(f l.0)"], "_.a", "e0:0/c0:1", T),
    ("(f r) and a call through f", &["{G}\n{MK}\n{R}\n...(f r)\n...(f (mk \"x\"))"], "_.a", "e0:0/c0:2", T),
    // As v0.155.0.
    ("r spread at the root (as v0.155.0)", &["{G}\n{MK}\n{R}\n...r"], "_.a", "e0:0/c0:1", T),
    ("r spread at the root twice (as v0.155.0)", &["{G}\n{MK}\n{R}\n...r\n...r"], "_.a", "e0:0/c0:1", T),
    ("r met with a record, at the root (as v0.155.0)", &["{G}\n{MK}\n{R}\n...(r & { b: 1 })"], "[_.a, _.b]", "e0:0/c0:1", TB),
    ("(f r) in a record (as v0.155.0)", &["{G}\n{MK}\n{R}\nq: { ...(f r) }"], "_.q.a", "e0:0/c0:1", T),
    ("a random r, (f r) at the root (as v0.155.0)", &["{RN}\n...(f r)"], "_.a = _.r.a", "e0:0/c0:0", N),
];

// ── r1 ── a record a call makes, through a function, spread at the root: once ──

#[test]
fn r1_a_calls_record_through_a_function_spread_at_the_root_is_done_once() {
    let bad = counts(ONCE, "r1", "R1");
    report(bad, ONCE.len());
}

// ── r2 ── two such spreads written alike are two ──

#[test]
fn r2_two_such_spreads_written_alike_are_two() {
    let bad = counts(TWICE, "r2", "R2");
    report(bad, TWICE.len());
}

// ── r3 ── a name's record through a function, spread at the root, is read ──

#[test]
fn r3_a_names_record_through_a_function_spread_at_the_root_is_read() {
    let bad = counts(NAMES, "r3", "R3");
    report(bad, NAMES.len());
}
