// Q-166 probe: a reference absorbs nothing. A union keeps a member unless
// another member that is at least as wide absorbs it (SPEC_01 §2.4.2). A
// member that holds a live reference, at any depth, reads what the
// reference's coordinate holds when it is read (SYNTAX_07 §2 #4): it has no
// content of its own to absorb a sibling with. Read, it is a value like any
// other, and absorbs as that value.
//
// v0.165.0 (Inbox I-368; the same on v0.150.0 and v0.120.0): `a: <<_.b>>`,
// `b: 7`. In `oo eval`, `_.a | 5`, `5 | _.a`, `a | 5` read `7`;
// `_.a | _.c | 5` reads `7 | 9`; `_.a | 6 | 8` reads `7`. A list holding a
// reference drops a list beside it: `l: [<<_.b>>]`, `_.l | [5]` reads `[7]`,
// ten lists deep the same. Stored, a union written before the coordinate
// its reference reads drops the other side for good: `a: <<_.b>>`,
// `k: a | 5`, then `b: 8`, reads `8`. The absorption probe forces the
// reference where its coordinate is not seen, reads `_ ;; #no_coordinate`,
// and `5 & _` is `5`: 5 counted as inside the reference.
//
// r1 — `oo eval`: a union with a member that reads a live reference — one
//      hop, two, the bare name, two references, a reference to a record, to
//      a union, to a type; a list holding a reference, ten deep, or a
//      union with one.
// r2 — stored: a union written before the coordinate its reference reads,
//      in one commit or two; beside it the same with a name, and the
//      coordinate written first.
// r3 — absorption that touches no live reference stands, and a reference
//      once read absorbs as the value it read: `_.t | 5` with `t` reading
//      `@int` is `@int`.
// r4 — roots: a file where commit stored a union a reference had absorbed
//      a member of moves; the others keep v0.165.0's root. An effect in a
//      union beside a reference is done once (at evolve, as v0.165.0 does
//      it), and both members read.
//
// Not here: what a missing coordinate prints; `I-066`.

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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("refabsorb-{tag}"));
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

    /// Each write evolved and committed in turn: "e<rc>/c<rc>" per write.
    fn write_all(&self, writes: &[&str]) -> String {
        let mut st = Vec::new();
        for (i, src) in writes.iter().enumerate() {
            let name = format!("f{i}.n");
            fs::write(self.ws.join(&name), format!("{src}\n")).unwrap();
            let (_, er) = self.oo(&["evolve", &name]);
            let (_, cr) = self.oo(&["commit", "-m", "c"]);
            st.push(format!("e{er}/c{cr}"));
        }
        st.join(" ")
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

fn print() -> bool {
    std::env::var_os("Q166_PRINT").is_some()
}

fn check(bad: &mut Vec<String>, label: &str, got: String, want: &str) {
    if got != want {
        bad.push(format!("{label}\n      got:  {got}\n      want: {want}"));
    }
}

fn report(bad: Vec<String>, of: usize) {
    assert!(bad.is_empty(), "{} of {} wrong:\n{}", bad.len(), of, bad.join("\n"));
}

// (the writes, each its own commit; the readings: (label, what is read, the reading))
type Group = (Vec<&'static str>, Vec<(&'static str, &'static str, &'static str)>);

fn readings(groups: &[Group], tag: &str) -> (Vec<String>, usize) {
    let mut bad = Vec::new();
    let mut n = 0;
    for (i, (writes, cells)) in groups.iter().enumerate() {
        let w = Ws::new(&format!("{tag}-{i}"));
        let st = w.write_all(writes);
        let short: String = writes.join(" ; ").chars().take(60).collect();
        let want_st = vec!["e0/c0"; writes.len()].join(" ");
        check(&mut bad, &format!("`{short}` evolve/commit"), st, &want_st);
        for (label, q, want) in cells.iter() {
            n += 1;
            let got = w.read(q);
            if print() {
                println!("{tag}\t{label}\t{q}\t{got}");
            }
            check(&mut bad, &format!("{label}: `{short}` | {q}"), got, want);
        }
    }
    (bad, n)
}

