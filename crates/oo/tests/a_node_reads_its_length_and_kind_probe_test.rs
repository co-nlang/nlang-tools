// Q-160 probe: a node reads its length and its kind. `<<[1, 2, 3]>>.%len` is
// `3`, in a file and by `oo eval`; a tuple's and a string's `%len` too, a
// string counting its characters. `<<x>>.%kind` names what `x` is: `#combo`
// for a record, `#data` for an atom or a node with `%val`, `#tuple`, `#enum`
// for a poset, `#type` for a type a file declares.
//
// SYNTAX_07 §3 and SYNTAX_08 §3 give `<<[1, 2, 3]>>.%len` ⟹ `3` and
// `<<@User>>.%kind` ⟹ `#type`; SPEC_03 §5.5: `%len` of a numeric combo is
// computed by the engine, max index + 1, `0` when empty; §5.3: a tuple has
// a fixed `%len`; SPEC_09 §6: `%len` is a container's length or a string's
// character count; SPEC_05 §4: `%kind` is derived at observation — `#logic`,
// `#type`, `#data` (`%val`, an atom), else `#combo`; SPEC_03 §4: a tuple is
// `#tuple`, a list `#list`, an enum `#enum`.
//
// v0.159.0 (Inbox I-352; v0.158.0, v0.157.0, v0.150.0, v0.119.0 too): every
// `%len` reads `_`, in a file and by `oo eval`; `%kind` answers only where a
// node stored one (a list, an arrow, a builtin type, a declared `%kind`), and
// `_` for a record, a tuple, an atom, a hybrid, a poset, a type a file
// declares.
//
// r1 — `%len`: lists (empty, with Top, nested, built by a builtin), tuples,
//      strings (empty, accented, CJK); collapsed and structural; a reading
//      used in arithmetic and comparison and written into the file; the
//      SYNTAX_08 line as written; a union distributes; and what was right
//      stays ("as v0.159.0").
// r2 — `%kind`, each shape; and what was right stays.
// r3 — `oo eval` answers as the file does.
// r4 — reading them writes nothing: the roots of files holding a list, a
//      tuple, a string, a record and a poset are v0.159.0's.
//
// Not here: a record's or an interval's `%len` (the spec says "container" in
// one place and "numeric combo" in another); `%kind` of a union of different
// kinds, of Top, of the root; `~%Str./len` counting bytes; a type in a field
// read through a path (`<<_.q.t>>.%name` reads `_` on v0.159.0 too); a
// name written as another name (`q: _.x`) read structurally — `<<_.q>>.a`
// reads `_` on v0.159.0 too, a plain field as well as a meta one.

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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("lenkind-{tag}"));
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
    std::env::var_os("Q160_PRINT").is_some()
}

// (label, the file, what is read, the reading)
type Case = (&'static str, &'static str, &'static str, &'static str);

/// Each case written and committed in its own directory, then read.
fn readings(cases: &[Case], tag: &str) -> Vec<String> {
    let mut bad = Vec::new();
    for (i, (label, src, q, want)) in cases.iter().enumerate() {
        let w = Ws::new(&format!("{tag}-{i}"));
        let st = w.write("f.n", src);
        let r = w.read(q);
        let got = format!("{st} | {r}");
        if print() {
            println!("{tag}\t{label}\t{got}");
        }
        check(&mut bad, &format!("{label}: `{src}` evolve/commit | {q}"), got, &format!("e0/c0 | {want}"));
    }
    bad
}

