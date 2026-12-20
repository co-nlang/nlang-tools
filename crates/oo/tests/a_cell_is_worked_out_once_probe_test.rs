// Q-168 probe: a written cell is worked out once, however it is read. In one
// observation a written field is one value, whether a bare name, a path, a
// sibling field or a record's field reads it (SPEC_10 §2.3.1 Q-126 clause 2);
// the cost of judging a write is the cells it wrote (D132; Q-134 "a chain,
// each name walked once"; Q-138 "a commit works each cell out once").
//
// v0.167.0 (Inbox I-369; the same on v0.164.0): the coordinate cache that
// makes a chain of bare names linear (Q-134 at evolve, Q-138 at commit) is
// keyed by the name a bare read spells. A chain read by path
// (`k_i: _.k_{i-1}`), through a record's field (`p_i: { a: p_{i-1}.a }`,
// `p_i: { b_i: p_{i-1}.a, a: b_i }`) or by siblings in one record
// (`r: { a0: 1, a1: a0, … }`) forces the same thunks afresh for every cell
// after them: N^2 forces. 250 long, the commit takes 1.8 s (path), 1.2 s
// (field), 7.8 s (records), 2.5 s (siblings), where the bare-name chain takes
// 0.13 s; evolve 2.9 s (path) and 2.4 s (siblings) against 0.18 s. A chain
// whose head draws a random number (`k0: ~%Math./random ()`) evolves in
// 4.8 s by path and 1.4 s by siblings, where by bare names 0.30 s: the
// thunks that read an effect's cell were not kept at all.
//
// r1 — commit: each chain, 250 long, commits in at most twice the time of the
//      bare-name chain of that length, plus 0.35 s.
// r2 — evolve: the same bound; the field and record chains already evolve so.
// r3 — what a cell reads is what it read: a coordinate written later (another
//      file, another commit), a sibling a later write adds, a late bottom by
//      path or by sibling refused, an effect done once read by path or by
//      siblings, two alike written twice are two.
// r4 — roots: chains 60 long, `+ 1` each cell, keep their roots and read 60.
//
// Not here: the cost past the depth horizon (I-370), a chain of references
// at evolve (I-366), memory (the gate's cand167 mcmp).
//
// The delivery may NOT edit this file. `rustfmt` must not touch it.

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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("cellonce-{tag}"));
        let root = scratch.path().to_path_buf();
        let ws = root.join("ws");
        fs::create_dir_all(&ws).unwrap();
        Ws { _scratch: scratch, root, ws }
    }

    /// Run `oo` capped at 3 GB, killed after 120 s: (output, rc, seconds).
    /// The output goes to a file, not a pipe.
    fn oo(&self, args: &[&str]) -> (String, i32, f64) {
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
                return ("DID NOT RETURN".into(), -1, start.elapsed().as_secs_f64());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let secs = start.elapsed().as_secs_f64();
        let status = child.wait().expect("wait");
        let text = String::from_utf8_lossy(&fs::read(&out_path).unwrap_or_default()).to_string();
        let rc = status.code().unwrap_or(-1);
        if text.contains("panicked") {
            return ("PANIC".into(), rc, secs);
        }
        if text.contains("stack overflow") || text.contains("memory allocation") || (rc != 0 && text.trim().is_empty()) {
            return ("CRASHED".into(), rc, secs);
        }
        (text, rc, secs)
    }

    fn read(&self, q: &str) -> String {
        squash(&self.oo(&["eval", "--", q]).0)
    }

    /// Each step: its files evolved together, then a commit. "e<rc>/c<rc>"
    /// and what the commit printed before it succeeded, per step.
    fn steps(&self, steps: &[&[&str]]) -> String {
        let mut st = Vec::new();
        let mut n = 0;
        for files in steps {
            let mut args = vec!["evolve".to_string()];
            for src in files.iter() {
                let name = format!("f{n}.n");
                n += 1;
                fs::write(self.ws.join(&name), format!("{src}\n")).unwrap();
                args.push(name);
            }
            let a: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            let (_, er, _) = self.oo(&a);
            let (co, cr, _) = self.oo(&["commit", "-m", "c"]);
            let said = match co.find("Commit successful") {
                Some(i) => squash(&co[..i]),
                None => "no commit".into(),
            };
            st.push(format!("e{er}/c{cr}[{said}]"));
        }
        st.join(" ")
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
    std::env::var_os("Q168_PRINT").is_some()
}

