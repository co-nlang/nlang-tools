// Q-170 probe: a path is read where it lies. Reading a field costs the read,
// not a copy of what the path passes through (D132: the cost of a judgement is
// the cells written; Q-117: writing a coordinate costs that coordinate).
//
// v0.169.0 (Inbox I-371, wider): a read through `_.` copies the whole root
// before it looks the first segment up; a read through `^.` copies the frame;
// a read of `r.k` copies the record `r` (and the effect label of a reader
// copies it again, once per layer it looks in). So N readers of one
// coordinate through the root, a reference or the parent anchor, and N
// readers of the fields of one record of N fields, cost N times the root or
// the record: at N = 4000, records over `_.z` commit in 34 s where records
// over `z` commit in 1.2 s; readers of `r.k_i` evolve in 27 s and commit in
// 20 s; records over `<<_.z>>` evolve in 22 s.
//
// r1 — cost: for each way of reading, a file of 3000 readers evolves and
//      commits each in at most twice the time of its control, plus 0.35 s,
//      and reads what it read.
// r2 — what a path reads, refuses and stores is what it did, and every
//      evolve, commit and read runs under OO_Q170_SHADOW=1 (a path read in
//      place is read as before too; a difference panics): wrappers, `#pure`
//      declarations, met records, records a call made, defaults, spreads,
//      misses, unions, private fields, carets, references, effects, `%len`,
//      `%kind`, `%effect`, bottoms, late writes, functions, `$`, the root as a
//      record, rings, types, prefixed names, tables, long chains of paths;
//      records written twice (one node met: a field reading a name of the
//      node reads it there), inner records of a met record, the effect of the
//      record a path passes, a `%len` a builtin stored; and records written
//      later in the same session.
// r3 — roots: the r1 files at 60 readers keep their roots, read under
//      OO_Q170_SHADOW=2 (as before first, then in place).
//
// Not here: the cost past the depth horizon (I-370); a record built by a
// call copied as a value (I-044).
//
// The delivery may NOT edit this file. `rustfmt` must not touch it.

use std::fs;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

struct Ws {
    _scratch: nlang_interpreter::ScratchDir,
    root: std::path::PathBuf,
    ws: std::path::PathBuf,
    shadow: &'static str,
}

impl Ws {
    fn new(tag: &str, shadow: &'static str) -> Self {
        let scratch = nlang_interpreter::ScratchDir::new(&format!("inplace-{tag}"));
        let root = scratch.path().to_path_buf();
        let ws = root.join("ws");
        fs::create_dir_all(&ws).unwrap();
        Ws { _scratch: scratch, root, ws, shadow }
    }

