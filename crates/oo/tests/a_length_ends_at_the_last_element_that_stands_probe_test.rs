// Q-161 probe: a length ends at the last element that stands. `%len` of a
// list or a tuple counts up to the last index whose element is not a
// conflict — `<<[1, 1 & 2]>>.%len` is `1`, `<<[1 & 2]>>.%len` is `0` — however
// the list was made; a `%len` written onto a node is ignored; `~%List./len`
// answers what `%len` answers, and `~%Str./len` counts characters.
//
// SPEC_03 §5.5: `%len = max(index | Combo[index] != _|_) + 1`, the
// "non-conflict boundary", `0` for an empty list. SPEC_08 §1.1 and SPEC_09
// §6.1: `%id`, `%len`, `%cause` are reflection, made by the engine; users
// must not assign them, and an assignment is ignored or refused when the
// node converges. SYNTAX_08 §4 #1 lists three lawful engine choices; this
// engine takes (b): the write is accepted, the computed value is read.
// User ruling 2026-12-07: `~%List./len` and `~%Str./len` mean what `%len`
// means (a list's non-conflict boundary; a string's characters).
//
// v0.160.0 (Inbox I-360, I-356): every conflict element counts
// (`[1, 1 & 2]` 2, `[1 & 2, 2 & 3]` 2, `~%List./map` stores its item count);
// a written `%len` wins (`[1, 2, 3] & { %len: 2 }` 2, `l.%len: 9` 9, a
// record's `%len: 7` 7) and reaches the builtins (`~%List./sum` of a list
// whose `%len` was written 2 sums two items); `~%List./len` counts conflicts
// too; `~%Str./len ("héllo")` is 6, its bytes.
//
// r1 — `%len` of lists and tuples holding a conflict: last, only, merged, in
//      a tuple, read by path, built by a builtin or a function; and what was
//      right stays ("as v0.160.0": a conflict in the middle or first, Top, a
//      record holding a conflict, a builtin's list).
// r2 — a written `%len` is ignored, in a file and by builtins taking items;
//      `%kind` (a trait) and `%id` stay as they were.
// r3 — `oo eval`: the builtins `~%List./len` and `~%Str./len` beside `%len`.
// r4 — the roots of files holding a conflict element, a written `%len`, a
//      builtin's list and a string are v0.160.0's.
//
// Not here: a record's or an interval's `%len` (I-361, a ruling); a hybrid's
// `%len` (`"ab" & { %len: 9 }`); a written `%len` on a list a builtin built,
// which conflicts with the count the builtin stored (as v0.160.0); a written
// `%cause` (engine-made results store a real one, e.g. `%err`); structural
// reads below the top level (`<<_.q.l>>.%len` reads `_`; I-357, I-359).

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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("lenstand-{tag}"));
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
    std::env::var_os("Q161_PRINT").is_some()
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

// r1: a conflict element does not count past the last element that stands.
const STAND: &[Case] = &[
    ("a conflict last", "l: [1, 1 & 2]", "<<_.l>>.%len", "1"),
    ("a conflict last, collapsed", "l: [1, 1 & 2]", "_.l.%len", "1"),
    ("only conflicts", "l: [1 & 2, 2 & 3]", "<<_.l>>.%len", "0"),
    ("two conflicts last", "l: [1, 2, 1 & 2, 2 & 3]", "<<_.l>>.%len", "2"),
    ("a merge conflicting at its end", "l: [1, 2] & [_, 3]", "<<_.l>>.%len", "1"),
    ("a tuple", "t: (1, 1 & 2)", "<<_.t>>.%len", "1"),
    ("an element read by path", "x: 1 & 2\nl: [1, _.x]", "_.l.%len", "1"),
    ("a list a builtin built (it stores a count)", "l: ~%List./map ((x -> x & 2), [2, 1])", "<<_.l>>.%len", "1"),
    ("a builtin's list, reversed", "l: ~%List./reverse ([1 & 2, 1])", "<<_.l>>.%len", "1"),
    ("a list a function built", "f: (x -> [x, x & 2])\nm: f 1", "_.m.%len", "1"),
    ("in arithmetic", "l: [1, 1 & 2]", "<<_.l>>.%len + 1", "2"),
    ("a conflict in the middle (as v0.160.0)", "l: [1, 1 & 2, 3]", "<<_.l>>.%len", "3"),
    ("a conflict first (as v0.160.0)", "l: [1 & 2, 1]", "<<_.l>>.%len", "2"),
    ("Top is not a conflict (as v0.160.0)", "l: [1, _]", "<<_.l>>.%len", "2"),
    ("a record holding a conflict is not one (as v0.160.0)", "l: [1, { a: 1 & 2 }]", "<<_.l>>.%len", "2"),
    ("a list holding a conflicting list (as v0.160.0)", "l: [1, [1 & 2]]", "<<_.l>>.%len", "2"),
    ("a builtin's list (as v0.160.0)", "l: ~%List./range (0, 3)", "<<_.l>>.%len", "3"),
    ("an empty list (as v0.160.0)", "l: []", "<<_.l>>.%len", "0"),
];

