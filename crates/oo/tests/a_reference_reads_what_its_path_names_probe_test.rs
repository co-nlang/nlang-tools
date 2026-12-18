// Q-162 probe: a reference reads what its path names. `<<P>>.f` reads what
// `P.f` reads — when `P` is two or more levels deep, when the member `P`
// names was written as an expression (another name, a spread, a meet, a
// call, a tuple of picked tags), and when a member holds the reference.
//
// SYNTAX_07 §4 #7: after `>>` a `.field` is ordinary postfix navigation and
// collapses — `<<x>>.field` and `x.field` are equivalent. §2 #4: a path in
// `<<…>>` is a live reference to that coordinate, bound when it is observed.
// §4 #3: `<<x>>.%field` is how a node's reflection is read.
//
// v0.161.0 (Inbox I-357, I-359; the same since v0.119.0 at least): the
// reference is read once; what a nested member or a recipe gives back is
// still a recipe, and the field step on it reads `_` — `q: { r: { a: 1 } }`
// reads `<<_.q.r>>.a` as `_`, `x: { a: 1 }`, `q: _.x` reads `<<_.q>>.a` as
// `_`, `f: (x -> { m: x })`, `q: f 1` reads `<<_.q>>.m` as `_`; a member that
// holds `<<_.q.r>>` reads `_.w.a` as `_`. The node prints whole all the
// while, and a reference given to a builtin, a meet, `=` or a function is
// read (as v0.161.0).
//
// r1 — nested literals: a field, a reflection field, a list's `%len` and
//      element, a type's `%name`, two and three levels down; arithmetic on
//      such a reading; one level down and atoms stay as they were.
// r2 — members written as expressions: another name, a spread, a meet, a
//      list's name, a tuple of picked tags, a function's result.
// r3 — a reference held: a member holding `<<_.q.r>>`, a reference to it,
//      readings written into the file, a bare name two deep, a parameter
//      inside an arrow, a hybrid node.
// r4 — the roots of files holding nested members, recipes and readings
//      through references are v0.161.0's; an effect reached through a
//      reference is done once (bytes after evolve, commit and reads).
//
// Not here: `<<_>>` reads `_` — a lone `_` is Top, and the root's reference
// is `<<_.>>`, which reads (SYNTAX_07 §2 #4; I-358 closes as no defect); a
// written `%cause` (I-362); a list with a gap (I-364).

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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("refpath-{tag}"));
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

    /// The bytes the effect has written.
    fn bytes(&self) -> usize {
        fs::read(self.ws.join("a.log")).map(|b| b.len()).unwrap_or(0)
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
    std::env::var_os("Q162_PRINT").is_some()
}

