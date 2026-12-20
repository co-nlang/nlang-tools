// Q-158 probe: a record written with a literal spread, piped into a record,
// is the record it spreads. `{ ...(1, 2) } |> { s: $.0 + $.1 }` is
// `{ 0: 1, 1: 2, s: 3 }`: the open term `$` on the right reads the input with
// its spreads landed, wherever the pipe stands and whether the answer is read
// in the session or from the store.
//
// SPEC_03 §3.1: a spread is the merge of what it spreads; its timing lets a
// forward-defined source take part, it does not make the spread's fields
// absent. SYNTAX_12 §4 #7 and QUICK_REFERENCE §7: `{ ...(1, 2) } |> { s: $.0
// + $.1 }` adds the field once the tuple is unwrapped. SYNTAX_12 (P1/P3): `|>`
// is where `$` binds, to the input. SPEC_07 §4 (bind additivity): a union
// input evolves branchwise, each branch with its own `$`.
//
// v0.157.0 (Inbox I-350; v0.119.0 too): written in a file, `ext: { ...(1, 2) }
// |> { s: $.0 + $.1 }` reads `{ 0: 1 1: 2 s: _ }`, and `oo eval` of the same
// expression `{ 0: 1 1: 2 s: 3 }`; `{ ...{ a: 1 } } |> { s: $ }` stores
// `s: {}`. A literal record holds its spreads pending; the pipe bound `$` to
// it as it was, and the store, which skips pending spreads, kept a `$` with
// none of the spread's fields. A union input was wrong in the session too:
// `({ ...{ a: 1 } } | { ...{ a: 2 } }) |> { s: $.a }` gave `s: 1` to both.
//
// r1 — a literal spread piped into a record, written at the root: `$` reads
//      its fields.
// r2 — the same wherever it stands: a list element, a union, two pipes, a
//      meet on the right, an own field reading a sibling the spread brings, a
//      spread with a key, a reader of the field; and the forms that were
//      already right stay so.
// r3 — the spread is the record it spreads: the same root as the record
//      written out; effects are done as before.
//
// Not here: whether a list with a field (`{ ...[1, 2] } |> { s: … }`) should
// print its field (it prints `[1, 2]` on both sides; `.s` reads it).

use std::fs;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const G: &str = "g: (s -> ~%Io./append_file (\"a.log\", s))";

struct Ws {
    _scratch: nlang_interpreter::ScratchDir,
    root: std::path::PathBuf,
    ws: std::path::PathBuf,
}

