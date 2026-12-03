// Q-153 probe: a spread of a record is that record written there. A record
// a call made, spread, is written each time it is spread; a record a name
// holds, spread, is read, as `q: r` reads it.
//
// SPEC_10 §2.3.1, the Q-126 clause (3): two records written alike are done
// each (D109: an application is an event); clause (2): one written field,
// however it is read, is done once — a field a spread brings in is written
// in its source and read in its holder. The Q-092 and Q-105 clauses: any
// grouping of the same writes gives one reading and one root. D51: two
// evolves are two injections; a commit does its own writes. D46 (2): evolve
// observes nothing.
//
// v0.152.0 (Inbox I-343; v0.150.0 was right for most of these, Q-151 and
// Q-152 broke them): with `mk: (s -> { a: g s })`, `q: { ...(mk "x") }` and
// `q: { ...(mk "yy") }` in one file append nothing and `_.q.a` reads `_`;
// so do two levels of spread, a spread beside a sibling, a record of two
// fields, a call whose input is not used, a lambda applied. `x, yy, zzz`
// appends 3 bytes, `x, yy` in two evolves 1; alike, three or four spreads
// append as two; written again over a commit, "Nothing to commit". With
// `r: mk "x"`, `q: { ...r }` written twice appends `r`'s effect again, and
// so does `q: { ...r }` met with `q: { b: 1 }`; `...r` written twice at the
// root appends it three times (v0.150.0 too). Q-151 builds two writes of a
// coordinate into records in the write's universe: the fields a call built
// carry its input, and the universe's own merge forced two such effect
// applications as bookkeeping, answering `_`, so the field went; a name's
// fields were copied in as if written there, and stored so, read back, were
// not the name's field any more; a third alike application was taken as
// held on landing; and the build itself was not bookkeeping, so a call it
// applied did an effect at evolve.
//
// r1 — a call spread is written each time: bytes after each step and the
//      reading ("x" appends 1, "yy" 2, "zzz" 3).
// r2 — a name spread is read: done once, however met (`r: mk "x"` and
//      `s: mk "yy"` append 3).
// r3 — evolve does nothing: a spread of a call met with another write.
// g1 — roots and readings: a spread is the record it spreads, written there.
//
// Not here (named in the order, new Inbox rows): a field a call spread wrote,
// read by a reader written later (`q: { m: a }`), is done again, and so is a
// name's call-made record spread through a function that returns it (v0.151.0
// on; v0.150.0 right); a name spread in a list element written twice reads
// `_` (v0.150.0 too).

use std::fs;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const G: &str = "g: (s -> ~%Io./append_file (\"a.log\", s))";
const MK: &str = "mk: (s -> { a: g s })";
const H: &str = "{MK}\nr: mk \"x\"\ns: mk \"yy\"";
const T: &str = "#true ;; %effect: #io";
const T2: &str = "[#true ;; %effect: #io, #true ;; %effect: #io]";
const T3: &str = "[#true ;; %effect: #io, #true ;; %effect: #io, #true ;; %effect: #io]";