    /// Run `oo` capped at 3 GB, killed after 150 s: (output, rc, seconds).
    /// OO_Q170_SHADOW is this workspace's setting ("" removes it).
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
            .env_remove("OO_Q170_SHADOW")
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err));
        if !self.shadow.is_empty() {
            cmd.env("OO_Q170_SHADOW", self.shadow);
        }
        let mut child = cmd.spawn().expect("oo runs");
        let start = Instant::now();
        loop {
            if child.try_wait().expect("wait").is_some() {
                break;
            }
            if start.elapsed() > Duration::from_secs(150) {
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
        let (o, _, _) = self.oo(&["eval", "--", q]);
        if o == "PANIC" { "PANIC".into() } else { squash(&o) }
    }

    fn write_files(&self, files: &[&str], n: &mut usize) -> Vec<String> {
        let mut args = vec!["evolve".to_string()];
        for src in files.iter() {
            let name = format!("f{n}.n");
            *n += 1;
            fs::write(self.ws.join(&name), format!("{src}\n")).unwrap();
            args.push(name);
        }
        args
    }

    fn evolve(&self, args: &[String]) -> String {
        let a: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (o, er, _) = self.oo(&a);
        if o == "PANIC" { "PANIC".into() } else { format!("e{er}") }
    }

    fn commit(&self) -> String {
        let (co, cr, _) = self.oo(&["commit", "-m", "c"]);
        if co == "PANIC" {
            return "PANIC".into();
        }
        let said = match co.find("Commit successful") {
            Some(i) => squash(&co[..i]),
            None => "no commit".into(),
        };
        format!("c{cr}[{said}]")
    }

    /// Each step: its files evolved together, then a commit.
    fn steps(&self, steps: &[Vec<&str>]) -> String {
        let mut st = Vec::new();
        let mut n = 0;
        for files in steps {
            let args = self.write_files(files, &mut n);
            st.push(format!("{}/{}", self.evolve(&args), self.commit()));
        }
        st.join(" ")
    }

    /// Each evolve: its files together; then one commit.
    fn session(&self, evolves: &[Vec<&str>]) -> String {
        let mut ev = Vec::new();
        let mut n = 0;
        for files in evolves {
            let args = self.write_files(files, &mut n);
            ev.push(self.evolve(&args));
        }
        format!("{} {}", ev.join("/"), self.commit())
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
    std::env::var_os("Q170_PRINT").is_some()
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
/// file weighed beside another is not weighed alone.
static WEIGH: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn big(n: usize) -> String {
    format!("r: {{ {} }}", (0..n).map(|i| format!("k{i}: {i}")).collect::<Vec<_>>().join(", "))
}

/// A file of `n` readers: the source and what is read back.
fn shape(kind: &str, n: usize) -> (String, String) {
    let z = || std::iter::once("z: 7".to_string());
    let (lines, q): (Vec<String>, String) = match kind {
        "records over the root" => (z().chain((0..n).map(|i| format!("a{i}: {{ x: _.z }}"))).collect(), format!("_.a{}.x", n - 1)),
        "records over a reference" => (z().chain((0..n).map(|i| format!("a{i}: {{ x: <<_.z>> }}"))).collect(), format!("_.a{}.x", n - 1)),
        "records over a name" => (z().chain((0..n).map(|i| format!("a{i}: {{ x: z }}"))).collect(), format!("_.a{}.x", n - 1)),
        "recipes over the root" => (z().chain((0..n).map(|i| format!("a{i}: _.z + {i}"))).collect(), format!("_.a{}", n - 1)),
        "recipes over a name" => (z().chain((0..n).map(|i| format!("a{i}: z + {i}"))).collect(), format!("_.a{}", n - 1)),
        "lists over the root" => (z().chain((0..n).map(|i| format!("a{i}: [_.z]"))).collect(), format!("_.a{}.0", n - 1)),
        "lists over a name" => (z().chain((0..n).map(|i| format!("a{i}: [z]"))).collect(), format!("_.a{}.0", n - 1)),
        "fields of one record by name" => (std::iter::once(big(n)).chain((0..n).map(|i| format!("a{i}: r.k{i} + 1"))).collect(), format!("_.a{}", n - 1)),
        "fields of one record through the root" => (std::iter::once(big(n)).chain((0..n).map(|i| format!("a{i}: _.r.k{i} + 1"))).collect(), format!("_.a{}", n - 1)),
        "one field of one record" => (std::iter::once(big(n)).chain((0..n).map(|i| format!("a{i}: r.k0 + {i}"))).collect(), format!("_.a{}", n - 1)),
        "one record, readers of nothing in it" => (std::iter::once(big(n)).chain((0..n).map(|i| format!("a{i}: {i} + 1"))).collect(), format!("_.a{}", n - 1)),
        "siblings through the parent" => (vec![format!("s: {{ z: 7, {} }}", (0..n).map(|i| format!("a{i}: {{ x: ^.z }}")).collect::<Vec<_>>().join(", "))], format!("_.s.a{}.x", n - 1)),
        "siblings by name" => (vec![format!("s: {{ z: 7, {} }}", (0..n).map(|i| format!("a{i}: {{ x: z }}")).collect::<Vec<_>>().join(", "))], format!("_.s.a{}.x", n - 1)),
        _ => unreachable!(),
    };
    (lines.join("\n") + "\n", q)
}

fn want_reading(kind: &str, n: usize) -> String {
    match kind {
        "recipes over the root" | "recipes over a name" => (n - 1 + 7).to_string(),
        "fields of one record by name" | "fields of one record through the root" | "one record, readers of nothing in it" => n.to_string(),
        "one field of one record" => (n - 1).to_string(),
        _ => "7".into(),
    }
}

/// Evolve and commit one file: (rc of each, evolve and commit seconds, the reading).
fn weigh(kind: &str, n: usize) -> (String, f64, f64, String) {
    let w = Ws::new(&format!("w-{}", kind.replace(' ', "-")), "");
    let (src, q) = shape(kind, n);
    fs::write(w.ws.join("f.n"), src).unwrap();
    let (_, er, te) = w.oo(&["evolve", "f.n"]);
    let (_, cr, tc) = w.oo(&["commit", "-m", "c"]);
    (format!("e{er}/c{cr}"), te, tc, w.read(&q))
}

const N: usize = 3000;

/// (shape, its control)
const PAIRS: &[(&str, &str)] = &[
    ("records over the root", "records over a name"),
    ("records over a reference", "records over a name"),
    ("recipes over the root", "recipes over a name"),
    ("lists over the root", "lists over a name"),
    ("fields of one record by name", "one record, readers of nothing in it"),
    ("fields of one record through the root", "one record, readers of nothing in it"),
    ("one field of one record", "one record, readers of nothing in it"),
    ("siblings through the parent", "siblings by name"),
];

#[test]
fn r1_a_reader_costs_the_read_not_what_it_passes() {
    let _alone = WEIGH.lock().unwrap_or_else(|e| e.into_inner());
    let mut bad = Vec::new();
    let mut base = std::collections::HashMap::new();
    let mut n = 0;
    for (_, control) in PAIRS.iter() {
        if base.contains_key(control) {
            continue;
        }
        n += 1;
        let (st, te, tc, r) = weigh(control, N);
        if print() {
            println!("r1\t{control}\t{st} evolve {te:.2}s commit {tc:.2}s | {r}");
        }
        check(&mut bad, &format!("{control}, {N}"), format!("{st} | {r}"), &format!("e0/c0 | {}", want_reading(control, N)));
        base.insert(*control, (te, tc));
    }
    for (kind, control) in PAIRS.iter() {
        n += 1;
        let (be, bc) = base[control];
        let (st, te, tc, r) = weigh(kind, N);
        let within = |t: f64, b: f64| if t <= 2.0 * b + 0.35 { "within".to_string() } else { format!("{t:.2}s against {b:.2}s") };
        if print() {
            println!("r1\t{kind}\t{st} evolve {te:.2}s commit {tc:.2}s ({control}: {be:.2}s {bc:.2}s) | {r}");
        }
        let got = format!("{st} | {r} | evolve {} | commit {}", within(te, be), within(tc, bc));
        check(&mut bad, &format!("{kind}, {N}"), got, &format!("e0/c0 | {} | evolve within | commit within", want_reading(kind, N)));
    }
    report(bad, n);
}

// (label, steps — each the files evolved together, then a commit; what
// evolve/commit said; the readings; the root, or "" for a cell with a draw)
type Cell = (&'static str, Vec<Vec<&'static str>>, &'static str, Vec<(&'static str, &'static str)>, &'static str);

const DRAW: &str = "~%Math./random ()";

fn cells() -> Vec<Cell> {
    vec![
        ("a wrapper", vec![vec!["r: { %val: 5 }\nk: r.%val\nm: _.r.%val + 1"]], "e0/c0[]", vec![("_.k", "_"), ("_.m", "_"), ("_.r", "5")], "e948d9a644cfc932"),
        ("a #pure declaration", vec![vec!["r: { %effect: #pure, a: 1 }\nk: r.a\nm: _.r.a"]], "e0/c0[]", vec![("_.k", "1"), ("_.m", "1")], "e353e464d0199d5f"),
        ("a #pure declaration that lies", vec![vec!["r: { %effect: #pure, a: DRAW }\nk: r.a\nm: _.r.a"]], "e1/c1[no commit]", vec![("_.k", "_"), ("_.m", "_")], "-"),
        ("a met record", vec![vec!["p: { a: 1, b: a + 1 }\nq: p & { c: b + 1 }\nk: q.c\nm: _.q.b\nn: q.b"]], "e0/c0[]", vec![("_.k", "3"), ("_.m", "2"), ("_.n", "2")], "6ca07d4e8c4087e1"), // AMENDED 2026-12-18 for Q-185 (the store form): was 8e7ccee6417d34ab
        ("a met record, deep", vec![vec!["p: { s: { a: 1, b: a + 1 } }\nq: p & { s: { c: b + 1 } }\nk: q.s.c\nm: _.q.s.b"]], "e0/c0[]", vec![("_.k", "3"), ("_.m", "2")], "104516baa979f996"), // AMENDED 2026-12-18 for Q-185 (the store form): was 616f940dedeae789
        ("a record a call made", vec![vec!["mk: (s -> { a: s, b: { c: s } })\nx: mk 2\nk: x.b.c\nm: _.x.b.c + 1"]], "e0/c0[]", vec![("_.k", "2"), ("_.m", "3")], "ff3a90145cb9d80a"),
        ("a record a name reads as", vec![vec!["p: { a: 3 }\nx: p\nk: x.a\nm: _.x.a"]], "e0/c0[]", vec![("_.k", "3"), ("_.m", "3")], "d0d42f3d69dcb595"),
        ("a default", vec![vec!["t: { a: 1, _: 9 }\nk: t.b\nm: _.t.a\nn: _.t.b"]], "e0/c0[]", vec![("_.k", "_"), ("_.m", "1"), ("_.n", "_")], "59d01deb143faac2"),
        ("a spread", vec![vec!["base: { a: 1 }\nr: { ...base, b: 2 }\nk: r.a\nm: _.r.b\nn: _.r.a"]], "e0/c0[]", vec![("_.k", "1"), ("_.m", "2"), ("_.n", "1")], "acc97643e33ce457"), // AMENDED 2026-12-18 for Q-185 (the store form): was bd0d7e21d331319c
        ("a spread of a later record", vec![vec!["r: { ...base, b: 2 }\nk: r.a"], vec!["base: { a: 1 }"]], "e0/c0[] e0/c0[]", vec![("_.k", "1"), ("_.r.a", "1")], "e5a1edf55e625c09"), // AMENDED 2026-12-18 for Q-185 (the store form): was a7be56569fbc177e
        ("a missing field", vec![vec!["r: { a: 1 }\nk: r.q\nm: _.r.q\nn: _.r.a.q"]], "e0/c0[]", vec![("_.k", "_"), ("_.m", "_"), ("_.n", "_")], "690c14d829c8318d"),
        ("a union", vec![vec!["u: { a: 1 } | { a: 2 }\nk: u.a\nm: _.u.a"]], "e0/c0[]", vec![("_.k", "1 | 2"), ("_.m", "1 | 2")], "83a2be38f726869b"),
        ("a private field", vec![vec!["r: { ~p: 1, a: ~p + 1 }\nk: r.a\nm: _.r.a"]], "e0/c0[]", vec![("_.k", "2"), ("_.m", "2"), ("_.r.~p", "_|_ ;; %cause: #private_access_violation")], "86ad3a05d8a6f89e"), // AMENDED 2026-12-18 for Q-185 (the store form): was a0558315f4ccf728
        ("two carets", vec![vec!["s: { z: 7, a: { b: { x: ^^.z } } }"]], "e0/c0[]", vec![("_.s.a.b.x", "7")], "84f447d069337315"), // AMENDED 2026-12-18 for Q-185 (the store form): was c1b052000c67424a
        ("a caret into a record", vec![vec!["s: { z: { w: 2 }, a: { x: ^.z.w } }"]], "e0/c0[]", vec![("_.s.a.x", "2")], "635c1b08241938dc"), // AMENDED 2026-12-18 for Q-185 (the store form): was 648e01362a0426f5
        ("a caret to a missing name", vec![vec!["s: { a: { x: ^.q } }"]], "e0/c0[]", vec![("_.s.a.x", "_")], "6f6a9242bfebd6e3"), // AMENDED 2026-12-18 for Q-185 (the store form): was 08e886960050d1e0
        ("a caret past the root", vec![vec!["s: { a: ^^.z }"]], "e0/c0[#out_of_horizon at s.a]", vec![("_.s.a", "_|_ ;; %cause: #out_of_horizon")], "16b56f79d523f59c"),
        ("a reference into a record", vec![vec!["r: { x: { y: 3 } }\nk: <<_.r.x>>\nm: k.y\nn: _.k.y"]], "e0/c0[]", vec![("_.m", "3"), ("_.n", "3")], "2e05b0cca9819766"), // AMENDED 2026-12-18 for Q-185 (the store form): was 3fea9fd4b6dbad09
        ("an effect in a record", vec![vec!["r: { d: DRAW }\nk: r.d\nm: _.r.d"]], "e0/c0[]", vec![("_.k = _.m", "#true ;; %effect: #nondet"), ("_.r.d = _.k", "#true ;; %effect: #nondet")], ""),
        ("an effect deep in a record", vec![vec!["r: { s: { d: DRAW } }\nk: r.s.d\nm: _.r.s.d"]], "e0/c0[]", vec![("_.k = _.m", "#true ;; %effect: #nondet")], ""),
        ("an effect written later", vec![vec!["k: r.d\nm: _.r.d + 0"], vec!["r: { d: DRAW }"]], "e0/c0[] e0/c0[]", vec![("_.k = _.r.d", "#true ;; %effect: #nondet"), ("_.m = _.k", "#true ;; %effect: #nondet")], ""),
        ("lengths", vec![vec!["l: [1, 2, 3]\nk: l.%len\nm: _.l.%len\nr: { a: 1, b: 2 }\nn: _.r.%len"]], "e0/c0[]", vec![("_.k", "3"), ("_.m", "3"), ("_.n", "_")], "9d273fcdb1207856"),
        ("kinds", vec![vec!["r: { a: 1 }\nk: _.r.%kind\nm: r.a.%kind"]], "e0/c0[]", vec![("_.k", "#combo"), ("_.m", "#data")], "f909a9296eb767d6"),
        ("effect tags", vec![vec!["r: { a: 1, d: DRAW }\nk: _.r.a.%effect\nm: _.r.%effect"]], "e0/c0[]", vec![("_.k", "#pure"), ("_.m", "#nondet")], ""), // AMENDED 2026-12-18 for Q-185 (ruling 6): a field read carries its own effect
        ("deep", vec![vec!["r: { a: { b: { c: 1 } } }\nk: r.a.b.c\nm: _.r.a.b"]], "e0/c0[]", vec![("_.k", "1"), ("_.m.c", "1"), ("_.m", "{ c: 1 }")], "0c582e3ebe989273"), // AMENDED 2026-12-18 for Q-185 (the store form): was 6107ceb370757f66
        ("a record written later", vec![vec!["k: _.r.a + 1\nm: r.a + 2"], vec!["r: { a: 6 }"]], "e0/c0[] e0/c0[]", vec![("_.k", "7"), ("_.m", "8")], "538d69fde03ebc08"),
        ("a field written later", vec![vec!["r: { a: 6 }\nk: _.r.b"], vec!["r: { b: 7 }"]], "e0/c0[] e0/c0[]", vec![("_.k", "7"), ("_.r", "{ a: 6 b: 7 }")], "fb0c5cf9742f7454"),
        ("a bottom in a record", vec![vec!["r: { a: 1 & 2 }\nk: r.a\nm: _.r.a"]], "e0/c0[#conflict at k #conflict at m #conflict at r.a]", vec![("_.k", "_|_ ;; %cause: #conflict"), ("_.m", "_|_ ;; %cause: #conflict")], "a98460a397be0bf2"), // AMENDED 2026-12-18 for Q-185 (the store form): was 7ffdf8ff6a26a1cf
        ("a late bottom through a path is refused", vec![vec!["k: _.r.a & 5"], vec!["r: { a: 6 }"]], "e0/c0[] e1/c1[no commit]", vec![("_.k", "5"), ("_.r.a", "_")], "6f5c2f9dd26a9ca4"), // AMENDED 2026-12-21 for Q-187 (a field's writes have one normal form): was b287dda4df05ea7c
        ("a function in a record", vec![vec!["r: { /f: (x -> x + 1) }\nk: r.f 2\nm: _.r.f 3"]], "e0/c0[]", vec![("_.k", "3"), ("_.m", "4")], "bf09aed8a8f51174"),
        ("functions reading a record", vec![vec!["r: { a: 4 }\nf: (x -> r.a + x)\ng: (x -> _.r.a + x)"]], "e0/c0[]", vec![("_.f 1", "5"), ("_.g 2", "6")], "47c01c2ac16c7059"),
        ("a dollar field", vec![vec!["f: (x -> { v: $, w: { u: $ } })\nk: (f 3).w.u"]], "e0/c0[]", vec![("_.k", "3"), ("(_.f 4).w.u", "4")], "958552ddaab3f27f"),
        ("the root as a record", vec![vec!["z: 1\nk: <<_.>>"]], "e0/c0[]", vec![("_.k.z", "1"), ("_.k.k.z", "1")], "62330c1854206903"),
        ("a ring through records", vec![vec!["r: { a: _.s.b }\ns: { b: _.r.a }"]], "e0/c0[]", vec![("_.r.a", "_ ;; %cause: #static_cycle")], "d1604832c5dae771"), // AMENDED 2026-12-18 for Q-185 (the store form): was 6ead213de3533eaa
        ("a record reading itself", vec![vec!["r: { a: 1, b: r.a + 1, c: _.r.b + 1 }"]], "e0/c0[]", vec![("_.r.c", "3")], "ca96f576ff2a4e13"), // AMENDED 2026-12-18 for Q-185 (the store form): was a5f5528a95ba3fee
        ("a type", vec![vec!["k: @int.%name\nr: { t: @int }\nm: _.r.t.%name"]], "e0/c0[]", vec![("_.k", "\"int\""), ("_.m", "\"int\"")], "16a48766f9241004"), // AMENDED 2026-12-18 for Q-185 (the store form): was f9da30a35ef8e228
        ("a prefixed name", vec![vec!["/p: { a: 2 }\nk: p.a\nm: _./p.a\nn: _.p.a"]], "e0/c0[]", vec![("_.k", "2"), ("_.m", "2"), ("_.n", "2")], "71352419e0bb6e27"),
        ("a config", vec![vec!["k: ~%Config.max_depth"]], "e0/c0[#missing_key at k]", vec![("_.k", "_|_ ;; %cause: #missing_key")], "aaa3a466bd9b909a"),
        ("a table", vec![vec!["t: { (n: @int) -> n + 1 }\nk: t.a"]], "e1/c1[no commit]", vec![("_.k", "_")], "-"),
        // A record written twice is one node met: a field that reads a name of
        // the node reads it on the node met (`rebind_to_met`).
        ("a record written twice", vec![vec!["a: { k: @int, r: k }\na: { k: 5, r: 5 | 6 }\nm: _.a.r\nn: a.r"]], "e0/c0[]", vec![("_.m", "5"), ("_.n", "5"), ("_.a.r", "5")], "fb13510dd2d72495"), // AMENDED 2026-12-18 for Q-185 (the store form): was 3b3cd202098fc481 // AMENDED 2026-12-21 for Q-187 (a field's writes have one normal form): was f7f0a04ac4b70a5e
        ("a record written twice, deep", vec![vec!["c: { k: @int, s: { j: @int, r: k + 0, q: j } }\nc: { k: 5, s: { j: 6 } }\nm: _.c.s.r\nn: c.s.q"]], "e0/c0[]", vec![("_.m", "5"), ("_.n", "6"), ("_.c.s.q", "6"), ("_.c.s.r", "5")], "a1d35b92bfcad129"), // AMENDED 2026-12-21 for Q-187 (a field's writes have one normal form): was a8b62ef1a6aa6deb
        ("a record written twice, two files", vec![vec!["a: { k: @int, r: k }", "a: { k: 5 }\nm: _.a.r\nn: a.r"]], "e0/c0[]", vec![("_.m", "5"), ("_.n", "5"), ("_.a.r", "5")], "b4ca964551992789"), // AMENDED 2026-12-18 for Q-185 (the store form): was 29d9bfa0eb079497
        ("a record written twice, two commits", vec![vec!["a: { k: @int, r: k + 1 }"], vec!["a: { k: 5 }\nm: _.a.r\nn: a.r"]], "e0/c0[] e0/c0[]", vec![("_.m", "6"), ("_.n", "6"), ("_.a.r", "6")], "8aabb8660bd26fc1"), // AMENDED 2026-12-18 for Q-185 (the store form): was 0991396da1cdf51f
        ("an inner record of a met record reads the node", vec![vec!["s: { k: @int, t: { r: k } }\ns: { k: 5 }\nm: _.s.t.r\nn: s.t.r"]], "e0/c0[]", vec![("_.m", "5"), ("_.n", "5"), ("_.s.t.r", "5")], "268c7273b26d2852"), // AMENDED 2026-12-18 for Q-185 (the store form): was 7ed10bfacf94761a
        ("an inner record of a met record, two commits", vec![vec!["s: { k: @int, t: { r: k + 1 } }"], vec!["s: { k: 5 }\nm: _.s.t.r\nn: s.t.r"]], "e0/c0[] e0/c0[]", vec![("_.m", "6"), ("_.n", "6"), ("_.s.t.r", "6")], "fac1b5a016883610"), // AMENDED 2026-12-18 for Q-185 (the store form): was 243eccfba4fbd726
        ("a spread of a met record's inner record", vec![vec!["s: { t: { j: 1 } }\n...s.t"], vec!["s.t.k: 2"]], "e0/c0[] e0/c0[]", vec![("_.k", "2"), ("_.j", "1"), ("_.s.t", "{ j: 1 k: 2 }")], "f24b67a27d6ee8ff"),
        // A path through a record carries the record's effect.
        ("a pure field of a record with a draw", vec![vec!["r: { a: 1, d: DRAW }\nk: _.r.a\nm: r.a"]], "e0/c0[]", vec![("_.k", "1"), ("_.m", "1"), ("_.r.a", "1")], ""), // AMENDED 2026-12-18 for Q-185 (ruling 6): a field read carries its own effect
        ("a pure field of a record a draw made", vec![vec!["mk: (s -> { a: s, d: DRAW })\nx: mk 1\nk: _.x.a\nm: x.a"]], "e0/c0[]", vec![("_.k", "1"), ("_.m", "1"), ("_.x.a", "1")], ""), // AMENDED 2026-12-18 for Q-185 (ruling 6): a field read carries its own effect
        // A `%len` stored is not the length (Q-161); a record's waits (I-361).
        ("a %len written into a record", vec![vec!["r: { a: 1, %kind: 7, %len: 9 }\nk: _.r.%len\nm: r.%len\nn: _.r.%kind"]], "e0/c0[]", vec![("_.k", "_"), ("_.m", "_"), ("_.n", "7"), ("_.r.%len", "_")], "19a40361dfd28300"),
        ("a list a builtin made", vec![vec!["l: ~%List./range (0, 4)\nk: _.l.%len\nm: l.%len\nn: _.l.2"]], "e0/c0[]", vec![("_.k", "4"), ("_.m", "4"), ("_.n", "2"), ("_.l.%len", "4")], "397b36b8b7776177"),
        ("a spread of a record written after it", vec![vec!["r: { ...base, b: 2 }\nk: _.r.a\nm: r.a\nbase: { a: 1 }"]], "e0/c0[]", vec![("_.k", "1"), ("_.m", "1"), ("_.r.a", "1")], "8ca3ea303106a8f3"), // AMENDED 2026-12-18 for Q-185 (the store form): was 41b41e9e4a3c40f2
        ("a record a name reads as, read later", vec![vec!["p: { a: 3, b: { c: 4 } }\nx: p"], vec!["k: _.x.b.c\nm: x.b.c"]], "e0/c0[] e0/c0[]", vec![("_.k", "4"), ("_.m", "4"), ("_.x.b.c", "4")], "8ecfdc9d7a93635b"), // AMENDED 2026-12-18 for Q-185 (the store form): was 46d022bb89763d41
    ]
}

fn long_cells() -> Vec<(&'static str, String, &'static str, &'static str, &'static str)> {
    let past = std::iter::once("k0: { a: 1 }".to_string()).chain((1..300).map(|i| format!("k{i}: {{ a: _.k{}.a }}", i - 1))).collect::<Vec<_>>().join("\n");
    let chain = std::iter::once("k0: 1".to_string()).chain((1..120).map(|i| format!("k{i}: _.k{}", i - 1))).collect::<Vec<_>>().join("\n");
    vec![
        ("a path past the depth limit", past, "_.k299.a", "1", "6a616c7ff89cb0ca"), // AMENDED 2026-12-18 for Q-185 (the store form): was 131d6469c8d257e6
        ("a chain of paths", chain, "_.k119", "1", "ea1bdfb9e3792379"),
    ]
}

#[test]
fn r2_what_a_path_reads_is_what_it_read() {
    let mut bad = Vec::new();
    let mut n = 0;
    for (i, (label, steps, want_st, reads, root)) in cells().iter().enumerate() {
        n += 1;
        let w = Ws::new(&format!("r2-{i}"), "1");
        let steps: Vec<Vec<String>> = steps.iter().map(|f| f.iter().map(|x| x.replace("DRAW", DRAW)).collect()).collect();
        let steps: Vec<Vec<&str>> = steps.iter().map(|f| f.iter().map(|x| x.as_str()).collect()).collect();
        let mut got = w.steps(&steps);
        let mut want = want_st.to_string();
        for (q, r) in reads.iter() {
            got.push_str(&format!(" | {q} => {}", w.read(q)));
            want.push_str(&format!(" | {q} => {r}"));
        }
        if !root.is_empty() {
            got.push_str(&format!(" | root {}", w.root_tail()));
            want.push_str(&format!(" | root {root}"));
        }
        if print() {
            println!("r2\t{label}\t{got}");
        }
        check(&mut bad, label, got, &want);
    }
    for (i, (label, src, q, r, root)) in long_cells().iter().enumerate() {
        n += 1;
        let w = Ws::new(&format!("r2l-{i}"), "1");
        let got = format!("{} | {q} => {} | root {}", w.steps(&[vec![src.as_str()]]), w.read(q), w.root_tail());
        if print() {
            println!("r2\t{label}\t{got}");
        }
        check(&mut bad, label, got, &format!("e0/c0[] | {q} => {r} | root {root}"));
    }
    // Records written later in one session (more evolves, then one commit).
    let s: Vec<(&str, Vec<Vec<&str>>, &str, Vec<(&str, &str)>)> = vec![
        ("a record, a later evolve", vec![vec!["k: _.r.a + 1\nm: r.a + 2"], vec!["r: { a: 6 }"]], "e0/e0 c0[]", vec![("_.k", "7"), ("_.m", "8")]),
        ("an effect in a record, a later evolve", vec![vec!["k: _.r.d\nm: r.d"], vec!["r: { d: DRAW }"]], "e0/e0 c0[]", vec![("_.k = _.r.d", "#true ;; %effect: #nondet"), ("_.m = _.k", "#true ;; %effect: #nondet")]),
        ("a caret reader, its record grows", vec![vec!["s: { z: 7, a: { x: ^.z } }"], vec!["s: { b: { y: ^.z } }"]], "e0/e0 c0[]", vec![("_.s.b.y", "7"), ("_.s.a.x", "7")]),
        ("a reference in a record, its target later", vec![vec!["a: { x: <<_.z>> }\nk: a.x + 1"], vec!["z: 4"]], "e0/e0 c0[]", vec![("_.k", "5"), ("_.a.x", "4")]),
        ("a record and its readers, a later field", vec![vec!["r: { k0: 0, k1: 1 }\na: r.k1 + 1"], vec!["r: { k2: 2 }\nb: _.r.k2 + 1"]], "e0/e0 c0[]", vec![("_.a", "2"), ("_.b", "3")]),
    ];
    for (i, (label, evolves, want_st, reads)) in s.iter().enumerate() {
        n += 1;
        let w = Ws::new(&format!("r2s-{i}"), "1");
        let ev: Vec<Vec<String>> = evolves.iter().map(|f| f.iter().map(|x| x.replace("DRAW", DRAW)).collect()).collect();
        let ev: Vec<Vec<&str>> = ev.iter().map(|f| f.iter().map(|x| x.as_str()).collect()).collect();
        let mut got = w.session(&ev);
        let mut want = want_st.to_string();
        for (q, r) in reads.iter() {
            got.push_str(&format!(" | {q} => {}", w.read(q)));
            want.push_str(&format!(" | {q} => {r}"));
        }
        if print() {
            println!("r2\t{label}\t{got}");
        }
        check(&mut bad, label, got, &want);
    }
    report(bad, n);
}

#[test]
fn r3_files_of_readers_keep_their_roots() {
    let mut bad = Vec::new();
    let roots: &[(&str, &str)] = &[
        ("records over the root", "ac1b99074514c283"), // AMENDED 2026-12-18 for Q-185 (the store form): was cd928327a81a9e91
        ("records over a reference", "0d65c6c759375066"), // AMENDED 2026-12-18 for Q-185 (the store form): was 4d64b2e6b8c9412f
        ("recipes over the root", "2d9e2d72ff0f1121"),
        ("lists over the root", "70b283d4b4144ff5"),
        ("fields of one record by name", "96c73ed94806a879"),
        ("fields of one record through the root", "19a66398a77f9542"),
        ("one field of one record", "f6c938a377e445eb"),
        ("siblings through the parent", "903f38f661130167"), // AMENDED 2026-12-18 for Q-185 (the store form): was 94a7d8c556dafe20
    ];
    for (kind, want) in roots.iter() {
        let w = Ws::new(&format!("r3-{}", kind.replace(' ', "-")), "2");
        let (src, q) = shape(kind, 60);
        let src = src.trim_end().to_string();
        let st = w.steps(&[vec![src.as_str()]]);
        let got = format!("{st} | {} | {}", w.read(&q), w.root_tail());
        if print() {
            println!("r3\t{kind}\t{got}");
        }
        check(&mut bad, &format!("{kind}, 60"), got, &format!("e0/c0[] | {} | {want}", want_reading(kind, 60)));
    }
    report(bad, roots.len());
}