// (a file; its readings: (label, what is read, the reading))
type Group = (&'static str, &'static [(&'static str, &'static str, &'static str)]);

/// Each file written and committed in its own directory, then read.
fn readings(groups: &[Group], tag: &str) -> (Vec<String>, usize) {
    let mut bad = Vec::new();
    let mut n = 0;
    for (i, (src, cells)) in groups.iter().enumerate() {
        let w = Ws::new(&format!("{tag}-{i}"));
        let st = w.write("f.n", src);
        check(&mut bad, &format!("`{src}` evolve/commit"), st, "e0/c0");
        for (label, q, want) in cells.iter() {
            n += 1;
            let got = w.read(q);
            if print() {
                println!("{tag}\t{label}\t{q}\t{got}");
            }
            check(&mut bad, &format!("{label}: `{src}` | {q}"), got, want);
        }
    }
    (bad, n)
}

const NESTED_FILE: &str = "q: { r: { a: 1, s: { b: 2 } }, l: [1, 2], v: 1, s: \"ab\", t: @int }";

// r1: nested literals.
const NESTED: &[Group] = &[
    (NESTED_FILE, &[
        ("a field two deep", "<<_.q.r>>.a", "1"),
        ("a reflection field two deep", "<<_.q.r>>.%kind", "#combo"),
        ("a field three deep", "<<_.q.r.s>>.b", "2"),
        ("a path after the reference", "<<_.q.r>>.s.b", "2"),
        ("a list's %len two deep", "<<_.q.l>>.%len", "2"),
        ("a list's element two deep", "<<_.q.l>>.0", "1"),
        ("a type's %name two deep", "<<_.q.t>>.%name", "\"int\""),
        ("in arithmetic", "<<_.q.r>>.a + 1", "2"),
        ("one level down (as v0.161.0)", "<<_.q>>.r.a", "1"),
        ("an atom two deep (as v0.161.0)", "<<_.q.v>>.%kind", "#data"),
        ("a string two deep (as v0.161.0)", "<<_.q.s>>.%len", "2"),
        ("a field not there (as v0.161.0)", "<<_.q.r>>.zz", "_"),
        ("the node prints (as v0.161.0)", "<<_.q.r>>", "{ a: 1 s: { b: 2 } }"),
    ]),
    ("l: [{ a: 1 }, { a: 2 }]\nm: ~%List./map ((t -> { b: t.a }), _.l)", &[
        ("a builtin's list, then an element's field", "<<_.m>>.1.b", "2"),
        ("an element of a literal list (as v0.161.0)", "<<_.l.1>>.a", "2"),
        ("an element of a builtin's list (as v0.161.0)", "<<_.m.1>>.b", "2"),
    ]),
];

#[test]
fn r1_a_reference_two_levels_down_reads_its_node() {
    let (bad, n) = readings(NESTED, "r1");
    report(bad, n);
}

// r2: members written as expressions.
const RECIPE: &[Group] = &[
    ("x: { a: 1 }\nq: _.x\nm: { ..._.x }\nn: _.x & { c: 1 }\ny: [1, 2]\np: _.y", &[
        ("another name", "<<_.q>>.a", "1"),
        ("another name, %kind", "<<_.q>>.%kind", "#combo"),
        ("another name, in arithmetic", "<<_.q>>.a + 1", "2"),
        ("a spread", "<<_.m>>.a", "1"),
        ("a meet, its own field", "<<_.n>>.c", "1"),
        ("a meet, the name's field", "<<_.n>>.a", "1"),
        ("a list's name, %len", "<<_.p>>.%len", "2"),
        ("a list's name, an element", "<<_.p>>.0", "1"),
        ("collapsed (as v0.161.0)", "_.q.a", "1"),
        ("the name itself (as v0.161.0)", "<<_.x>>.a", "1"),
        ("the node prints (as v0.161.0)", "<<_.q>>", "{ a: 1 }"),
    ]),
    ("~P: #{ #a < #b }\nt: (~P.#a, ~P.#b)\nu: (1, 2)", &[
        ("a tuple of picked tags, %kind", "<<_.t>>.%kind", "#tuple"),
        ("a tuple of picked tags, %len", "<<_.t>>.%len", "2"),
        ("a tuple of picked tags, an element", "<<_.t>>.0", "#a ;; %rank: 1"),
        ("collapsed (as v0.161.0)", "_.t.%kind", "#tuple"),
        ("a literal tuple (as v0.161.0)", "<<_.u>>.0", "1"),
    ]),
    ("f: (x -> { m: x, k: [x, x] })\nq: f 1", &[
        ("a function's result", "<<_.q>>.m", "1"),
        ("a function's result, %kind", "<<_.q>>.%kind", "#combo"),
        ("a function's result, a list in it", "<<_.q>>.k.1", "1"),
        ("a list in a function's result", "<<_.q.k>>.1", "1"),
        ("given to a builtin", "~%List./sum (<<_.q>>.k)", "2"),
        ("collapsed (as v0.161.0)", "_.q.m", "1"),
        ("collapsed, given to a builtin (as v0.161.0)", "~%List./sum (_.q.k)", "2"),
    ]),
];

#[test]
fn r2_a_member_written_as_an_expression_reads_its_node() {
    let (bad, n) = readings(RECIPE, "r2");
    report(bad, n);
}

// r3: a reference held, written into the file, or not at the root.
const HELD: &[Group] = &[
    ("q: { r: { a: 1 } }\nw: <<_.q.r>>\nv: { h: <<_.q.r>> }\nn: <<_.w>>\nk: <<_.q.r>>.a\nc: { a: <<_.q.r>>.a, b: <<_.q.r>>.a + 1 }", &[
        ("a member holding the reference", "_.w.a", "1"),
        ("a reference to that member", "<<_.w>>.a", "1"),
        ("a reference to a held reference", "<<_.v.h>>.a", "1"),
        ("a reference to a reference", "_.n.a", "1"),
        ("a reference to a reference, structural", "<<_.n>>.a", "1"),
        ("a reading written in the file", "_.k", "1"),
        ("readings written in a record", "_.c.a", "1"),
        ("readings written in a record, arithmetic", "_.c.b", "2"),
        ("a held reference read through its record (as v0.161.0)", "_.v.h.a", "1"),
        ("a held reference, structural record (as v0.161.0)", "<<_.v>>.h.a", "1"),
        ("the member prints (as v0.161.0)", "_.w", "{ a: 1 }"),
    ]),
    ("q: { r: { a: { b: 1 } }, k: <<r.a>>.b, j: <<r>>.a.b }\nf: (t -> <<t.r>>.a)\ns: { r: { a: 3 } }\ni: f _.s\nx: { a: 1 }\np: { y: _.x, z: <<y>>.a }", &[
        ("a bare name two deep", "_.q.k", "1"),
        ("a parameter inside an arrow", "_.i", "3"),
        ("a member written as another name, two deep", "<<_.p.y>>.a", "1"),
        ("a bare name one deep (as v0.161.0)", "_.q.j", "1"),
        ("a bare name to another name (as v0.161.0)", "_.p.z", "1"),
    ]),
    ("q: { r: 5 & { n: 1 } }", &[
        ("a hybrid two deep, its field", "<<_.q.r>>.n", "1"),
        ("a hybrid two deep, its %val", "<<_.q.r>>.%val", "5"),
        ("collapsed (as v0.161.0)", "_.q.r", "5"),
        ("collapsed, its field (as v0.161.0)", "_.q.r.n", "1"),
        ("in arithmetic (as v0.161.0)", "<<_.q.r>> + 1", "6"),
        ("the node prints (as v0.161.0)", "<<_.q.r>>", "{ %val: 5 n: 1 }"),
    ]),
];

#[test]
fn r3_a_reference_held_or_written_reads_its_node() {
    let (bad, n) = readings(HELD, "r3");
    report(bad, n);
}

// r4: the roots are v0.161.0's (all "as v0.161.0"); an effect reached
// through a reference is done once.
const ROOTS: &[(&str, &str)] = &[
    ("q: { r: { a: 1, s: { b: 2 } }, l: [1, 2] }\ny: 1", "4ac766cbf88b5eb4"), // AMENDED 2026-12-18 for Q-185 (the store form): was a861793ec33f63ec
    ("x: { a: 1 }\nq: _.x\ny: 1", "829bc2d0fb62dfa5"),
    ("f: (x -> { m: x })\nq: f 1\ny: 1", "f3831198c49218d2"),
    ("q: { r: { a: 1 } }\nk: <<_.q.r>>.a\ny: 1", "4d2bc00548e76364"), // AMENDED 2026-12-18 for Q-185 (the store form): was a70f7e95af7452b7
    ("q: { r: { a: 1 } }\nw: <<_.q.r>>\ny: 1", "25dd3f79866bb79a"), // AMENDED 2026-12-18 for Q-185 (the store form): was 6ea5e32f05f932c9
    ("q: { r: { a: 1 } }\nc: { a: <<_.q.r>>.a, b: <<_.q.r>>.a + 1 }\ny: 1", "2c0f3889af7350c5"), // AMENDED 2026-12-18 for Q-185 (the store form): was 34f65d427fcce932
    ("x: { a: 1 }\nq: _.x\nk: <<_.q>>.a\ny: 1", "2a8ae15374b41d26"),
    ("q: { l: [1, 2, 3] }\nn: <<_.q.l>>.%len\ny: 1", "1fa40d4099a30062"), // AMENDED 2026-12-18 for Q-185 (the store form): was f460ac9ce01f7f23
    ("q: { r: { a: 1 } }\nk: <<_.q>>.r.a\ny: 1", "0a12fe1a397dfc6d"), // AMENDED 2026-12-18 for Q-185 (the store form): was c340918c79f442a8
];

const GA: &str = "g: (s -> ~%Io./append_file (\"a.log\", s))";

// (label, written after GA, readings, what they read, bytes after evolve / commit / the readings)
const ONCE: &[(&str, &str, &[&str], &str, &str)] = &[
    ("a nested member's effect, a reading in the file", "q: { r: { a: g \"x\" } }\nk: <<_.q.r>>.a",
     &["_.k", "<<_.q.r>>.a"], "#true ;; %effect: #io | #true ;; %effect: #io", "0/1/1"),
    ("another name's effect, a reading in the file", "x: { a: g \"x\" }\nq: _.x\nk: <<_.q>>.a",
     &["_.k", "<<_.q>>.a", "_.q.a"], "#true ;; %effect: #io | #true ;; %effect: #io | #true ;; %effect: #io", "0/1/1"),
    ("a function's effect (as v0.161.0)", "f: (s -> { m: g s })\nq: f \"x\"\nk: <<_.q>>.m",
     &["_.k", "<<_.q>>.m", "_.q.m"], "#true ;; %effect: #io | #true ;; %effect: #io | #true ;; %effect: #io", "0/1/1"),
];

#[test]
fn r4_the_roots_stay_and_an_effect_is_done_once() {
    let mut bad = Vec::new();
    for (i, (src, want)) in ROOTS.iter().enumerate() {
        let w = Ws::new(&format!("r4-{i}"));
        w.write("f.n", src);
        let _ = w.read("[<<_.q.r>>.a, <<_.q>>.a, _.k]");
        let got = w.root_tail();
        if print() {
            println!("r4\t{src:?}\t{got}");
        }
        check(&mut bad, &format!("the root of `{src}` (as v0.161.0)"), got, want);
    }
    for (i, (label, src, qs, want, bytes)) in ONCE.iter().enumerate() {
        let w = Ws::new(&format!("r4-once-{i}"));
        fs::write(w.ws.join("f.n"), format!("{GA}\n{src}\n")).unwrap();
        let (_, er) = w.oo(&["evolve", "f.n"]);
        let be = w.bytes();
        let (_, cr) = w.oo(&["commit", "-m", "c"]);
        let bc = w.bytes();
        let got: Vec<String> = qs.iter().map(|q| w.read(q)).collect();
        let br = w.bytes();
        let got = format!("e{er}/c{cr} {be}/{bc}/{br} | {}", got.join(" | "));
        if print() {
            println!("r4\t{label}\t{got}");
        }
        check(&mut bad, &format!("{label}: `{src}`"), got, &format!("e0/c0 {bytes} | {want}"));
    }
    report(bad, ROOTS.len() + ONCE.len());
}
