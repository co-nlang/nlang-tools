// Q-146 probe: a reader written later into a record that holds an effect's answer is taken.
//
// D118 (甲) and Q-105: a record read back from the store or the working set
// is the node it was written as, and a later write is a meet on that node; the
// same writes, however grouped, read one answer. SPEC_10 §2.3.1, the Q-092
// clause: a recipe met by a write keeps both sides; in any order, across
// commits or not, the reading and the root are the same, and the reading is
// that of the two written as one `&`. The clause refuses only an answer that
// does not print back because it holds a function a call made (a store an
// older engine wrote; two writes that do not read the universe meeting into a
// value with a framed function). D131: a cell that reads a sibling in its own
// record stores its answer — D134 (2026-11-30, 甲): whether the sibling is a
// recipe or an answer the store already holds, so one root and one reading
// however the writes are grouped, a pin included. The Q-126 clause: the
// effect is done once.
//
// v0.145.0 (since at least v0.125.0, Inbox I-019): `q: { a: g "x" }`
// committed, then `q: { m: a }`, is refused at the second evolve,
// `#conflict at q`. So is any later write to `q` that reads the universe — a
// sibling (an effect field or a pure one), a name at the root, `_.z`,
// `<<z>>`, `_.q.a` — and the two writes in one file, and a dotted `q.m: a`.
// The record a committed effect field is stored in holds the answer the
// effect gave, `#true ;; %effect: #io`; written back as syntax it loses that
// mark (the mark is the annotation layer), so the meet judged it "does not
// print back" and refused it. The pure record is taken.
//
// r1 — the later write is taken: every step rc 0, each effect done once,
//      reading does none; the reading is the one of the record written at
//      once. Guards: the shapes v0.145.0 takes, and a real clash refused.
// r2 — one value: `random` read through the later reader is one answer.
// r3 — guard: a store an older engine wrote, a record holding a call's function
//      that does not print back, still refuses a later reader at the coordinate.
// g1 — roots and readings: written later has the root of the record
//      written at once and of the two writes in one file (either order), a
//      pin after any of them the same root; the pure record's roots do not
//      move.

use std::fs;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const GA: &str = "g: (s -> ~%Io./append_file (\"a.log\", s))";

