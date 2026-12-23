// Q-175 probe: a range bound written in parentheses is refused by name.
// Ruling D139 (2026-12-12, the user, 乙): the grammar does not change — a
// range bound is an atom or a path (SYNTAX_04 §1) — but a bound written in
// parentheses is refused by name, not read as something else.
//
// v0.174.0 (Inbox I-099), each silently:
// * `(3) .. 7` read as `(3)` applied to the prefix range `..7` and answered
//   `_|_ #conflict`; `n .. (n + 4)` read as `n..` applied to `(n + 4)`, the
//   same; a file holding such a field evolved, committed and stored the ⊥;
// * written in a pattern, `@{ (1 + 1).. }` was a pattern that matches
//   nothing: an arrow answered `#no_matching_branch`, and a table fell
//   silently to its `_:` branch.
//
// r1 — the targets: a `..` of a range touching a parenthesis — `(e) ..b`,
//      `(e)..`, `a .. (e)`, `..(e)`, a step `a..b .. (s)` — anywhere: one-shot
//      eval, a field, a list, a pattern, an arrow's body, a file. Each is
//      refused, and the refusal says why (`range bound in parentheses`,
//      SYNTAX_04). A refused file changes nothing in the universe.
// r2 — the other half: ranges with atom and path bounds; a prefix range
//      handed to a function in parentheses (`f (..7)`, `(f) (..7)`); `(3)`
//      as a value; `...` after a parenthesis (a spread, not a range);
//      `@( )` and `@{ }` patterns with atom bounds; stored recipes that hold
//      ranges inside applications read back the same after another evolve
//      (the store keeps recipes as printed text and parses them again: the
//      printer writes both bounds, `1..#_`, and parenthesizes an argument
//      that starts with `..`, so no stored text has the refused shape).
// r3 — roots of the r1 and r2 files.
//
// Not here: whether a bound may be an expression (ruling D139 said no);
// `(f) ..7` with `f` a function was an application before this card and is
// refused now — its spelling is `f (..7)`.
//
// The delivery may NOT edit this file. `rustfmt` must not touch it.

use std::fs;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

struct Ws {
    _scratch: nlang_interpreter::ScratchDir,
    root: std::path::PathBuf,
    ws: std::path::PathBuf,
    n: std::cell::Cell<usize>,
}