fn check(bad: &mut Vec<String>, label: &str, got: String, want: &str) {
    if got != want {
        bad.push(format!("{label}\n      got:  {got}\n      want: {want}"));
    }
}

fn report(bad: Vec<String>, of: usize) {
    assert!(bad.is_empty(), "{} of {} wrong:\n{}", bad.len(), of, bad.join("\n"));
}

/// Timed cells run one at a time: tests in this file run in parallel, and a
/// chain weighed beside another is not weighed alone.
static WEIGH: std::sync::Mutex<()> = std::sync::Mutex::new(());

const N: usize = 250;

/// The chains, `n` long: the file and what its last cell is read by.
fn chain(kind: &str, n: usize) -> (String, String) {
    let lines: Vec<String> = match kind {
        "name" => std::iter::once("k0: 1".to_string()).chain((1..n).map(|i| format!("k{i}: k{}", i - 1))).collect(),
        "path" => std::iter::once("k0: 1".to_string()).chain((1..n).map(|i| format!("k{i}: _.k{}", i - 1))).collect(),
        "field" => std::iter::once("p0: { a: 1 }".to_string()).chain((1..n).map(|i| format!("p{i}: {{ a: p{}.a + 1 }}", i - 1))).collect(),
        "records" => std::iter::once("p0: { b0: 1, a: b0 }".to_string()).chain((1..n).map(|i| format!("p{i}: {{ b{i}: p{}.a, a: b{i} }}", i - 1))).collect(),
        "effect path" => std::iter::once("k0: ~%Math./random ()".to_string()).chain((1..n).map(|i| format!("k{i}: _.k{}", i - 1))).collect(),
        "effect siblings" => vec![format!("r: {{ {} }}", std::iter::once("a0: ~%Math./random ()".to_string()).chain((1..n).map(|i| format!("a{i}: a{}", i - 1))).collect::<Vec<_>>().join(", "))],
        "siblings" => vec![format!("r: {{ {} }}", std::iter::once("a0: 1".to_string()).chain((1..n).map(|i| format!("a{i}: a{}", i - 1))).collect::<Vec<_>>().join(", "))],
        _ => unreachable!(),
    };
    let q = match kind {
        "name" | "path" | "effect path" => format!("_.k{}", n - 1),
        "field" | "records" => format!("_.p{}.a", n - 1),
        _ => format!("_.r.a{}", n - 1),
    };
    (lines.join("\n") + "\n", q)
}

/// Evolve and commit one chain: (rc of each, seconds of each, the reading).
fn weigh(kind: &str) -> (String, f64, f64, String) {
    let w = Ws::new(&format!("w-{kind}"));
    let (src, q) = chain(kind, N);
    fs::write(w.ws.join("f.n"), src).unwrap();
    let (_, er, te) = w.oo(&["evolve", "f.n"]);
    let (_, cr, tc) = w.oo(&["commit", "-m", "c"]);
    let r = w.read(&q);
    // A chain whose head draws a random number reads that draw.
    let r = if kind.starts_with("effect") && r.starts_with("0.") && r.ends_with(";; %effect: #nondet") { "a draw".to_string() } else { r };
    (format!("e{er}/c{cr}"), te, tc, r)
}

fn want_reading(kind: &str) -> String {
    match kind {
        "field" => N.to_string(),
        k if k.starts_with("effect") => "a draw".into(),
        _ => "1".into(),
    }
}