// r1: %len.
const LEN: &[Case] = &[
    ("a list", "l: [1, 2, 3]", "<<_.l>>.%len", "3"),
    ("a list, collapsed", "l: [1, 2, 3]", "_.l.%len", "3"),
    ("an empty list", "l: []", "<<_.l>>.%len", "0"),
    ("a list holding Top", "l: [1, _]", "<<_.l>>.%len", "2"),
    ("a list of lists", "l: [[1], [2, 3]]", "[<<_.l>>.%len, <<_.l.1>>.%len]", "[2, 2]"),
    ("a list a builtin built", "l: ~%List./reverse ([1, 2, 3])", "<<_.l>>.%len", "3"),
    ("a list written past its end: max index + 1", "l: [1, 2]\nl.4: 5", "<<_.l>>.%len", "5"),
    ("a tuple", "t: (1, \"a\", #t)", "<<_.t>>.%len", "3"),
    ("a string", "s: \"abc\"", "<<_.s>>.%len", "3"),
    ("an empty string", "s: \"\"", "<<_.s>>.%len", "0"),
    ("an accented string counts characters", "s: \"héllo\"", "<<_.s>>.%len", "5"),
    ("a CJK string counts characters", "s: \"中文字\"", "_.s.%len", "3"),
    ("in arithmetic", "l: [1, 2, 3]", "<<_.l>>.%len + 1", "4"),
    ("compared", "l: [1, 2, 3]", "_.l.%len == 3", "#true"),
    ("its own kind", "l: [1, 2, 3]", "<<_.l>>.%len.%kind", "#data"),
    ("written into the file", "n: <<[1, 2, 3]>>.%len\nm: <<\"héllo\">>.%len", "[_.n, _.m]", "[3, 5]"),
    ("the SYNTAX_08 line", "len: <<[1, 2, 3]>>.%len   ;; 3", "_.len", "3"),
    ("a union distributes", "v: [1] | (1, 2)", "<<_.v>>.%len", "1 | 2"),
    ("a record has none (as v0.159.0)", "q: { a: 1, b: 2 }", "<<_.q>>.%len", "_"),
    ("a number has none (as v0.159.0)", "x: 5", "<<_.x>>.%len", "_"),
    // Q-161: a written `%len` is ignored (SPEC_08 §1.1, SYNTAX_08 §4 #1 (b));
    // a record has no count of its own, so it reads `_`.
    ("a written %len is ignored", "q: { a: 1, %len: 7 }", "<<_.q>>.%len", "_"),
    ("~%List./len (as v0.159.0)", "l: [1, 2, 3]", "~%List./len (_.l)", "3"),
];

// r2: %kind.
const KIND: &[Case] = &[
    ("a record", "q: { a: 1, b: 2 }", "<<_.q>>.%kind", "#combo"),
    ("an empty record", "q: {}\ny: 1", "<<_.q>>.%kind", "#combo"),
    ("a closed record", "q: {{ a: 1 }}", "<<_.q>>.%kind", "#combo"),
    ("a record of numeric keys", "q: { 0: 1, 1: 2 }", "<<_.q>>.%kind", "#combo"),
    ("a record, collapsed", "u: { name: \"A\" }", "_.u.%kind", "#combo"),
    ("a tuple", "t: (1, 2)", "<<_.t>>.%kind", "#tuple"),
    ("a string", "s: \"abc\"", "<<_.s>>.%kind", "#data"),
    ("a number", "x: 5", "<<_.x>>.%kind", "#data"),
    ("a float", "x: 1.5", "<<_.x>>.%kind", "#data"),
    ("a tag", "x: #t", "<<_.x>>.%kind", "#data"),
    ("a Unit", "x: ()", "<<_.x>>.%kind", "#data"),
    ("a hybrid", "x: 1 & { name: \"A\" }", "<<_.x>>.%kind", "#data"),
    ("a union of atoms", "u: 1 | \"a\"", "<<_.u>>.%kind", "#data"),
    ("a poset", "x: #{ #a < #b }", "<<_.x>>.%kind", "#enum"),
    ("a declared poset", "~P: #{ #a <= #b < #c }\ny: 1", "<<~P>>.%kind", "#enum"),
    ("tags picked from a poset", "~P: #{ #a < #b }\nq: { m: ~P.#a, n: ~P.#b }", "<<_.q>>.%kind", "#combo"),
    ("ranked tags read from a poset by path", "x: #{ #a < #b }\nq: { m: _.x.#a, n: _.x.#b }", "<<_.q>>.%kind", "#combo"),
    ("a tuple of tags picked from a poset", "~P: #{ #a < #b }\nt: (~P.#a, ~P.#b)", "_.t.%kind", "#tuple"),
    ("a type the file declares", "@User: { name: @str }", "<<_.@User>>.%kind", "#type"),
    ("the SYNTAX_07 lines", "@User: { name: @str }\nkind: <<@User>>.%kind       ;; #type", "_.kind", "#type"),
    ("a list (as v0.159.0)", "l: [1, 2]", "<<_.l>>.%kind", "#list"),
    ("an arrow (as v0.159.0)", "f: (x -> x)", "<<_.f>>.%kind", "#logic"),
    ("a builtin type (as v0.159.0)", "t: @int", "<<_.t>>.%kind", "#type"),
    ("a declared kind (as v0.159.0)", "q: { a: 1, %kind: #data }", "<<_.q>>.%kind", "#data"),
];

