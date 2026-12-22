// Q-171 probe: a record on the way is not copied. Reading a field through a
// record that is not yet worked out costs the read, not that record's size
// (D132: the cost of a judgement is the cells written; Q-117: writing a
// coordinate costs that coordinate; the Q-170 order §0).
//
// v0.170.0 (Inbox I-372): a record held inside another record (`o: { r: {…} }`)
// or inside a record's frame (`s: { r: {…}, a: r.k }`) is a thunk until it is
// read, and every read forces it again: the thunk is copied with its syntax,
// its identity prints its whole expression, and the memo hands back a copy of
// the record. So N readers of the fields of one record of N fields cost N
// times the record: at N = 4000, readers of `o.r.k_i` evolve in 27 s where
// readers of nothing in it evolve in 2.0 s; readers of a sibling `r.k_i` in
// 16 s where readers of nothing evolve in 0.5 s.
//
// r1 — cost: for each way of reading, a file of 3000 readers evolves and
//      commits each in at most twice the time of its control, plus 0.35 s,
//      and reads what it read.
// r2 — what is read, refused and stored is what it was: records written twice,
//      grown later, met, spread, copied by a name, holding effects, private
//      fields, defaults, carets, references, rings, bottoms, `%len`, functions
//      and calls, unions; and records written later in the same session. A
//      record one holder changes is not changed for another.
// r3 — roots: the r1 files at 60 readers keep their roots.
//
// Not here: the cost past the depth horizon (I-370); a record a call builds
// is still built per call, and lists share no structure (I-044).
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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("onway-{tag}"));
        let root = scratch.path().to_path_buf();
        let ws = root.join("ws");
        fs::create_dir_all(&ws).unwrap();
        Ws { _scratch: scratch, root, ws }
    }

    /// Run `oo` capped at 3 GB, killed after 150 s: (output, rc, seconds).
    fn oo(&self, args: &[&str]) -> (String, i32, f64) {
        let out_path = self.root.join("out.txt");
        let out = fs::File::create(&out_path).expect("output file");
        let err = out.try_clone().expect("output file");
        let mut child = Command::new("sh")
            .arg("-c")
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
            .stderr(Stdio::from(err))
            .spawn()
            .expect("oo runs");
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
    std::env::var_os("Q171_PRINT").is_some()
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

fn fields(n: usize) -> String {
    (0..n).map(|i| format!("k{i}: {i}")).collect::<Vec<_>>().join(", ")
}

fn each(n: usize, f: impl Fn(usize) -> String) -> String {
    (0..n).map(f).collect::<Vec<_>>().join(", ")
}

/// A file of `n` readers: the source and what is read back.
fn shape(kind: &str, n: usize) -> (String, String) {
    let nested = || format!("o: {{ r: {{ {} }} }}", fields(n));
    let deep = || format!("o: {{ p: {{ r: {{ {} }} }} }}", fields(n));
    let top = || format!("r: {{ {} }}", fields(n));
    let lines = |head: String, f: &dyn Fn(usize) -> String| std::iter::once(head).chain((0..n).map(f)).collect::<Vec<_>>();
    let (lines, q): (Vec<String>, String) = match kind {
        "fields of a nested record by name" => (lines(nested(), &|i| format!("a{i}: o.r.k{i} + 1")), format!("_.a{}", n - 1)),
        "fields of a nested record through the root" => (lines(nested(), &|i| format!("a{i}: _.o.r.k{i} + 1")), format!("_.a{}", n - 1)),
        "one field of a nested record" => (lines(nested(), &|i| format!("a{i}: o.r.k0 + {i}")), format!("_.a{}", n - 1)),
        "a nested record, readers of nothing in it" => (lines(nested(), &|i| format!("a{i}: {i} + 1")), format!("_.a{}", n - 1)),
        "fields of a record two deep" => (lines(deep(), &|i| format!("a{i}: o.p.r.k{i} + 1")), format!("_.a{}", n - 1)),
        "a record two deep, readers of nothing in it" => (lines(deep(), &|i| format!("a{i}: {i} + 1")), format!("_.a{}", n - 1)),
        "fields of a sibling by name" => (vec![format!("s: {{ {}, {} }}", top(), each(n, |i| format!("a{i}: r.k{i} + 1")))], format!("_.s.a{}", n - 1)),
        "a sibling, readers of nothing in it" => (vec![format!("s: {{ {}, {} }}", top(), each(n, |i| format!("a{i}: {i} + 1")))], format!("_.s.a{}", n - 1)),
        "fields of a sibling through the parent" => (vec![format!("s: {{ {}, {} }}", top(), each(n, |i| format!("a{i}: {{ x: ^.r.k{i} + 1 }}")))], format!("_.s.a{}.x", n - 1)),
        "a sibling, readers of nothing in it, one deeper" => (vec![format!("s: {{ {}, {} }}", top(), each(n, |i| format!("a{i}: {{ x: {i} + 1 }}")))], format!("_.s.a{}.x", n - 1)),
        _ => unreachable!(),
    };
    (lines.join("\n") + "\n", q)
}

fn want_reading(kind: &str, n: usize) -> String {
    match kind {
        "one field of a nested record" => (n - 1).to_string(),
        _ => n.to_string(),
    }
}

/// Evolve and commit one file: (rc of each, evolve and commit seconds, the reading).
fn weigh(kind: &str, n: usize) -> (String, f64, f64, String) {
    let w = Ws::new(&format!("w-{}", kind.replace(' ', "-").replace(',', "")));
    let (src, q) = shape(kind, n);
    fs::write(w.ws.join("f.n"), src).unwrap();
    let (_, er, te) = w.oo(&["evolve", "f.n"]);
    let (_, cr, tc) = w.oo(&["commit", "-m", "c"]);
    (format!("e{er}/c{cr}"), te, tc, w.read(&q))
}

const N: usize = 3000;

/// (shape, its control)
const PAIRS: &[(&str, &str)] = &[
    ("fields of a nested record by name", "a nested record, readers of nothing in it"),
    ("fields of a nested record through the root", "a nested record, readers of nothing in it"),
    ("one field of a nested record", "a nested record, readers of nothing in it"),
    ("fields of a record two deep", "a record two deep, readers of nothing in it"),
    ("fields of a sibling by name", "a sibling, readers of nothing in it"),
    ("fields of a sibling through the parent", "a sibling, readers of nothing in it, one deeper"),
];

#[test]
fn r1_a_reader_costs_the_read_not_the_record_on_the_way() {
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
        // One holder changes a record; another holder of it reads it as it was.
        ("a nested record met into another", vec![vec!["p: { r: { a: 1 } }\nq: p & { r: { b: 2 } }\nk: p.r\nm: q.r\nn: _.p.r.b"]], "e0/c0[]", vec![("_.k", "{ a: 1 }"), ("_.m", "{ a: 1 b: 2 }"), ("_.n", "_"), ("_.p", "{ r: { a: 1 } }")], "67d407bdce1a1c99"), // AMENDED 2026-12-18 for Q-185 (the store form): was 1c5d380f4f26c6a3
        ("a nested record spread into another", vec![vec!["p: { r: { a: 1 } }\nq: { ...p.r, b: 2 }\nk: p.r\nm: q"]], "e0/c0[]", vec![("_.k", "{ a: 1 }"), ("_.m", "{ a: 1 b: 2 }")], "6d33d8136ada148c"), // AMENDED 2026-12-18 for Q-185 (the store form): was 7de54bf4b7031104
        ("a sibling met inside its record", vec![vec!["s: { r: { a: 1 }, b: r & { c: 2 }, k: r }"]], "e0/c0[]", vec![("_.s.k", "{ a: 1 }"), ("_.s.b", "{ a: 1 c: 2 }"), ("_.s.r", "{ a: 1 }")], "69a537821e4e82c5"), // AMENDED 2026-12-18 for Q-185 (the store form): was 7b4e8fb649059b58
        ("a record a name reads as, grown later", vec![vec!["p: { r: { a: 1 } }\nq: p"], vec!["q.r.b: 2"]], "e0/c0[] e0/c0[]", vec![("_.q.r", "{ a: 1 b: 2 }"), ("_.p.r", "{ a: 1 }")], "015f67d9be13ae64"), // AMENDED 2026-12-18 for Q-185 (the store form): was 2ddf446163720c2b
        ("a record and its copy by a met, grown later", vec![vec!["p: { r: { a: 1 } }\nq: p & { c: 3 }"], vec!["p.r.b: 2"]], "e0/c0[] e0/c0[]", vec![("_.p.r", "{ a: 1 b: 2 }"), ("_.q.r", "{ a: 1 b: 2 }"), ("_.q.c", "3")], "a537505c23347905"),
        // Written twice, grown, read late.
        ("a nested record written twice", vec![vec!["o: { r: { a: 1 } }\no: { r: { b: 2 } }\nk: o.r.a\nm: _.o.r.b"]], "e0/c0[]", vec![("_.k", "1"), ("_.m", "2"), ("_.o.r", "{ a: 1 b: 2 }")], "9f9d286e35b962b8"),
        ("a nested record grown in a later commit", vec![vec!["o: { r: { a: 1 } }\nk: o.r.a + 1"], vec!["o.r.b: 2\nm: _.o.r.b + 1"]], "e0/c0[] e0/c0[]", vec![("_.k", "2"), ("_.m", "3"), ("_.o.r", "{ a: 1 b: 2 }")], "a2841e90ed5bdf1f"),
        ("a nested record written later", vec![vec!["k: o.r.a + 1\nm: _.o.r.a + 2"], vec!["o: { r: { a: 6 } }"]], "e0/c0[] e0/c0[]", vec![("_.k", "7"), ("_.m", "8")], "af59d20b14966cb4"), // AMENDED 2026-12-18 for Q-185 (the store form): was 0e7ae2da78605326
        ("a late bottom through a nested path is refused", vec![vec!["k: _.o.r.a & 5"], vec!["o: { r: { a: 6 } }"]], "e0/c0[] e1/c1[no commit]", vec![("_.k", "5"), ("_.o.r.a", "_")], "b59d87d6f3377002"), // AMENDED 2026-12-21 for Q-187 (a field's writes have one normal form): was 4095d2f4842b8c4e
        ("an inner record of a met record, two deep", vec![vec!["s: { k: @int, t: { u: { r: k + 1 } } }"], vec!["s: { k: 5 }\nm: _.s.t.u.r\nn: s.t.u.r"]], "e0/c0[] e0/c0[]", vec![("_.m", "6"), ("_.n", "6"), ("_.s.t.u.r", "6")], "6605b8a616b017a4"), // AMENDED 2026-12-18 for Q-185 (the store form): was 7ea01521db74e310
        // What a nested record holds.
        ("an effect in a nested record", vec![vec!["o: { r: { d: DRAW } }\nk: o.r.d\nm: _.o.r.d"]], "e0/c0[]", vec![("_.k = _.m", "#true ;; %effect: #nondet"), ("_.o.r.d = _.k", "#true ;; %effect: #nondet")], ""),
        ("an effect in a sibling", vec![vec!["s: { r: { d: DRAW }, k: r.d, m: ^.s.r.d }"]], "e0/c0[]", vec![("_.s.k = _.s.m", "#true ;; %effect: #nondet"), ("_.s.r.d = _.s.k", "#true ;; %effect: #nondet")], ""),
        ("a pure field of a nested record with a draw", vec![vec!["o: { r: { a: 1, d: DRAW } }\nk: _.o.r.a\nm: o.r.a"]], "e0/c0[]", vec![("_.k", "1"), ("_.m", "1")], ""), // AMENDED 2026-12-18 for Q-185 (ruling 6): a field read carries its own effect
        ("a private field of a nested record", vec![vec!["o: { r: { ~p: 1, a: ~p + 1 } }\nk: o.r.a\nm: _.o.r.a"]], "e0/c0[]", vec![("_.k", "2"), ("_.m", "2"), ("_.o.r.~p", "_|_ ;; %cause: #private_access_violation")], "b04b07dae5aeaf48"), // AMENDED 2026-12-18 for Q-185 (the store form): was 43a814657ef40cf9
        ("a default of a nested record", vec![vec!["o: { r: { a: 1, _: 9 } }\nk: o.r.b\nm: _.o.r.a"]], "e0/c0[]", vec![("_.k", "_"), ("_.m", "1")], "92a021d04abba659"), // AMENDED 2026-12-18 for Q-185 (the store form): was cd00804db2d23ce6
        ("two carets out of a nested record", vec![vec!["s: { z: 7, r: { a: { x: ^^.z } } }\nk: s.r.a.x"]], "e0/c0[]", vec![("_.k", "7"), ("_.s.r.a.x", "7")], "6ad0151dda2967cd"), // AMENDED 2026-12-18 for Q-185 (the store form): was 55441a62cea36907
        ("a reference in a nested record", vec![vec!["o: { r: { x: <<_.z>> } }\nz: 4\nk: o.r.x + 1"]], "e0/c0[]", vec![("_.k", "5"), ("_.o.r.x", "4")], "0b7765dc83697894"), // AMENDED 2026-12-18 for Q-185 (the store form): was 82b6418ce1dd699b
        ("a ring through nested records", vec![vec!["o: { r: { a: _.p.s.b } }\np: { s: { b: _.o.r.a } }"]], "e0/c0[]", vec![("_.o.r.a", "_ ;; %cause: #static_cycle")], "6df16b8705a4aeb2"), // AMENDED 2026-12-18 for Q-185 (the store form): was 9209ed71b89c1f8e
        ("a nested record reading itself", vec![vec!["o: { r: { a: 1, b: a + 1, c: _.o.r.b + 1 } }"]], "e0/c0[]", vec![("_.o.r.c", "3")], "bda7edee8b415dd2"), // AMENDED 2026-12-18 for Q-185 (the store form): was 85b2836ea634b49a
        ("a bottom in a nested record", vec![vec!["o: { r: { a: 1 & 2 } }\nk: o.r.a"]], "e0/c0[#conflict at k #conflict at o.r.a]", vec![("_.k", "_|_ ;; %cause: #conflict ;; Incompatible types: 1 vs 2")], "f1823d1b59ef98a1"), // AMENDED 2026-12-18; 2026-12-22 (Q-187 R-2, user): `k` keeps its definition, was 49a253e69428af8d for Q-185 (the store form): was 60e582c2ab909d98
        ("lengths in a nested record", vec![vec!["o: { l: [1, 2, 3], r: { a: 1, %len: 9 } }\nk: o.l.%len\nm: _.o.l.2\nn: _.o.r.%len"]], "e0/c0[]", vec![("_.k", "3"), ("_.m", "3"), ("_.n", "_")], "f00789816436d233"), // AMENDED 2026-12-18 for Q-185 (the store form): was 4f010e9ec0521fe6
        ("a union of nested records", vec![vec!["u: { r: { a: 1 } } | { r: { a: 2 } }\nk: u.r.a"]], "e0/c0[]", vec![("_.k", "1 | 2")], "b893a3b9fe8fff32"), // AMENDED 2026-12-18 for Q-185 (the store form): was b893a3b9fe8fff32 // AMENDED 2026-12-20 for Q-186 (I-407: a record in a union stores no path frame): was 6bede1df035a43a7, back to v0.183.0's
        ("a function closing over a nested record", vec![vec!["o: { r: { a: 4 } }\nf: (x -> o.r.a + x)\nk: f 1"]], "e0/c0[]", vec![("_.k", "5"), ("_.f 2", "6")], "0f81a2bfe3e2deea"), // AMENDED 2026-12-18 for Q-185 (the store form): was b794c5a8c065a053
        ("a nested record a call made", vec![vec!["mk: (s -> { r: { a: s } })\nx: mk 3\nk: x.r.a\nm: _.x.r.a + 1"]], "e0/c0[]", vec![("_.k", "3"), ("_.m", "4")], "58cb1fc4054bac9f"),
        ("a nested record given to a call", vec![vec!["o: { r: { a: 2 } }\nf: (x -> x.a + 1)\nk: f o.r\nm: f _.o.r"]], "e0/c0[]", vec![("_.k", "3"), ("_.m", "3")], "04c25faf062cee1c"), // AMENDED 2026-12-18 for Q-185 (the store form): was b1bdc439aef274c1
        ("a sibling read through the parent and by name", vec![vec!["s: { r: { a: 1, b: 2 }, k: r.a, m: { x: ^.r.b } }"]], "e0/c0[]", vec![("_.s.k", "1"), ("_.s.m.x", "2")], "335ef24d9b8a9ed5"), // AMENDED 2026-12-18 for Q-185 (the store form): was 735a8b5c35579585
    ]
}

