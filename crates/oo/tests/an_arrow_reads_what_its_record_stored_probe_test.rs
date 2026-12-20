// Q-144 probe: an arrow in a record reads what its record stored.
//
// D120 (SPEC_10 §2.3.1): an arrow whose body reads its own node's names is
// stored as its syntax in the node's frame, "as a field of the same node that
// reads a name (`r: k`) is", and read back it reads the node — after a later
// meet, the met node. D46 ②: a field that did an effect stores its answer.
// So applying such an arrow from history reads the stored answer: the effect
// is not done again, and the value is the one the record holds.
//
// v0.143.0 (since v0.107.0, Inbox I-059): `q: { a: g "x", t: (y -> a) }`
// commits 1 byte, and every later application of `_.q.t` appends one more;
// `random` reads `_.q.t 1 = _.q.a` and `_.q.t 1 = _.q.t 2` as #false. The
// frame the arrow holds keeps `a` as written (`g "x"`) while the record
// stores `#true`, so read back the frame does not read as the record and is
// not that node: the arrow works `a` out again, and a later meet of the
// record (`h: { k: 5 }` after `h: { a: g "x", k: @int, f: (x -> [a, k]) }`)
// is not seen — `k` reads `@int`, and that second commit does the effect
// again. Written at the top level or two records deep the arrow is stored
// otherwise and reads right.
//
// r1 — each effect is done once: at commit, and never again when the arrow
//      is applied, read twice, from history; also with the arrow or a field
//      written in a second commit, pinned, or met later.
// r2 — one value: `random` reads the stored answer through the arrow; after
//      a later meet or a pin the arrow reads the met node.
// g1 — roots and readings, as the reference stores them. Pure records do not
//      move; a record written at once and the same record in two commits
//      have one root.

use std::fs;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const GA: &str = "g: (s -> ~%Io./append_file (\"a.log\", s))";

