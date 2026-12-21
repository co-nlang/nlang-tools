// Q-186 probe: the store form holds a record in a union, three writes in any
// order, and a spread read many times. v0.185.0 (Q-185) regressed on all
// three where v0.183.0 did not (found by the v0.185.0 inventory scans):
//
// r1 — I-407: a record literal in a union at the root (or in a list), a
//      field reading its sibling, reads `_` once committed: the commit wrote
//      the field's frame as the path of the coordinate, and the coordinate
//      reads back as the union, not the record. Each shape, each grouping:
//      the reading written, one root.
// r2 — I-408: one file meeting a literal, a record a call made and an alias
//      at one coordinate read `_` in two of six writing orders and stored
//      three roots (a meet waiting for the node, split as syntax, lost its
//      frame; the conjuncts were kept as they came). Six orders, two orders
//      committed one by one and two evolved: the readings, one root.
// r3 — I-409: a record spread from a name, then N fields reading it, commits
//      expanding the spread once per reader (v0.185.0 N=2000 17.7 s, v0.183.0
//      0.52 s; with an effect field in the spread record 39 s against 0.56 s).
//      Against the same N fields written in place, on this machine; the effect
//      done once.
//
// SPEC_10 §2.3.1 (the Q-105 clause): the same writes, in any grouping and any
// order, read the same and store one root. No ruling.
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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("union-order-spread-{tag}"));
        let root = scratch.path().to_path_buf();
        let ws = root.join("ws");
        fs::create_dir_all(&ws).unwrap();
        Ws { _scratch: scratch, root, ws }
    }

    /// Run `oo` capped at 3 GB, killed after 120 s: (output, rc, seconds).
    fn oo_env(&self, args: &[&str], shadow: bool) -> (String, i32, f64) {
        let out_path = self.root.join("out.txt");
        let out = fs::File::create(&out_path).expect("output file");
        let err = out.try_clone().expect("output file");
        let start = Instant::now();
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg("ulimit -v 3000000; exec \"$0\" \"$@\"")
            .arg(env!("CARGO_BIN_EXE_oo"))
            .args(args)
            .current_dir(&self.ws)
            .env("OO_IDENTITY", self.root.join("identity"))
            .env("OO_NODE_HOME", self.root.join("node-home"))
            .env("NLM", "nlm-value")
            .env_remove("OO_Q117_SHADOW")
            .env_remove("OO_Q170_SHADOW")
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err));
        if shadow {
            cmd.env("OO_Q170_SHADOW", "1");
        }
        let mut child = cmd.spawn().expect("oo runs");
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
        let status = child.wait().expect("wait");
        let secs = start.elapsed().as_secs_f64();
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

    fn oo(&self, args: &[&str]) -> (String, i32, f64) {
        self.oo_env(args, false)
    }

    fn read(&self, q: &str) -> String {
        let (o, rc, _) = self.oo(&["eval", "--", q]);
        if rc != 0 {
            return format!("rc {rc}: {}", squash(&o));
        }
        squash(&o)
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

    fn bytes(&self) -> u64 {
        fs::metadata(self.ws.join("a.log")).map(|m| m.len()).unwrap_or(0)
    }

    /// Steps, each `K:src` (src lines joined by `;`) or `K`: `c` evolve and
    /// commit, `e` evolve, `C` commit, `p` evolve --pin, `P` commit --grant
    /// pin, `S` evolve under the Q-170 shadow. "e0c0 …" when all succeed.
    fn steps(&self, steps: &[&str]) -> String {
        let mut out = Vec::new();
        for s in steps {
            let (k, src) = s.split_once(':').unwrap_or((s, ""));
            if !src.is_empty() {
                fs::write(self.ws.join("f.n"), format!("{}\n", src.replace(';', "\n"))).unwrap();
            }
            match k {
                "c" => {
                    let e = self.oo(&["evolve", "f.n"]).1;
                    let c = self.oo(&["commit", "-m", "c"]).1;
                    out.push(format!("e{e}c{c}"));
                }
                "e" => out.push(format!("e{}", self.oo(&["evolve", "f.n"]).1)),
                "C" => out.push(format!("C{}", self.oo(&["commit", "-m", "c"]).1)),
                "p" => out.push(format!("p{}", self.oo(&["evolve", "--pin", "--grant", "pin", "f.n"]).1)),
                "P" => out.push(format!("P{}", self.oo(&["commit", "-m", "p", "--grant", "pin"]).1)),
                "S" => out.push(format!("S{}", self.oo_env(&["evolve", "f.n"], true).1)),
                other => panic!("step {other}"),
            }
        }
        out.join(" ")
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

fn report(bad: Vec<String>, n: usize) {
    assert!(bad.is_empty(), "{} of {n} wrong:\n{}", bad.len(), bad.join("\n"));
}

fn all_ok(rcs: &str) -> bool {
    rcs.chars().filter(|c| c.is_ascii_digit()).all(|c| c == '0')
}


/// Each grouping of `writes`: one file, each committed, evolves then one commit.
fn groupings(writes: &[&str]) -> Vec<(&'static str, Vec<String>)> {
    let one = vec![format!("c:{}", writes.join(";"))];
    let each: Vec<String> = writes.iter().map(|w| format!("c:{w}")).collect();
    let mut evolves: Vec<String> = writes[..writes.len() - 1].iter().map(|w| format!("e:{w}")).collect();
    evolves.push(format!("c:{}", writes[writes.len() - 1]));
    vec![("one file", one), ("each committed", each), ("evolves, one commit", evolves)]
}

/// (label, writes, (question, reading wanted), a.log bytes wanted).
fn unions() -> Vec<(&'static str, Vec<&'static str>, Vec<(&'static str, &'static str)>, u64)> {
    vec![
        ("a record in a union at the root, a field reading its sibling",
         vec!["r: { s: p, p: 5 } | 7", "x: 1"], vec![("_.r", "7 | { p: 5 s: 5 }")], 0),
        ("two records in a union, one reading its sibling",
         vec!["r: { s: p, p: 5 } | { s: 0 }", "x: 1"], vec![("_.r", "{ p: 5 s: 5 } | { s: 0 }")], 0),
        ("a meet of two literals in a union",
         vec!["r: ({ s: p } & { p: 5 }) | { s: 0 }", "x: 1"], vec![("_.r", "{ p: 5 s: 5 } | { s: 0 }")], 0),
        ("a sum of the sibling in a union",
         vec!["r: { s: p + 1, p: 5 } | { s: 0 }", "x: 1"], vec![("_.r", "{ p: 5 s: 6 } | { s: 0 }")], 0),
        ("a union in a list",
         vec!["r: [{ s: p, p: 5 } | 7]", "x: 1"], vec![("_.r", "[7 | { p: 5 s: 5 }]")], 0),
        ("both branches records, the second reading its sibling",
         vec!["r: { s: p, p: 5 } | { s: 1, p: 2 }", "x: 1"], vec![("_.r", "{ p: 2 s: 1 } | { p: 5 s: 5 }")], 0),
        ("a record nested in a branch reads the branch",
         vec!["r: { q: { t: p }, p: 5 } | 7", "x: 1"], vec![("_.r", "7 | { p: 5 q: { t: 5 } }")], 0),
        ("an effect beside the sibling reader in a branch",
         vec!["r: { w: ~%Io./append_file (\"a.log\", \"x\"), s: p, p: 5 } | 7", "x: 1"],
         vec![("_.r", "7 ;; %effect: #io | { %effect: #io p: 5 s: 5 w: #true ;; %effect: #io } ;; %effect: #io")], 1),
        // Control: the union inside a record field (right in v0.185.0).
        ("control: the union in a record field",
         vec!["c: { r: { s: p, p: 5 } | 7 }", "x: 1"], vec![("_.c.r", "7 | { p: 5 s: 5 }")], 0),
    ]
}

#[test]
fn r1_a_record_in_a_union_reads_as_written() {
    let mut bad = Vec::new();
    let mut n = 0;
    for (i, (label, writes, qs, bytes)) in unions().into_iter().enumerate() {
        let mut root0: Option<String> = None;
        for (j, (way, steps)) in groupings(&writes).into_iter().enumerate() {
            let w = Ws::new(&format!("r1-{i}-{j}"));
            let st: Vec<&str> = steps.iter().map(|s| s.as_str()).collect();
            let rcs = w.steps(&st);
            check(&mut bad, &format!("{label}: {way}: every step rc 0"), if all_ok(&rcs) { "ok".into() } else { rcs }, "ok");
            for (q, want) in &qs {
                check(&mut bad, &format!("{label}: {way}: {q}"), w.read(q), want);
                n += 1;
            }
            check(&mut bad, &format!("{label}: {way}: bytes"), w.bytes().to_string(), &bytes.to_string());
            let root = w.root_tail();
            match &root0 {
                None => root0 = Some(root),
                Some(r0) => check(&mut bad, &format!("{label}: {way}: root (as one file)"), root, r0),
            }
            n += 3;
        }
    }
    report(bad, n);
}

const PRE: &str = "n: 5;c: { b: 2 }";

/// (label, the three writes, questions with the readings wanted, a.log bytes).
fn threes() -> Vec<(&'static str, [&'static str; 3], Vec<(&'static str, &'static str)>, u64)> {
    vec![
        ("nested: a literal, a record a call made, an alias",
         ["s: { r: { k: 1 } }", "s: { r: (x -> { z: (y -> x + y) }) 1 }", "s: { r: c }"],
         vec![("_.s.r.z 2", "3"), ("_.s.r.b", "2"), ("_.s.r.k", "1")], 0),
        ("dotted at the root",
         ["r.k: 1", "r.z: (x -> (y -> x + y)) 1", "r: c"],
         vec![("_.r.z 2", "3"), ("_.r.b", "2"), ("_.r.k", "1")], 0),
        ("dotted, one level down",
         ["s.r.k: 1", "s.r: (x -> { z: (y -> x + y) }) 1", "s.r: c"],
         vec![("_.s.r.z 2", "3"), ("_.s.r.b", "2"), ("_.s.r.k", "1")], 0),
        ("nested, one side an effect",
         ["s: { r: { k: 1 } }", "s: { r: { w: ~%Io./append_file (\"a.log\", \"x\") } }", "s: { r: c }"],
         vec![("_.s.r.w", "#true ;; %effect: #io"), ("_.s.r.b", "2"), ("_.s.r.k", "1")], 1),
    ]
}

#[test]
fn r2_three_writes_in_any_order_one_root() {
    let mut bad = Vec::new();
    let mut n = 0;
    let orders: [[usize; 3]; 6] = [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]];
    for (i, (label, w3, qs, bytes)) in threes().into_iter().enumerate() {
        let mut ways: Vec<(String, Vec<String>)> = Vec::new();
        for o in orders.iter() {
            let src = o.iter().map(|k| w3[*k]).collect::<Vec<_>>().join(";");
            ways.push((format!("one file {o:?}"), vec![format!("c:{PRE};{src}")]));
        }
        for o in [[0usize, 1, 2], [2, 1, 0]] {
            let mut st = vec![format!("c:{PRE}")];
            st.extend(o.iter().map(|k| format!("c:{}", w3[*k])));
            ways.push((format!("each committed {o:?}"), st));
            let mut ev = vec![format!("c:{PRE}"), format!("e:{}", w3[o[0]]), format!("e:{}", w3[o[1]])];
            ev.push(format!("c:{}", w3[o[2]]));
            ways.push((format!("evolves, one commit {o:?}"), ev));
        }
        let mut root0: Option<String> = None;
        for (j, (way, steps)) in ways.into_iter().enumerate() {
            let w = Ws::new(&format!("r2-{i}-{j}"));
            let st: Vec<&str> = steps.iter().map(|s| s.as_str()).collect();
            let rcs = w.steps(&st);
            check(&mut bad, &format!("{label}: {way}: every step rc 0"), if all_ok(&rcs) { "ok".into() } else { rcs }, "ok");
            for (q, want) in &qs {
                check(&mut bad, &format!("{label}: {way}: {q}"), w.read(q), want);
                n += 1;
            }
            check(&mut bad, &format!("{label}: {way}: bytes"), w.bytes().to_string(), &bytes.to_string());
            let root = w.root_tail();
            match &root0 {
                None => root0 = Some(root),
                Some(r0) => check(&mut bad, &format!("{label}: {way}: root (as the first)"), root, r0),
            }
            n += 3;
        }
    }
    report(bad, n);
}

