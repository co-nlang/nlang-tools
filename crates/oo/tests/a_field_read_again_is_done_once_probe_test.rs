// Q-154 probe: a field a call built, stored by a meet, read again, is the
// field already done. One written field, however it is read — walked as the
// record's field, found by a reader by name, through a list, a dotted
// write, another reader, another evolve — is done once and reads one value.
//
// SPEC_10 §2.3.1, the Q-126 clause (2): one written field, however it is
// read, is done once; clause (3): two records written alike are done each
// (D109: an application is an event). The Q-092 and Q-105 clauses: any
// grouping of the same writes gives one reading. D51: two evolves are two
// injections.
//
// v0.153.0 (Inbox I-344; v0.150.0 was right, Q-151 broke it): with
// `mk: (s -> { a: g s })`, `q: { ...(mk "x") }` and `q: { m: a }` in one
// file append 2 bytes; so do two readers, a reader in a list, a dotted
// reader, a reader in the next evolve, the reader written first, a lambda
// applied, an own method, a builtin, two levels. With a random field,
// `_.q.a = _.q.m` reads `#false`. Two applications met on the field and then
// read are done again: `x, yy` then a reader appends 6 (3), a record of two
// such fields read by two readers 18 (9); `q` and `p` each with one spread
// and a reader append 4 (2). Q-151 builds the two writes of a coordinate
// into a record in the write's universe and stores it: the field a call
// built carries the call's input on the frame that call made, which is no
// written node, and the commit kept what forcing it did on no frame at all;
// a reader that found it by name in its record kept it there, missed, and
// did it again. So did a field that is a meet of two such applications.
//
// r1 — one written field read again is done once ("x" appends 1).
// r2 — applications met on a field are each done once, however read.
// r3 — one application reads one value (random).
//
// Not here (named in the order, a new Inbox row): a name's call-made record
// spread through a function that returns it (`{ ...(f r) }`), met with
// another write, is done again at commit (v0.151.0 on; v0.150.0 right).

use std::fs;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const G: &str = "g: (s -> ~%Io./append_file (\"a.log\", s))";
const MK: &str = "mk: (s -> { a: g s })";
const M2: &str = "mk2: (s -> { a: g s, c: g (s + s) })";
const RN: &str = "mkr: (s -> { a: ~%Math./random (), t: s })";
const T: &str = "#true ;; %effect: #io";
const T2: &str = "[#true ;; %effect: #io, #true ;; %effect: #io]";
const T3: &str = "[#true ;; %effect: #io, #true ;; %effect: #io, #true ;; %effect: #io]";
const T4: &str = "[#true ;; %effect: #io, #true ;; %effect: #io, #true ;; %effect: #io, #true ;; %effect: #io]";
const N: &str = "#true ;; %effect: #nondet";

