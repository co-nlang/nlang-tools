// Q-152 probe: a record that does an effect, written four times or more, is
// done that many times.
//
// SPEC_10 §2.3.1, the Q-126 clause (3): two records written alike are done
// each, met or not (D109: an application is an event). The Q-092 and Q-105
// clauses: any grouping of the same writes gives one reading and one root.
// D51: two evolves are two injections; a commit does its own writes. The
// clause (2): one written field, however it is read, is done once.
//
// v0.151.0 (Inbox I-341): `q: { a: g "x" }` written four, five or eight times
// in one file, or in four or five evolves, appends three times; four in one
// `&` sentence append four. A record a call made, or one in a list, written
// three or four times appends twice. Committed, then written three times in
// one file, the evolve is refused (`#conflict at q`). Two unlike records
// written to one node with one repeated (`x, yy, x`; `x, yy, yy`) append as
// if the repeat were not written (v0.150.0 too). Q-148 keeps two
// applications written alike as one expression `e1 & e2`; a third, or an
// unlike second, is a meet left for the node beside it, whose label is
// predicted from `~l & ~r` and reads pure; a fourth is taken as held by that
// meet, whose side has its address; and two such sides stored alike are one
// field to the observation, done once.
//
// r1 — done n times: written n times, however grouped and whatever the
//      record, alike or not; bytes after each step and the reading ("x"
//      appends 1, "yy" 2, "zzz" 3). Four evolves are run four times: the
//      commit folds the members in an order their ids give.
// r2 — the other half: one write read many ways is done once; a pure record
//      written again is already in HEAD; a function body applied four times.
// r3 — `oo eval` (as v0.151.0).
// g1 — roots and readings: n times is one `&` sentence of n; pure n times is
//      once. (Green at v0.151.0 too: the roots were already one; g1 guards
//      them.)
//
// Not here (named in the order, new Inbox rows): readers of a committed
// effect field written later, each in its own record, are refused
// (`#conflict at q`; v0.150.0 too); a record a call made, spread three times
// or more, or spread with unlike inputs (`...(mk "x")`, `...(mk "yy")`),
// is done too few times, or reads `_` (v0.150.0 too).

use std::fs;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const G: &str = "g: (s -> ~%Io./append_file (\"a.log\", s))";
const S: &str = "q: { ...{ a: g \"x\" } }";
const Q: &str = "q: { a: g \"x\" }";
const T: &str = "#true ;; %effect: #io";