#[test]
fn r1_a_list_a_tuple_a_string_read_their_length() {
    let bad = readings(LEN, "r1");
    report(bad, LEN.len());
}

#[test]
fn r2_a_node_reads_its_kind() {
    let bad = readings(KIND, "r2");
    report(bad, KIND.len());
}

// r3: `oo eval` in an empty directory answers as the file does.
const EVAL: &[(&str, &str)] = &[
    ("<<[1, 2, 3]>>.%len", "3"),
    ("<<[]>>.%len", "0"),
    ("[1, 2, 3].%len + 1", "4"),
    ("<<[1, 2] & { 4: 5 }>>.%len", "5"),
    ("<<(1, 2)>>.%len", "2"),
    ("<<\"héllo\">>.%len", "5"),
    ("<<{ a: 1 }>>.%kind", "#combo"),
    ("<<(1, 2)>>.%kind", "#tuple"),
    ("<<5>>.%kind", "#data"),
    ("<<#{ #a < #b }>>.%kind", "#enum"),
    ("<<{ a: @int }>>.%kind", "#type"),
    ("<<[1, 2, 3]>>.%kind (as v0.159.0)", "#list"),
];

#[test]
fn r3_oo_eval_answers_as_the_file_does() {
    let mut bad = Vec::new();
    let w = Ws::new("r3");
    for (q, want) in EVAL {
        let expr = q.trim_end_matches(" (as v0.159.0)");
        let got = w.read(expr);
        if print() {
            println!("r3\t{q}\t{got}");
        }
        check(&mut bad, q, got, want);
    }
    report(bad, EVAL.len());
}

// r4: reading writes nothing — the roots are v0.159.0's (all "as v0.159.0").
const ROOTS: &[(&str, &str)] = &[
    ("l: [1, 2, 3]\ny: 1", "ce8e1ac3e786196c"),
    ("t: (1, 2)\ny: 1", "8ae4eacd8aac1e36"),
    ("s: \"héllo\"\ny: 1", "c72cf43f22a03312"),
    ("q: { a: 1 }\ny: 1", "2c3469d2a4757c6b"),
    ("x: #{ #a < #b }\ny: 1", "c0b5f0b3bfceec1b"),
];

#[test]
fn r4_reading_them_writes_nothing() {
    let mut bad = Vec::new();
    for (i, (src, want)) in ROOTS.iter().enumerate() {
        let w = Ws::new(&format!("r4-{i}"));
        w.write("f.n", src);
        let _ = w.read("[<<_.l>>.%len, <<_.t>>.%kind, <<_.s>>.%len, <<_.q>>.%kind, <<_.x>>.%kind]");
        let got = w.root_tail();
        if print() {
            println!("r4\t{src:?}\t{got}");
        }
        check(&mut bad, &format!("the root of `{src}` (as v0.159.0)"), got, want);
    }
    report(bad, ROOTS.len());
}