// A step is a file. It evolves and then commits ("e<rc>:<bytes>/c<rc>:<bytes>"),
// or, written "+…", only evolves ("e<rc>:<bytes>"). "{G}" is the closure,
// "{MK}" a function that makes a record applying it, "{M2}" one that makes a
// record of two such fields ("x" appends 1 and 2), "{RN}" one that makes a
// record holding a random number.
// (label, steps, the reading, the steps' bytes, what the reading reads)
type Case = (&'static str, &'static [&'static str], &'static str, &'static str, &'static str);

struct Ws {
    _scratch: nlang_interpreter::ScratchDir,
    root: std::path::PathBuf,
    ws: std::path::PathBuf,
}

impl Ws {
    fn new(tag: &str) -> Self {
        let scratch = nlang_interpreter::ScratchDir::new(&format!("readagain-{tag}"));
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
    s.replace("{MK}", MK).replace("{M2}", M2).replace("{RN}", RN).replace("{G}", G)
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
    std::env::var_os("Q154_PRINT").is_some()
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

// r1: one written field read again is done once.
const READERS: &[Case] = &[
    ("a call spread, then a reader", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { m: a }"], "[_.q.a, _.q.m]", "e0:0/c0:1", T2),
    ("a call spread, then a reader, reading the field", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { m: a }"], "_.q.a", "e0:0/c0:1", T),
    ("a call spread, then two readers", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { m: a }\nq: { n: a }"], "[_.q.m, _.q.n]", "e0:0/c0:1", T2),
    ("a call spread, then a reader and a sibling", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { m: a }\nq: { b: 1 }"], "[_.q.a, _.q.m]", "e0:0/c0:1", T2),
    ("a call spread, the reader in the next evolve", &["+{G}\n{MK}\nq: { ...(mk \"x\") }", "q: { m: a }"], "[_.q.a, _.q.m]", "e0:0 e0:0/c0:1", T2),
    ("readers in three evolves", &["+{G}\n{MK}\nq: { ...(mk \"x\") }", "+q: { m: a }", "q: { n: a }"], "[_.q.a, _.q.m, _.q.n]", "e0:0 e0:0 e0:0/c0:1", T3),
    ("the reader first, then the call spread", &["{G}\n{MK}\nq: { m: a }\nq: { ...(mk \"x\") }"], "[_.q.a, _.q.m]", "e0:0/c0:1", T2),
    ("a reader in a list", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { m: [a] }"], "_.q.m", "e0:0/c0:1", "[#true ;; %effect: #io]"),
    ("a reader reading it twice", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { m: [a, a] }"], "_.q.m", "e0:0/c0:1", T2),
    ("a dotted reader", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq.m: a"], "_.q.m", "e0:0/c0:1", T),
    ("a reader of the reader", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { m: a }\nq: { n: m }"], "[_.q.m, _.q.n]", "e0:0/c0:1", T2),
    ("a lambda applied in place, then a reader", &["{G}\nq: { ...((s -> { a: g s }) \"x\") }\nq: { m: a }"], "[_.q.a, _.q.m]", "e0:0/c0:1", T2),
    ("an own method, then a reader", &["{G}\nq: { ...(k \"x\"), k: (s -> { a: g s }) }\nq: { m: a }"], "[_.q.a, _.q.m]", "e0:0/c0:1", T2),
    ("a builtin in the call, then a reader", &["mk: (s -> { a: ~%Io./append_file (\"a.log\", s) })\nq: { ...(mk \"x\") }\nq: { m: a }"], "[_.q.a, _.q.m]", "e0:0/c0:1", T2),
    ("two levels, then a reader", &["{G}\n{MK}\nq: { ...{ ...(mk \"x\") } }\nq: { m: a }"], "[_.q.a, _.q.m]", "e0:0/c0:1", T2),
    ("a record of two fields, then a reader", &["{G}\nmk: (s -> { a: g s, c: g s })\nq: { ...(mk \"x\") }\nq: { m: a }"], "[_.q.a, _.q.c, _.q.m]", "e0:0/c0:2", T3),
    ("a field of its own written alike, then a reader", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { s: \"zz\", z: g s }\nq: { m: a }"], "[_.q.a, _.q.z, _.q.m]", "e0:0/c0:3", T3),
    // As v0.153.0.
    ("a field of its own written alike (as v0.153.0)", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { s: \"zz\", z: g s }"], "[_.q.a, _.q.z]", "e0:0/c0:3", T2),
    ("a call spread, then a sibling (as v0.153.0)", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { b: 1 }"], "_.q.a", "e0:0/c0:1", T),
    ("the reader in the same record (as v0.153.0)", &["{G}\n{MK}\nq: { ...(mk \"x\"), m: a }"], "[_.q.a, _.q.m]", "e0:0/c0:1", T2),
    ("committed, then a reader (as v0.153.0)", &["{G}\n{MK}\nq: { ...(mk \"x\") }", "q: { m: a }"], "[_.q.a, _.q.m]", "e0:0/c0:1 e0:1/c0:1", T2),
    ("a reader by the root path (as v0.153.0)", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { m: _.q.a }"], "_.q.m", "e0:0/c0:1", T),
    ("a call, not spread, then a reader (as v0.153.0)", &["{G}\n{MK}\nq: mk \"x\"\nq: { m: a }"], "[_.q.a, _.q.m]", "e0:0/c0:1", T2),
    ("a literal record spread, then a reader (as v0.153.0)", &["{G}\nq: { ...{ a: g \"x\" } }\nq: { m: a }"], "[_.q.a, _.q.m]", "e0:0/c0:1", T2),
    ("in a record, a reader there (as v0.153.0)", &["{G}\n{MK}\nq: { v: { ...(mk \"x\") } }\nq: { v: { m: a } }"], "[_.q.v.a, _.q.v.m]", "e0:0/c0:1", T2),
    ("at the root, then a reader (as v0.153.0)", &["{G}\n{MK}\n...(mk \"x\")\nm: a"], "[_.a, _.m]", "e0:0/c0:1", T2),
];

// r2: applications met on a field are each done once, however read.
const MEETS: &[Case] = &[
    ("x twice, then a reader", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { ...(mk \"x\") }\nq: { m: a }"], "[_.q.a, _.q.m]", "e0:0/c0:2", T2),
    ("x, yy, then a reader", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { ...(mk \"yy\") }\nq: { m: a }"], "[_.q.a, _.q.m]", "e0:0/c0:3", T2),
    ("yy three times, then a reader", &["{G}\n{MK}\nq: { ...(mk \"yy\") }\nq: { ...(mk \"yy\") }\nq: { ...(mk \"yy\") }\nq: { m: a }"], "[_.q.a, _.q.m]", "e0:0/c0:6", T2),
    ("x, yy, the reader in the next evolve", &["+{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { ...(mk \"yy\") }", "q: { m: a }"], "[_.q.a, _.q.m]", "e0:0 e0:0/c0:3", T2),
    ("two fields, x, yy, then two readers", &["{G}\n{M2}\nq: { ...(mk2 \"x\") }\nq: { ...(mk2 \"yy\") }\nq: { m: a, n: c }"], "[_.q.a, _.q.c, _.q.m, _.q.n]", "e0:0/c0:9", T4),
    ("two fields, x, yy, then a reader of the second", &["{G}\n{M2}\nq: { ...(mk2 \"x\") }\nq: { ...(mk2 \"yy\") }\nq: { n: c }"], "_.q.n", "e0:0/c0:9", T),
    ("two holders, each a call spread and a reader", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { m: a }\np: { ...(mk \"x\") }\np: { m: a }"], "[_.q.m, _.p.m]", "e0:0/c0:2", T2),
    ("two names and a holder, alike", &["{G}\n{MK}\nr: mk \"x\"\ns: mk \"x\"\nq: { ...(mk \"x\") }\nq: { m: a }"], "[_.r.a, _.s.a, _.q.m]", "e0:0/c0:3", T3),
    ("a spread and a reader committed, then the spread again (D51)", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { m: a }", "q: { ...(mk \"x\") }"], "[_.q.a, _.q.m]", "e0:0/c0:1 e0:1/c0:2", T2),
    ("x twice, a field of its own written alike, then a reader", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { ...(mk \"x\") }\nq: { s: \"zz\", z: g s }\nq: { m: a }"], "[_.q.a, _.q.z, _.q.m]", "e0:0/c0:4", T3),
    // As v0.153.0.
    ("x twice, a field of its own written alike (as v0.153.0)", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { ...(mk \"x\") }\nq: { s: \"zz\", z: g s }"], "[_.q.a, _.q.z]", "e0:0/c0:4", T2),
    ("x, yy, a field of its own written alike (as v0.153.0)", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { ...(mk \"yy\") }\nq: { s: \"zz\", z: g s }"], "[_.q.a, _.q.z]", "e0:0/c0:5", T2),
    ("x twice, no reader (as v0.153.0)", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { ...(mk \"x\") }"], "_.q.a", "e0:0/c0:2", T),
    ("two fields, x, yy, no reader (as v0.153.0)", &["{G}\n{M2}\nq: { ...(mk2 \"x\") }\nq: { ...(mk2 \"yy\") }"], "[_.q.a, _.q.c]", "e0:0/c0:9", T2),
    ("two fields, not spread, then two readers (as v0.153.0)", &["{G}\n{M2}\nq: mk2 \"x\"\nq: mk2 \"yy\"\nq: { m: a, n: c }"], "[_.q.m, _.q.n]", "e0:0/c0:9", T2),
    ("two records written, then a reader (as v0.153.0)", &["{G}\nq: { a: g \"x\" }\nq: { a: g \"yy\" }\nq: { m: a }"], "[_.q.a, _.q.m]", "e0:0/c0:3", T2),
    ("a call twice, not spread, then a reader (as v0.153.0)", &["{G}\n{MK}\nq: mk \"x\"\nq: mk \"x\"\nq: { m: a }"], "[_.q.a, _.q.m]", "e0:0/c0:2", T2),
    ("x, yy committed, then a reader (as v0.153.0)", &["{G}\n{MK}\nq: { ...(mk \"x\") }\nq: { ...(mk \"yy\") }", "q: { m: a }"], "[_.q.a, _.q.m]", "e0:0/c0:3 e0:3/c0:3", T2),
];

// r3: one application reads one value.
const VALUES: &[Case] = &[
    ("a random field spread, then a reader", &["{RN}\nq: { ...(mkr \"x\") }\nq: { m: a }"], "_.q.a = _.q.m", "e0:0/c0:0", N),
    ("a random field spread, the reader in the next evolve", &["+{RN}\nq: { ...(mkr \"x\") }", "q: { m: a }"], "_.q.a = _.q.m", "e0:0 e0:0/c0:0", N),
    ("a random field spread, then a reader in a list", &["{RN}\nq: { ...(mkr \"x\") }\nq: { m: [a] }"], "_.q.a = _.q.m.0", "e0:0/c0:0", N),
    // As v0.153.0.
    ("a random field spread, two readers agree (as v0.153.0)", &["{RN}\nq: { ...(mkr \"x\") }\nq: { m: a }\nq: { n: a }"], "_.q.m = _.q.n", "e0:0/c0:0", N),
    ("a random field, not spread, then a reader (as v0.153.0)", &["{RN}\nq: mkr \"x\"\nq: { m: a }"], "_.q.a = _.q.m", "e0:0/c0:0", N),
];

// ── r1 ── one written field read again is done once ──

#[test]
fn r1_one_written_field_read_again_is_done_once() {
    let bad = counts(READERS, "r1", "R1");
    report(bad, READERS.len());
}

// ── r2 ── applications met on a field are each done once ──

#[test]
fn r2_applications_met_on_a_field_are_each_done_once() {
    let bad = counts(MEETS, "r2", "R2");
    report(bad, MEETS.len());
}

// ── r3 ── one application reads one value ──

#[test]
fn r3_one_application_reads_one_value() {
    let bad = counts(VALUES, "r3", "R3");
    report(bad, VALUES.len());
}
