// Q-167 probe: a bottom is reported where it is read. A commit reports the
// coordinates a reader reads as bottom, and nothing else (SPEC_10 §2.3.1,
// D56, Q-122); a write that makes a definition it did not write read as
// bottom is refused at evolve (the Q-122 clause), whatever way the
// definition reaches what it reads — a name, a path, or a live reference
// (D110 lists "a live reference reached through a name"). A reader reads
// through a live reference (SYNTAX_07 §2 #4).
//
// v0.166.0 (Inbox I-066; the same on v0.150.0 and v0.123.0; v0.122.0 reports
// none of these and misses a true one): a recipe that meets a live
// reference — `b: 7`, `k: <<_.b>> & 7`; `a: <<_.b>>`, `k: a + 1`; a call
// through a reference; in a record, in a list — commits and prints
// `#conflict at k`, and the commit stores `reported_bottoms: ["k #conflict"]`
// in its digest; every later commit prints it again. The reader reads 7, 6.
// The walk that finds bottoms kept live references unread
// (`preserve_refs`), so the recipe met an unread reference. With a bottom
// already (falsely) there, the evolve gate also let a later write through:
// `a: <<_.b>>`, `k: a & 5`, then `b: 8`, commits and stores the bottom,
// where the same with a name or a path is refused.
//
// r1 — no reader reads bottom: commit prints no conflict and stores no
//      report; a later commit prints none either.
// r2 — true bottoms are still reported, at the coordinate a reader reads
//      them, and again by later commits.
// r3 — evolve: a later write that makes a recipe over a reference read
//      bottom is refused, as with a name or a path; one that does not is
//      taken.
// r4 — roots do not move (the report is the commit's, not the root's); a
//      recipe chain over references, under the depth horizon, commits in
//      the time it did.
//
// Not here: the cost past the depth horizon (the order's Q4).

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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("botread-{tag}"));
        let root = scratch.path().to_path_buf();
        let ws = root.join("ws");
        fs::create_dir_all(&ws).unwrap();
        Ws { _scratch: scratch, root, ws }
    }

    /// Run `oo` capped at 3 GB, killed after 120 s: (output, rc). The output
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
            if start.elapsed() > Duration::from_secs(120) {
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

    /// Each write evolved and committed in turn: "e<rc>/c<rc>[what commit
    /// printed before it succeeded]" per write.
    fn write_all(&self, writes: &[&str]) -> String {
        let mut st = Vec::new();
        for (i, src) in writes.iter().enumerate() {
            let name = format!("f{i}.n");
            fs::write(self.ws.join(&name), format!("{src}\n")).unwrap();
            let (_, er) = self.oo(&["evolve", &name]);
            let (co, cr) = self.oo(&["commit", "-m", "c"]);
            let said = match co.find("Commit successful") {
                Some(i) => squash(&co[..i]),
                None => "no commit".into(),
            };
            st.push(format!("e{er}/c{cr}[{said}]"));
        }
        st.join(" ")
    }

    /// What HEAD's commit object stores as `reported_bottoms`, or "-".
    fn reported(&self) -> String {
        let head = fs::read_to_string(self.ws.join(".oo").join("HEAD")).unwrap_or_default();
        let hex = head.trim().rsplit(':').next().unwrap_or("").to_string();
        if hex.len() < 3 {
            return "no head".into();
        }
        let p = self.ws.join(".oo").join("objects").join("sha256").join(&hex[..2]).join(&hex[2..]);
        let text = String::from_utf8_lossy(&fs::read(p).unwrap_or_default()).to_string();
        match text.find("reported_bottoms:") {
            Some(i) => {
                let rest = &text[i + "reported_bottoms:".len()..];
                let end = rest.find(']').map(|e| e + 1).unwrap_or(rest.len());
                squash(&rest[..end])
            }
            None => "-".into(),
        }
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
    std::env::var_os("Q167_PRINT").is_some()
}

fn check(bad: &mut Vec<String>, label: &str, got: String, want: &str) {
    if got != want {
        bad.push(format!("{label}\n      got:  {got}\n      want: {want}"));
    }
}

fn report(bad: Vec<String>, of: usize) {
    assert!(bad.is_empty(), "{} of {} wrong:\n{}", bad.len(), of, bad.join("\n"));
}

// (label, the writes, each its own commit; what evolve/commit said; what HEAD
// stores as reported; the readings: (what is read, the reading))
type Cell = (&'static str, Vec<&'static str>, &'static str, &'static str, Vec<(&'static str, &'static str)>);

fn cells(cells: &[Cell], tag: &str) -> (Vec<String>, usize) {
    let mut bad = Vec::new();
    let mut n = 0;
    for (i, (label, writes, want_st, want_rep, reads)) in cells.iter().enumerate() {
        let w = Ws::new(&format!("{tag}-{i}"));
        n += 1;
        let st = w.write_all(writes);
        let rep = w.reported();
        let mut got = format!("{st} | {rep}");
        let mut want = format!("{want_st} | {want_rep}");
        for (q, r) in reads.iter() {
            got.push_str(&format!(" | {q} => {}", w.read(q)));
            want.push_str(&format!(" | {q} => {r}"));
        }
        if print() {
            println!("{tag}\t{label}\t{got}");
        }
        check(&mut bad, label, got, &want);
    }
    (bad, n)
}

const CONFLICT: &str = "_|_ ;; %cause: #conflict";

#[test]
fn r1_what_no_reader_reads_as_bottom_is_not_reported() {
    let c: Vec<Cell> = vec![
        ("a call through a reference", vec!["g: (s -> s)\nt: <<g>>\nk: t \"x\""], "e0/c0[]", "-", vec![("_.k", "\"x\"")]),
        ("arithmetic on a field holding one", vec!["a: <<_.b>>\nb: 5\nk: _.a + 1"], "e0/c0[]", "-", vec![("_.k", "6")]),
        ("arithmetic on a literal one", vec!["b: 5\nk: <<_.b>> + 1"], "e0/c0[]", "-", vec![("_.k", "6")]),
        ("a meet with a literal one", vec!["b: 7\nk: <<_.b>> & 7"], "e0/c0[]", "-", vec![("_.k", "7")]),
        ("a meet with a type", vec!["b: 7\na: <<_.b>>\nk: a & @int"], "e0/c0[]", "-", vec![("_.k", "7")]),
        ("in a record", vec!["b: 7\nr: { k: <<_.b>> & 7 }"], "e0/c0[]", "-", vec![("_.r.k", "7")]),
        ("in a list", vec!["b: 7\nl: [<<_.b>> & 7]"], "e0/c0[]", "-", vec![("_.l", "[7]")]),
        ("passed to a function", vec!["b: 5\nf: (x -> x + 1)\nk: f (<<_.b>>)"], "e0/c0[]", "-", vec![("_.k", "6")]),
        ("read by a function", vec!["b: 5\na: <<_.b>>\nf: (x -> x + a)\nk: f 1"], "e0/c0[]", "-", vec![("_.k", "6")]),
        ("two hops", vec!["b: 5\nc: <<_.b>>\na: <<_.c>>\nk: a + 1"], "e0/c0[]", "-", vec![("_.k", "6")]),
        ("to a union", vec!["b: 5 | 6\na: <<_.b>>\nk: a & 5"], "e0/c0[]", "-", vec![("_.k", "5")]),
        ("to a record, met", vec!["b: { x: 1 }\na: <<_.b>>\nk: a & { y: 2 }"], "e0/c0[]", "-", vec![("_.k", "{ x: 1 y: 2 }")]),
        ("the universe, met", vec!["b: 1\nk: <<_.>> & { z: 2 }"], "e0/c0[]", "-", vec![("_.k.z", "2")]),
        ("its coordinate never written", vec!["a: <<_.b>>\nk: a + 1"], "e0/c0[]", "-", vec![("_.k", "_")]),
        ("a ring of references", vec!["a: <<_.c>>\nc: <<_.a>>\nk: a + 1"], "e0/c0[]", "-", vec![("_.k", "_")]),
        ("two fields", vec!["a: <<_.b>>\nb: 5\nk: a + 1\nm: a & 5"], "e0/c0[]", "-", vec![("_.k", "6"), ("_.m", "5")]),
        ("a later commit", vec!["a: <<_.b>>\nb: 5\nk: a + 1", "z: 1"], "e0/c0[] e0/c0[]", "-", vec![("_.k", "6")]),
        ("the coordinate written later", vec!["a: <<_.b>>\nk: a + 1", "b: 5"], "e0/c0[] e0/c0[]", "-", vec![("_.k", "6")]),
        ("already right: a bare reference", vec!["b: 7\na: <<_.b>>\nk: a"], "e0/c0[]", "-", vec![("_.k", "7")]),
        ("already right: a path", vec!["b: 7\nk: _.b & 7"], "e0/c0[]", "-", vec![("_.k", "7")]),
        ("already right: a comparison", vec!["b: 7\na: <<_.b>>\nk: a = 7"], "e0/c0[]", "-", vec![("_.k", "#true")]),
    ];
    let (bad, n) = cells(&c, "r1");
    report(bad, n);
}

#[test]
fn r2_a_true_bottom_is_still_reported() {
    let c: Vec<Cell> = vec![
        ("a reference met with another value", vec!["b: 7\nk: <<_.b>> & 5"], "e0/c0[#conflict at k]", "[\"k #conflict\"]", vec![("_.k", "_|_ ;; %cause: #conflict ;; Incompatible types: 5 vs 7")]), // AMENDED 2026-12-21 for Q-187 (the conjuncts in canonical order): was 7 vs 5
        ("the coordinate written in the same file", vec!["a: <<_.b>>\nk: a & 5\nb: 8"], "e0/c0[#conflict at k]", "[\"k #conflict\"]", vec![("_.k", "_|_ ;; %cause: #conflict ;; Incompatible types: 5 vs 8")]), // AMENDED 2026-12-22 (Q-187 R-3, user): the definition is kept, was CONFLICT
        ("a reference to a bottom, + 1", vec!["b: 1 & 2\nk: <<_.b>> + 1"], "e0/c0[#conflict at b #conflict at k]", "[\"b #conflict\", \"k #conflict\"]", vec![("_.k", CONFLICT)]),
        ("a field holding one to a bottom, + 1", vec!["b: 1 & 2\na: <<_.b>>\nk: a + 1"], "e0/c0[#conflict at b #conflict at k]", "[\"b #conflict\", \"k #conflict\"]", vec![("_.k", CONFLICT)]),
        ("a reference to a bottom alone", vec!["b: 1 & 2\nk: <<_.b>>"], "e0/c0[#conflict at b]", "[\"b #conflict\"]", vec![("_.k", CONFLICT)]),
        ("already right: a name to a bottom, + 1", vec!["b: 1 & 2\nk: b + 1"], "e0/c0[#conflict at b #conflict at k]", "[\"b #conflict\", \"k #conflict\"]", vec![("_.k", CONFLICT)]),
        ("already right: a plain conflict", vec!["k: 7 & 5"], "e0/c0[#conflict at k]", "[\"k #conflict\"]", vec![("_.k", CONFLICT)]),
        ("already right: again at a later commit", vec!["k: 7 & 5", "z: 1"], "e0/c0[#conflict at k] e0/c0[#conflict at k]", "[\"k #conflict\"]", vec![("_.z", "1")]),
    ];
    let (bad, n) = cells(&c, "r2");
    report(bad, n);
}

#[test]
fn r3_evolve_refuses_a_write_that_makes_a_recipe_over_a_reference_read_bottom() {
    let c: Vec<Cell> = vec![
        ("a field holding one, met", vec!["a: <<_.b>>\nk: a & 5", "b: 8"], "e0/c0[] e1/c1[no commit]", "-", vec![("_.k", "5"), ("_.b", "_")]),
        ("a field holding one, + 1, a string", vec!["a: <<_.b>>\nk: a + 1", "b: \"s\""], "e0/c0[] e1/c1[no commit]", "-", vec![("_.k", "_"), ("_.b", "_")]),
        ("a literal one in a record", vec!["r: { k: <<_.b>> & 5 }", "b: 8"], "e0/c0[] e1/c1[no commit]", "-", vec![("_.r.k", "5")]),
        ("a literal one", vec!["k: <<_.b>> & 5", "b: 8"], "e0/c0[] e1/c1[no commit]", "-", vec![("_.k", "5")]),
        ("taken: the write agrees", vec!["a: <<_.b>>\nk: a & 5", "b: 5"], "e0/c0[] e0/c0[]", "-", vec![("_.k", "5")]),
        ("already right: a name", vec!["k: b & 5", "b: 8"], "e0/c0[] e1/c1[no commit]", "-", vec![("_.k", "5")]),
        ("already right: a path", vec!["k: _.b & 5", "b: 8"], "e0/c0[] e1/c1[no commit]", "-", vec![("_.k", "5")]),
    ];
    let (bad, n) = cells(&c, "r3");
    report(bad, n);
}

#[test]
fn r4_roots_stay_and_a_chain_under_the_horizon_costs_what_it_did() {
    let mut bad = Vec::new();
    let mut n = 0;
    let roots: &[(&[&str], &str)] = &[
        (&["b: 7\nk: <<_.b>> & 7"], "e3d825298bf35bc0"), // AMENDED 2026-12-21 for Q-187 (a field's writes have one normal form): was 60bd65c569eb0f69
        (&["a: <<_.b>>\nb: 5\nk: _.a + 1"], "fa71d04af5b5dc60"),
        (&["b: 7\nr: { k: <<_.b>> & 7 }"], "9543b9039aaadef7"), // AMENDED 2026-12-18 for Q-185 (the store form): was e0fda3d619ca272c // AMENDED 2026-12-21 for Q-187 (a field's writes have one normal form): was fae0b1c6b33b4d3c
        (&["k: 7 & 5"], "aaa3a466bd9b909a"),
    ];
    for (i, (writes, want)) in roots.iter().enumerate() {
        n += 1;
        let w = Ws::new(&format!("r4-root-{i}"));
        w.write_all(writes);
        let got = w.root_tail();
        if print() {
            println!("r4\troot {i}\t{got}");
        }
        let short: String = writes.join(" ; ").chars().take(60).collect();
        check(&mut bad, &format!("root of `{short}`"), got, want);
    }
    // A recipe chain over literal references, 200 long: under the depth
    // horizon, each cell is read once.
    n += 1;
    let w = Ws::new("r4-chain");
    let src: Vec<String> = std::iter::once("k0: 1".to_string())
        .chain((1..200).map(|i| format!("k{i}: <<_.k{}>> + 1", i - 1)))
        .collect();
    fs::write(w.ws.join("f.n"), src.join("\n") + "\n").unwrap();
    let t = Instant::now();
    let (_, er) = w.oo(&["evolve", "f.n"]);
    let te = t.elapsed().as_secs_f64();
    let t = Instant::now();
    let (co, cr) = w.oo(&["commit", "-m", "c"]);
    let tc = t.elapsed().as_secs_f64();
    let got = format!("e{er}/c{cr} conflict {} | {} | evolve {} commit {}", co.contains("#conflict"), w.read("_.k199"), te < 15.0, tc < 10.0);
    if print() {
        println!("r4\tchain\t{got}\tevolve {te:.2}s commit {tc:.2}s");
    }
    check(&mut bad, "a recipe chain over references, 200", got, "e0/c0 conflict false | 200 | evolve true commit true");
    report(bad, n);
}