/// r1 and r2 share the weighing: each chain against the bare-name chain.
fn cost(commit: bool, kinds: &[&str]) -> (Vec<String>, usize) {
    let _alone = WEIGH.lock().unwrap_or_else(|e| e.into_inner());
    let mut bad = Vec::new();
    let (st0, te0, tc0, r0) = weigh("name");
    let base = if commit { tc0 } else { te0 };
    check(&mut bad, "the bare-name chain", format!("{st0} | {r0}"), "e0/c0 | 1");
    let mut n = 1;
    for kind in kinds {
        n += 1;
        let (st, te, tc, r) = weigh(kind);
        let t = if commit { tc } else { te };
        let ok = t <= 2.0 * base + 0.35;
        if print() {
            println!("{}\t{kind}\t{st} evolve {te:.2}s commit {tc:.2}s (name {te0:.2}s {tc0:.2}s) | {r}", if commit { "r1" } else { "r2" });
        }
        let what = if commit { "commit" } else { "evolve" };
        let got = format!("{st} | {r} | {what} {}", if ok { "within".to_string() } else { format!("{t:.2}s against {base:.2}s") });
        check(&mut bad, &format!("{kind} chain, {N} long"), got, &format!("e0/c0 | {} | {what} within", want_reading(kind)));
    }
    (bad, n)
}

#[test]
fn r1_a_chain_commits_in_the_cells_it_wrote() {
    // path, field, records, siblings: targets; the effect-headed: already right.
    let (bad, n) = cost(true, &["path", "field", "records", "siblings", "effect path", "effect siblings"]);
    report(bad, n);
}

#[test]
fn r2_a_chain_evolves_in_the_cells_it_wrote() {
    // path, siblings, and both headed by an effect: targets; field, records:
    // already right.
    let (bad, n) = cost(false, &["path", "siblings", "effect path", "effect siblings", "field", "records"]);
    report(bad, n);
}

