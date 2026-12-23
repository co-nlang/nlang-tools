// Q-174 probe: a branch is chosen by the pattern written. A table answers
// from its most specific matching branches (SPEC_06 §1.5: `A ⊆ B` iff
// `A & B = A`); an arrow's left side is a pattern, `x @{ P }` as `x @(P)`
// (SPEC_07 §1.2); `cond ? a : b` is the table `{ #true: a, #false: b,
// _: _|_ }` (SYNTAX_12 §3 #3).
//
// v0.173.0 (Inbox I-004, I-180, I-117), each silently:
// * a table whose matching patterns are records answered every matching
//   branch: `({ @{ { a: 1 } }: #one, @{ { a: _ } }: #any }) { a: 1 }` read
//   `#any | #one` (a record pattern's fields were compared as unforced
//   thunks, so no record pattern was ever finer than another; atom patterns
//   were right);
// * `(x @{ 4.. } -> x) 5` read `_` — the parameter was read as the
//   application `x (@{ 4.. })`, so the pattern was Top and `x` unbound;
//   `x @(4..)` was right;
// * `5 ? 1 : 2` read `_`, not `_|_`.
//
// r1 — the targets: conditions that are values and not booleans; arrows with
//      `@{ }` patterns, in place, stored, across evolves, met; record, nested
//      and typed-field patterns, in place.
// r2 — the other half: boolean, union, complement, bottom conditions; a
//      condition not yet a value (`_`, a record with no `%val`, a name not
//      yet written) stays `_`; arrows without `@{ }`; `@{ }` outside an
//      arrow's left side is still an application (Q-108 stored text); atom
//      tables (SPEC_06 §1.5 examples A and B); incomparable patterns and
//      list patterns answer the union, as `(A & B) = A` says.
//      A record table stored in the universe (its patterns were forced when
//      stored) read right before this card too.
// r3 — roots of the r1 and r2 files.
// r4 — for pairs of patterns, the branch a table chooses is the one
//      `(A & B) = A` says is finer, or both when neither is.
//
// Not here: `{ a: 1, b: _ }` against `{ a: 1 }` (`<=`, `=` and the table give
// three answers; I-379); whether a list pattern is open (`[1, _] & [_, _]`
// is `[1]`; I-087); a condition that is a type, a function or a range.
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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("branch-{tag}"));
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

    fn read(&self, q: &str) -> String {
        short(&squash(&self.oo(&["eval", "--", q]).0))
    }

    /// One more file evolved, then committed: `e<rc>/c<rc>[what the commit said]`.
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
        let said = match co.find("Commit successful") {
            Some(i) => squash(&co[..i]),
            None => "no commit".into(),
        };
        format!("e{er}/c{cr}[{said}]")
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

/// A bottom or a horizon reduced to its kind and cause; a union's members
/// sorted; anything else cut to 60 bytes.
fn short(got: &str) -> String {
    for cause in ["#conflict", "#no_matching_branch", "#fuel_exhausted", "#max_depth_exceeded"] {
        if (got.starts_with("_|_") || got.starts_with("#blur")) && got.contains(cause) {
            return format!("{} {cause}", got.split_whitespace().next().unwrap_or(""));
        }
    }
    let g: String = got.chars().take(60).collect();
    if g.starts_with('#') && g.contains(" | ") {
        let mut parts: Vec<&str> = g.split(" | ").collect();
        parts.sort();
        return parts.join(" | ");
    }
    g
}

fn print() -> bool {
    std::env::var_os("Q174_PRINT").is_some()
}

fn check(bad: &mut Vec<String>, label: &str, got: String, want: &str) {
    if got != want {
        bad.push(format!("{label}\n      got:  {got}\n      want: {want}"));
    }
}

fn report(bad: Vec<String>, of: usize) {
    assert!(bad.is_empty(), "{} of {} wrong:\n{}", bad.len(), of, bad.join("\n"));
}

const NOT_BOOL: &str = "_|_ #conflict";
const NO_MATCH: &str = "_|_ #no_matching_branch";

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