// A step is a file. It evolves and then commits ("e<rc>:<bytes>/c<rc>:<bytes>"),
// or, written "+…", only evolves ("e<rc>:<bytes>"). "{G}", "{S}" and "{Q}" in a
// step are the closure, the spread of its application, and its application;
// "{Q4}" is "{Q}" on four lines, "{Q3}" on three.
// (label, steps, the reading, the steps' bytes, what the reading reads)
type Case = (&'static str, &'static [&'static str], &'static str, &'static str, &'static str);

const MK: &str = "mk: (s -> { a: g s })";

// r1: done n times.
const NTIMES: &[Case] = &[
    ("four times in one file", &["{G}\n{Q4}"], "_.q.a", "e0:0/c0:4", T),
    ("five times in one file", &["{G}\n{Q4}\n{Q}"], "_.q.a", "e0:0/c0:5", T),
    ("eight times in one file", &["{G}\n{Q4}\n{Q4}"], "_.q.a", "e0:0/c0:8", T),
    ("four evolves, one commit", &["+{G}\n{Q}", "+{Q}", "+{Q}", "{Q}"], "_.q.a", "e0:0 e0:0 e0:0 e0:0/c0:4", T),
    // The commit folds the members in an order their ids give, which is not fixed: the same four evolves, three times more.
    ("four evolves, one commit (another order)", &["+{G}\n{Q}", "+{Q}", "+{Q}", "{Q}"], "_.q.a", "e0:0 e0:0 e0:0 e0:0/c0:4", T),
    ("four evolves, one commit (a third order)", &["+{G}\n{Q}", "+{Q}", "+{Q}", "{Q}"], "_.q.a", "e0:0 e0:0 e0:0 e0:0/c0:4", T),
    ("four evolves, one commit (a fourth order)", &["+{G}\n{Q}", "+{Q}", "+{Q}", "{Q}"], "_.q.a", "e0:0 e0:0 e0:0 e0:0/c0:4", T),
    ("five evolves, one commit", &["+{G}\n{Q}", "+{Q}", "+{Q}", "+{Q}", "{Q}"], "_.q.a", "e0:0 e0:0 e0:0 e0:0 e0:0/c0:5", T),
    ("g alone, then four files alike", &["+{G}", "+{Q}", "+{Q}", "+{Q}", "{Q}"], "_.q.a", "e0:0 e0:0 e0:0 e0:0 e0:0/c0:4", T),
    ("a file of two, then a file of two", &["+{G}\n{Q}\n{Q}", "{Q}\n{Q}"], "_.q.a", "e0:0 e0:0/c0:4", T),
    ("a file of three, then one", &["+{G}\n{Q3}", "{Q}"], "_.q.a", "e0:0 e0:0/c0:4", T),
    ("one, then a file of three", &["+{G}\n{Q}", "{Q3}"], "_.q.a", "e0:0 e0:0/c0:4", T),
    ("a spread four times", &["{G}\n{S}\n{S}\n{S}\n{S}"], "_.q.a", "e0:0/c0:4", T),
    ("a record a call made, three times", &["{G}\n{MK}\nq: mk \"x\"\nq: mk \"x\"\nq: mk \"x\""], "_.q.a", "e0:0/c0:3", T),
    ("a record a call made, four times", &["{G}\n{MK}\nq: mk \"x\"\nq: mk \"x\"\nq: mk \"x\"\nq: mk \"x\""], "_.q.a", "e0:0/c0:4", T),
    ("a record a call made, three evolves", &["+{G}\n{MK}\nq: mk \"x\"", "+q: mk \"x\"", "q: mk \"x\""], "_.q.a", "e0:0 e0:0 e0:0/c0:3", T),
    ("a record in a list, three times", &["{G}\nl: [{ a: g \"x\" }]\nl: [{ a: g \"x\" }]\nl: [{ a: g \"x\" }]"], "_.l.0.a", "e0:0/c0:3", T),
    ("a record in a list, four times", &["{G}\nl: [{ a: g \"x\" }]\nl: [{ a: g \"x\" }]\nl: [{ a: g \"x\" }]\nl: [{ a: g \"x\" }]"], "_.l.0.a", "e0:0/c0:4", T),
    ("a record in a list, three evolves", &["+{G}\nl: [{ a: g \"x\" }]", "+l: [{ a: g \"x\" }]", "l: [{ a: g \"x\" }]"], "_.l.0.a", "e0:0 e0:0 e0:0/c0:3", T),
    ("dotted, four times", &["{G}\nq.a: g \"x\"\nq.a: g \"x\"\nq.a: g \"x\"\nq.a: g \"x\""], "_.q.a", "e0:0/c0:4", T),
    ("a record in a record, four times", &["{G}\np: { q: { a: g \"x\" } }\np: { q: { a: g \"x\" } }\np: { q: { a: g \"x\" } }\np: { q: { a: g \"x\" } }"], "_.p.q.a", "e0:0/c0:4", T),
    ("beside a sibling, four times", &["{G}\nq: { a: g \"x\", b: 1 }\nq: { a: g \"x\", b: 1 }\nq: { a: g \"x\", b: 1 }\nq: { a: g \"x\", b: 1 }"], "_.q.a", "e0:0/c0:4", T),
    ("two fields, each four times", &["{G}\nq: { a: g \"x\", b: g \"y\" }\nq: { a: g \"x\", b: g \"y\" }\nq: { a: g \"x\", b: g \"y\" }\nq: { a: g \"x\", b: g \"y\" }"], "_.q.a", "e0:0/c0:8", T),
    ("a builtin in place, four times", &["q: { a: ~%Io./append_file (\"a.log\", \"x\") }\nq: { a: ~%Io./append_file (\"a.log\", \"x\") }\nq: { a: ~%Io./append_file (\"a.log\", \"x\") }\nq: { a: ~%Io./append_file (\"a.log\", \"x\") }"], "_.q.a", "e0:0/c0:4", T),
    ("committed once, then three in one file (D51)", &["{G}\n{Q}", "{Q3}"], "_.q.a", "e0:0/c0:1 e0:1/c0:4", T),
    ("committed three, then three in one file (D51)", &["{G}\n{Q3}", "{Q3}"], "_.q.a", "e0:0/c0:3 e0:3/c0:6", T),
    ("committed four, then one (D51)", &["{G}\n{Q4}", "{Q}"], "_.q.a", "e0:0/c0:4 e0:4/c0:5", T),
    // Unlike writes: bytes tell the arguments apart ("x" 1, "yy" 2, "zzz" 3).
    ("x, yy, x in one file", &["{G}\nq: { a: g \"x\" }\nq: { a: g \"yy\" }\nq: { a: g \"x\" }"], "_.q.a", "e0:0/c0:4", T),
    ("x, yy, yy in one file", &["{G}\nq: { a: g \"x\" }\nq: { a: g \"yy\" }\nq: { a: g \"yy\" }"], "_.q.a", "e0:0/c0:5", T),
    ("x, yy, x, yy in one file", &["{G}\nq: { a: g \"x\" }\nq: { a: g \"yy\" }\nq: { a: g \"x\" }\nq: { a: g \"yy\" }"], "_.q.a", "e0:0/c0:6", T),
    ("x, yy, x in three evolves", &["+{G}\nq: { a: g \"x\" }", "+q: { a: g \"yy\" }", "q: { a: g \"x\" }"], "_.q.a", "e0:0 e0:0 e0:0/c0:4", T),
    ("x, yy, x beside a pure sibling", &["{G}\nq: { a: g \"x\", c: 1 }\nq: { a: g \"yy\", c: 1 }\nq: { a: g \"x\", c: 1 }"], "_.q.a", "e0:0/c0:4", T),
    ("committed x, then x, yy, x in one file (D51)", &["{G}\nq: { a: g \"x\" }", "q: { a: g \"x\" }\nq: { a: g \"yy\" }\nq: { a: g \"x\" }"], "_.q.a", "e0:0/c0:1 e0:1/c0:5", T),
    ("x, x, x in three evolves, then yy", &["+{G}\nq: { a: g \"x\" }", "+q: { a: g \"x\" }", "+q: { a: g \"x\" }", "q: { a: g \"yy\" }"], "_.q.a", "e0:0 e0:0 e0:0 e0:0/c0:5", T),
    ("committed x, then yy and zzz in one file (D51)", &["{G}\nq: { a: g \"x\" }", "q: { a: g \"yy\" }\nq: { a: g \"zzz\" }"], "_.q.a", "e0:0/c0:1 e0:1/c0:6", T),
    ("a call made with x, yy, x", &["{G}\n{MK}\nq: mk \"x\"\nq: mk \"yy\"\nq: mk \"x\""], "_.q.a", "e0:0/c0:4", T),
    ("a call made with x, x, yy, yy", &["{G}\n{MK}\nq: mk \"x\"\nq: mk \"x\"\nq: mk \"yy\"\nq: mk \"yy\""], "_.q.a", "e0:0/c0:6", T),
    ("a call made with yy, three evolves", &["+{G}\n{MK}\nq: mk \"yy\"", "+q: mk \"yy\"", "q: mk \"yy\""], "_.q.a", "e0:0 e0:0 e0:0/c0:6", T),
    ("a call made with x, then yy, then a record with zzz", &["{G}\n{MK}\nq: mk \"x\"\nq: mk \"yy\"\nq: { a: g \"zzz\" }"], "_.q.a", "e0:0/c0:6", T),
    ("a call made with x, yy, x, in a record",&["{G}\n{MK}\np: { q: mk \"x\" }\np: { q: mk \"yy\" }\np: { q: mk \"x\" }"], "_.p.q.a", "e0:0/c0:4", T),
    ("beside a pure sibling, four times", &["{G}\nq: { a: g \"x\", b: 1 + 1 }\nq: { a: g \"x\", b: 1 + 1 }\nq: { a: g \"x\", b: 1 + 1 }\nq: { a: g \"x\", b: 1 + 1 }"], "_.q.a", "e0:0/c0:4", T),
    ("four times, then a pure sibling twice", &["{G}\n{Q4}\nq: { b: 5 }\nq: { b: 5 }"], "_.q.a", "e0:0/c0:4", T),
    // As v0.151.0.
    ("x, x, yy in one file (as v0.151.0)", &["{G}\nq: { a: g \"x\" }\nq: { a: g \"x\" }\nq: { a: g \"yy\" }"], "_.q.a", "e0:0/c0:4", T),
    ("x, yy, zzz in one file (as v0.151.0)",&["{G}\nq: { a: g \"x\" }\nq: { a: g \"yy\" }\nq: { a: g \"zzz\" }"], "_.q.a", "e0:0/c0:6", T),
    ("a call made with x, yy, zzz (as v0.151.0)", &["{G}\n{MK}\nq: mk \"x\"\nq: mk \"yy\"\nq: mk \"zzz\""], "_.q.a", "e0:0/c0:6", T),
    ("twice in one file (as v0.151.0)", &["{G}\n{Q}\n{Q}"], "_.q.a", "e0:0/c0:2", T),
    ("three times in one file (as v0.151.0)", &["{G}\n{Q3}"], "_.q.a", "e0:0/c0:3", T),
    ("three evolves (as v0.151.0)", &["+{G}\n{Q}", "+{Q}", "{Q}"], "_.q.a", "e0:0 e0:0 e0:0/c0:3", T),
    ("one & sentence of four (as v0.151.0)", &["{G}\nq: { a: g \"x\" } & { a: g \"x\" } & { a: g \"x\" } & { a: g \"x\" }"], "_.q.a", "e0:0/c0:4", T),
    ("an & of two, written twice (as v0.151.0)", &["{G}\nq: { a: g \"x\" } & { a: g \"x\" }\nq: { a: g \"x\" } & { a: g \"x\" }"], "_.q.a", "e0:0/c0:4", T),
    ("four different arguments (as v0.151.0)", &["{G}\nq: { a: g \"x\" }\nq: { a: g \"y\" }\nq: { a: g \"z\" }\nq: { a: g \"w\" }"], "_.q.a", "e0:0/c0:4", T),
    ("one in each of four commits (as v0.151.0)", &["{G}\n{Q}", "{Q}", "{Q}", "{Q}"], "_.q.a", "e0:0/c0:1 e0:1/c0:2 e0:2/c0:3 e0:3/c0:4", T),
    ("committed once, then two in one file (as v0.151.0)", &["{G}\n{Q}", "{Q}\n{Q}"], "_.q.a", "e0:0/c0:1 e0:1/c0:3", T),
];

// r2: the other half. (label, steps, the reading, the steps' bytes, what it reads); a reading adds nothing.
const ONCE: &[Case] = &[
    ("four times, then a later reader of it", &["{G}\n{Q4}", "q: { m: a }"], "_.q.m", "e0:0/c0:4 e0:4/c0:4", T),
    // As v0.151.0.
    ("a function body applied four times alike (as v0.151.0)", &["{G}\nf: (s -> { a: g s })\nl: [f \"x\", f \"x\", f \"x\", f \"x\"]"], "_.l.3.a", "e0:0/c0:4", T),
    ("once, read four ways (as v0.151.0)", &["{G}\nq: { a: g \"x\", b: [a, a, a, a], m: a }\nr: q"], "_.r.m", "e0:0/c0:1", T),
    // Readers written later each in their own record are refused (a new Inbox row): here one record holds them.
    ("once, four readers later in one record (as v0.151.0)", &["{G}\n{Q}", "q: { m: a, n: a, o: a, p: a }"], "_.q.p", "e0:0/c0:1 e0:1/c0:1", T),
    ("one record, spread by name four times (as v0.151.0)", &["{G}\nr: { a: g \"x\" }\nq: { ...r }\nq: { ...r }\nq: { ...r }\nq: { ...r }"], "_.q.a", "e0:0/c0:1", T),
    ("a pure record four times (as v0.151.0)", &["q: { a: 1 + 1 }\nq: { a: 1 + 1 }\nq: { a: 1 + 1 }\nq: { a: 1 + 1 }"], "_.q.a", "e0:0/c0:0", "2"),
    ("a reader of the universe four times (as v0.151.0)", &["z: 5\nq: { a: z }\nq: { a: z }\nq: { a: z }\nq: { a: z }"], "_.q.a", "e0:0/c0:0", "5"),
];

// r2: already in HEAD. (label, steps, the steps' bytes) — the last commit prints "already in HEAD".
const HELD: &[(&str, &[&str], &str)] = &[
    ("a pure record four times, written again (as v0.151.0)", &["q: { a: 1 + 1 }\nq: { a: 1 + 1 }\nq: { a: 1 + 1 }\nq: { a: 1 + 1 }", "q: { a: 1 + 1 }"], "e0:0/c0:0 e0:0/c1:0"),
    ("a reader of the universe written again (as v0.151.0)", &["z: 5\nq: { a: z }", "q: { a: z }\nq: { a: z }\nq: { a: z }"], "e0:0/c0:0 e0:0/c1:0"),
];

// r3: oo eval after the steps. (label, steps, expression, bytes the expression adds, what it reads)
const EVAL: &[(&str, &[&str], &str, usize, &str)] = &[
    ("one & of four (as v0.151.0)", &["{G}"], "({ q: { a: _.g \"x\" } } & { q: { a: _.g \"x\" } } & { q: { a: _.g \"x\" } } & { q: { a: _.g \"x\" } }).q.a", 4, T),
    ("one & of five (as v0.151.0)", &["{G}"], "({ q: { a: _.g \"x\" } } & { q: { a: _.g \"x\" } } & { q: { a: _.g \"x\" } } & { q: { a: _.g \"x\" } } & { q: { a: _.g \"x\" } }).q.a", 5, T),
];

// g1: (label, steps, the reading); SAME names pairs whose roots and readings are one.
const SHAPES: &[(&str, &[&str], &str)] = &[
    ("once", &["{G}\n{Q}"], "_.q.a"),
    ("four times in one file", &["{G}\n{Q4}"], "_.q.a"),
    ("four times, one &", &["{G}\nq: { a: g \"x\" } & { a: g \"x\" } & { a: g \"x\" } & { a: g \"x\" }"], "_.q.a"),
    ("four evolves", &["+{G}\n{Q}", "+{Q}", "+{Q}", "{Q}"], "_.q.a"),
    ("two files of two", &["+{G}\n{Q}\n{Q}", "{Q}\n{Q}"], "_.q.a"),
    ("call-made four times in one file", &["{G}\n{MK}\nq: mk \"x\"\nq: mk \"x\"\nq: mk \"x\"\nq: mk \"x\""], "_.q.a"),
    ("call-made four times, one &", &["{G}\n{MK}\nq: (mk \"x\") & (mk \"x\") & (mk \"x\") & (mk \"x\")"], "_.q.a"),
    ("in a list four times in one file", &["{G}\nl: [{ a: g \"x\" }]\nl: [{ a: g \"x\" }]\nl: [{ a: g \"x\" }]\nl: [{ a: g \"x\" }]"], "_.l.0.a"),
    ("in a list four times, one &", &["{G}\nl: [{ a: g \"x\" }] & [{ a: g \"x\" }] & [{ a: g \"x\" }] & [{ a: g \"x\" }]"], "_.l.0.a"),
    ("a pure record once", &["q: { a: 1 + 1 }"], "_.q.a"),
    ("a pure record four times", &["q: { a: 1 + 1 }\nq: { a: 1 + 1 }\nq: { a: 1 + 1 }\nq: { a: 1 + 1 }"], "_.q.a"),
];

const SAME: &[(&str, &str)] = &[
    ("four times in one file", "four times, one &"),
    ("four evolves", "four times, one &"),
    ("two files of two", "four times, one &"),
    ("four times, one &", "once"),
    ("call-made four times in one file", "call-made four times, one &"),
    ("in a list four times in one file", "in a list four times, one &"),
    ("a pure record four times", "a pure record once"),
];

struct Ws {
    _scratch: nlang_interpreter::ScratchDir,
    root: std::path::PathBuf,
    ws: std::path::PathBuf,
}

impl Ws {
    fn new(tag: &str) -> Self {
        let scratch = nlang_interpreter::ScratchDir::new(&format!("four-{tag}"));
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
    s.replace("{Q4}", "{Q}\n{Q}\n{Q}\n{Q}").replace("{Q3}", "{Q}\n{Q}\n{Q}").replace("{MK}", MK).replace("{G}", G).replace("{S}", S).replace("{Q}", Q)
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
    std::env::var_os("Q152_PRINT").is_some()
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

// ── r1 ── done n times ──

#[test]
fn r1_a_record_written_n_times_is_done_n_times() {
    let bad = counts(NTIMES, "r1", "R1");
    report(bad, NTIMES.len());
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
fn r3_oo_eval_of_n_records() {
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
fn g1_n_times_is_one_sentence_and_pure_n_times_is_once() {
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