impl Ws {
    fn new(tag: &str) -> Self {
        let scratch = nlang_interpreter::ScratchDir::new(&format!("range-bound-{tag}"));
        let root = scratch.path().to_path_buf();
        let ws = root.join("ws");
        fs::create_dir_all(&ws).unwrap();
        Ws { _scratch: scratch, root, ws, n: std::cell::Cell::new(0) }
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

    /// A reading, or `REFUSED` when `oo` exits non-zero and names the rule.
    fn read(&self, q: &str) -> String {
        let (o, rc) = self.oo(&["eval", "--", q]);
        named(&o, rc).unwrap_or_else(|| short(&squash(&o)))
    }

    /// One more file evolved, then committed: `e<rc>/c<rc>[what evolve or the commit said]`.
    fn write(&self, src: &str) -> String {
        let k = self.n.get();
        self.n.set(k + 1);
        let name = format!("f{k}.n");
        fs::write(self.ws.join(&name), format!("{src}\n")).unwrap();
        let (eo, er) = self.oo(&["evolve", &name]);
        if eo == "PANIC" {
            return "PANIC".into();
        }
        let (co, cr) = self.oo(&["commit", "-m", "c"]);
        if co == "PANIC" {
            return "PANIC".into();
        }
        let evolve_said = match named(&eo, er) {
            Some(r) => format!("{r} in {name} at {}", at(&eo)),
            None if er != 0 => "evolve refused, not by name".into(),
            None => "evolved".into(),
        };
        let commit_said = match co.find("Commit successful") {
            Some(i) => format!("committed {}", squash(&co[..i])).trim_end().to_string(),
            None => "no commit".into(),
        };
        format!("e{er}/c{cr}[{evolve_said}; {commit_said}]")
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

/// `REFUSED` when the run failed and its text names the rule.
fn named(out: &str, rc: i32) -> Option<String> {
    (rc != 0 && out.contains("range bound in parentheses") && out.contains("SYNTAX_04")).then(|| "REFUSED".to_string())
}

/// `line:col` after "range bound in parentheses at ".
fn at(out: &str) -> String {
    match out.split("range bound in parentheses at ").nth(1) {
        Some(t) => {
            let lc: String = t.chars().take_while(|c| c.is_ascii_digit() || *c == ':').collect();
            lc.trim_end_matches(':').to_string()
        }
        None => "-".into(),
    }
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A bottom reduced to its kind and cause; anything else cut to 60 bytes.
fn short(got: &str) -> String {
    for cause in ["#conflict", "#no_matching_branch", "#fuel_exhausted", "#max_depth_exceeded"] {
        if (got.starts_with("_|_") || got.starts_with("#blur") || got.starts_with("[_|_")) && got.contains(cause) {
            return format!("{} {cause}", got.split_whitespace().next().unwrap_or(""));
        }
    }
    got.chars().take(60).collect()
}

fn print() -> bool {
    std::env::var_os("Q175_PRINT").is_some()
}

fn check(bad: &mut Vec<String>, label: &str, got: String, want: &str) {
    if got != want {
        bad.push(format!("{label}\n      got:  {got}\n      want: {want}"));
    }
}

fn report(bad: Vec<String>, of: usize) {
    assert!(bad.is_empty(), "{} of {} wrong:\n{}", bad.len(), of, bad.join("\n"));
}

const REFUSED: &str = "REFUSED";

/// One-shot evals: (label, expression, reading).
fn evals(cells: &[(&str, &str, &str)], tag: &str) -> (Vec<String>, usize) {
    let w = Ws::new(tag);
    let mut bad = Vec::new();
    for (label, ex, want) in cells {
        let got = w.read(ex);
        if print() {
            println!("{tag}\t{label}\t{got}");
        }
        check(&mut bad, label, got, want);
    }
    (bad, cells.len())
}

type FileCell = (&'static str, Vec<&'static str>, Vec<(&'static str, &'static str)>, &'static str, &'static str);

fn files(cells: Vec<FileCell>, tag: &str, bad: &mut Vec<String>) -> usize {
    let mut n = 0;
    for (label, writes, reads, said, _) in cells {
        n += 1;
        let w = Ws::new(tag);
        let mut got = writes.iter().map(|s| w.write(s)).collect::<Vec<_>>().join(" ");
        let mut want = said.to_string();
        for (q, r) in reads.iter() {
            got.push_str(&format!(" | {q} => {}", w.read(q)));
            want.push_str(&format!(" | {q} => {r}"));
        }
        if print() {
            println!("{tag}\t{label}\t{got}");
        }
        check(bad, label, got, &want);
    }
    n
}

/// Files: (label, writes in order, [(path, reading)], what evolve and the commits said, root tail).
fn r1_files() -> Vec<FileCell> {
    vec![
        ("a field `(3) .. 7`", vec!["r: (3) .. 7"], vec![("_.r", "_")],
         "e1/c1[REFUSED in f0.n at 1:4; no commit]", "-"),
        ("a field `n .. (n + 4)` on line 2", vec!["n: 3\nr: n .. (n + 4)"], vec![("_.r", "_"), ("_.n", "_")],
         "e1/c1[REFUSED in f0.n at 2:4; no commit]", "-"),
        ("a table key `@{ (1 + 1).. }`", vec!["t: { @{ (1 + 1).. }: #big, _: #small }\nk: t 5"], vec![("_.k", "_")],
         "e1/c1[REFUSED in f0.n at 1:9; no commit]", "-"),
        ("a later write `(a) .. 9` leaves the first", vec!["a: 1", "r: (a) .. 9"], vec![("_.r", "_"), ("_.a", "1")],
         "e0/c0[evolved; committed] e1/c1[REFUSED in f1.n at 1:4; no commit]", "653102f987f6c3cd"),
        ("a step `1 .. 9 .. (2)` in a record", vec!["s: { r: 1 .. 9 .. (2) }"], vec![("_.s.r", "_")],
         "e1/c1[REFUSED in f0.n at 1:16; no commit]", "-"),
    ]
}

#[test]
fn r1_a_range_bound_in_parentheses_is_refused_by_name() {
    let cells: &[(&str, &str, &str)] = &[
        ("`(3) .. 7`", "(3) .. 7", REFUSED),
        ("`(3)..7`", "(3)..7", REFUSED),
        ("`(3)..`", "(3)..", REFUSED),
        ("`..(7)`", "..(7)", REFUSED),
        ("`.. (7)`", ".. (7)", REFUSED),
        ("`1 .. (2 | 3)`", "1 .. (2 | 3)", REFUSED),
        ("`(1 | 2) .. 3`", "(1 | 2) .. 3", REFUSED),
        ("`(-3) .. 7`", "(-3) .. 7", REFUSED),
        ("`(1, 2) .. 3`", "(1, 2) .. 3", REFUSED),
        ("inside a meet", "((3) .. 7) & 5", REFUSED),
        ("a step `3 .. 7 .. (2)`", "3 .. 7 .. (2)", REFUSED),
        ("`n .. (n + 4)` in a record", "{ n: 3, r: n .. (n + 4) }.r", REFUSED),
        ("`(n + 0) .. 7` in a record", "{ n: 3, r: (n + 0) .. 7 }.r", REFUSED),
        ("`0 .. (len s)`", "{ s: [1, 2, 3], r: 0 .. (~%List./len (s)) }.r", REFUSED),
        ("nested two records down", "{ a: { b: (1) .. 2 } }.a.b", REFUSED),
        ("a list element", "[(3) .. 7]", REFUSED),
        ("the third operand of a juxtaposition", "{ f: (x -> x), r: f (3) .. 7 }.r", REFUSED),
        ("an arrow's body", "((y -> (y) .. 9) 1)", REFUSED),
        ("an arrow's `@{ }` pattern", "(x @{ (1 + 1).. } -> x) 5", REFUSED),
        ("an arrow's `@( )` pattern", "(x @((1 + 1)..) -> x) 5", REFUSED),
        ("a table key (was silently `_:`)", "({ @{ (1 + 1).. }: #big, _: #small }) 5", REFUSED),
        ("`(f) ..7` with `f` a function", "{ f: (x -> x), r: (f) ..7 }.r", REFUSED),
    ];
    let (mut bad, mut n) = evals(cells, "r1");
    n += files(r1_files(), "r1f", &mut bad);
    report(bad, n);
}

fn r2_files() -> Vec<FileCell> {
    vec![
        ("`...` after a field", vec!["a: 1\n...{ b: 2 }"], vec![("_.a", "1"), ("_.b", "2")], "e0/c0[evolved; committed]", "0c4b0e66a5073b4a"),
        ("Q-108: `g (@{ 1.. })` stored as text", vec!["g: (x -> x)\nr: g (@{ 1.. })", "z: 1"], vec![("_.r", "1..#_")], "e0/c0[evolved; committed] e0/c0[evolved; committed]", "6090d50c8c551a13"),
        ("a path bound across evolves", vec!["n: 3", "r: n .. 9"], vec![("_.r", "3..9")], "e0/c0[evolved; committed] e0/c0[evolved; committed]", "3011c8bb5b76aaf2"),
        ("open ranges", vec!["k: 1..", "j: ..9"], vec![("_.k", "1..#_"), ("_.j", "#_|_..9")], "e0/c0[evolved; committed] e0/c0[evolved; committed]", "2487d0e198f777af"),
        ("a recipe `g (..n)` read again", vec!["g: (x -> x)\nn: 3\nr: g (..n)", "z: 1"], vec![("_.r", "#_|_..3")], "e0/c0[evolved; committed] e0/c0[evolved; committed]", "0f04cde7729e8b8f"),
        ("a recipe `(g) (..7)` read again", vec!["g: (x -> x)\nr: (g) (..7)", "z: 1"], vec![("_.r", "#_|_..7")], "e0/c0[evolved; committed] e0/c0[evolved; committed]", "7277dcbe104f7cc1"),
        ("a recipe `(n..) 1` read again", vec!["n: 3\nq: (n..) 1", "z: 1"], vec![("_.q", "_|_ #conflict")], "e0/c0[evolved; committed #conflict at q] e0/c0[evolved; committed #conflict at q]", "c4ddfe016ca7e416"), // AMENDED 2026-12-22 (Q-187 R-3, user): the definition is kept, was 97e8eae4afbf7bef
        ("a table with `@{ 1.. }` read again", vec!["t: { @{ 1.. }: #a, _: #b }\nk: t 5\nm: t 0", "z: 1"],
         vec![("_.k", "#a"), ("_.m", "#b")], "e0/c0[evolved; committed] e0/c0[evolved; committed]", "8a838ce15d627e1d"),
        ("an arrow `x @(4..)` beside `n`", vec!["n: 3\nf: (x @(4..) -> x + n)\nr: f 5", "z: 1"], vec![("_.r", "8"), ("_.f 9", "12")], "e0/c0[evolved; committed] e0/c0[evolved; committed]", "44b8a90333fa068c"),
    ]
}

#[test]
fn r2_the_other_half_is_as_it_was() {
    let cells: &[(&str, &str, &str)] = &[
        ("`3 .. 7`", "3 .. 7", "3..7"),
        ("`3..7`", "3..7", "3..7"),
        ("`..7`", "..7", "#_|_..7"),
        ("`3..`", "3..", "3..#_"),
        ("`..`", "..", "#_|_..#_"),
        ("`(-5..5) & 0`", "(-5..5) & 0", "0"),
        ("`1..7..2`", "1..7..2", "1..7..2"),
        ("`(3 .. 7) & 5`", "(3 .. 7) & 5", "5"),
        ("a path bound", "{ n: 3, r: n .. 7 }.r", "3..7"),
        ("a named bound", "{ n: 3, k: n + 1, r: k .. 9 }.r", "4..9"),
        ("a dotted path bound", "{ a: { b: 2 }, r: a.b .. 9 }.r", "2..9"),
        ("`f (..7)`", "{ f: (x -> x), r: f (..7) }.r", "#_|_..7"),
        ("`(f) (..7)`", "{ f: (x -> x), r: (f) (..7) }.r", "#_|_..7"),
        ("`(g 1) (..7)`", "{ g: (x -> x), r: (g 1) (..7) }.r", "_|_ #conflict"),
        ("`(3) (..7)`", "(3) (..7)", "_|_ #conflict"),
        ("`3 (..7)`", "3 (..7)", "_|_ #conflict"),
        ("`(n..) 1`", "{ n: 3, q: (n..) 1 }.q", "_|_ #conflict"),
        ("`x @(4..)`", "(x @(4..) -> x) 5", "5"),
        ("`x @{ 4.. }`", "(x @{ 4.. } -> x) 5", "5"),
        ("a table key `@{ 4.. }`", "({ @{ 4.. }: #big, _: #small }) 5", "#big"),
        ("`{ ...({ a: 1 }) }`", "{ ...({ a: 1 }) }", "{ a: 1 }"),
        ("`...(r)`", "{ r: { a: 1 }, s: { ...(r) } }.s", "{ a: 1 }"),
        ("`(1) ...{ b: 2 }`", "{ a: (1) ...{ b: 2 } }", "{ a: 1 b: 2 }"),
        ("`a: 1 ...{ b: 2 }`", "{ a: 1 ...{ b: 2 } }", "{ a: 1 b: 2 }"),
        ("a range in a list", "[1 .. 3, 5]", "[1..3, 5]"),
        ("`#_|_..7`", "#_|_..7", "#_|_..7"),
        ("`1..#_`", "1..#_", "1..#_"),
        ("ranges joined", "(1..3) | (5..7)", "1..3 | 5..7"),
        ("`~%List./range (0, (3))`", "~%List./range (0, (3))", "[0, 1, 2]"),
        ("`(3) + 1`", "(3) + 1", "4"),
        ("`(3)`", "(3)", "3"),
    ];
    let (mut bad, mut n) = evals(cells, "r2");
    n += files(r2_files(), "r2f", &mut bad);
    report(bad, n);
}

#[test]
fn r3_the_files_keep_the_roots_they_store() {
    let mut bad = Vec::new();
    let mut n = 0;
    for (label, writes, _, _, root) in r1_files().into_iter().chain(r2_files()) {
        n += 1;
        let w = Ws::new("r3");
        for s in &writes {
            w.write(s);
        }
        let got = w.root_tail();
        if print() {
            println!("r3\t{label}\t{got}");
        }
        check(&mut bad, label, got, root);
    }
    report(bad, n);
}