/// Files: (label, writes in order, [(path, reading)], what the commits said, root tail).
fn r1_files() -> Vec<FileCell> {
    vec![
        ("a name read as a condition", vec!["n: 5\nk: n ? 1 : 2"], vec![("_.k", NOT_BOOL)], "e0/c0[#conflict at k]", "29ec7ae51a6fb14c"), // AMENDED 2026-12-22 (Q-187 R-3, user): the definition is kept, was 45417d2d9754df0f
        ("a function's condition", vec!["r: { f: (v -> v ? #y : #n) }\na: r.f #true\nb: r.f 0"], vec![("_.a", "#y"), ("_.b", NOT_BOOL)], "e0/c0[#conflict at b]", "fa332e76521b9874"), // AMENDED 2026-12-22 (Q-187 R-3, user): the definition is kept, was 4e3dbf9bf419452c
        ("a stored arrow with @{ }", vec!["f: (x @{ 4.. } -> x * 2)\nr: f 5\ns: f 1"], vec![("_.r", "10"), ("_.s", NO_MATCH), ("_.f 6", "12")], "e0/c0[#no_matching_branch at s]", "2a497e47cd7c0979"), // AMENDED 2026-12-22 (Q-187 R-3, user): the definition is kept, was 2e34d11d821fbaa8
        ("an arrow with @{ }, applied in the next evolve", vec!["f: (x @{ 4.. } -> x * 2)", "r: f 5"], vec![("_.r", "10")], "e0/c0[] e0/c0[]", "b9100cdbc7ce3214"),
        ("two arrows with @{ } met", vec!["f: (x @{ 4.. } -> #big) & (x @{ ..3 } -> #small)\nr: f 5\ns: f 2"], vec![("_.r", "#big"), ("_.s", "#small")], "e0/c0[]", "85199b86619eec3b"),
        ("an @{ } arrow beside a sibling named as its binder", vec!["x: 100\nf: (x @{ 4.. } -> x * 2)\nr: f 5"], vec![("_.r", "10")], "e0/c0[]", "09d72fb73beb9dd1"),
    ]
}