const INT: &str = "{{ %kind: #type %name: \"int\" }}";

const FILE: &str = "a: <<_.b>>\nb: 7\nc: <<_.d>>\nd: 9\nh: <<_.a>>\nr: <<_.s>>\ns: { x: 1 }\nv: <<_.w>>\nw: 7 | 8\nt: <<_.u>>\nu: @int\nl: [<<_.b>>]\no: { a: <<_.b>> }";

#[test]
fn r1_in_oo_eval_a_reference_absorbs_nothing() {
    let groups: Vec<Group> = vec![
        (vec![FILE], vec![
            ("one hop", "_.a | 5", "5 | 7"),
            ("the other side first", "5 | _.a", "5 | 7"),
            ("the bare name", "a | 5", "5 | 7"),
            ("in parentheses", "(_.a) | 5", "5 | 7"),
            ("three members", "_.a | 6 | 8", "6 | 7 | 8"),
            ("two hops", "_.h | 5", "5 | 7"),
            ("two references", "_.a | _.c | 5", "5 | 7 | 9"),
            ("to a record", "_.r | { y: 2 }", "{ x: 1 } | { y: 2 }"),
            ("to a record, an atom beside", "_.r | 5", "5 | { x: 1 }"),
            ("to a union", "_.v | 5", "5 | 7 | 8"),
            ("to a type, a string beside", "_.t | \"s\"", "\"s\" | {{ %kind: #type %name: \"int\" }}"),
            ("a list holding one", "_.l | [5]", "[5] | [7]"),
            ("the list on the right", "[5] | _.l", "[5] | [7]"),
            ("a longer list beside", "_.l | [5, 6]", "[5, 6] | [7]"),
            ("already right: a record holding one", "_.o | { a: 5 }", "{ a: 5 } | { a: 7 }"),
            ("already right: in a list", "[_.a | 5]", "[5 | 7]"),
            ("already right: a literal reference", "<<_.b>> | 5", "5 | 7"),
            ("already right: the coordinate itself", "_.b | 5", "5 | 7"),
        ]),
        (vec!["d: [[[[[[[[[[<<_.b>>]]]]]]]]]]\nb: 7"], vec![
            ("ten lists deep", "_.d | [[[[[[[[[[5]]]]]]]]]]", "[[[[[[[[[[5]]]]]]]]]] | [[[[[[[[[[7]]]]]]]]]]"),
        ]),
        (vec!["p: [<<_.b>> | 9]\nb: 7"], vec![
            ("a list holding a union with one", "_.p | [5]", "[5] | [7 | 9]"),
            ("already right: a list it does hold", "_.p | [9]", "[7 | 9]"),
        ]),
    ];
    let (bad, n) = readings(&groups, "r1");
    report(bad, n);
}

#[test]
fn r2_stored_a_union_keeps_what_its_reference_had_not_read() {
    let groups: Vec<Group> = vec![
        (vec!["a: <<_.b>>\nk: a | 5", "b: 8"], vec![("written before the coordinate", "_.k", "5 | 8")]),
        (vec!["a: <<_.b>>", "k: a | 5", "b: 8"], vec![("three commits", "_.k", "5 | 8")]),
        (vec!["a: <<_.b>>\nk: _.a | 5", "b: 8"], vec![("already right: by its path", "_.k", "5 | 8")]),
        (vec!["k: <<_.zz>> | 5"], vec![("its coordinate never written", "_.k", "5 | _")]),
        (vec!["a: _.b\nk: a | 5", "b: 8"], vec![("already right: a name, not a reference", "_.k", "5 | 8")]),
        (vec!["b: 7\na: <<_.b>>\nk: a | 5"], vec![("already right: the coordinate first", "_.k", "5 | 7")]),
        (vec!["l: [<<_.b>>]\nk: l | [5]", "b: 8"], vec![("already right: a list holding one", "_.k", "[5] | [8]")]),
        (vec!["k: <<_.b>> | 5", "b: 8"], vec![("already right: a literal reference", "_.k", "5 | 8")]),
    ];
    let (bad, n) = readings(&groups, "r2");
    report(bad, n);
}