// (label, steps — each the files evolved together, then a commit; what
// evolve/commit said; the readings)
type Cell = (&'static str, Vec<Vec<&'static str>>, &'static str, Vec<(&'static str, &'static str)>);

#[test]
fn r3_what_a_cell_reads_is_what_it_read() {
    let c: Vec<Cell> = vec![
        ("a coordinate in another file, by path", vec![vec!["k1: _.k0 + 1\nk2: _.k1 + 1\nm: k2", "k0: 5"]], "e0/c0[]", vec![("_.k2", "7"), ("_.m", "7")]),
        ("a coordinate in a later commit, by path", vec![vec!["k1: _.k0 + 1\nk2: _.k1 + 1"], vec!["k0: 5"]], "e0/c0[] e0/c0[]", vec![("_.k2", "7")]),
        ("a record in a later commit, by field", vec![vec!["p1: { a: p0.a + 1 }\np2: { a: p1.a + 1 }"], vec!["p0: { a: 5 }"]], "e0/c0[] e0/c0[]", vec![("_.p2.a", "7")]),
        ("a sibling a later write adds", vec![vec!["r: { a1: a0 + 1, a2: a1 + 1 }"], vec!["r: { a0: 5 }"]], "e0/c0[] e0/c0[]", vec![("_.r.a2", "7")]),
        ("a chain by path, its head met later", vec![vec!["k0: 1\nk1: _.k0 + 1\nk2: _.k1 + 1"], vec!["k0: 1 | 2"]], "e0/c0[] e0/c1[no commit]", vec![("_.k2", "3")]),
        ("a chain by path to a bottom", vec![vec!["k0: 1 & 2\nk1: _.k0 + 1\nk2: _.k1 + 1"]], "e0/c0[#conflict at k0 #conflict at k1 #conflict at k2]", vec![("_.k2", "_|_ ;; %cause: #conflict")]),
        ("a late bottom by path is refused", vec![vec!["k1: _.k0 + 1\nk2: _.k1 & 6"], vec!["k0: 7"]], "e0/c0[] e1/c1[no commit]", vec![("_.k2", "6"), ("_.k0", "_")]),
        ("a late bottom by sibling is refused", vec![vec!["r: { a1: a0 + 1, a2: a1 & 6 }"], vec!["r: { a0: 7 }"]], "e0/c0[] e1/c1[no commit]", vec![("_.r.a2", "6"), ("_.r.a0", "_")]),
        ("an effect read twice by path is done once", vec![vec!["q: { a: ~%Math./random (), b: _.q.a, e: _.q.a = _.q.b }"]], "e0/c0[]", vec![("_.q.e", "#true ;; %effect: #nondet")]),
        ("an effect read by siblings is done once", vec![vec!["q: { a: ~%Math./random (), b: [a, a], e: a = a }"]], "e0/c0[]", vec![("_.q.e", "#true ;; %effect: #nondet")]),
        ("two alike, read by path, are two", vec![vec!["q: { a: ~%Math./random (), b: ~%Math./random () }\nk: _.q.a = _.q.b"]], "e0/c0[]", vec![("_.k", "#false ;; %effect: #nondet")]),
    ];
    let mut bad = Vec::new();
    for (i, (label, steps, want_st, reads)) in c.iter().enumerate() {
        let w = Ws::new(&format!("r3-{i}"));
        let s: Vec<&[&str]> = steps.iter().map(|v| v.as_slice()).collect();
        let mut got = w.steps(&s);
        let mut want = want_st.to_string();
        for (q, r) in reads.iter() {
            got.push_str(&format!(" | {q} => {}", w.read(q)));
            want.push_str(&format!(" | {q} => {r}"));
        }
        if print() {
            println!("r3\t{label}\t{got}");
        }
        check(&mut bad, label, got, &want);
    }
    report(bad, c.len());
}

#[test]
fn r4_the_chains_keep_their_roots() {
    let mut bad = Vec::new();
    let roots: &[(&str, &str, &str)] = &[
        ("name", "_.k59", "3a17745d9f34bf83"),
        ("path", "_.k59", "434567861822ef27"),
        ("records", "_.p59.a", "290f14be53edfb75"), // AMENDED 2026-12-18 for Q-185 (the store form): was c9fbdf4ece27e143
        ("siblings", "_.r.a59", "04ea6210e3fe4740"), // AMENDED 2026-12-18 for Q-185 (the store form): was 820c28ad58914caa
    ];
    for (kind, q, want) in roots.iter() {
        let w = Ws::new(&format!("r4-{kind}"));
        let lines: Vec<String> = match *kind {
            "name" => std::iter::once("k0: 1".to_string()).chain((1..60).map(|i| format!("k{i}: k{} + 1", i - 1))).collect(),
            "path" => std::iter::once("k0: 1".to_string()).chain((1..60).map(|i| format!("k{i}: _.k{} + 1", i - 1))).collect(),
            "records" => std::iter::once("p0: { b0: 1, a: b0 }".to_string()).chain((1..60).map(|i| format!("p{i}: {{ b{i}: p{}.a + 1, a: b{i} }}", i - 1))).collect(),
            _ => vec![format!("r: {{ {} }}", std::iter::once("a0: 1".to_string()).chain((1..60).map(|i| format!("a{i}: a{} + 1", i - 1))).collect::<Vec<_>>().join(", "))],
        };
        let src = lines.join("\n");
        let st = w.steps(&[&[src.as_str()]]);
        let got = format!("{st} | {} | {}", w.read(q), w.root_tail());
        if print() {
            println!("r4\t{kind}\t{got}");
        }
        check(&mut bad, &format!("{kind} chain, 60 long"), got, &format!("e0/c0[] | 60 | {want}"));
    }
    report(bad, roots.len());
}