// (label, written first, written in a second commit or "", pinned in a third or "", the reading, bytes the commits append)
type Case = (&'static str, &'static str, &'static str, &'static str, &'static str, usize);

// r1: the effects are done by the commits, and reading the arrow twice does none.
const ONCE: &[Case] = &[
    ("flat", "q: { a: g \"x\", t: (y -> a) }", "", "", "_.q.t 1", 1),
    ("flat, applied twice in one reading", "q: { a: g \"x\", t: (y -> a) }", "", "", "[_.q.t 1, _.q.t 2]", 1),
    ("two effect siblings", "q: { a: g \"x\", b: g \"y\", t: (y -> [a, b]) }", "", "", "_.q.t 1", 2),
    ("a sibling through a sibling", "q: { a: g \"x\", b: a, t: (y -> b) }", "", "", "_.q.t 1", 1),
    ("^.a", "q: { a: g \"x\", t: (y -> ^.a) }", "", "", "_.q.t 1", 1),
    ("/t", "q: { a: g \"x\", /t: (y -> a) }", "", "", "_.q./t 1", 1),
    ("a private effect field", "q: { ~a: g \"x\", t: (y -> ~a) }", "", "", "_.q.t 1", 1),
    ("the body builds a list", "q: { a: g \"x\", t: (y -> [a, y]) }", "", "", "_.q.t 1", 1),
    ("an alias of the arrow (as v0.143.0)", "q: { a: g \"x\", t: (y -> a), u: t }", "", "", "_.q.u 1", 1),
    ("the arrow in a list (as v0.143.0)", "q: { a: g \"x\", l: [(y -> a)] }", "", "", "_.q.l.0 1", 1),
    ("a private arrow read by a sibling (as v0.143.0)", "q: { a: g \"x\", ~t: (y -> a), m: ~t 1 }", "", "", "_.q.m", 1),
    ("two records deep (as v0.143.0)", "q: { r: { a: g \"x\", t: (y -> a) } }", "", "", "_.q.r.t 1", 1),
    ("top level (as v0.143.0)", "a: g \"x\"\nt: (y -> a)", "", "", "_.t 1", 1),
    ("a record a call makes (as v0.143.0)", "mk: (s -> { a: g s, t: (y -> a) })\nq: mk \"x\"", "", "", "_.q.t 1", 1),
    ("the arrow in a second commit (as v0.143.0)", "q: { a: g \"x\" }", "q: { t: (y -> a) }", "", "_.q.t 1", 1),
    ("a later meet of the record", "h: { a: g \"x\", k: @int, f: (x -> [a, k]) }", "h: { k: 5 }", "", "_.h.f 0", 1),
    ("the effect field pinned", "q: { a: g \"x\", t: (y -> a) }", "", "q: { a: g \"z\" }", "_.q.t 1", 2),
    ("a pure field pinned beside the effect", "q: { a: g \"x\", k: 1, t: (y -> [a, k]) }", "", "q: { k: 2 }", "_.q.t 1", 1),
    ("the arrow pinned (as v0.143.0)", "q: { a: g \"x\", t: (y -> 0) }", "", "q: { t: (y -> a) }", "_.q.t 1", 1),
];

// r2: (label, first, second or "", pin or "", the reading, what it reads)
const ONE: &[(&str, &str, &str, &str, &str, &str)] = &[
    ("random, flat", "q: { a: ~%Math./random (), t: (y -> a) }", "", "",
     "[_.q.t 1 = _.q.a, _.q.t 1 = _.q.t 2]", "[#true ;; %effect: #nondet, #true ;; %effect: #nondet]"),
    ("random, a later meet", "q: { a: ~%Math./random (), k: @int, t: (y -> [a, k]) }", "q: { k: 5 }", "",
     "[(_.q.t 1).0 = _.q.a, (_.q.t 1).1]", "[#true ;; %effect: #nondet, 5]"), // AMENDED 2026-12-18 for Q-185 (ruling 6): a field read carries its own effect
    ("g, a later meet: the met node", "h: { a: g \"x\", k: @int, f: (x -> [a, k]) }", "h: { k: 5 }", "",
     "_.h.f 0", "[#true ;; %effect: #io, 5]"),
    ("g, a pure field pinned: the pinned value", "q: { a: g \"x\", k: 1, t: (y -> [a, k]) }", "", "q: { k: 2 }",
     "_.q.t 1", "[#true ;; %effect: #io, 2]"),
    ("pure, a later meet (D120, as v0.143.0)", "h: { k: @int, f: (x -> k) }", "h: { k: 5 }", "",
     "_.h.f 0", "5"),
];

// g1: (label, first, second or "", the reading); written with g unless "pure"
const SHAPES: &[(&str, &str, &str, &str)] = &[
    ("pure: flat", "q: { a: 1 + 1, t: (y -> a) }", "", "_.q.t 1"),
    ("pure: a literal sibling", "q: { a: 2, t: (y -> a) }", "", "_.q.t 1"),
    ("pure: a record sibling", "q: { a: { b: 1 }, t: (y -> a.b) }", "", "_.q.t 1"),
    ("pure: a later meet", "h: { k: @int, f: (x -> k) }", "h: { k: 5 }", "_.h.f 0"),
    ("g: flat, at once", "q: { a: g \"x\", t: (y -> a) }", "", "_.q.t 1"),
    ("g: flat, the arrow in a second commit", "q: { a: g \"x\" }", "q: { t: (y -> a) }", "_.q.t 1"),
    ("g: two effect siblings", "q: { a: g \"x\", b: g \"y\", t: (y -> [a, b]) }", "", "_.q.t 1"),
    ("g: a later meet", "h: { a: g \"x\", k: @int, f: (x -> [a, k]) }", "h: { k: 5 }", "_.h.f 0"),
    ("g: two records deep", "q: { r: { a: g \"x\", t: (y -> a) } }", "", "_.q.r.t 1"),
];

// g1: what the reference answers (measured).
const WANT_G1: &[(&str, &str)] = &[
    ("pure: flat", r#"0 0 | ef36fb6c5b111fd2 | _.q.t 1=2"#), // AMENDED 2026-12-18 for Q-185 (the store form): was ff17b90aa5354461
    ("pure: a literal sibling", r#"0 0 | 388090ada67560c2 | _.q.t 1=2"#), // AMENDED 2026-12-18 for Q-185 (the store form): was 2e6c9b9ae675a5ab
    ("pure: a record sibling", r#"0 0 | b4834eb76cac684f | _.q.t 1=1"#), // AMENDED 2026-12-18 for Q-185 (the store form): was f68ef4f75912c529
    ("pure: a later meet", r#"0 0 0 0 | efea30d192fc402a | _.h.f 0=5"#), // AMENDED 2026-12-18 for Q-185 (the store form): was 2091795c0666a22e
    ("g: flat, at once", r#"0 0 | 9c25c96a1bd929f8 | _.q.t 1=#true ;; %effect: #io"#), // AMENDED 2026-12-18 for Q-185 (the store form): was e8569fc7f637d411
    ("g: flat, the arrow in a second commit", r#"0 0 0 0 | 9c25c96a1bd929f8 | _.q.t 1=#true ;; %effect: #io"#), // AMENDED 2026-12-18 for Q-185 (the store form): was e8569fc7f637d411
    ("g: two effect siblings", r#"0 0 | 34c92c3553d59e85 | _.q.t 1=[#true ;; %effect: #io, #true ;; %effect: #io]"#), // AMENDED 2026-12-18 for Q-185 (the store form): was a61011b1570f83a5
    ("g: a later meet", r#"0 0 0 0 | 6619be8ce7d6bc6f | _.h.f 0=[#true ;; %effect: #io, 5]"#), // AMENDED 2026-12-18 for Q-185 (the store form): was 6c9f9d744051b839
    ("g: two records deep", r#"0 0 | bc85777bf994619d | _.q.r.t 1=#true ;; %effect: #io"#), // AMENDED 2026-12-18 for Q-185 (the store form): was 8f09a6582e1cd6d6
];

struct Ws {
    _scratch: nlang_interpreter::ScratchDir,
    root: std::path::PathBuf,
    ws: std::path::PathBuf,
}

impl Ws {
    fn new(tag: &str) -> Self {
        let scratch = nlang_interpreter::ScratchDir::new(&format!("arrow-{tag}"));
        let root = scratch.path().to_path_buf();
        let ws = root.join("ws");
        fs::create_dir_all(&ws).unwrap();
        fs::write(ws.join("a.log"), "").unwrap();
        Ws { _scratch: scratch, root, ws }
    }

    /// Run `oo` capped at 3 GB, killed after `kill`: (output, rc). The
    /// output goes to a file, not a pipe.
    fn oo(&self, args: &[&str], kill: Duration) -> (String, i32) {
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
            if start.elapsed() > kill {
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

    fn run(&self, args: &[&str]) -> i32 {
        self.oo(args, Duration::from_secs(60)).1
    }

    fn file(&self, name: &str, src: &str) {
        fs::write(self.ws.join(name), format!("{src}\n")).unwrap();
    }

    /// Bytes an effect appended to `a.log`.
    fn bytes(&self) -> usize {
        fs::read(self.ws.join("a.log")).map(|b| b.len()).unwrap_or(0)
    }

    fn read(&self, q: &str) -> String {
        squash(&self.oo(&["eval", "--", q], Duration::from_secs(60)).0)
    }

    /// The committed root's address, last 16 hex digits.
    fn root_tail(&self) -> String {
        let head = fs::read_to_string(self.ws.join(".oo").join("HEAD")).unwrap_or_default();
        let o = self.oo(&["inspect", head.trim()], Duration::from_secs(60)).0;
        o.lines()
            .find(|l| l.contains("root:"))
            .and_then(|l| l.split_whitespace().last())
            .map(|r| r[r.len().saturating_sub(16)..].to_string())
            .unwrap_or_else(|| "-".into())
    }

    /// Evolve and commit `first`; then `second` the same way, and `pin` by a
    /// pin. The rc of each step.
    fn commits(&self, first: &str, second: &str, pin: &str) -> String {
        self.file("f.n", first);
        let mut rcs = vec![self.run(&["evolve", "f.n"]), self.run(&["commit", "-m", "a"])];
        if !second.is_empty() {
            self.file("p.n", second);
            rcs.push(self.run(&["evolve", "p.n"]));
            rcs.push(self.run(&["commit", "-m", "b"]));
        }
        if !pin.is_empty() {
            self.file("q.n", pin);
            rcs.push(self.run(&["evolve", "--pin", "--grant", "pin", "q.n"]));
            rcs.push(self.run(&["commit", "-m", "c", "--grant", "pin"]));
        }
        rcs.iter().map(|r| r.to_string()).collect::<Vec<_>>().join(" ")
    }
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn zeros(second: &str, pin: &str) -> String {
    let n = 2 + if second.is_empty() { 0 } else { 2 } + if pin.is_empty() { 0 } else { 2 };
    vec!["0"; n].join(" ")
}

fn check(bad: &mut Vec<String>, label: &str, got: String, want: &str) {
    if got != want {
        bad.push(format!("{label}\n      got:  {got}\n      want: {want}"));
    }
}

fn report(bad: Vec<String>, of: usize) {
    assert!(bad.is_empty(), "{} of {} wrong:\n{}", bad.len(), of, bad.join("\n"));
}

// ── r1 ── each effect is done once ──

#[test]
fn r1_an_arrow_applied_from_history_does_no_effect() {
    let mut bad = Vec::new();
    for (i, (label, first, second, pin, q, want)) in ONCE.iter().enumerate() {
        let w = Ws::new(&format!("r1-{i}"));
        let rcs = w.commits(&format!("{GA}\n{first}"), second, pin);
        let c = w.bytes();
        let _ = w.read(q);
        let r1 = w.bytes();
        let _ = w.read(q);
        let r2 = w.bytes();
        check(&mut bad, &format!("{label}: rc of each step | bytes after the commits, after reading {q} once, twice"),
            format!("{rcs} | {c} {r1} {r2}"), &format!("{} | {want} {want} {want}", zeros(second, pin)));
    }
    report(bad, ONCE.len());
}

// ── r2 ── one value ──

#[test]
fn r2_an_arrow_reads_the_value_its_record_holds() {
    let mut bad = Vec::new();
    for (i, (label, first, second, pin, q, want)) in ONE.iter().enumerate() {
        let w = Ws::new(&format!("r2-{i}"));
        let src = if first.contains("g \"") { format!("{GA}\n{first}") } else { first.to_string() };
        let rcs = w.commits(&src, second, pin);
        check(&mut bad, &format!("{label}: rc of each step | {q}"), format!("{rcs} | {}", w.read(q)),
            &format!("{} | {want}", zeros(second, pin)));
    }
    report(bad, ONE.len());
}

// ── g1 ── roots and readings ──

fn g1_lines() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (n, (label, first, second, q)) in SHAPES.iter().enumerate() {
        let w = Ws::new(&format!("g1-{n}"));
        let src = if label.starts_with("pure") { first.to_string() } else { format!("{GA}\n{first}") };
        let rcs = w.commits(&src, second, "");
        out.push((label.to_string(), format!("{rcs} | {} | {q}={}", w.root_tail(), w.read(q))));
    }
    out
}

#[test]
fn g1_what_is_stored_and_read() {
    let got = g1_lines();
    if std::env::var_os("Q144_PRINT").is_some() {
        for (l, g) in &got {
            println!("G1\t{l}\t{g}");
        }
    }
    let mut bad = Vec::new();
    for (label, g) in &got {
        match WANT_G1.iter().find(|(l, _)| l == label) {
            Some((_, want)) => check(&mut bad, label, g.clone(), want),
            None => bad.push(format!("{label}: no expectation\n      got:  {g}")),
        }
    }
    report(bad, got.len());
}
