// Q-159 probe: a Unit written is a Unit read. `q: { u: () }` commits, reads
// back `{ u: Unit }`, and the store stays readable: a later write commits and
// reads. `x: ()` at the root commits and reads `Unit`; `[()]` reads `[Unit]`.
//
// SYNTAX_02 §2 and §4 #1: `()` is the Unit atom; all `()` are equal; `()` is
// not `{}` and not Top. The store is content-addressed: an object read back
// recomputes to the address it was stored under, or the store is corrupt
// (SPEC_02, CAID).
//
// v0.158.0 (Inbox I-351; v0.157.0, v0.150.0, v0.119.0 too): `q: { u: () }`
// commits with `Commit successful`, then every read, evolve and commit fails
// `#caid_mismatch: object at digest path is corrupt`; `x: ()` alone answers
// `Nothing to commit` and reads `_`; `l: [()]` reads `[_]`. The store writes
// a Unit as `()` and read `()` back as Top.
//
// r1 — a Unit in a record field: committed, read back, the store readable
//      after, a later write committed.
// r2 — wherever it stands: the root, a list, a tuple, a union, a closed
//      record, a hybrid, an argument; it equals `()`; and the forms that were
//      already right stay so, every other atom kind included.
// r3 — a Unit is not Top: the root of `x: ()` is not the root of `x: _`, nor
//      `[()]` the root of `[_]`.
//
// Not here: a store written by an earlier build. A record field holding a
// Unit was stored under the Unit's address, and reads back once `()` reads as
// Unit; a root name or a list element holding one was stored as Top, and stays
// so.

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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("unitread-{tag}"));
        let root = scratch.path().to_path_buf();
        let ws = root.join("ws");
        fs::create_dir_all(&ws).unwrap();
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

    fn read(&self, q: &str) -> String {
        squash(&self.oo(&["eval", "--", q]).0)
    }

    /// The source evolved and committed: "e<rc>/c<rc>".
    fn write(&self, name: &str, src: &str) -> String {
        fs::write(self.ws.join(name), format!("{src}\n")).unwrap();
        let (_, er) = self.oo(&["evolve", name]);
        let (_, cr) = self.oo(&["commit", "-m", "c"]);
        format!("e{er}/c{cr}")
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

fn check(bad: &mut Vec<String>, label: &str, got: String, want: &str) {
    if got != want {
        bad.push(format!("{label}\n      got:  {got}\n      want: {want}"));
    }
}

fn report(bad: Vec<String>, of: usize) {
    assert!(bad.is_empty(), "{} of {} wrong:\n{}", bad.len(), of, bad.join("\n"));
}

fn print() -> bool {
    std::env::var_os("Q159_PRINT").is_some()
}

// (label, the file, what is read, the reading)
type Case = (&'static str, &'static str, &'static str, &'static str);

/// Each case written and committed, read; then `z: 5` written and committed
/// in a second file, and `_.z` read: the store is still a store.
fn readings(cases: &[Case], tag: &str) -> Vec<String> {
    let mut bad = Vec::new();
    for (i, (label, src, q, want)) in cases.iter().enumerate() {
        let w = Ws::new(&format!("{tag}-{i}"));
        let st = w.write("f.n", src);
        let r = w.read(q);
        let later = w.write("g.n", "z: 5");
        let z = w.read("_.z");
        let got = format!("{st} | {r} | later {later} {z}");
        if print() {
            println!("{tag}\t{label}\t{got}");
        }
        check(&mut bad, &format!("{label}: evolve/commit | {q} | later z: 5 evolve/commit _.z"), got, &format!("e0/c0 | {want} | later e0/c0 5"));
    }
    bad
}

// r1: a Unit in a record field.
const FIELD: &[Case] = &[
    ("a field", "q: { u: () }", "_.q", "{ u: Unit }"),
    ("the field read", "q: { u: () }", "_.q.u", "Unit"),
    ("the field equals ()", "q: { u: () }", "_.q.u == ()", "#true"),
    ("a sibling field", "q: { u: (), v: 2 }", "_.q.v", "2"),
    ("another root name", "q: { u: () }\ny: 1", "_.y", "1"),
    ("a record of a Unit in a list", "l: [{ a: () }]", "_.l", "[{ a: Unit }]"),
    ("a record of a Unit at the root, read whole", "x: { a: () }", "_.x", "{ a: Unit }"),
    ("a Unit and an empty record", "q: { u: (), e: {} }", "_.q", "{ e: {} u: Unit }"),
];

// r2: wherever it stands; what was right stays so ("as v0.158.0").
const WHERE: &[Case] = &[
    ("the root", "x: ()", "_.x", "Unit"),
    ("the root, equals ()", "x: ()", "_.x == ()", "#true"),
    ("the root with a sibling", "x: ()\ny: 1", "[_.x, _.y]", "[Unit, 1]"),
    ("a list", "l: [()]", "_.l", "[Unit]"),
    ("a list element equals ()", "l: [()]", "_.l.0 == ()", "#true"),
    ("a list of mixed", "l: [1, (), #a]", "_.l", "[1, Unit, #a]"),
    ("a list in a list", "l: [[()]]", "_.l", "[[Unit]]"),
    ("a tuple in a list", "l: [(1, ())]", "_.l.0.1", "Unit"),
    ("a union", "x: () | 1", "_.x", "1 | Unit"),
    ("a closed record", "q: {{ u: () }}", "_.q.u", "Unit"),
    ("a hybrid in a list", "l: [() & { a: 1 }]", "[_.l.0, _.l.0.a]", "[Unit, 1]"),
    ("an argument", "y: (x -> x) ()", "_.y", "Unit"),
    ("two levels deep (as v0.158.0)", "q: { a: { b: () } }", "_.q", "{ a: { b: Unit } }"),
    ("() & () in a field (as v0.158.0)", "q: { u: () & () }", "_.q.u", "Unit"),
    ("a function gives it (as v0.158.0)", "f: (x -> ())\ny: f 1", "_.y", "Unit"),
    ("Top in a field stays Top (as v0.158.0)", "q: { u: _, v: 1 }", "_.q", "{ u: _ v: 1 }"),
    (
        "every other atom kind (as v0.158.0)",
        "k: { i: 1, f: 2.5, c: 1+2i, s: \"a b\", t: #ok, e: #_, b: #_|_, r: r\"a.*\", p: p\"/x/y\", y: b\"abc\", u: u\"https://e.org/a\", m: t\"2026-12-06T00:00:00Z\", n: 123456789012345678901234567890 }",
        "_.k",
        "{ b: #_|_ c: 1+2i e: #_ f: 2.5 i: 1 m: Time(\"2026-12-06T00:00:00Z\") n: 123456789012345678901234567890 p: PathLit(\"/x/y\") r: Regex(\"a.*\") s: \"a b\" t: #ok u: Uri(\"https://e.org/a\") y: b\"[97, 98, 99]\" }",
    ),
];

#[test]
fn r1_a_unit_in_a_record_field_is_read_and_the_store_stays() {
    let bad = readings(FIELD, "r1");
    report(bad, FIELD.len());
}

#[test]
fn r2_wherever_it_stands_and_what_was_right_stays() {
    let bad = readings(WHERE, "r2");
    report(bad, WHERE.len());
}

// r3: a Unit is not Top. Each side has a sibling, so both commit.
// Not claimed: `q: { u: () }` and `q: { u: () & () }` hold different roots on
// both sides (the meet is kept as written).
const DIFFER: &[(&str, &str, &str)] = &[
    ("a root name", "x: ()\ny: 1", "x: _\ny: 1"),
    ("a list element", "l: [()]\ny: 1", "l: [_]\ny: 1"),
    ("a tuple's second", "l: [(1, ())]\ny: 1", "l: [(1, _)]\ny: 1"),
];

#[test]
fn r3_a_unit_is_not_top() {
    let mut bad = Vec::new();
    let roots = |tag: &str, a: &str, b: &str| {
        let wa = Ws::new(&format!("{tag}a"));
        let wb = Ws::new(&format!("{tag}b"));
        wa.write("f.n", a);
        wb.write("f.n", b);
        (wa.root_tail(), wb.root_tail())
    };
    for (i, (label, a, b)) in DIFFER.iter().enumerate() {
        let (ra, rb) = roots(&format!("r3-d{i}"), a, b);
        if print() {
            println!("r3\t{label}\t{ra} {rb}");
        }
        let got = if ra == "-" || rb == "-" { "no root".to_string() } else if ra == rb { "one root".to_string() } else { "two roots".to_string() };
        check(&mut bad, &format!("{label}: `{a}` and `{b}`"), got, "two roots");
    }
    report(bad, DIFFER.len());
}
