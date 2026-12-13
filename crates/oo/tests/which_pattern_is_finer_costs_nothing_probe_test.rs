// Q-176 probe: which pattern is finer costs nothing.
// Inbox I-381 (v0.174.0 inventory, 2026-12-12), brought in by Q-174.
//
// A table that several branches match answers its finest branch (SPEC_06
// §1.5). Which of two patterns is finer is the table's own bookkeeping — Q-119
// wrote it down (`filter_minimal_branches`: "it spends no fuel"; D113): it may
// not depend on how many branches match at once. Q-174 forced each matching
// pattern, and each pair's meet, through `force_recursive`, which spends the
// reading's fuel at every node it walks — N patterns and N² meets.
//
// v0.175.0, each without a word of why:
// * 100 overlapping ranges `@{ i.. }` read at 100000 answer a union of
//   `#blur #fuel_exhausted` (v0.173.0: `99`); committed, 300 of them read
//   `293 | 294 | … | 299` and 1000 read `698 | … | 999` — wrong values, no
//   horizon at all;
// * 40 nested record patterns `@{ { a: i.., b: @int } }` read
//   `31 | 32 | 33 | 34 | #blur …`;
// * a record pattern with fields the argument does not carry (`p_k: @int`)
//   is worked out only here: 5 patterns of 300 fields `1 + 1` read `3 | 4`.
//
// r1 — the targets, evaluated in place: how many match at once does not move
//      the answer — the finest branch, as with three.
// r2 — the same tables committed, read from the root.
// r3 — a reading of such a table committed as a field: what it reads, and
//      the root it stores.
// g1 — the other half: one branch or a few; incomparable and list patterns
//      still answer the union; a pattern that is a horizon where it looks
//      still answers that horizon (Q-119); a table whose TESTS run out of
//      fuel still answers the horizon — a test is an observation and spends
//      (2000 overlapping ranges in place); Q-119's committed 1900 rows.
// g2 — the other half: roots of committed tables and of a few readings.
//
// Not here: whether the meet has to be forced at all once the patterns are
// (it is kept forced, as Q-174 left it); `{ a: 1, b: _ }` against
// `{ a: 1 }` (I-379); patterns written differently with one value (I-380).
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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("finer-free-{tag}"));
        let root = scratch.path().to_path_buf();
        let ws = root.join("ws");
        fs::create_dir_all(&ws).unwrap();
        Ws { _scratch: scratch, root, ws }
    }

    /// Run `oo` capped at 3 GB, killed after 120 s: (output, rc).
    fn oo(&self, args: &[&str]) -> (String, i32) {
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
            if start.elapsed() > Duration::from_secs(120) {
                let _ = child.kill();
                let _ = child.wait();
                return ("DID NOT RETURN".into(), -1);
            }
            std::thread::sleep(Duration::from_millis(5));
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
        let (o, rc) = self.oo(&["eval", "--", q]);
        if rc != 0 {
            return format!("rc {rc}: {}", short(&squash(&o)));
        }
        short(&squash(&o))
    }

    /// One file evolved, then committed: `e<rc>/c<rc>`.
    fn write(&self, src: &str) -> String {
        fs::write(self.ws.join("f.n"), format!("{src}\n")).unwrap();
        let (eo, er) = self.oo(&["evolve", "f.n"]);
        if eo == "PANIC" || eo == "DID NOT RETURN" {
            return eo;
        }
        let (co, cr) = self.oo(&["commit", "-m", "c"]);
        if co == "PANIC" || co == "DID NOT RETURN" {
            return co;
        }
        format!("e{er}/c{cr}")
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

/// A horizon or bottom reduced to its kind and cause when it is the whole
/// answer; anything else (a union holding one included) cut to 60 bytes.
fn short(got: &str) -> String {
    for cause in ["#conflict", "#no_matching_branch", "#fuel_exhausted", "#max_depth_exceeded"] {
        let whole = !got.contains(" | ");
        if whole && (got.starts_with("_|_") || got.starts_with("#blur")) && got.contains(cause) {
            return format!("{} {cause}", got.split_whitespace().next().unwrap_or(""));
        }
    }
    got.chars().take(60).collect()
}

fn print() -> bool {
    std::env::var_os("Q176_PRINT").is_some()
}

fn check(bad: &mut Vec<String>, label: &str, got: String, want: &str) {
    if print() {
        println!("{label}\t{got}");
    }
    if got != want {
        bad.push(format!("{label}\n      got:  {got}\n      want: {want}"));
    }
}

fn report(bad: Vec<String>, of: usize) {
    assert!(bad.is_empty(), "{} of {} wrong:\n{}", bad.len(), of, bad.join("\n"));
}

/// `{ @{ 0.. }: 0, @{ 1.. }: 1, … }`: read at 100000, all n match.
fn ranges(n: usize) -> String {
    format!("{{ {} }}", (0..n).map(|i| format!("@{{ {i}.. }}: {i}")).collect::<Vec<_>>().join(", "))
}

/// `{ @{ { a: 0.., b: @int } }: 0, … }`: read at `{ a: 100000, b: 1 }`, all n match.
fn records(n: usize) -> String {
    format!("{{ {} }}", (0..n).map(|i| format!("@{{ {{ a: {i}.., b: @int }} }}: {i}")).collect::<Vec<_>>().join(", "))
}

/// n patterns `{ a: i.., p0: rhs, …, p(m-1): rhs }`: read at `{ a: 100000 }`,
/// which carries none of the `p` fields — the test leaves them unworked.
fn unworked(n: usize, m: usize, rhs: &str) -> String {
    let fields = (0..m).map(|k| format!("p{k}: {rhs}")).collect::<Vec<_>>().join(", ");
    format!("{{ {} }}", (0..n).map(|i| format!("@{{ {{ a: {i}.., {fields} }} }}: {i}")).collect::<Vec<_>>().join(", "))
}

#[test]
fn r1_in_place_the_finest_branch_however_many_match() {
    let w = Ws::new("r1");
    let mut bad = Vec::new();
    let mut cells: Vec<(String, String, String)> = Vec::new();
    for n in [100usize, 300, 1000] {
        cells.push((format!("{n} ranges"), format!("({}) 100000", ranges(n)), format!("{}", n - 1)));
    }
    for n in [40usize, 80, 300] {
        cells.push((format!("{n} record patterns"), format!("({}) {{ a: 100000, b: 1 }}", records(n)), format!("{}", n - 1)));
    }
    for (n, m, rhs) in [(2usize, 1000usize, "@int"), (10, 300, "@int"), (40, 50, "@int"), (5, 300, "1 + 1"), (20, 100, "1 + 1")] {
        cells.push((format!("{n} patterns of {m} unworked fields `{rhs}`"), format!("({}) {{ a: 100000 }}", unworked(n, m, rhs)), format!("{}", n - 1)));
    }
    for (label, ex, want) in &cells {
        check(&mut bad, label, w.read(ex), want);
    }
    report(bad, cells.len());
}

#[test]
fn r2_committed_read_from_the_root() {
    let mut bad = Vec::new();
    let cells: Vec<(String, String, &str, String)> = vec![
        ("300 ranges".into(), format!("t: {}", ranges(300)), "_.t 100000", "299".into()),
        ("1000 ranges".into(), format!("t: {}", ranges(1000)), "_.t 100000", "999".into()),
        ("40 record patterns".into(), format!("t: {}", records(40)), "_.t { a: 100000, b: 1 }", "39".into()),
        ("300 record patterns".into(), format!("t: {}", records(300)), "_.t { a: 100000, b: 1 }", "299".into()),
        ("10 patterns of 300 unworked `@int`".into(), format!("t: {}", unworked(10, 300, "@int")), "_.t { a: 100000 }", "9".into()),
    ];
    for (label, src, q, want) in &cells {
        let w = Ws::new("r2");
        let said = w.write(src);
        check(&mut bad, label, format!("{said} {}", w.read(q)), &format!("e0/c0 {want}"));
    }
    report(bad, cells.len());
}

#[test]
fn r3_a_committed_reading_stores_the_finest_branch() {
    let mut bad = Vec::new();
    let cells: Vec<(String, String, &str, &str, &str)> = vec![
        ("300 ranges, `k: t 100000`".into(), format!("t: {}\nk: t 100000", ranges(300)), "_.k", "299", "483985727b1a7f9b"),
        ("40 record patterns, `k: t {…}`".into(), format!("t: {}\nk: t {{ a: 100000, b: 1 }}", records(40)), "_.k", "39", "a7566dfd2b016d9f"),
        ("10 patterns of 300 unworked, `k: t {…}`".into(), format!("t: {}\nk: t {{ a: 100000 }}", unworked(10, 300, "@int")), "_.k", "9", "07f52a584d790d39"),
    ];
    for (label, src, q, want, root) in &cells {
        let w = Ws::new("r3");
        let said = w.write(src);
        check(&mut bad, label, format!("{said} {} {}", w.read(q), w.root_tail()), &format!("e0/c0 {want} {root}"));
    }
    report(bad, cells.len());
}

#[test]
fn g1_the_other_half_answers_as_it_did() {
    let w = Ws::new("g1");
    let mut bad = Vec::new();
    let f = "/f: (x -> /f x), ";
    let cells: Vec<(String, String, &str)> = vec![
        ("300 ranges read at 0: one matches".into(), format!("({}) 0", ranges(300)), "0"),
        ("300 single atoms at 5".into(), format!("({{ {} }}) 5", (0..300).map(|i| format!("@{{ {i} }}: {i}")).collect::<Vec<_>>().join(", ")), "5"),
        ("three ranges".into(), "({ @{ 0.. }: 0, @{ 10.. }: 1, @{ 20.. }: 2 }) 15".into(), "1"),
        ("two record patterns".into(), "({ @{ { a: 1 } }: #one, @{ { a: _ } }: #any }) { a: 1 }".into(), "#one"),
        ("incomparable records: the union".into(), "({ @{ { a: 1 } }: #a, @{ { b: 1 } }: #b }) { a: 1, b: 1 }".into(), "#a | #b"),
        ("list patterns: the union".into(), "({ @{ [1, _] }: #x, @{ [_, _] }: #y }) [1, 2]".into(), "#x | #y"),
        ("20 disjoint open records: the union".into(), format!("({{ {} }}) {{ k7: 1 }}", (0..20).map(|i| format!("@{{ {{ k{i}: 1 }} }}: {i}")).collect::<Vec<_>>().join(", ")), "0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 12 | 13 | "),
        ("`{ a: 1, z: _ }` against `{ a: 1 }` (I-379)".into(), "({ @{ { a: 1, z: _ } }: #x, @{ { a: 1 } }: #y }) { a: 1 }".into(), "#y"),
        ("a pattern that is a horizon (Q-119)".into(), format!("({{{f}t: {{ @{{ /f 5000 }}: 1, @{{ 5 }}: 2, _: 7 }} }}).t 5"), "#blur #max_depth_exceeded"),
        ("a horizon where the pattern looks, two match".into(), format!("({{{f}t: {{ @{{ {{ a: 1, z: /f 1 }} }}: #x, @{{ {{ a: 1 }} }}: #y }} }}).t {{ a: 1, z: 0 }}"), "#blur #max_depth_exceeded"),
        ("a horizon where the argument has nothing (Q-119 g1)".into(), format!("({{{f}t: {{ @{{ {{ a: 1, z: /f 1 }} }}: #x, @{{ {{ a: 1 }} }}: #y }} }}).t {{ a: 1 }}"), "#x"),
        ("2000 ranges in place: the tests spend and run out".into(), format!("({}) 0", ranges(2000)), "#blur #fuel_exhausted"),
        ("2000 single atoms in place: the tests run out".into(), format!("({{ {} }}) 5", (0..2000).map(|i| format!("@{{ {i} }}: {i}")).collect::<Vec<_>>().join(", ")), "#blur #fuel_exhausted"),
    ];
    for (label, ex, want) in &cells {
        check(&mut bad, label, w.read(ex), want);
    }
    let mut n = cells.len();
    let rows = format!("t: {{ {}, _: 0 }}", (0..1900).map(|i| format!("@{{ {i} }}: {i} * 2")).collect::<Vec<_>>().join(", "));
    let t = Ws::new("g1t");
    let said = t.write(&rows);
    for (q, want) in [("_.t 1899", "3798"), ("_.t 5", "10"), ("_.t 1900", "0")] {
        check(&mut bad, &format!("Q-119 1900 rows {q}"), format!("{said} {}", t.read(q)), &format!("e0/c0 {want}"));
        n += 1;
    }
    let t = Ws::new("g1r");
    let said = t.write(&format!("t: {}", ranges(60)));
    check(&mut bad, "Q-119 60 ranges at 1000", format!("{said} {}", t.read("_.t 1000")), "e0/c0 59");
    n += 1;
    report(bad, n);
}

#[test]
fn g2_roots_of_the_other_half_do_not_move() {
    let mut bad = Vec::new();
    let cells: Vec<(String, String, &str)> = vec![
        ("300 ranges, the table alone".into(), format!("t: {}", ranges(300)), "019dc661975fa259"),
        ("40 record patterns, the table alone".into(), format!("t: {}", records(40)), "d302886298edac58"),
        ("a table read at one branch".into(), format!("t: {}\nk: t 0", ranges(300)), "172c25711adeaf6e"),
        ("two record patterns read".into(), "k: ({ @{ { a: 1 } }: #one, @{ { a: _ } }: #any }) { a: 1 }".into(), "b78abce9a6656fcf"),
        ("incomparable records read".into(), "k: ({ @{ { a: 1 } }: #a, @{ { b: 1 } }: #b }) { a: 1, b: 1 }".into(), "cbd17074301cbfd0"),
    ];
    for (label, src, root) in &cells {
        let w = Ws::new("g2");
        let said = w.write(src);
        check(&mut bad, label, format!("{said} {}", w.root_tail()), &format!("e0/c0 {root}"));
    }
    report(bad, cells.len());
}