#[test]
fn r1_a_branch_is_chosen_by_the_pattern_written() {
    let t1 = "({ @{ { a: 1 } }: #one, @{ { a: _ } }: #any })";
    let t2 = "({ @{ { a: 0.. } }: 0, @{ { a: 10.. } }: 1 })";
    let t3 = "({ @{ { a: _ } }: #any, @{ { a: @int } }: #int, @{ { a: 1 } }: #one })";
    let owned: Vec<(String, String, String)> = vec![
        // `? :` on a condition that is a value and not a boolean
        ("5 ? :", "5 ? 1 : 2".into(), NOT_BOOL.into()),
        ("\"s\" ? :", "\"s\" ? 1 : 2".into(), NOT_BOOL.into()),
        ("#yes ? :", "#yes ? 1 : 2".into(), NOT_BOOL.into()),
        ("() ? :", "() ? 1 : 2".into(), NOT_BOOL.into()),
        ("1.5 ? :", "1.5 ? 1 : 2".into(), NOT_BOOL.into()),
        ("[#true] ? :", "[#true] ? 1 : 2".into(), NOT_BOOL.into()),
        ("[] ? :", "[] ? 1 : 2".into(), NOT_BOOL.into()),
        ("{ %val: 5 } ? :", "{ %val: 5 } ? 1 : 2".into(), NOT_BOOL.into()),
        ("(5 | \"s\") ? :", "(5 | \"s\") ? 1 : 2".into(), NOT_BOOL.into()),
        ("(#true | 5) ? :", "(#true | 5) ? 1 : 2".into(), "1".into()),
        ("a ternary answering 7, as a condition", "(#false ? #true : 7) ? 1 : 2".into(), NOT_BOOL.into()),
        // an arrow's parameter with `@{ }`
        ("x @{ 4.. } on 5", "(x @{ 4.. } -> x) 5".into(), "5".into()),
        ("x @{ 4.. } on 1", "(x @{ 4.. } -> x) 1".into(), NO_MATCH.into()),
        ("x @{ 4.. } binds x", "(x @{ 4.. } -> x * 2) 5".into(), "10".into()),
        ("x @{ 1 | 2 } on 1", "(x @{ 1 | 2 } -> x) 1".into(), "1".into()),
        ("x @{ 1 | 2 } on 3", "(x @{ 1 | 2 } -> x) 3".into(), NO_MATCH.into()),
        ("x @{ @int } on 5", "(x @{ @int } -> x + 1) 5".into(), "6".into()),
        ("x @{ @int } on a string", "(x @{ @int } -> x + 1) \"s\"".into(), NO_MATCH.into()),
        ("x @{ { a: 1 } } on a match", "(x @{ { a: 1 } } -> x.b) { a: 1, b: 2 }".into(), "2".into()),
        ("x @{ { a: 1 } } on a miss", "(x @{ { a: 1 } } -> x.b) { a: 2, b: 2 }".into(), NO_MATCH.into()),
        ("_ @{ 4.. } on 1", "(_ @{ 4.. } -> 7) 1".into(), NO_MATCH.into()),
        ("two @{ } arrows met, 5", "((x @{ 4.. } -> #big) & (x @{ ..3 } -> #small)) 5".into(), "#big".into()),
        ("two @{ } arrows met, 2", "((x @{ 4.. } -> #big) & (x @{ ..3 } -> #small)) 2".into(), "#small".into()),
        ("an @{ } arrow returning an arrow", "(x @{ 4.. } -> (y -> x + y)) 5 1".into(), "6".into()),
        // record patterns: the most specific branch
        ("{ a: 1 } over { a: _ }", format!("{t1} {{ a: 1 }}"), "#one".into()),
        ("{ a: 1 } over { a: _ }, wider argument", format!("{t1} {{ a: 1, b: 2 }}"), "#one".into()),
        ("{ a: 10.. } over { a: 0.. }", format!("{t2} {{ a: 50 }}"), "1".into()),
        ("three levels, { a: 1 }", format!("{t3} {{ a: 1 }}"), "#one".into()),
        ("three levels, { a: 2 }", format!("{t3} {{ a: 2 }}"), "#int".into()),
        ("{ a: 1, b: 2 } over { a: 1 }", "({ @{ { a: 1 } }: #a1, @{ { a: 1, b: 2 } }: #a1b2 }) { a: 1, b: 2 }".into(), "#a1b2".into()),
        ("nested { a: { b: 1 } }", "({ @{ { a: { b: 1 } } }: #deep, @{ { a: { b: _ } } }: #shallow }) { a: { b: 1 } }".into(), "#deep".into()),
        ("{ a: 5 } over { a: @int }", "({ @{ { a: @int } }: #int, @{ { a: 5 } }: #five }) { a: 5 }".into(), "#five".into()),
        ("two record arrows met", "((x @{ { a: 1 } } -> #one) & (x @{ { a: _ } } -> #any)) { a: 1 }".into(), "#one".into()),
    ]
    .into_iter()
    .map(|(a, b, c): (&str, String, String)| (a.to_string(), b, c))
    .collect();
    let cells: Vec<(&str, &str, &str)> = owned.iter().map(|(a, b, c)| (a.as_str(), b.as_str(), c.as_str())).collect();
    let (mut bad, mut n) = evals(&cells, "r1");
    for (label, writes, reads, said, _) in r1_files() {
        n += 1;
        let w = Ws::new("r1f");
        let mut got = writes.iter().map(|s| w.write(s)).collect::<Vec<_>>().join(" ");
        let mut want = said.to_string();
        for (q, r) in reads.iter() {
            got.push_str(&format!(" | {q} => {}", w.read(q)));
            want.push_str(&format!(" | {q} => {r}"));
        }
        if print() {
            println!("r1\t{label}\t{got}");
        }
        check(&mut bad, label, got, &want);
    }
    report(bad, n);
}

