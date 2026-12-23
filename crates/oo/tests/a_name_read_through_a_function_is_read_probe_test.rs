// Q-155 probe: a name's record, reached through a function that returns
// it, spread, is read there: the name's own effect is not done again. A
// record `r` holds, given back by `f: (x -> x)`, by a function that spreads
// or navigates its argument, by a function that names `r` in its body, by a
// lambda in place, through an alias or a list, met with a record no name
// holds, is `r`'s record; spreading it reads `r`'s fields.
//
// SPEC_10 §2.3.1, the Q-126 clause (2): one written field, however it is
// read, is done once; clause (3): two records written alike are done each
// (D109: an application is an event). The Q-092 and Q-105 clauses: any
// grouping of the same writes gives one reading. D112: a field spread from
// a name is read there. D51: two evolves are two injections.
//
// v0.154.0 (Inbox I-346; v0.150.0 was right, v0.151.0 broke it): with
// `mk: (s -> { a: g s })`, `r: mk "x"` and `f: (x -> x)`, `q: { ...(f r) }`
// met with `q: { b: 1 }` appends 2 bytes (1); written twice 3, three times
// 4; `r: mk "x"`, `s: mk "yy"` and `(f r)`, `(f s)` 6 (3); `r`, `s` alike,
// spread in `q` and in `p`, 4 (2); a random field reads two values
// (`_.q.a = _.r.a` is `#false`). Q-151 builds the two writes of a coordinate
// into a record in the write's universe; `f r` there gives back a record of
// copies of `r`'s fields, which read back are no node's, and the commit does
// `r`'s effect again for the copy. Q-153 made a spread written as a name
// read that name; a spread whose source is not written as one was not.
//
// r1 — a name's record through a function, spread, is read ("x" appends 1).
// r2 — two names are two; met with other records, each name's field is its.
// r3 — what is read is the name's value (random).
//
// Not here (named in the order): a record a call makes, given to a function
// and spread (`{ ...(f (mk "x")) }`), appends one more on every version
// (I-052); a spread at the root of a call (`...(mk "x")`, `...(f r)`) is
// done twice, or at evolve, on every version (new Inbox row).

use std::fs;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const G: &str = "g: (s -> ~%Io./append_file (\"a.log\", s))";
const MK: &str = "mk: (s -> { a: g s })";
const R: &str = "r: mk \"x\"\nf: (x -> x)";
const RN: &str = "mkr: (s -> { a: ~%Math./random (), t: s })\nr: mkr \"x\"\nf: (x -> x)";
const T: &str = "#true ;; %effect: #io";
const T2: &str = "[#true ;; %effect: #io, #true ;; %effect: #io]";
const TB: &str = "[#true ;; %effect: #io, 1]"; // AMENDED 2026-12-18 for Q-185 (ruling 6): a field read carries its own effect
const N: &str = "#true ;; %effect: #nondet";

// A step is a file. It evolves and then commits ("e<rc>:<bytes>/c<rc>:<bytes>"),
// or, written "+…", only evolves ("e<rc>:<bytes>"). "{G}" is the closure,
// "{MK}" a function that makes a record applying it ("x" appends 1), "{R}"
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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("readname-{tag}"));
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
    s.replace("{RN}", RN).replace("{R}", R).replace("{MK}", MK).replace("{G}", G)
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
    std::env::var_os("Q155_PRINT").is_some()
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