// A step is a file evolved and committed; "PIN " in front pins it. The first
// step is written after GA.
// (label, steps, the reading, rc of each step, bytes the commits append, what the reading reads)
type Case = (&'static str, &'static [&'static str], &'static str, &'static str, usize, &'static str);

// r1: the later write is taken; the reading is the record written at once.
const TAKEN: &[Case] = &[
    ("a sibling reads the effect field", &["q: { a: g \"x\" }", "q: { m: a }"], "_.q.m", "0 0 0 0", 1, "#true ;; %effect: #io"),
    ("a sibling reads a pure field beside it", &["q: { a: g \"x\", b: 1 }", "q: { m: b }"], "_.q.m", "0 0 0 0", 1, "1"),
    ("a list field reads it", &["q: { a: g \"x\" }", "q: { m: [a] }"], "_.q.m", "0 0 0 0", 1, "[#true ;; %effect: #io]"),
    ("two effect fields, one read", &["q: { a: g \"x\", b: g \"y\" }", "q: { m: b }"], "_.q.m", "0 0 0 0", 2, "#true ;; %effect: #io"),
    ("a name at the root", &["q: { a: g \"x\" }\nz: 5", "q: { m: z }"], "_.q.m", "0 0 0 0", 1, "5"),
    ("an absolute path", &["q: { a: g \"x\" }\nz: 5", "q: { m: _.z }"], "_.q.m", "0 0 0 0", 1, "5"), // AMENDED 2026-12-18 for Q-185 (ruling 6): a field read carries its own effect
    ("a reference", &["q: { a: g \"x\" }\nz: 5", "q: { m: <<z>> }"], "_.q.m", "0 0 0 0", 1, "5"),
    ("the effect field by its absolute path", &["q: { a: g \"x\" }", "q: { m: _.q.a }"], "_.q.m", "0 0 0 0", 1, "#true ;; %effect: #io"),
    ("written by a dotted key", &["q: { a: g \"x\" }", "q.m: a"], "_.q.m", "0 0 0 0", 1, "#true ;; %effect: #io"),
    ("the record two deep", &["p: { q: { a: g \"x\" } }", "p: { q: { m: a } }"], "_.p.q.m", "0 0 0 0", 1, "#true ;; %effect: #io"),
    ("the record in a list", &["l: [{ a: g \"x\" }]", "l: [{ m: a }]"], "_.l.0.m", "0 0 0 0", 1, "#true ;; %effect: #io"),
    ("the field a spread brought in", &["q: { ...{ a: g \"x\" } }", "q: { m: a }"], "_.q.m", "0 0 0 0", 1, "#true ;; %effect: #io"),
    ("the record a call made", &["mk: (s -> { a: g s })\nq: mk \"x\"", "q: { m: a }"], "_.q.m", "0 0 0 0", 1, "#true ;; %effect: #io"),
    ("read through an alias of the record", &["q: { a: g \"x\" }\nr: q", "q: { m: a }"], "[_.q.m, _.r.m]", "0 0 0 0", 1, "[#true ;; %effect: #io, #true ;; %effect: #io]"),
    ("a third write reads the second", &["q: { a: g \"x\" }", "q: { m: a }", "q: { n: m }"], "[_.q.m, _.q.n]", "0 0 0 0 0 0", 1, "[#true ;; %effect: #io, #true ;; %effect: #io]"),
    ("then the effect field pinned (D131: the reader keeps the answer)", &["q: { a: g \"x\" }", "q: { m: a }", "PIN q.a: 7"], "_.q", "0 0 0 0 0 0", 1, "{ a: 7 m: 7 }"), // AMENDED 2026-12-18 for Q-185 (ruling 5): a reader is code, it follows the pin; the record holds no effect once it is pinned
    ("then a clash on the pure field (refused)", &["q: { a: g \"x\", b: 1 }", "q: { m: a }", "q: { b: 2 }"], "_.q.b", "0 0 0 0 1 1", 1, "1"), // AMENDED 2026-12-18 for Q-185 (ruling 6): a field read carries its own effect
    ("then a clash on the reader (refused)", &["q: { a: g \"x\" }", "q: { m: a }", "q: { m: #false }"], "_.q.m", "0 0 0 0 1 1", 1, "#true ;; %effect: #io"),
    ("a later field that reads nothing (as v0.145.0)", &["q: { a: g \"x\" }", "q: { m: 5 }"], "_.q.m", "0 0 0 0", 1, "5"), // AMENDED 2026-12-18 for Q-185 (ruling 6): a field read carries its own effect
    ("a later arrow (as v0.145.0)", &["q: { a: g \"x\" }", "q: { t: (y -> a) }"], "_.q.t 1", "0 0 0 0", 1, "#true ;; %effect: #io"),
    ("a later reader outside the record (as v0.145.0)", &["q: { a: g \"x\" }", "k: q.a"], "_.k", "0 0 0 0", 1, "#true ;; %effect: #io"),
    ("a later meet of a type (as v0.145.0)", &["h: { a: g \"x\", k: @int }", "h: { k: 5 }"], "_.h.k", "0 0 0 0", 1, "5"), // AMENDED 2026-12-18 for Q-185 (ruling 6): a field read carries its own effect
    ("the record written at once (as v0.145.0)", &["q: { a: g \"x\", m: a }"], "_.q.m", "0 0", 1, "#true ;; %effect: #io"),
    ("pure: a sibling written later (as v0.145.0)", &["q: { a: 1 + 1 }", "q: { m: a }"], "_.q.m", "0 0 0 0", 0, "2"),
    ("pure: a name at the root written later (as v0.145.0)", &["q: { a: 1 + 1 }\nz: 5", "q: { m: z }"], "_.q.m", "0 0 0 0", 0, "5"),
];

// r2: (label, steps, the reading, what it reads); written without GA
const ONE: &[(&str, &[&str], &str, &str)] = &[
    ("random, a sibling written later", &["q: { a: ~%Math./random () }", "q: { m: a, e: m = a }"], "_.q.e", "#true ;; %effect: #nondet"),
    ("random, read twice", &["q: { a: ~%Math./random () }", "q: { m: a }"], "[_.q.m = _.q.a, _.q.m = _.q.m]", "[#true ;; %effect: #nondet, #true ;; %effect: #nondet]"),
];

// r3: a store v0.93.0 wrote (tests/fixtures/v093_dotted_functions_repo): records holding functions a
// call made, kept as answers that do not print back. A later write that reads the universe there is
// refused at the coordinate (SPEC_10 §2.3.1 Q-092: what does not print back is refused, not read
// wrong). (the write, the coordinate named)
const FIXTURE: &str = "v093_dotted_functions_repo";
// Q-177 (2026-12-13): `api: { h: k }` and `s: { y: k }` left this list. `api`
// and `s` hold only arrows from a literal, whose closure frames captured
// nothing; they print back as written, and a later reader of them is taken
// (a_function_in_a_record_takes_a_later_reader_probe_test, r2). `r` holds a
// call's function, its frame binding `x`.
const REFUSED: &[(&str, &str)] = &[
    ("r: { y: k }", "r"),
    ("r: { y: c }", "r"),
    ("r.y: k", "r"),
];

// g1: (label, steps, the reading); the first step written after GA
const SHAPES: &[(&str, &[&str], &str)] = &[
    ("written later", &["q: { a: g \"x\", b: 1 }", "q: { m: a }"], "_.q"),
    ("written at once", &["q: { a: g \"x\", b: 1, m: a }"], "_.q"),
    ("two later writes", &["q: { a: g \"x\", b: 1 }", "q: { m: a }", "q: { n: m }"], "_.q"),
    ("both later fields in one write", &["q: { a: g \"x\", b: 1 }", "q: { m: a, n: m }"], "_.q"),
    ("all written at once", &["q: { a: g \"x\", b: 1, m: a, n: m }"], "_.q"),
    ("the two writes in one file", &["q: { a: g \"x\", b: 1 }\nq: { m: a }"], "_.q"),
    ("the two writes in one file, the reader first", &["q: { m: a }\nq: { a: g \"x\", b: 1 }"], "_.q"),
    ("then pinned", &["q: { a: g \"x\", b: 1 }", "q: { m: a }", "PIN q.a: 7"], "_.q"),
    ("written at once, then pinned", &["q: { a: g \"x\", b: 1, m: a }", "PIN q.a: 7"], "_.q"),
    ("the two writes in one file, then pinned", &["q: { a: g \"x\", b: 1 }\nq: { m: a }", "PIN q.a: 7"], "_.q"),
    ("the record in a list, written later", &["l: [{ a: g \"x\" }]", "l: [{ m: a }]"], "_.l"),
    ("the record in a list, written at once", &["l: [{ a: g \"x\", m: a }]"], "_.l"),
    ("pure, written later", &["q: { a: 1 + 1, b: 1 }", "q: { m: a }"], "_.q"),
    ("pure, the two writes in one file", &["q: { a: 1 + 1, b: 1 }\nq: { m: a }"], "_.q"),
    ("pure, a name at the root written later", &["q: { a: 1 + 1 }\nz: 5", "q: { m: z }"], "_.q"),
];

// g1: what the reference answers (measured).
const WANT_G1: &[(&str, &str)] = &[
    ("written later", r#"0 0 0 0 | 323f9b84b95768bd | _.q={ %effect: #io a: #true ;; %effect: #io b: 1 m: #true ;; %effect: #io } ;; %effect: #io"#), // AMENDED 2026-12-18 for Q-185 (the store form): was 2b75904947525a21
    ("written at once", r#"0 0 | 323f9b84b95768bd | _.q={ %effect: #io a: #true ;; %effect: #io b: 1 m: #true ;; %effect: #io } ;; %effect: #io"#), // AMENDED 2026-12-18 for Q-185 (the store form): was 2b75904947525a21
    ("two later writes", r#"0 0 0 0 0 0 | 9b42687749a04d65 | _.q={ %effect: #io a: #true ;; %effect: #io b: 1 m: #true ;; %effect: #io n: #true ;; %effect: #io } ;; %effect: #io"#), // AMENDED 2026-12-18 for Q-185 (the store form): was a24fef1885b19eca
    ("both later fields in one write", r#"0 0 0 0 | 9b42687749a04d65 | _.q={ %effect: #io a: #true ;; %effect: #io b: 1 m: #true ;; %effect: #io n: #true ;; %effect: #io } ;; %effect: #io"#), // AMENDED 2026-12-18 for Q-185 (the store form): was a24fef1885b19eca
    ("all written at once", r#"0 0 | 9b42687749a04d65 | _.q={ %effect: #io a: #true ;; %effect: #io b: 1 m: #true ;; %effect: #io n: #true ;; %effect: #io } ;; %effect: #io"#), // AMENDED 2026-12-18 for Q-185 (the store form): was a24fef1885b19eca
    ("the two writes in one file", r#"0 0 | 323f9b84b95768bd | _.q={ %effect: #io a: #true ;; %effect: #io b: 1 m: #true ;; %effect: #io } ;; %effect: #io"#), // AMENDED 2026-12-18 for Q-185 (the store form): was 2b75904947525a21
    ("the two writes in one file, the reader first", r#"0 0 | 323f9b84b95768bd | _.q={ %effect: #io a: #true ;; %effect: #io b: 1 m: #true ;; %effect: #io } ;; %effect: #io"#), // AMENDED 2026-12-18 for Q-185 (the store form): was 2b75904947525a21
    ("then pinned", r#"0 0 0 0 0 0 | 20d6afc4f514a87d | _.q={ a: 7 b: 1 m: 7 }"#), // AMENDED 2026-12-18 for Q-185 (ruling 5): a reader is code, it follows the pin
    ("written at once, then pinned", r#"0 0 0 0 | 20d6afc4f514a87d | _.q={ a: 7 b: 1 m: 7 }"#), // AMENDED 2026-12-18 for Q-185 (ruling 5): a reader is code, it follows the pin
    ("the two writes in one file, then pinned", r#"0 0 0 0 | 20d6afc4f514a87d | _.q={ a: 7 b: 1 m: 7 }"#), // AMENDED 2026-12-18 for Q-185 (ruling 5): a reader is code, it follows the pin
    ("the record in a list, written later", r#"0 0 0 0 | d52cfe8d79e2aa68 | _.l=[{ %effect: #io a: #true ;; %effect: #io m: #true ;; %effect: #io } ;; %effect: #io]"#), // AMENDED 2026-12-18 for Q-185 (the store form): was 35e9779084c19b85
    ("the record in a list, written at once", r#"0 0 | d52cfe8d79e2aa68 | _.l=[{ %effect: #io a: #true ;; %effect: #io m: #true ;; %effect: #io } ;; %effect: #io]"#), // AMENDED 2026-12-18 for Q-185 (the store form): was 35e9779084c19b85
    ("pure, written later", r#"0 0 0 0 | 978cd04bbbfd26ec | _.q={ a: 2 b: 1 m: 2 }"#), // AMENDED 2026-12-18 for Q-185 (the store form): was 68353127f2de7959
    ("pure, the two writes in one file", r#"0 0 | 978cd04bbbfd26ec | _.q={ a: 2 b: 1 m: 2 }"#), // AMENDED 2026-12-18 for Q-185 (the store form): was 68353127f2de7959
    ("pure, a name at the root written later", r#"0 0 0 0 | 644f527b824fc09a | _.q={ a: 2 m: 5 }"#), // AMENDED 2026-12-18 for Q-185 (the store form): was cd8db6d78c49bd5b
];

// g1: the roots that must be one.
const SAME_ROOT: &[(&str, &str)] = &[
    ("written later", "written at once"),
    ("two later writes", "all written at once"),
    ("both later fields in one write", "all written at once"),
    ("the two writes in one file", "written at once"),
    ("the two writes in one file, the reader first", "written at once"),
    ("then pinned", "written at once, then pinned"),
    ("the two writes in one file, then pinned", "written at once, then pinned"),
    ("the record in a list, written later", "the record in a list, written at once"),
    ("pure, the two writes in one file", "pure, written later"),
];
struct Ws {
    _scratch: nlang_interpreter::ScratchDir,
    root: std::path::PathBuf,
    ws: std::path::PathBuf,
}

impl Ws {
    fn new(tag: &str) -> Self {
        let scratch = nlang_interpreter::ScratchDir::new(&format!("later-{tag}"));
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

    /// Evolve and commit each step in turn ("PIN " in front: pinned). The rc
    /// of each evolve and commit.
    fn steps(&self, steps: &[&str], ga: bool) -> String {
        let mut rcs = Vec::new();
        for (i, s) in steps.iter().enumerate() {
            let name = format!("s{i}.n");
            let (pin, src) = match s.strip_prefix("PIN ") {
                Some(rest) => (true, rest),
                None => (false, *s),
            };
            if i == 0 && ga {
                self.file(&name, &format!("{GA}\n{src}"));
            } else {
                self.file(&name, src);
            }
            if pin {
                rcs.push(self.run(&["evolve", "--pin", "--grant", "pin", &name]));
                rcs.push(self.run(&["commit", "-m", &format!("c{i}"), "--grant", "pin"]));
            } else {
                rcs.push(self.run(&["evolve", &name]));
                rcs.push(self.run(&["commit", "-m", &format!("c{i}")]));
            }
        }
        rcs.iter().map(|r| r.to_string()).collect::<Vec<_>>().join(" ")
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
    std::env::var_os("Q146_PRINT").is_some()
}

// ── r1 ── the later write is taken ──

#[test]
fn r1_a_reader_written_later_is_taken() {
    let mut bad = Vec::new();
    for (i, (label, steps, q, rcs_want, b, want)) in TAKEN.iter().enumerate() {
        let w = Ws::new(&format!("r1-{i}"));
        let rcs = w.steps(steps, true);
        let c = w.bytes();
        let x = w.read(q);
        let r1 = w.bytes();
        let _ = w.read(q);
        let r2 = w.bytes();
        let got = format!("{rcs} | {c} {r1} {r2} | {x}");
        if print() {
            println!("R1\t{label}\t{got}");
        }
        check(&mut bad, &format!("{label}: rc of each step | bytes after the commits, after reading {q} once, twice | {q}"),
            got, &format!("{rcs_want} | {b} {b} {b} | {want}"));
    }
    report(bad, TAKEN.len());
}

// ── r2 ── one value ──

#[test]
fn r2_the_later_reader_reads_one_value() {
    let mut bad = Vec::new();
    for (i, (label, steps, q, want)) in ONE.iter().enumerate() {
        let w = Ws::new(&format!("r2-{i}"));
        let rcs = w.steps(steps, false);
        let got = format!("{rcs} | {}", w.read(q));
        if print() {
            println!("R2\t{label}\t{got}");
        }
        check(&mut bad, &format!("{label}: rc of each step | {q}"), got, &format!("0 0 0 0 | {want}"));
    }
    report(bad, ONE.len());
}

// ── r3 ── what does not print back for a call's function is still refused ──

fn copy_fixture(from: &std::path::Path, to: &std::path::Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            copy_fixture(&p, &to.join(e.file_name()));
        } else {
            fs::copy(&p, to.join(e.file_name())).unwrap();
        }
    }
}

#[test]
fn r3_a_call_s_function_that_does_not_print_back_is_still_refused() {
    let mut bad = Vec::new();
    for (i, (src, at)) in REFUSED.iter().enumerate() {
        let w = Ws::new(&format!("r3-{i}"));
        copy_fixture(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(FIXTURE).join("oo_dir"),
            &w.ws.join(".oo"),
        );
        // AMENDED 2026-12-18 for Q-185 (ruling 8): migrated first.
        let (mo, mrc) = w.oo(&["migrate", "--grant", "migrate"], Duration::from_secs(60));
        assert_eq!(mrc, 0, "migrate: {mo}");
        w.file("p.n", src);
        let (o, rc) = w.oo(&["evolve", "p.n"], Duration::from_secs(60));
        let named = o.contains(&format!("#conflict at {at}"));
        let got = format!("evolve rc {rc}, names {at}: {named} | _.r.k {} | _.r.z 2 {}", w.read("_.r.k"), w.read("_.r.z 2"));
        if print() {
            println!("R3\t{src}\t{got}");
        }
        check(&mut bad, &format!("{src}: evolve | _.r.k | _.r.z 2"), got, &format!("evolve rc 0, names {at}: false | _.r.k 1 | _.r.z 2 3")); // AMENDED 2026-12-18 for Q-185 (ruling 4): written down, so taken
    }
    report(bad, REFUSED.len());
}

// ── g1 ── roots and readings ──

fn g1_lines() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (n, (label, steps, q)) in SHAPES.iter().enumerate() {
        let w = Ws::new(&format!("g1-{n}"));
        let rcs = w.steps(steps, true);
        out.push((label.to_string(), format!("{rcs} | {} | {q}={}", w.root_tail(), w.read(q))));
    }
    out
}

#[test]
fn g1_what_is_stored_and_read() {
    let got = g1_lines();
    if print() {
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
    let root = |l: &str| got.iter().find(|(x, _)| x == l).map(|(_, g)| g.split(" | ").nth(1).unwrap_or("").to_string()).unwrap_or_default();
    for (a, b) in SAME_ROOT {
        check(&mut bad, &format!("the root of \"{a}\" is the root of \"{b}\""), root(a), &root(b));
    }
    report(bad, got.len() + SAME_ROOT.len());
}