fn r2_files() -> Vec<FileCell> {
    vec![
        ("a condition written later", vec!["k: n ? 1 : 2", "n: #true"], vec![("_.k", "1")], "e0/c0[] e0/c0[]", "84c9c57e59fad4ed"),
        ("a condition never written", vec!["k: n ? 1 : 2"], vec![("_.k", "_")], "e0/c0[]", "d7c4715fd7a28b20"),
        ("a boolean condition", vec!["n: #false\nk: n ? 1 : 2"], vec![("_.k", "2")], "e0/c0[]", "12271a1b12db20b9"),
        ("@{ } applied outside an arrow (Q-108)", vec!["g: (y -> y)\nr: g (@{ 1.. })"], vec![("_.r", "1..#_")], "e0/c0[]", "15e6556e2194c7a1"),
        ("an @( ) arrow stored", vec!["f: (x @(4..) -> x * 2)\nr: f 5"], vec![("_.r", "10")], "e0/c0[]", "b9100cdbc7ce3214"),
        // The same arrow written `x @(4..)` beside `x: 100`: the same root as the `@{ }` one in r1.
        ("an @( ) arrow beside a sibling named as its binder", vec!["x: 100\nf: (x @(4..) -> x * 2)\nr: f 5"], vec![("_.r", "10")], "e0/c0[]", "09d72fb73beb9dd1"),
        ("an atom table stored", vec!["t: { @{ 0.. }: 0, @{ 10.. }: 1 }\nr: t 50"], vec![("_.r", "1")], "e0/c0[]", "93dfc7dcddcb688e"),
        ("incomparable record patterns stored", vec!["t: { @{ { a: 1 } }: #a, @{ { b: 2 } }: #b }\nr: t { a: 1, b: 2 }"], vec![("_.r", "#a | #b")], "e0/c0[]", "7b3f185149e6d569"),
        // A table stored in the universe has its patterns forced when it is
        // stored: these read right on v0.173.0 too, and must stay so.
        ("a stored record table", vec!["t: { @{ { a: 1 } }: #one, @{ { a: _ } }: #any }\nr: t { a: 1 }\ns: t { a: 9 }"], vec![("_.r", "#one"), ("_.s", "#any")], "e0/c0[]", "f6a14bc10161f7c2"),
        ("a record table, applied in the next evolve", vec!["t: { @{ { a: 1 } }: #one, @{ { a: _ } }: #any }", "r: t { a: 1 }"], vec![("_.r", "#one")], "e0/c0[] e0/c0[]", "51a96aa99512e18c"),
        ("a record table built over two evolves", vec!["t: { @{ { a: _ } }: #any }", "t: { @{ { a: 1 } }: #one }", "r: t { a: 1 }"], vec![("_.r", "#one"), ("_.t { a: 3 }", "#any")], "e0/c0[] e0/c0[] e0/c0[]", "51a96aa99512e18c"),
        ("a record table read with a name", vec!["m: { a: 1 }\nt: { @{ { a: 1 } }: #one, @{ { a: _ } }: #any }\nr: t m"], vec![("_.r", "#one")], "e0/c0[]", "5cf5fd3dcba26aaf"),
    ]
}

