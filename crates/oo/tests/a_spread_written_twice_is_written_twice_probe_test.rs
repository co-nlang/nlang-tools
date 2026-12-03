// Q-151 probe: a record that does an effect, spread and written twice, is
// written twice.
//
// SPEC_10 §2.3.1, the Q-126 clause (3): two records written alike are done
// each, met or not (D109: an application is an event). The Q-092 and Q-105
// clauses: any grouping of the same writes gives one reading and one root.
// D51: two evolves are two injections. The clause (2): one written field,
// however it is read, is done once.
//
// v0.150.0 (Inbox I-337): `q: { ...{ a: g "x" } }` written twice in one file
// appends once; written as one `&` sentence it appends twice, and so does
// `q: { a: g "x" }` written twice. The same for two evolves before one
// commit, a record a call made, two levels of spread, a spread in a list,
// a spread beside a sibling, and `g` committed before. Written again after a
// commit, the write is taken as one HEAD already holds ("Nothing to commit");
// a plain record written again after a commit is done again (D51). The
// spread's recipe carries no effect label, and the meet that asks whether two
// writes do an effect reads it where no name is bound: `g` reads `_`.
//
// r1 — done twice: a spread written twice, however grouped and whatever it
//      spreads, wherever `g` is written; bytes after each step and the
//      reading. Three evolves are run four times: the commit folds the
//      members in an order their ids give.
// r2 — the other half: one write read many ways is done once; a pure spread
//      written again is already in HEAD; spreads in a function body.
// r3 — `oo eval` (as v0.150.0).
// g1 — roots and readings: twice is one `&` sentence; pure twice is once.
//      (Green at v0.150.0 too: the roots were already one; g1 guards them.)
//
// Not here (named in the order): a record written four or more times, plain
// or spread, is done three times (v0.150.0 too; a new Inbox row).

use std::fs;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const G: &str = "g: (s -> ~%Io./append_file (\"a.log\", s))";
const S: &str = "q: { ...{ a: g \"x\" } }";
const Q: &str = "q: { a: g \"x\" }";
const T: &str = "#true ;; %effect: #io";