fn long_cells() -> Vec<(&'static str, String, &'static str, &'static str, &'static str)> {
    let past = std::iter::once("k0: { r: { a: 1 } }".to_string()).chain((1..300).map(|i| format!("k{i}: {{ r: {{ a: _.k{}.r.a }} }}", i - 1))).collect::<Vec<_>>().join("\n");
    let chain = std::iter::once("k0: { r: { a: 1 } }".to_string()).chain((1..120).map(|i| format!("k{i}: {{ r: {{ a: k{}.r.a }} }}", i - 1))).collect::<Vec<_>>().join("\n");
    vec![
        ("nested records past the depth limit", past, "_.k299.r.a", "1", "b4d1b088592eaf49"), // AMENDED 2026-12-18 for Q-185 (the store form): was afba52e7e1d9df6b
        ("a chain of nested records", chain, "_.k119.r.a", "1", "6c45659684af8113"), // AMENDED 2026-12-18 for Q-185 (the store form): was 22706e86cfbe36f6
    ]
}

#[test]
fn r2_what_is_read_through_a_record_is_what_it_was() {
    let mut bad = Vec::new();
    let mut n = 0;
    for (i, (label, steps, want_st, reads, root)) in cells().iter().enumerate() {
        n += 1;
        let w = Ws::new(&format!("r2-{i}"));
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
        let w = Ws::new(&format!("r2l-{i}"));
        let got = format!("{} | {q} => {} | root {}", w.steps(&[vec![src.as_str()]]), w.read(q), w.root_tail());
        if print() {
            println!("r2\t{label}\t{got}");
        }
        check(&mut bad, label, got, &format!("e0/c0[] | {q} => {r} | root {root}"));
    }
    // Records written later in one session (more evolves, then one commit).
    let s: Vec<(&str, Vec<Vec<&str>>, &str, Vec<(&str, &str)>)> = vec![
        ("a nested record, a later evolve grows it", vec![vec!["o: { r: { a: 1 } }\nk: o.r.a + 1"], vec!["o: { r: { b: 2 } }\nm: o.r.b + 1"]], "e0/e0 c0[]", vec![("_.k", "2"), ("_.m", "3"), ("_.o.r", "{ a: 1 b: 2 }")]),
        ("an effect in a nested record, a later evolve", vec![vec!["k: o.r.d\nm: _.o.r.d"], vec!["o: { r: { d: DRAW } }"]], "e0/e0 c0[]", vec![("_.k = _.o.r.d", "#true ;; %effect: #nondet"), ("_.m = _.k", "#true ;; %effect: #nondet")]),
        ("a sibling, its record grows", vec![vec!["s: { r: { a: 1 }, k: r.a }"], vec!["s: { r: { b: 2 }, m: r.b }"]], "e0/e0 c0[]", vec![("_.s.k", "1"), ("_.s.m", "2"), ("_.s.r", "{ a: 1 b: 2 }")]),
        ("a nested record and its readers, a later field", vec![vec!["o: { r: { k0: 0, k1: 1 } }\na: o.r.k1 + 1"], vec!["o: { r: { k2: 2 } }\nb: _.o.r.k2 + 1"]], "e0/e0 c0[]", vec![("_.a", "2"), ("_.b", "3")]),
    ];
    for (i, (label, evolves, want_st, reads)) in s.iter().enumerate() {
        n += 1;
        let w = Ws::new(&format!("r2s-{i}"));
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
        ("fields of a nested record by name", "369447bfe8933dbf"), // AMENDED 2026-12-18 for Q-185 (the store form): was 5157b2d77bf3f30e
        ("fields of a nested record through the root", "cbe753f1f996679f"), // AMENDED 2026-12-18 for Q-185 (the store form): was 546bf67dd665268d
        ("one field of a nested record", "6d16ae52d11ddc82"), // AMENDED 2026-12-18 for Q-185 (the store form): was 713c96a5909420a5
        ("fields of a record two deep", "c01cf56245746294"), // AMENDED 2026-12-18 for Q-185 (the store form): was 8e71fe0cbc9a5fdd
        ("fields of a sibling by name", "0c98b4977d0a4a86"), // AMENDED 2026-12-18 for Q-185 (the store form): was 3ede8e72149cf5ba
        ("fields of a sibling through the parent", "901e24b28f035646"), // AMENDED 2026-12-18 for Q-185 (the store form): was 78103eddacd1e501
    ];
    for (kind, want) in roots.iter() {
        let w = Ws::new(&format!("r3-{}", kind.replace(' ', "-")));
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