#[test]
fn r3_absorption_without_a_live_reference_stands() {
    let groups: Vec<Group> = vec![
        (vec!["n: 5\nm: @int\nc: <<_.n>>\nt: <<_.u>>\nu: @int\ng: <<_.r>>\nr: { x: 1 }\nk: c | 5\nj: t | 5"], vec![
            ("equal atoms", "5 | 5", "5"),
            ("a wider record", "{ a: 1 } | { a: 1, b: 2 }", "{ a: 1 }"),
            ("a type", "@int | 5", INT),
            ("Top", "_ | 5", "_"),
            ("a range", "1..10 | 5", "1..10"),
            ("equal lists", "[1] | [1]", "[1]"),
            ("a name", "_.n | 5", "5"),
            ("a name holding a type", "_.m | 5", INT),
            ("a reference read, equal", "_.c | 5", "5"),
            ("a reference to a type, read", "_.t | 5", INT),
            ("a reference to a record, read", "_.g | { x: 1, y: 2 }", "{ x: 1 }"),
            ("the record first", "{ x: 1, y: 2 } | _.g", "{ x: 1 }"),
            ("stored, equal", "_.k", "5"),
            ("stored, a type", "_.j", INT),
            ("a missing coordinate is kept beside", "_.zz | 5", "5 | _"),
            ("the reference read alone", "_.c", "5"),
        ]),
    ];
    let (bad, n) = readings(&groups, "r3");
    report(bad, n);
}

#[test]
fn r4_roots_and_an_effect() {
    let mut bad = Vec::new();
    let mut n = 0;
    let roots: &[(&[&str], &str)] = &[
        // moved: commit stored the union a reference had absorbed into
        (&["a: <<_.b>>\nk: a | 5", "b: 8"], "89e9c00a09efe668"),
        (&["b: 7\na: <<_.b>>\nk: a | 7"], "81c4f50ec1285719"),
        // kept
        (&["b: 7\na: <<_.b>>\nk: a | 5"], "5db292b74c876870"),
        (&["l: [<<_.b>>]\nk: l | [5]", "b: 8"], "4bfb155648589289"),
        (&["b: 7\nk: <<_.b>> | 5"], "317826b1f4ca7af3"),
        (&["k: <<_.zz>> | 5"], "7ab13db444279dfc"),
    ];
    for (i, (writes, want)) in roots.iter().enumerate() {
        n += 1;
        let w = Ws::new(&format!("r4-root-{i}"));
        let st = w.write_all(writes);
        let got = format!("{st} {}", w.root_tail());
        if print() {
            println!("r4\troot {i}\t{got}");
        }
        let short: String = writes.join(" ; ").chars().take(60).collect();
        let want_st = vec!["e0/c0"; writes.len()].join(" ");
        check(&mut bad, &format!("root of `{short}`"), got, &format!("{want_st} {want}"));
    }
    // An effect in a union beside a reference: done once, at commit.
    n += 1;
    let w = Ws::new("r4-effect");
    fs::write(w.ws.join("f.n"), "b: 7\na: <<_.b>>\nk: a | ~%Io./append_file (\"a.log\", \"x\")\n").unwrap();
    let (_, er) = w.oo(&["evolve", "f.n"]);
    let after_evolve = w.bytes();
    let (_, cr) = w.oo(&["commit", "-m", "c"]);
    let after_commit = w.bytes();
    let r = w.read("_.k");
    let got = format!("e{er}/c{cr} bytes {after_evolve} {after_commit} {} | 7 {} #true {}", w.bytes(), r.contains("7"), r.contains("#true"));
    if print() {
        println!("r4\teffect\t{got}");
    }
    check(&mut bad, "an effect beside a reference", got, "e0/c0 bytes 1 1 1 | 7 true #true true");
    report(bad, n);
}