// r1: a name's record through a function, spread, is read.
const READS: &[Case] = &[
    ("(f r) spread, then a sibling", &["{G}\n{MK}\n{R}\nq: { ...(f r) }\nq: { b: 1 }"], "[_.q.a, _.q.b]", "e0:0/c0:1", TB),
    ("(f r) spread, then a sibling, reading r", &["{G}\n{MK}\n{R}\nq: { ...(f r) }\nq: { b: 1 }"], "[_.q.a, _.r.a]", "e0:0/c0:1", T2),
    ("(f r) spread twice", &["{G}\n{MK}\n{R}\nq: { ...(f r) }\nq: { ...(f r) }"], "_.q.a", "e0:0/c0:1", T),
    ("(f r) spread three times", &["{G}\n{MK}\n{R}\nq: { ...(f r) }\nq: { ...(f r) }\nq: { ...(f r) }"], "_.q.a", "e0:0/c0:1", T),
    ("(f r) spread, evolved again", &["+{G}\n{MK}\n{R}\nq: { ...(f r) }", "q: { ...(f r) }"], "_.q.a", "e0:0 e0:0/c0:1", T),
    ("(f r) spread, then a reader", &["{G}\n{MK}\n{R}\nq: { ...(f r) }\nq: { m: a }"], "[_.q.a, _.q.m]", "e0:0/c0:1", T2),
    ("(f r) and r spread", &["{G}\n{MK}\n{R}\nq: { ...(f r) }\nq: { ...r }"], "_.q.a", "e0:0/c0:1", T),
    ("r and f first, the spread in the next evolve", &["+{G}\n{MK}\n{R}", "q: { ...(f r) }\nq: { b: 1 }"], "_.q.a", "e0:0 e0:0/c0:1", T),
    ("a function spreading its argument", &["{G}\n{MK}\n{R}\nh: (x -> { ...x })\nq: { ...(h r) }\nq: { b: 1 }"], "_.q.a", "e0:0/c0:1", T),
    ("a function spreading its argument beside a field", &["{G}\n{MK}\n{R}\nw: (x -> { ...x, b: 1 })\nq: { ...(w r) }\nq: { c: 1 }"], "[_.q.a, _.q.b]", "e0:0/c0:1", TB),
    ("a function applying f", &["{G}\n{MK}\n{R}\nf2: (x -> f x)\nq: { ...(f2 r) }\nq: { b: 1 }"], "_.q.a", "e0:0/c0:1", T),
    ("a function navigating its argument", &["{G}\n{MK}\np: { r: mk \"x\" }\nfr: (x -> x.r)\nq: { ...(fr p) }\nq: { b: 1 }"], "_.q.a", "e0:0/c0:1", T),
    ("a field of a name, through f", &["{G}\n{MK}\np: { r: mk \"x\" }\nf: (x -> x)\nq: { ...(f p.r) }\nq: { b: 1 }"], "_.q.a", "e0:0/c0:1", T),
    ("a lambda in place", &["{G}\n{MK}\n{R}\nq: { ...((x -> x) r) }\nq: { b: 1 }"], "_.q.a", "e0:0/c0:1", T),
    ("a function naming r in its body", &["{G}\n{MK}\n{R}\nk: (_ -> r)\nq: { ...(k 0) }\nq: { b: 1 }"], "_.q.a", "e0:0/c0:1", T),
    ("an alias, through f", &["{G}\n{MK}\n{R}\ns: r\nq: { ...(f s) }\nq: { b: 1 }"], "_.q.a", "e0:0/c0:1", T),
    ("a list element, through f", &["{G}\n{MK}\n{R}\nl: [r]\nq: { ...(f l.0) }\nq: { b: 1 }"], "_.q.a", "e0:0/c0:1", T),
    ("r met with a record, spread", &["{G}\n{MK}\n{R}\nq: { ...(r & { b: 1 }) }\nq: { c: 1 }"], "[_.q.a, _.q.b]", "e0:0/c0:1", TB),
    ("r met with a record, through f", &["{G}\n{MK}\n{R}\nq: { ...(f (r & { b: 1 })) }\nq: { c: 1 }"], "[_.q.a, _.q.b]", "e0:0/c0:1", TB),
    ("committed, then evolved again", &["{G}\n{MK}\n{R}\nq: { ...(f r) }\nq: { b: 1 }", "q: { ...(f r) }"], "_.q.a", "e0:0/c0:1 e0:1/c1:1", T), // AMENDED 2026-12-22 (Q-187 R-3): the same spread again is the same field (it was stored `r.a & r.a`), so there is nothing to commit; was c0
    // As v0.154.0.
    ("(f r) spread once (as v0.154.0)", &["{G}\n{MK}\n{R}\nq: { ...(f r) }"], "_.q.a", "e0:0/c0:1", T),
    ("q: f r, then a sibling (as v0.154.0)", &["{G}\n{MK}\n{R}\nq: f r\nq: { b: 1 }"], "_.q.a", "e0:0/c0:1", T),
    ("q: f r twice (as v0.154.0)", &["{G}\n{MK}\n{R}\nq: f r\nq: f r"], "_.q.a", "e0:0/c0:1", T),
    ("r spread, then a sibling (as v0.154.0)", &["{G}\n{MK}\n{R}\nq: { ...r }\nq: { b: 1 }"], "_.q.a", "e0:0/c0:1", T),
    ("a literal record named, through f (as v0.154.0)", &["{G}\nr: { a: g \"x\" }\nf: (x -> x)\nq: { ...(f r) }\nq: { b: 1 }"], "_.q.a", "e0:0/c0:1", T),
    ("r reading its own field, through f (as v0.154.0)", &["{G}\nr: { a: g \"x\", m: a }\nf: (x -> x)\nq: { ...(f r) }\nq: { b: 1 }"], "[_.q.a, _.q.m]", "e0:0/c0:1", T2),
    ("r committed, then (f r) twice (as v0.154.0)", &["{G}\n{MK}\n{R}", "q: { ...(f r) }\nq: { ...(f r) }"], "_.q.a", "e0:0/c0:1 e0:1/c0:1", T),
    ("r committed, then (f r) and a sibling (as v0.154.0)", &["{G}\n{MK}\n{R}", "q: { ...(f r) }\nq: { b: 1 }"], "_.q.a", "e0:0/c0:1 e0:1/c0:1", T),
    ("a name met with a record, spread by name (as v0.154.0)", &["{G}\n{MK}\n{R}\nt: r & { c: g \"yy\" }\nq: { ...t }\nq: { b: 1 }"], "[_.q.a, _.q.c]", "e0:0/c0:3", T2),
];