// A step is a file. It evolves and then commits ("e<rc>:<bytes>/c<rc>:<bytes>"),
// or, written "+…", only evolves ("e<rc>:<bytes>"). "{G}", "{S}" and "{Q}" in a
// step are the closure, the spread of its application, and its application.
// (label, steps, the reading, the steps' bytes, what the reading reads)
type Case = (&'static str, &'static [&'static str], &'static str, &'static str, &'static str);

// r1: done twice.
const TWICE: &[Case] = &[
    ("a literal spread twice in one file", &["{G}\n{S}\n{S}"], "_.q.a", "e0:0/c0:2", T),
    ("a literal spread three times in one file", &["{G}\n{S}\n{S}\n{S}"], "_.q.a", "e0:0/c0:3", T),
    ("two evolves, one commit", &["+{G}\n{S}", "{S}"], "_.q.a", "e0:0 e0:0/c0:2", T),
    ("three evolves, one commit", &["+{G}\n{S}", "+{S}", "{S}"], "_.q.a", "e0:0 e0:0 e0:0/c0:3", T),
    // The commit folds the members in an order their ids give, which is not fixed: the same three evolves, three times more.
    ("three evolves, one commit (another order)", &["+{G}\n{S}", "+{S}", "{S}"], "_.q.a", "e0:0 e0:0 e0:0/c0:3", T),
    ("three evolves, one commit (a third order)", &["+{G}\n{S}", "+{S}", "{S}"], "_.q.a", "e0:0 e0:0 e0:0/c0:3", T),
    ("three evolves, one commit (a fourth order)", &["+{G}\n{S}", "+{S}", "{S}"], "_.q.a", "e0:0 e0:0 e0:0/c0:3", T),
    ("g, a spread, a spread: three evolves", &["+{G}", "+{S}", "{S}"], "_.q.a", "e0:0 e0:0 e0:0/c0:2", T),
    ("a spread, g, a spread: three evolves", &["+{S}", "+{G}", "{S}"], "_.q.a", "e0:0 e0:0 e0:0/c0:2", T),
    ("g written after the spread, twice", &["{S}\n{S}\n{G}"], "_.q.a", "e0:0/c0:2", T),
    ("a spread then g, the spread again in a second evolve", &["+{S}\n{G}", "{S}"], "_.q.a", "e0:0 e0:0/c0:2", T),
    ("a record a call made, spread twice", &["{G}\nmk: (s -> { a: g s })\nq: { ...(mk \"x\") }\nq: { ...(mk \"x\") }"], "_.q.a", "e0:0/c0:2", T),
    ("two levels of spread, twice", &["{G}\nq: { ...{ ...{ a: g \"x\" } } }\nq: { ...{ ...{ a: g \"x\" } } }"], "_.q.a", "e0:0/c0:2", T),
    ("a spread in a list, twice", &["{G}\nl: [{ ...{ a: g \"x\" } }]\nl: [{ ...{ a: g \"x\" } }]"], "_.l.0.a", "e0:0/c0:2", T),
    ("a spread beside a sibling, twice", &["{G}\nq: { ...{ a: g \"x\" }, b: 1 }\nq: { ...{ a: g \"x\" }, b: 1 }"], "_.q.a", "e0:0/c0:2", T),
    ("a spread a sibling reads, twice", &["{G}\nq: { ...{ a: g \"x\" }, m: a }\nq: { ...{ a: g \"x\" }, m: a }"], "_.q.m", "e0:0/c0:2", T),
    ("g committed first, then a spread twice", &["{G}", "{S}\n{S}"], "_.q.a", "e0:0/c0:0 e0:0/c0:2", T),
    ("committed, then the spread written again (D51)", &["{G}\n{S}", "{S}"], "_.q.a", "e0:0/c0:1 e0:1/c0:2", T),
    ("committed, then the whole file again (D51)", &["{G}\n{S}", "{G}\n{S}"], "_.q.a", "e0:0/c0:1 e0:1/c0:2", T),
    // As v0.150.0.
    ("one & sentence (as v0.150.0)", &["{G}\nq: { ...{ a: g \"x\" } } & { ...{ a: g \"x\" } }"], "_.q.a", "e0:0/c0:2", T),
    ("two spreads in one record (as v0.150.0)", &["{G}\nq: { ...{ a: g \"x\" }, ...{ a: g \"x\" } }"], "_.q.a", "e0:0/c0:2", T),
    ("a builtin applied in place, spread twice (as v0.150.0)", &["q: { ...{ a: ~%Io./append_file (\"a.log\", \"x\") } }\nq: { ...{ a: ~%Io./append_file (\"a.log\", \"x\") } }"], "_.q.a", "e0:0/c0:2", T),
    ("a plain record twice (as v0.150.0)", &["{G}\n{Q}\n{Q}"], "_.q.a", "e0:0/c0:2", T),
    ("a plain record committed, written again (as v0.150.0)", &["{G}\n{Q}", "{Q}"], "_.q.a", "e0:0/c0:1 e0:1/c0:2", T),
    ("a plain record in three evolves (as v0.150.0)", &["+{G}\n{Q}", "+{Q}", "{Q}"], "_.q.a", "e0:0 e0:0 e0:0/c0:3", T),
];

// r2: the other half. (label, steps, the reading, the steps' bytes, what it reads); a reading adds nothing.
const ONCE: &[Case] = &[
    ("a spread twice, then a later reader of it", &["{G}\n{S}\n{S}", "q: { m: a }"], "_.q.m", "e0:0/c0:2 e0:2/c0:2", T),
    // As v0.150.0.
    ("a spread once (as v0.150.0)", &["{G}\n{S}"], "_.q.a", "e0:0/c0:1", T),
    ("a spread once, a later reader of it (as v0.150.0)", &["{G}\n{S}", "q: { m: a }"], "_.q.m", "e0:0/c0:1 e0:1/c0:1", T),
    ("a spread once, read by an alias (as v0.150.0)", &["{G}\n{S}\nr: q"], "_.r.a", "e0:0/c0:1", T),
    ("one record, spread by name twice (as v0.150.0)", &["{G}\nr: { a: g \"x\" }\nq: { ...r }\nq: { ...r }"], "_.q.a", "e0:0/c0:1", T),
    ("a spread in a function body, two inputs (as v0.150.0)", &["{G}\nf: (s -> { ...{ a: g s } })\nl: [f \"x\", f \"y\"]"], "_.l.1.a", "e0:0/c0:2", T),
    ("a spread in a function body, one input twice (as v0.150.0)", &["{G}\nf: (s -> { ...{ a: g s } })\nl: [f \"x\", f \"x\"]"], "_.l.1.a", "e0:0/c0:2", T),
    ("a pure spread twice (as v0.150.0)", &["q: { ...{ a: 1 + 1 } }\nq: { ...{ a: 1 + 1 } }"], "_.q.a", "e0:0/c0:0", "2"),
    ("a spread of a reader of the universe twice (as v0.150.0)", &["z: 5\nq: { ...{ a: z } }\nq: { ...{ a: z } }"], "_.q.a", "e0:0/c0:0", "5"),
];

// r2: already in HEAD. (label, steps, the steps' bytes) — the last commit prints "already in HEAD".
const HELD: &[(&str, &[&str], &str)] = &[
    ("a pure spread written again (as v0.150.0)", &["q: { ...{ a: 1 + 1 } }", "q: { ...{ a: 1 + 1 } }"], "e0:0/c0:0 e0:0/c1:0"),
    ("a pure spread of a call written again (as v0.150.0)", &["mk: (s -> { a: s })\nq: { ...(mk 1) }", "mk: (s -> { a: s })\nq: { ...(mk 1) }"], "e0:0/c0:0 e0:0/c1:0"),
    ("a spread of a reader written again (as v0.150.0)", &["z: 5\nq: { ...{ a: z } }", "q: { ...{ a: z } }"], "e0:0/c0:0 e0:0/c1:0"),
];

// r3: oo eval after the steps. (label, steps, expression, bytes the expression adds, what it reads)
const EVAL: &[(&str, &[&str], &str, usize, &str)] = &[
    ("one & of two spreads (as v0.150.0)", &["{G}"], "({ q: { ...{ a: _.g \"x\" } } } & { q: { ...{ a: _.g \"x\" } } }).q.a", 2, T),
    ("one spread (as v0.150.0)", &["{G}"], "({ q: { ...{ a: _.g \"x\" } } }).q.a", 1, T),
];

// g1: (label, steps, the reading); SAME names pairs whose roots and readings are one.
const SHAPES: &[(&str, &[&str], &str)] = &[
    ("spread once", &["{G}\n{S}"], "_.q.a"),
    ("spread twice in one file", &["{G}\n{S}\n{S}"], "_.q.a"),
    ("spread twice, one &", &["{G}\nq: { ...{ a: g \"x\" } } & { ...{ a: g \"x\" } }"], "_.q.a"),
    ("spread in two evolves", &["+{G}\n{S}", "{S}"], "_.q.a"),
    ("call-made twice in one file", &["{G}\nmk: (s -> { a: g s })\nq: { ...(mk \"x\") }\nq: { ...(mk \"x\") }"], "_.q.a"),
    ("call-made twice, one &", &["{G}\nmk: (s -> { a: g s })\nq: { ...(mk \"x\") } & { ...(mk \"x\") }"], "_.q.a"),
    ("in a list twice in one file", &["{G}\nl: [{ ...{ a: g \"x\" } }]\nl: [{ ...{ a: g \"x\" } }]"], "_.l.0.a"),
    ("in a list twice, one &", &["{G}\nl: [{ ...{ a: g \"x\" } }] & [{ ...{ a: g \"x\" } }]"], "_.l.0.a"),
    ("beside a sibling twice in one file", &["{G}\nq: { ...{ a: g \"x\" }, b: 1 }\nq: { ...{ a: g \"x\" }, b: 1 }"], "_.q"),
    ("beside a sibling twice, one &", &["{G}\nq: { ...{ a: g \"x\" }, b: 1 } & { ...{ a: g \"x\" }, b: 1 }"], "_.q"),
    ("committed, written again", &["{G}\n{S}", "{S}"], "_.q.a"),
    ("a pure spread once", &["q: { ...{ a: 1 + 1 } }"], "_.q.a"),
    ("a pure spread twice", &["q: { ...{ a: 1 + 1 } }\nq: { ...{ a: 1 + 1 } }"], "_.q.a"),
];

const SAME: &[(&str, &str)] = &[
    ("spread twice in one file", "spread twice, one &"),
    ("spread in two evolves", "spread twice, one &"),
    ("spread twice, one &", "spread once"),
    ("committed, written again", "spread once"),
    ("call-made twice in one file", "call-made twice, one &"),
    ("in a list twice in one file", "in a list twice, one &"),
    ("beside a sibling twice in one file", "beside a sibling twice, one &"),
    ("a pure spread twice", "a pure spread once"),
];

struct Ws {
    _scratch: nlang_interpreter::ScratchDir,
    root: std::path::PathBuf,
    ws: std::path::PathBuf,
}

impl Ws {
    fn new(tag: &str) -> Self {
        let scratch = nlang_interpreter::ScratchDir::new(&format!("spread2-{tag}"));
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

    fn file(&self, name: &str, src: &str) {
        fs::write(self.ws.join(name), format!("{src}\n")).unwrap();
    }

    /// Bytes the effects appended to `a.log`.
    fn bytes(&self) -> usize {
        fs::read(self.ws.join("a.log")).map(|b| b.len()).unwrap_or(0)
    }

    fn read(&self, q: &str) -> String {
        squash(&self.oo(&["eval", "--", q]).0)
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

    /// Each step evolved, and committed unless written "+…": the bytes after
    /// each, and what the last commit printed.
    fn steps(&self, steps: &[&str]) -> (String, String) {
        let mut out = Vec::new();
        let mut last = String::new();
        for (i, s) in steps.iter().enumerate() {
            let (only, s) = match s.strip_prefix('+') {
                Some(r) => (true, r),
                None => (false, *s),
            };
            let name = format!("s{i}.n");
            self.file(&name, &fill(s));
            let (_, er) = self.oo(&["evolve", &name]);
            let eb = self.bytes();
            if only {
                out.push(format!("e{er}:{eb}"));
                continue;
            }
            let (co, cr) = self.oo(&["commit", "-m", &format!("c{i}")]);
            let cb = self.bytes();
            last = co;
            out.push(format!("e{er}:{eb}/c{cr}:{cb}"));
        }
        (out.join(" "), last)
    }
}

fn fill(s: &str) -> String {
    s.replace("{G}", G).replace("{S}", S).replace("{Q}", Q)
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
    std::env::var_os("Q151_PRINT").is_some()
}

/// The bytes after the last step, from "…:<bytes>".
fn last(st: &str) -> usize {
    st.rsplit(':').next().and_then(|b| b.parse().ok()).unwrap_or(0)
}

fn counts(cases: &[Case], tag: &str, print_tag: &str) -> Vec<String> {
    let mut bad = Vec::new();
    for (i, (label, steps, q, want_steps, want)) in cases.iter().enumerate() {
        let w = Ws::new(&format!("{tag}-{i}"));
        let (st, _) = w.steps(steps);
        let x = w.read(q);
        let got = format!("{st} | read adds {} | {x}", w.bytes() - last(&st));
        if print() {
            println!("{print_tag}\t{label}\t{got}");
        }
        check(&mut bad, &format!("{label}: each step | bytes the reading adds | {q}"), got, &format!("{want_steps} | read adds 0 | {want}"));
    }
    bad
}

// ── r1 ── done twice ──

#[test]
fn r1_a_spread_written_twice_is_done_twice() {
    let bad = counts(TWICE, "r1", "R1");
    report(bad, TWICE.len());
}

// ── r2 ── the other half ──

#[test]
fn r2_one_write_is_done_once_and_a_pure_one_is_held() {
    let mut bad = counts(ONCE, "r2", "R2");
    for (i, (label, steps, want_steps)) in HELD.iter().enumerate() {
        let w = Ws::new(&format!("r2h-{i}"));
        let (st, said) = w.steps(steps);
        let got = format!("{st} | already in HEAD: {}", said.contains("already in HEAD"));
        if print() {
            println!("R2\t{label}\t{got}");
        }
        check(&mut bad, &format!("{label}: each step | the last commit"), got, &format!("{want_steps} | already in HEAD: true"));
    }
    report(bad, ONCE.len() + HELD.len());
}

// ── r3 ── oo eval ──

#[test]
fn r3_oo_eval_of_spreads() {
    let mut bad = Vec::new();
    for (i, (label, steps, e, want_bytes, want)) in EVAL.iter().enumerate() {
        let w = Ws::new(&format!("r3-{i}"));
        let (st, _) = w.steps(steps);
        let before = w.bytes();
        let x = w.read(e);
        let got = format!("bytes {} | {x}", w.bytes() - before);
        if print() {
            println!("R3\t{label}\t{st} | {got}");
        }
        check(&mut bad, &format!("{label}: bytes the expression adds | the reading"), got, &format!("bytes {want_bytes} | {want}"));
    }
    report(bad, EVAL.len());
}

// ── g1 ── roots and readings ──

#[test]
fn g1_twice_is_one_sentence_and_pure_twice_is_once() {
    let mut got = Vec::new();
    for (n, (label, steps, q)) in SHAPES.iter().enumerate() {
        let w = Ws::new(&format!("g1-{n}"));
        let (st, _) = w.steps(steps);
        got.push((label.to_string(), format!("{st} | {} | {}", w.root_tail(), w.read(q))));
    }
    if print() {
        for (l, g) in &got {
            println!("G1\t{l}\t{g}");
        }
    }
    let mut bad = Vec::new();
    for (l, g) in &got {
        if !g.split(" | ").next().unwrap_or("").split(' ').all(|s| s.starts_with("e0:")) {
            bad.push(format!("{l}: an evolve was refused\n      got:  {g}"));
        }
    }
    let root = |l: &str| got.iter().find(|(x, _)| x == l).map(|(_, g)| g.split(" | ").nth(1).unwrap_or("").to_string()).unwrap_or_default();
    let read = |l: &str| got.iter().find(|(x, _)| x == l).map(|(_, g)| g.split(" | ").nth(2).unwrap_or("").to_string()).unwrap_or_default();
    for (a, b) in SAME {
        check(&mut bad, &format!("the root and reading of \"{a}\" are those of \"{b}\""), format!("{} | {}", root(a), read(a)), &format!("{} | {}", root(b), read(b)));
    }
    report(bad, got.len() + SAME.len());
}