#[test]
fn r1_a_length_ends_at_the_last_element_that_stands() {
    let bad = readings(STAND, "r1");
    report(bad, STAND.len());
}

// r2: a written `%len` is ignored.
const WRITTEN: &[Case] = &[
    ("written smaller by a merge", "l: [1, 2, 3] & { %len: 2 }", "<<_.l>>.%len", "3"),
    ("written larger by a path", "l: [1, 2, 3]\nl.%len: 9", "<<_.l>>.%len", "3"),
    ("written on a record", "q: { a: 1, %len: 7 }", "<<_.q>>.%len", "_"),
    ("written on a cocoon", "q: {{ a: 1, %len: 7 }}", "<<_.q>>.%len", "_"),
    ("a builtin sums every item", "l: [1, 2, 3]\nl.%len: 2", "~%List./sum (_.l)", "6"),
    ("a builtin takes every item", "l: [1, 2, 3]\nl.%len: 2", "~%List./flat_map ((x -> [x]), _.l)", "[1, 2, 3]"),
    ("~%List./len (as v0.160.0)", "l: [1, 2, 3]\nl.%len: 9", "~%List./len (_.l)", "3"),
    ("the list prints as it was (as v0.160.0)", "l: [1, 2, 3]\nl.%len: 9", "_.l", "[1, 2, 3]"),
    ("a written %kind is read (as v0.160.0)", "q: { a: 1, %kind: #data }", "<<_.q>>.%kind", "#data"),
    ("a written %id is not (as v0.160.0)", "w: { %id: \"x\", a: 1 }", "<<_.w>>.%id == \"x\"", "#false"),
];

#[test]
fn r2_a_written_length_is_ignored() {
    let bad = readings(WRITTEN, "r2");
    report(bad, WRITTEN.len());
}

// r3: `oo eval` in an empty directory; the builtins beside `%len`.
const EVAL: &[(&str, &str)] = &[
    ("<<[1, 1 & 2]>>.%len", "1"),
    ("<<[1 & 2]>>.%len", "0"),
    ("<<[1, 2, 3] & { %len: 2 }>>.%len", "3"),
    ("~%List./len ([1, 1 & 2])", "1"),
    ("~%List./len ([1 & 2])", "0"),
    ("~%List./len ([1, 2] & { 4: 5 })", "5"),
    ("~%Str./len (\"héllo\")", "5"),
    ("~%Str./len (\"中文字\")", "3"),
    ("~%List./len ([1, 2, 3]) (as v0.160.0)", "3"),
    ("~%List./len ({ a: 1 }) (as v0.160.0)", "0"),
    ("~%Str./len (\"abc\") (as v0.160.0)", "3"),
    ("<<\"héllo\">>.%len (as v0.160.0)", "5"),
];

#[test]
fn r3_the_builtins_answer_as_len_does() {
    let mut bad = Vec::new();
    let w = Ws::new("r3");
    for (q, want) in EVAL {
        let expr = q.trim_end_matches(" (as v0.160.0)");
        let got = w.read(expr);
        if print() {
            println!("r3\t{q}\t{got}");
        }
        check(&mut bad, q, got, want);
    }
    report(bad, EVAL.len());
}

// r4: the roots are v0.160.0's (all "as v0.160.0").
const ROOTS: &[(&str, &str)] = &[
    ("l: [1, 1 & 2]\ny: 1", "500b881a83a6813d"),
    ("l: [1, 2, 3]\nl.%len: 9\ny: 1", "4637d5a89d646816"),
    ("l: ~%List./range (0, 3)\ny: 1", "5c65175143c0aa83"),
    ("s: \"héllo\"\ny: 1", "c72cf43f22a03312"),
];

#[test]
fn r4_the_roots_stay() {
    let mut bad = Vec::new();
    for (i, (src, want)) in ROOTS.iter().enumerate() {
        let w = Ws::new(&format!("r4-{i}"));
        w.write("f.n", src);
        let _ = w.read("[<<_.l>>.%len, ~%List./len (_.l), ~%Str./len (_.s)]");
        let got = w.root_tail();
        if print() {
            println!("r4\t{src:?}\t{got}");
        }
        check(&mut bad, &format!("the root of `{src}` (as v0.160.0)"), got, want);
    }
    report(bad, ROOTS.len());
}