// r2: two names are two; met with other records, each name's field is its.
const TWO: &[Case] = &[
    ("r and s, (f r) and (f s)", &["{G}\n{MK}\n{R}\ns: mk \"yy\"\nq: { ...(f r) }\nq: { ...(f s) }"], "_.q.a", "e0:0/c0:3", T),
    ("r and s alike, (f r) and (f s)", &["{G}\n{MK}\n{R}\ns: mk \"x\"\nq: { ...(f r) }\nq: { ...(f s) }"], "_.q.a", "e0:0/c0:2", T),
    ("r and s alike, in q and in p, siblings", &["{G}\n{MK}\n{R}\ns: mk \"x\"\nq: { ...(f r) }\nq: { b: 1 }\np: { ...(f s) }\np: { b: 1 }"], "[_.q.a, _.p.a]", "e0:0/c0:2", T2),
    ("r and s alike, (f r) and a sibling, reading s", &["{G}\n{MK}\n{R}\ns: mk \"x\"\nq: { ...(f r) }\nq: { b: 1 }"], "[_.q.a, _.s.a]", "e0:0/c0:2", T2),
    ("r in q and in p, siblings", &["{G}\n{MK}\n{R}\nq: { ...(f r) }\nq: { b: 1 }\np: { ...(f r) }\np: { b: 1 }"], "[_.q.a, _.p.a]", "e0:0/c0:1", T2),
    ("r met with an effect field, through f", &["{G}\n{MK}\n{R}\nq: { ...(f (r & { c: g \"yy\" })) }\nq: { b: 1 }"], "[_.q.a, _.q.c]", "e0:0/c0:3", T2),
    ("r and s alike met, through f", &["{G}\n{MK}\n{R}\ns: mk \"x\"\nq: { ...(f (r & s)) }\nq: { b: 1 }"], "_.q.a", "e0:0/c0:2", T),
    // As v0.154.0.
    ("r and s alike, each spread once (as v0.154.0)", &["{G}\n{MK}\n{R}\ns: mk \"x\"\nq: { ...(f r) }\np: { ...(f s) }"], "[_.q.a, _.p.a]", "e0:0/c0:2", T2),
    ("r and s alike, spread by name (as v0.154.0)", &["{G}\n{MK}\n{R}\ns: mk \"x\"\nq: { ...r }\nq: { ...s }"], "_.q.a", "e0:0/c0:2", T),
    ("r and s, not spread (as v0.154.0)", &["{G}\n{MK}\n{R}\ns: mk \"yy\"\nq: f r\np: f s"], "[_.q.a, _.p.a]", "e0:0/c0:3", T2),
];

// r3: what is read is the name's value.
const VALUES: &[Case] = &[
    ("a random r, (f r) and a sibling", &["{RN}\nq: { ...(f r) }\nq: { b: 1 }"], "_.q.a = _.r.a", "e0:0/c0:0", N),
    ("a random r, (f r) twice", &["{RN}\nq: { ...(f r) }\nq: { ...(f r) }"], "_.q.a = _.r.a", "e0:0/c0:0", N),
    ("a random r, a function spreading it, a sibling", &["{RN}\nh: (x -> { ...x })\nq: { ...(h r) }\nq: { b: 1 }"], "_.q.a = _.r.a", "e0:0/c0:0", N),
    // As v0.154.0.
    ("a random r spread by name, a sibling (as v0.154.0)", &["{RN}\nq: { ...r }\nq: { b: 1 }"], "_.q.a = _.r.a", "e0:0/c0:0", N),
    ("a random r, q: f r (as v0.154.0)", &["{RN}\nq: f r"], "_.q.a = _.r.a", "e0:0/c0:0", N),
];

// ── r1 ── a name's record through a function, spread, is read ──

#[test]
fn r1_a_names_record_through_a_function_spread_is_read() {
    let bad = counts(READS, "r1", "R1");
    report(bad, READS.len());
}

// ── r2 ── two names are two; met, each name's field is its ──

#[test]
fn r2_two_names_are_two_and_met_each_field_is_its_names() {
    let bad = counts(TWO, "r2", "R2");
    report(bad, TWO.len());
}

// ── r3 ── what is read is the name's value ──

#[test]
fn r3_what_is_read_is_the_names_value() {
    let bad = counts(VALUES, "r3", "R3");
    report(bad, VALUES.len());
}