#[test]
fn r2_the_other_half_is_as_it_was() {
    let cells: &[(&str, &str, &str)] = &[
        ("#true ? :", "#true ? 1 : 2", "1"),
        ("#false ? :", "#false ? 1 : 2", "2"),
        ("_ ? :", "_ ? 1 : 2", "_"),
        ("a record with no %val ? :", "{ a: 1 } ? 1 : 2", "_"),
        ("{ %val: #true } ? :", "{ %val: #true } ? 1 : 2", "1"),
        ("(#true | #false) ? :", "(#true | #false) ? 1 : 2", "1 | 2"),
        ("!#true ? :", "!#true ? 1 : 2", "2"),
        ("_|_ ? :", "_|_ ? 1 : 2", NOT_BOOL),
        ("/gt ? :", "~%Math./gt (3, 2) ? #big : #small", "#big"),
        ("x @(4..) on 5", "(x @(4..) -> x) 5", "5"),
        ("x @(4..) on 1", "(x @(4..) -> x) 1", NO_MATCH),
        ("x @(1 | 2) on 1", "(x @(1 | 2) -> x) 1", "1"),
        ("x @int", "(x @int -> x + 1) 5", "6"),
        ("@{ 4.. } with no binder", "(@{ 4.. } -> 7) 5", "7"),
        ("_ @{ 4.. } on 5", "(_ @{ 4.. } -> 7) 5", "7"),
        ("two binders", "(x y -> x + y) 1 2", "3"),
        ("a binder", "(x -> x) 5", "5"),
        ("@{ } applied outside an arrow", "{ g: (y -> y), r: g (@{ 1.. }) }.r", "1..#_"),
        ("5 @(4..)", "5 @(4..)", "5"),
        ("a table key @{ 4.. }", "({ @{ 4.. }: #big, _: #small }) 5", "#big"),
        ("atoms: @{ 10.. } over @{ 0.. }", "({ @{ 0.. }: 0, @{ 10.. }: 1 }) 50", "1"),
        ("atoms: @{ 5 } over @int", "({ @int: #int, @{ 5 }: #five }) 5", "#five"),
        ("SPEC_06 §1.5 example A", "({ 1: #exact, @{ @int }: #generic }) 1", "#exact"),
        ("SPEC_06 §1.5 example B", "({ @{ @int & 4.. }: #A, @{ @int & ..6 }: #B }) 5", "#A | #B"),
        ("incomparable records", "({ @{ { a: 1 } }: #a, @{ { b: 2 } }: #b }) { a: 1, b: 2 }", "#a | #b"),
        ("list patterns ([1, _] & [_, _] is [1])", "({ @{ [1, _] }: #one, @{ [_, _] }: #any }) [1, 2]", "#any | #one"),
        ("one record pattern twice", "({ @{ { a: 1 } }: #x, @{ { a: 1 } }: #y }) { a: 1 }", NOT_BOOL),
        ("a record pattern beside _:", "({ @{ { a: 1 } }: #one, _: #other }) { a: 1 }", "#one"),
        ("a record pattern, no match", "({ @{ { a: 1 } }: #one }) { a: 2 }", NO_MATCH),
    ];
    let (mut bad, mut n) = evals(cells, "r2");
    for (label, writes, reads, said, _) in r2_files() {
        n += 1;
        let w = Ws::new("r2f");
        let mut got = writes.iter().map(|s| w.write(s)).collect::<Vec<_>>().join(" ");
        let mut want = said.to_string();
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

/// Pairs of patterns, and an argument both match.
const PAIRS: &[(&str, &str, &str)] = &[
    ("{ a: 1 }", "{ a: _ }", "{ a: 1 }"),
    ("{ a: 10.. }", "{ a: 0.. }", "{ a: 50 }"),
    ("{ a: @int }", "{ a: _ }", "{ a: 3 }"),
    ("{ a: 1 }", "{ a: @int }", "{ a: 1 }"),
    ("{ a: 1, b: 2 }", "{ a: 1 }", "{ a: 1, b: 2 }"),
    ("{ a: { b: 1 } }", "{ a: { b: _ } }", "{ a: { b: 1 } }"),
    ("{ a: 5 }", "{ a: @int }", "{ a: 5 }"),
    ("{ a: \"s\", b: #t }", "{ b: #t }", "{ a: \"s\", b: #t }"),
    ("{ a: { b: 1, c: 2 } }", "{ a: { b: 1 } }", "{ a: { b: 1, c: 2 } }"),
    ("{ a: 1 }", "{ b: 2 }", "{ a: 1, b: 2 }"),
    ("[1, _]", "[_, _]", "[1, 2]"),
    ("@int & 4..", "@int & ..6", "5"),
    ("10..", "0..", "50"),
    ("5", "@int", "5"),
];

#[test]
fn r4_finer_is_what_equals_says() {
    let w = Ws::new("r4");
    let mut bad = Vec::new();
    for (a, b, x) in PAIRS {
        let ab = w.read(&format!("(({a}) & ({b})) = ({a})"));
        let ba = w.read(&format!("(({b}) & ({a})) = ({b})"));
        let want = match (ab.as_str(), ba.as_str()) {
            ("#true", "#false") => "#a".to_string(),
            ("#false", "#true") => "#b".to_string(),
            ("#false", "#false") => "#a | #b".to_string(),
            _ => format!("? (A&B)=A {ab}, (B&A)=B {ba}"),
        };
        let got = w.read(&format!("({{ @{{ {a} }}: #a, @{{ {b} }}: #b }}) {x}"));
        let flipped = w.read(&format!("({{ @{{ {b} }}: #b, @{{ {a} }}: #a }}) {x}"));
        let label = format!("{a} / {b} on {x}");
        if print() {
            println!("r4\t{label}\t{got} / {flipped} (=: {ab} {ba})");
        }
        check(&mut bad, &label, format!("{got} / {flipped}"), &format!("{want} / {want}"));
    }
    report(bad, PAIRS.len());
}