/// The commit of `a` plus `s: { ...a, z_i: k_i + 1 }` against the same N fields
/// written in `s` directly, on this machine: within 2 times and a second. Once
/// with a pure `a`, once with `a` holding an effect field (done once).
#[test]
fn r3_a_spread_read_many_times_costs_as_one_record() {
    let mut bad = Vec::new();
    let n = 2000;
    let ks = (0..n).map(|i| format!("k{i}: {i}")).collect::<Vec<_>>().join(", ");
    let zs = (0..n).map(|i| format!("z{i}: k{i} + 1")).collect::<Vec<_>>().join(", ");
    let io = "w: ~%Io./append_file (\"a.log\", \"x\")";
    let cases = [
        ("pure", format!("a: {{ {ks} }}\ns: {{ ...a, {zs} }}"), format!("s: {{ {ks}, {zs} }}"), 0u64),
        ("an effect field", format!("a: {{ {io}, {ks} }}\ns: {{ ...a, {zs} }}"), format!("s: {{ {io}, {ks}, {zs} }}"), 1u64),
    ];
    let mut m = 0;
    for (label, spread, plain, bytes) in cases {
        let mut secs = Vec::new();
        for (tag, src) in [("spread", spread), ("plain", plain)] {
            let w = Ws::new(&format!("r3-{label}-{tag}"));
            fs::write(w.ws.join("f.n"), format!("{src}\n")).unwrap();
            let e = w.oo(&["evolve", "f.n"]).1;
            let (_, c, t) = w.oo(&["commit", "-m", "c"]);
            check(&mut bad, &format!("{label}, {tag}: evolve, commit rc"), format!("{e} {c}"), "0 0");
            check(&mut bad, &format!("{label}, {tag}: _.s.z{}", n - 1), w.read(&format!("_.s.z{}", n - 1)), &n.to_string());
            check(&mut bad, &format!("{label}, {tag}: bytes"), w.bytes().to_string(), &bytes.to_string());
            secs.push(t);
            m += 3;
        }
        let bound = 2.0 * secs[1] + 1.0;
        check(&mut bad, &format!("{label}: spread commit {:.2}s within 2 x plain {:.2}s + 1s", secs[0], secs[1]),
              (secs[0] <= bound).to_string(), "true");
        m += 1;
    }
    report(bad, m);
}