// A step is a file. It evolves and then commits ("e<rc>:<bytes>/c<rc>:<bytes>"),
// or, written "+…", only evolves ("e<rc>:<bytes>"). "{G}" is the closure,
// "{MK}" a function that makes a record applying it, "{H}" that function and
// two names holding records it made (`r` with "x", `s` with "yy").
// (label, steps, the reading, the steps' bytes, what the reading reads)
type Case = (&'static str, &'static [&'static str], &'static str, &'static str, &'static str);

struct Ws {
    _scratch: nlang_interpreter::ScratchDir,
    root: std::path::PathBuf,
    ws: std::path::PathBuf,
}

impl Ws {
    fn new(tag: &str) -> Self {
        let scratch = nlang_interpreter::ScratchDir::new(&format!("callspread-{tag}"));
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
    s.replace("{H}", H).replace("{MK}", MK).replace("{G}", G)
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
    std::env::var_os("Q153_PRINT").is_some()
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

// r1: a call spread is written each time.
const CALLS: &[Case] = &[
    ("x, yy in one file", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { ...(mk \"yy\") }"], "_.q.a", "e0:0/c0:3", T),
    ("yy, x in one file", &["{G}\n{MK}\nq: { ...(mk \"yy\") }\nq: { ...(mk \"x\") }"], "_.q.a", "e0:0/c0:3", T),
    ("x, yy, x in one file", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { ...(mk \"yy\") }\nq: { ...(mk \"x\") }"], "_.q.a", "e0:0/c0:4", T),
    ("x, yy, zzz in one file", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { ...(mk \"yy\") }\nq: { ...(mk \"zzz\") }"], "_.q.a", "e0:0/c0:6", T),
    ("x, yy in two evolves", &["+{G}\n{MK}\nq: { ...(mk \"x\") }", "q: { ...(mk \"yy\") }"], "_.q.a", "e0:0 e0:0/c0:3", T),
    ("x committed, then yy (D51)", &["{G}\n{MK}\nq: { ...(mk \"x\") }", "q: { ...(mk \"yy\") }"], "_.q.a", "e0:0/c0:1 e0:1/c0:3", T),
    ("yy committed, then yy again (D51)", &["{G}\n{MK}\nq: { ...(mk \"yy\") }", "q: { ...(mk \"yy\") }"], "_.q.a", "e0:0/c0:2 e0:2/c0:4", T),
    ("yy three times in one file", &["{G}\n{MK}\nq: { ...(mk \"yy\") }\nq: { ...(mk \"yy\") }\nq: { ...(mk \"yy\") }"], "_.q.a", "e0:0/c0:6", T),
    ("yy four times in one file", &["{G}\n{MK}\nq: { ...(mk \"yy\") }\nq: { ...(mk \"yy\") }\nq: { ...(mk \"yy\") }\nq: { ...(mk \"yy\") }"], "_.q.a", "e0:0/c0:8", T),
    ("x four times in one file", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { ...(mk \"x\") }\nq: { ...(mk \"x\") }\nq: { ...(mk \"x\") }"], "_.q.a", "e0:0/c0:4", T),
    ("yy, three evolves", &["+{G}\n{MK}\nq: { ...(mk \"yy\") }", "+q: { ...(mk \"yy\") }", "q: { ...(mk \"yy\") }"], "_.q.a", "e0:0 e0:0 e0:0/c0:6", T),
    ("yy, four evolves", &["+{G}\n{MK}\nq: { ...(mk \"yy\") }", "+q: { ...(mk \"yy\") }", "+q: { ...(mk \"yy\") }", "q: { ...(mk \"yy\") }"], "_.q.a", "e0:0 e0:0 e0:0 e0:0/c0:8", T),
    ("yy committed, then three in one file (D51)", &["{G}\n{MK}\nq: { ...(mk \"yy\") }", "q: { ...(mk \"yy\") }\nq: { ...(mk \"yy\") }\nq: { ...(mk \"yy\") }"], "_.q.a", "e0:0/c0:2 e0:2/c0:8", T),
    ("two levels, x, yy", &["{G}\n{MK}\nq: { ...{ ...(mk \"x\") } }\nq: { ...{ ...(mk \"yy\") } }"], "_.q.a", "e0:0/c0:3", T),
    ("beside a sibling, x, yy", &["{G}\n{MK}\nq: { ...(mk \"x\"), b: 1 }\nq: { ...(mk \"yy\"), b: 1 }"], "_.q.a", "e0:0/c0:3", T),
    ("a record of two fields, x, yy", &["{G}\nmk: (s -> { a: g s, b: g s })\nq: { ...(mk \"x\") }\nq: { ...(mk \"yy\") }"], "[_.q.a, _.q.b]", "e0:0/c0:6", T2),
    ("a call whose input is not used, 1 and 2", &["{G}\nmk: (s -> { a: g \"x\" })\nq: { ...(mk 1) }\nq: { ...(mk 2) }"], "_.q.a", "e0:0/c0:2", T),
    ("a lambda applied, x, yy", &["{G}\nq: { ...((s -> { a: g s }) \"x\") }\nq: { ...((s -> { a: g s }) \"yy\") }"], "_.q.a", "e0:0/c0:3", T),
    ("at the root, x, yy", &["{G}\n{MK}\n...(mk \"x\")\n...(mk \"yy\")"], "_.a", "e0:0/c0:3", T),
    // As v0.152.0.
    ("with a field of its own, twice (as v0.152.0)", &["{G}\n{MK}\nq: { ...(mk \"x\"), c: g \"zzz\" }\nq: { ...(mk \"x\"), c: g \"zzz\" }"], "[_.q.a, _.q.c]", "e0:0/c0:8", T2),
    ("once (as v0.152.0)", &["{G}\n{MK}\nq: { ...(mk \"x\") }"], "_.q.a", "e0:0/c0:1", T),
    ("yy twice in one file (as v0.152.0)", &["{G}\n{MK}\nq: { ...(mk \"yy\") }\nq: { ...(mk \"yy\") }"], "_.q.a", "e0:0/c0:4", T),
    ("x, x, yy in one file (as v0.152.0)", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { ...(mk \"x\") }\nq: { ...(mk \"yy\") }"], "_.q.a", "e0:0/c0:4", T),
    ("in a list, x, yy (as v0.152.0)", &["{G}\n{MK}\nl: [{ ...(mk \"x\") }]\nl: [{ ...(mk \"yy\") }]"], "_.l.0.a", "e0:0/c0:3", T),
    ("dotted, x, yy (as v0.152.0)", &["{G}\n{MK}\np.q: { ...(mk \"x\") }\np.q: { ...(mk \"yy\") }"], "_.p.q.a", "e0:0/c0:3", T),
    ("one & of four (as v0.152.0)", &["{G}\n{MK}\nq: { ...(mk \"yy\") } & { ...(mk \"yy\") } & { ...(mk \"yy\") } & { ...(mk \"yy\") }"], "_.q.a", "e0:0/c0:8", T),
    ("a spread, a call and a record, yy (as v0.152.0)", &["{G}\n{MK}\nq: { ...(mk \"yy\") }\nq: mk \"yy\"\nq: { a: g \"yy\" }"], "_.q.a", "e0:0/c0:6", T),
    ("a call, not spread, x, yy (as v0.152.0)", &["{G}\n{MK}\nq: mk \"x\"\nq: mk \"yy\""], "_.q.a", "e0:0/c0:3", T),
];

// r2: a name spread is read. `{H}` appends 3 ("x" for r, "yy" for s).
const NAMES: &[Case] = &[
    ("a name spread twice", &["{G}\n{H}\nq: { ...r }\nq: { ...r }"], "_.q.a", "e0:0/c0:3", T),
    ("a name spread four times", &["{G}\n{H}\nq: { ...r }\nq: { ...r }\nq: { ...r }\nq: { ...r }"], "_.q.a", "e0:0/c0:3", T),
    ("two names spread", &["{G}\n{H}\nq: { ...r }\nq: { ...s }"], "[_.q.a, _.r.a, _.s.a]", "e0:0/c0:3", T3),
    ("a name spread, then a pure sibling", &["{G}\n{H}\nq: { ...r }\nq: { b: 1 }"], "_.q.a", "e0:0/c0:3", T),
    ("a name spread, then a call spread", &["{G}\n{H}\nq: { ...r }\nq: { ...(mk \"yy\") }"], "_.q.a", "e0:0/c0:5", T),
    ("a name spread, then another in an evolve", &["+{G}\n{H}\nq: { ...r }", "q: { ...s }"], "_.q.a", "e0:0 e0:0/c0:3", T),
    ("two literal records spread by name", &["{G}\nr: { a: g \"x\" }\ns: { a: g \"yy\" }\nq: { ...r }\nq: { ...s }"], "_.q.a", "e0:0/c0:3", T),
    ("a path spread twice", &["{G}\n{MK}\np: { r: mk \"x\" }\nq: { ...p.r }\nq: { ...p.r }"], "_.q.a", "e0:0/c0:1", T),
    ("a name beside a field of its own, then a sibling", &["{G}\n{MK}\nr: mk \"x\"\nq: { ...r, c: g \"zzz\" }\nq: { b: 1 }"], "[_.q.a, _.q.c]", "e0:0/c0:4", T2),
    ("a name spread, then a reader", &["{G}\n{MK}\nr: mk \"x\"\nq: { ...r }\nq: { m: a }"], "[_.q.a, _.q.m]", "e0:0/c0:1", T2),
    ("a literal record through a function that returns it, then a sibling", &["{G}\nr: { a: g \"x\" }\nf: (x -> x)\nq: { ...(f r) }\nq: { b: 1 }"], "_.q.a", "e0:0/c0:1", T),
    ("a name spread at the root, twice", &["{G}\n{MK}\nr: mk \"x\"\n...r\n...r"], "_.a", "e0:0/c0:1", T),
    // As v0.152.0.
    ("a name spread once (as v0.152.0)", &["{G}\n{H}\nq: { ...r }"], "_.q.a", "e0:0/c0:3", T),
    ("two names, not spread (as v0.152.0)", &["{G}\n{H}\nq: r\nq: s"], "_.q.a", "e0:0/c0:3", T),
    ("a name spread and the name (as v0.152.0)", &["{G}\n{H}\nq: { ...r }\nq: r"], "_.q.a", "e0:0/c0:3", T),
    ("a name committed, then spread twice (as v0.152.0)", &["{G}\n{MK}\nr: mk \"x\"", "q: { ...r }\nq: { ...r }"], "_.q.a", "e0:0/c0:1 e0:1/c0:1", T),
    ("one record spread by name four times (as v0.152.0)", &["{G}\nr: { a: g \"x\" }\nq: { ...r }\nq: { ...r }\nq: { ...r }\nq: { ...r }"], "_.q.a", "e0:0/c0:1", T),
];

// r3: evolve does nothing. (label, steps, all evolve-only)
const EVOLVE: &[(&str, &[&str])] = &[
    ("a name's record through a function that returns it, then a sibling", &["+{G}\n{MK}\nr: mk \"x\"\nf: (x -> x)\nq: { ...(f r) }\nq: { b: 1 }"]),
    ("a name's record through a function that returns it, twice", &["+{G}\n{MK}\nr: mk \"x\"\nf: (x -> x)\nq: { ...(f r) }\nq: { ...(f r) }"]),
    ("a literal record through a function that returns it, then a sibling", &["+{G}\nr: { a: g \"x\" }\nf: (x -> x)\nq: { ...(f r) }\nq: { b: 1 }"]),
    ("in the next evolve", &["+{G}\n{MK}\nr: mk \"x\"\nf: (x -> x)\nq: { ...(f r) }", "+q: { ...(f r) }"]),
    ("x, yy (as v0.152.0)", &["+{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { ...(mk \"yy\") }"]),
];

// g1: (label, steps, the reading); SAME names pairs whose roots and readings are one.
const SHAPES: &[(&str, &[&str], &str)] = &[
    ("spread x, yy", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { ...(mk \"yy\") }"], "_.q.a"),
    ("not spread x, yy", &["{G}\n{MK}\nq: mk \"x\"\nq: mk \"yy\""], "_.q.a"),
    ("spread yy four times", &["{G}\n{MK}\nq: { ...(mk \"yy\") }\nq: { ...(mk \"yy\") }\nq: { ...(mk \"yy\") }\nq: { ...(mk \"yy\") }"], "_.q.a"),
    ("not spread yy four times", &["{G}\n{MK}\nq: mk \"yy\"\nq: mk \"yy\"\nq: mk \"yy\"\nq: mk \"yy\""], "_.q.a"),
    ("two names spread", &["{G}\n{H}\nq: { ...r }\nq: { ...s }"], "_.q.a"),
    ("two names, not spread", &["{G}\n{H}\nq: r\nq: s"], "_.q.a"),
    ("a name spread twice", &["{G}\n{H}\nq: { ...r }\nq: { ...r }"], "_.q.a"),
    ("a name spread once", &["{G}\n{H}\nq: { ...r }"], "_.q.a"),
];

const SAME: &[(&str, &str)] = &[
    ("spread x, yy", "not spread x, yy"),
    ("spread yy four times", "not spread yy four times"),
    ("a name spread twice", "a name spread once"),
];

// ── r1 ── a call spread is written each time ──

#[test]
fn r1_a_call_spread_is_written_each_time() {
    let bad = counts(CALLS, "r1", "R1");
    report(bad, CALLS.len());
}

// ── r2 ── a name spread is read ──

#[test]
fn r2_a_name_spread_is_read() {
    let bad = counts(NAMES, "r2", "R2");
    report(bad, NAMES.len());
}

// ── r3 ── evolve does nothing ──

#[test]
fn r3_evolve_does_nothing() {
    let mut bad = Vec::new();
    for (i, (label, steps)) in EVOLVE.iter().enumerate() {
        let w = Ws::new(&format!("r3-{i}"));
        let (st, _) = w.steps(steps);
        if print() {
            println!("R3\t{label}\t{st}");
        }
        let want = vec!["e0:0"; steps.len()].join(" ");
        check(&mut bad, &format!("{label}: each evolve"), st, &want);
    }
    report(bad, EVOLVE.len());
}

// ── g1 ── a spread is the record it spreads ──

#[test]
fn g1_a_spread_is_the_record_it_spreads() {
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