impl Ws {
    fn new(tag: &str) -> Self {
        let scratch = nlang_interpreter::ScratchDir::new(&format!("spreadpipe-{tag}"));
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

    fn bytes(&self) -> usize {
        fs::read(self.ws.join("a.log")).map(|b| b.len()).unwrap_or(0)
    }

    fn read(&self, q: &str) -> String {
        squash(&self.oo(&["eval", "--", q]).0)
    }

    /// The source evolved and committed: "e<rc>:<bytes>/c<rc>:<bytes>".
    fn write(&self, src: &str) -> String {
        fs::write(self.ws.join("f.n"), format!("{}\n", src.replace("{G}", G))).unwrap();
        let (_, er) = self.oo(&["evolve", "f.n"]);
        let eb = self.bytes();
        let (_, cr) = self.oo(&["commit", "-m", "c"]);
        format!("e{er}:{eb}/c{cr}:{}", self.bytes())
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
    std::env::var_os("Q158_PRINT").is_some()
}

// (label, the file, what is read, the reading)
type Case = (&'static str, &'static str, &'static str, &'static str);

fn readings(cases: &[Case], tag: &str) -> Vec<String> {
    let mut bad = Vec::new();
    for (i, (label, src, q, want)) in cases.iter().enumerate() {
        let w = Ws::new(&format!("{tag}-{i}"));
        let st = w.write(src);
        let got = format!("{st} | {}", w.read(q));
        if print() {
            println!("{tag}\t{label}\t{got}");
        }
        check(&mut bad, &format!("{label}: evolve/commit | {q}"), got, &format!("e0:0/c0:0 | {want}"));
    }
    bad
}

// r1: written at the root, `$` reads the spread's fields.
const ROOT: &[Case] = &[
    ("a tuple spread", "ext: { ...(1, 2) } |> { s: $.0 + $.1 }", "_.ext", "{ 0: 1 1: 2 s: 3 }"),
    ("a record spread", "ext: { ...{ a: 1, b: 2 } } |> { s: $.a + $.b }", "_.ext", "{ a: 1 b: 2 s: 3 }"),
    ("two spreads", "ext: { ...{ a: 1 }, ...{ b: 2 } } |> { s: $.a + $.b }", "_.ext", "{ a: 1 b: 2 s: 3 }"),
    ("in parentheses", "ext: ({ ...(1, 2) }) |> { s: $.0 + $.1 }", "_.ext", "{ 0: 1 1: 2 s: 3 }"),
    ("a spread of a spread", "ext: { ...{ ...{ a: 1 } } } |> { s: $.a }", "_.ext", "{ a: 1 s: 1 }"),
    ("the whole $", "ext: { ...{ a: 1 } } |> { s: $ }", "_.ext", "{ a: 1 s: { a: 1 } }"),
    ("$ read inside a record", "ext: { ...{ a: 1 } } |> { s: { v: $.a }.v }", "_.ext", "{ a: 1 s: 1 }"),
    ("$ in a nested record", "ext: { ...{ a: 1 } } |> { s: $.a, w: { x: $.a } }", "_.ext", "{ a: 1 s: 1 w: { x: 1 } }"),
    ("a list's field", "ext: { ...[1, 2] } |> { s: $.0 + $.1 }", "_.ext.s", "3"),
    ("QUICK_REFERENCE §7, as written", "ext: { ...(1, 2) } |> { s: $.0 + $.1 }     ;; 顯式拆封後才可加欄位", "_.ext.s", "3"),
];

// r2: wherever it stands; and what was right stays so ("as v0.157.0").
const WHERE: &[Case] = &[
    ("a spread with a key", "ext: { ...{ a: 1 }, k: 5 } |> { s: $.a + $.k }", "_.ext", "{ a: 1 k: 5 s: 6 }"),
    ("a private field", "ext: { ...{ a: 1, ~p: 2 } } |> { s: $.a }", "_.ext", "{ a: 1 s: 1 }"),
    ("a list element", "l: [{ ...{ a: 1 } } |> { s: $.a }]", "_.l", "[{ a: 1 s: 1 }]"),
    ("a union input", "ext: ({ ...{ a: 1 } } | { ...{ a: 2 } }) |> { s: $.a }", "_.ext", "{ a: 1 s: 1 } | { a: 2 s: 2 }"),
    ("two pipes", "ext: { ...{ a: 1 } } |> { s: $.a } |> { t: $.s }", "_.ext", "{ a: 1 s: 1 t: 1 }"),
    ("a reader of the field", "ext: { ...{ a: 1 } } |> { s: $.a }\nm: ext.s", "[_.m, _.ext.s]", "[1, 1]"),
    ("the right side a meet", "ext: { ...{ a: 1 } } |> ({ s: $.a } & { u: 2 })", "_.ext", "{ a: 1 s: 1 u: 2 }"),
    ("an own field reading a sibling the spread brings", "ext: { ...{ a: 1 }, b: a + 1 } |> { s: $.b }", "_.ext", "{ a: 1 b: 2 s: 2 }"),
    ("the right side a name (as v0.157.0)", "t: { s: $.a }\next: { ...{ a: 1 } } |> t", "_.ext", "{ a: 1 s: 1 }"),
    ("the right side a field (as v0.157.0)", "q: { t: { s: $.a } }\next: { ...{ a: 1 } } |> q.t", "_.ext", "{ a: 1 s: 1 }"),
    ("an own field reading a spread sibling, into a name (as v0.157.0)", "t: { s: $.b }\next: { ...{ a: 1 }, b: a + 1 } |> t", "_.ext", "{ a: 1 b: 2 s: 2 }"),
    ("in a record (as v0.157.0)", "q: { ext: { ...{ a: 1 } } |> { s: $.a } }", "_.q.ext", "{ a: 1 s: 1 }"),
    ("a name of it (as v0.157.0)", "x: { ...{ a: 1 } }\next: x |> { s: $.a }", "_.ext", "{ a: 1 s: 1 }"),
    ("a name spread (as v0.157.0)", "r: { a: 1 }\next: { ...r } |> { s: $.a }", "_.ext", "{ a: 1 s: 1 }"),
    ("a name defined later (as v0.157.0)", "ext: { ...r } |> { s: $.a }\nr: { a: 1 }", "_.ext", "{ a: 1 s: 1 }"),
    ("a name inside, defined later (as v0.157.0)", "ext: { ...{ a: k } } |> { s: $.a }\nk: 4", "_.ext", "{ a: 4 s: 4 }"),
    ("no spread (as v0.157.0)", "ext: { a: 1 } |> { s: $.a }", "_.ext", "{ a: 1 s: 1 }"),
    ("into an arrow (as v0.157.0)", "ext: { ...{ a: 1 } } |> (p -> p.a)", "_.ext", "1"),
    ("into a constant (as v0.157.0)", "ext: { ...{ a: 1 } } |> { s: 7 }", "_.ext", "{ a: 1 s: 7 }"),
    ("a table given a spread (as v0.157.0)", "/f: { @{ { a: @int } }: $.a }\nv: /f { ...{ a: 3 } }", "_.v", "3"),
];

#[test]
fn r1_a_literal_spread_piped_into_a_record_at_the_root_is_read() {
    let bad = readings(ROOT, "r1");
    report(bad, ROOT.len());
}

#[test]
fn r2_wherever_it_stands_and_what_was_right_stays() {
    let mut bad = readings(WHERE, "r2");
    // In the session too: `oo eval` of the union pipe.
    let w = Ws::new("r2-eval");
    let got = w.read("({ ...{ a: 1 } } | { ...{ a: 2 } }) |> { s: $.a }");
    if print() {
        println!("r2\teval, a union input\t{got}");
    }
    check(&mut bad, "eval, a union input", got, "{ a: 1 s: 1 } | { a: 2 s: 2 }");
    let w = Ws::new("r2-eval2");
    let got = w.read("{ ...(1, 2) } |> { s: $.0 + $.1 }");
    if print() {
        println!("r2\teval, a tuple spread (as v0.157.0)\t{got}");
    }
    check(&mut bad, "eval, a tuple spread (as v0.157.0)", got, "{ 0: 1 1: 2 s: 3 }");
    report(bad, WHERE.len() + 2);
}

// r3: the spread is the record it spreads — the same root as the record
// written out; effects as before (D129: evolve none, the commit once).
// Not claimed: a tuple's spread and `{ 0: 1, 1: 2 }` hold different roots on
// both sides, and so do a name's spread and the name (D112 keeps the
// source's spelling).
const SAME: &[(&str, &str, &str)] = &[
    ("a record spread, $.a", "ext: { ...{ a: 1 } } |> { s: $.a }", "ext: { a: 1 } |> { s: $.a }"),
    ("a record spread, the whole $", "ext: { ...{ a: 1 } } |> { s: $ }", "ext: { a: 1 } |> { s: $ }"),
    ("in a list element", "l: [{ ...{ a: 1 } } |> { s: $.a }]", "l: [{ a: 1 } |> { s: $.a }]"),
    ("into a constant (as v0.157.0)", "ext: { ...{ a: 1 } } |> { s: 7 }", "ext: { a: 1 } |> { s: 7 }"),
];

// An effect in the spread was read right on v0.157.0 too (原因未查).
const EFFECTS: &[Case] = &[
    ("an effect in the spread, not read (as v0.157.0)", "{G}\next: { ...{ a: g \"x\" } } |> { s: 1 }", "_.ext.s", "1"), // AMENDED 2026-12-18 for Q-185 (ruling 6): a field read carries its own effect
    ("an effect in the spread, read by $ (as v0.157.0)", "{G}\next: { ...{ a: g \"x\" } } |> { s: $.a }", "_.ext.s", "#true ;; %effect: #io"),
    ("an effect in a record, read by $ (as v0.157.0)", "{G}\next: { a: g \"x\" } |> { s: $.a }", "_.ext.s", "#true ;; %effect: #io"),
];

#[test]
fn r3_the_spread_is_the_record_it_spreads() {
    let mut bad = Vec::new();
    for (i, (label, a, b)) in SAME.iter().enumerate() {
        let wa = Ws::new(&format!("r3-{i}a"));
        let wb = Ws::new(&format!("r3-{i}b"));
        wa.write(a);
        wb.write(b);
        let (ra, rb) = (wa.root_tail(), wb.root_tail());
        if print() {
            println!("r3\t{label}\t{ra} {rb}");
        }
        check(&mut bad, &format!("{label}: the root, the same as the record written out"), ra, &rb);
    }
    for (i, (label, src, q, want)) in EFFECTS.iter().enumerate() {
        let w = Ws::new(&format!("r3-e{i}"));
        let st = w.write(src);
        let before = w.bytes();
        let x = w.read(q);
        let got = format!("{st} | read adds {} | {x}", w.bytes() - before);
        if print() {
            println!("r3\t{label}\t{got}");
        }
        check(&mut bad, &format!("{label}: evolve/commit | bytes the reading adds | {q}"), got, &format!("e0:0/c0:1 | read adds 0 | {want}"));
    }
    report(bad, SAME.len() + EFFECTS.len());
}
