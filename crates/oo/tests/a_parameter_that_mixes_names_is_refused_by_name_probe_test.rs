// Q-178 probe: a parameter that mixes names with patterns is refused by name.
// Ruling D140 (2026-12-13, the user, 乙, the whole class): a tuple parameter
// `((x, y) -> …)` and juxtaposed parameters `(x y -> …)` are bare names only
// (SYNTAX_11 §2 #4). One that names something and also holds anything else —
// a type, a pattern, a literal, `_`, a nested tuple, a sigil path — is a parse
// error that says where and why, not an arrow.
//
// v0.177.0 (Inbox I-384), each silently: the whole left side was read as one
// pattern, so no name was bound and the type did nothing —
// * `((x @int, y) -> x + y) (1, 2)` ⟹ `_`; `((x @int, y @int) -> 7) ("a", 2)`
//   ⟹ `7` (the `@int` did not stop `"a"`);
// * `(x @int y @int -> x + y) 1 2` ⟹ `_`;
// * `((x, _) -> x) (1, 2)`, `(x _ -> x) 1 2`, `((x, 1) -> x) (5, 1)`,
//   `((x, (y, z)) -> x + z) (1, (2, 3))` ⟹ `_`;
// * `((x, y) @{ (@int, _) } -> x) (1, 2)` ⟹ `#no_matching_branch`;
// * a file holding any of them evolved, committed and stored the arrow.
//
// r1 — the targets, one-shot and in files (a field, a record, an arrow's body,
//      a table's body, a later write): each refused, and the refusal names the
//      rule (`mixes names with patterns`, SYNTAX_11, D140) and the line:col.
//      A refused file changes nothing in the universe.
// r2 — the other half: names only (tuple, juxtaposed, three of each); one name
//      with its pattern (`x @int`, `x @{ P }`, `x @(P)`, `_ @{ P }`, Q-174);
//      patterns with no name (`((@int, @str) -> …)`, `((_, _) -> …)`,
//      `((1, 2) -> …)`); each name its own arrow (`x @int -> y @int -> …`);
//      one name and a tuple pattern (`p @{ (@int, _) } -> …`); the table row
//      `{ @{ (@int, _) }: ((x, y) -> …) }`; files holding them, read again
//      after another evolve (stored recipes are printed text parsed again: the
//      printer never writes a mixed parameter); a record holding typed arrows,
//      committed, then a later reader (Q-177).
// r3 — roots of the r1 and r2 files.
// r4 — a store v0.177.0 wrote (`tests/fixtures/v177_mixed_parameters_repo`),
//      whose stored text holds mixed parameters (inside arrow bodies, in a
//      recipe, in a record): it reads, takes another write and a later reader,
//      with the readings and roots v0.177.0 gives. Stored text is the earlier
//      engine's, read as it was written then; refusing it there made every
//      coordinate of that universe `#object_undecodable`.
//
// Not here: reading a mixed parameter some other way (ruling D140 said no);
// `((x, ^y) -> …)` is a grammar error before and after.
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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("mixed-param-{tag}"));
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
    (rc != 0 && out.contains("mixes names with patterns") && out.contains("SYNTAX_11") && out.contains("D140"))
        .then(|| "REFUSED".to_string())
}

/// `line:col` after "mixes names with patterns at ".
fn at(out: &str) -> String {
    match out.split("mixes names with patterns at ").nth(1) {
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
    std::env::var_os("Q178_PRINT").is_some()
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
        ("a field `((x @int, y) -> …)`", vec!["f: ((x @int, y) -> x + y)\nk: f (1, 2)"], vec![("_.k", "_"), ("_.f", "_")],
         "e1/c1[REFUSED in f0.n at 1:5; no commit]", "-"),
        ("a field `(x @int y @int -> …)` on line 2", vec!["n: 1\nf: (x @int y @int -> x + y)"], vec![("_.f", "_"), ("_.n", "_")],
         "e1/c1[REFUSED in f0.n at 2:5; no commit]", "-"),
        ("`((x, _) -> x)` in a record", vec!["c: { b: 2, f: ((x, _) -> x) }"], vec![("_.c.b", "_")],
         "e1/c1[REFUSED in f0.n at 1:16; no commit]", "-"),
        ("a nested tuple in an arrow's body", vec!["g: (a -> ((x, (y, z)) -> x + z))"], vec![("_.g", "_")],
         "e1/c1[REFUSED in f0.n at 1:11; no commit]", "-"),
        ("`(x _ -> x)` in a table's body", vec!["t: { @{ @int }: (x _ -> x), _: 0 }"], vec![("_.t", "_")],
         "e1/c1[REFUSED in f0.n at 1:18; no commit]", "-"),
        ("a later write leaves the first", vec!["a: 1", "f: ((x, 1) -> x)"], vec![("_.f", "_"), ("_.a", "1")],
         "e0/c0[evolved; committed] e1/c1[REFUSED in f1.n at 1:5; no commit]", "653102f987f6c3cd"),
        ("a later write into a record holding a function", vec!["c: { b: 2, f: (y -> y + 1) }", "c: { g: ((x, y) @int -> x) }"],
         vec![("_.c.f 1", "2"), ("_.c.g", "_")], "e0/c0[evolved; committed] e1/c1[REFUSED in f1.n at 1:10; no commit]", "da243c14d2c2e759"),
    ]
}

#[test]
fn r1_a_mixed_parameter_is_refused_by_name() {
    let cells: &[(&str, &str, &str)] = &[
        ("`((x @int, y) -> …)`", "((x @int, y) -> x + y) (1, 2)", REFUSED),
        ("`((x, y @int) -> …)`", "((x, y @int) -> x + y) (1, 2)", REFUSED),
        ("`((x @int, y @int) -> 7)` was `7` for `\"a\"`", "((x @int, y @int) -> 7) (\"a\", 2)", REFUSED),
        ("`((x @{ 0.. }, y) -> …)`", "((x @{ 0.. }, y) -> x + y) (1, 2)", REFUSED),
        ("`((x, y @{ 0.. }) -> …)`", "((x, y @{ 0.. }) -> x + y) (1, 2)", REFUSED),
        ("`((x @(1 | 2), y) -> …)`", "((x @(1 | 2), y) -> x) (1, 2)", REFUSED),
        ("`(x @int y @int -> …)`", "(x @int y @int -> x + y) 1 2", REFUSED),
        ("`(x y @int -> …)`", "(x y @int -> x) 1 2", REFUSED),
        ("`(x @int y -> …)`", "(x @int y -> x) 1 2", REFUSED),
        ("`(x @{ 0.. } y -> …)`", "(x @{ 0.. } y -> x) 1 2", REFUSED),
        ("`(x y @{ 0.. } -> …)`", "(x y @{ 0.. } -> x) 1 2", REFUSED),
        ("`(x y z @int -> …)`", "(x y z @int -> x) 1 2 3", REFUSED),
        ("`((x, _) -> x)`", "((x, _) -> x) (1, 2)", REFUSED),
        ("`((_, y) -> y)`", "((_, y) -> y) (1, 2)", REFUSED),
        ("`(x _ -> x)`", "(x _ -> x) 1 2", REFUSED),
        ("`(_ y -> y)`", "(_ y -> y) 1 2", REFUSED),
        ("`((x, 1) -> x)`", "((x, 1) -> x) (5, 1)", REFUSED),
        ("`((1, y) -> y)`", "((1, y) -> y) (1, 2)", REFUSED),
        ("`((x, #a) -> x)`", "((x, #a) -> x) (5, #a)", REFUSED),
        ("`((x, \"s\") -> x)`", "((x, \"s\") -> x) (5, \"s\")", REFUSED),
        ("`((x, @int) -> x)`", "((x, @int) -> x) (5, 1)", REFUSED),
        ("`((x, 1..) -> x)`", "((x, 1..) -> x) (5, 1)", REFUSED),
        ("`((x, (y, z)) -> …)`", "((x, (y, z)) -> x + z) (1, (2, 3))", REFUSED),
        ("`(((x, y), z) -> …)`", "(((x, y), z) -> x + z) ((1, 2), 3)", REFUSED),
        ("`((1, (y, z)) -> z)`", "((1, (y, z)) -> z) (1, (2, 3))", REFUSED),
        ("`((x, y) @{ (@int, _) } -> x)` was `#no_matching_branch`", "((x, y) @{ (@int, _) } -> x) (1, 2)", REFUSED),
        ("`((x, y) @int -> x)`", "((x, y) @int -> x) (1, 2)", REFUSED),
        ("`(x 1 -> x)`", "(x 1 -> x) 1", REFUSED),
        ("`(x #a -> x)`", "(x #a -> x) 1", REFUSED),
        ("`(x (y, z) -> x)`", "(x (y, z) -> x) 1 (2, 3)", REFUSED),
        ("`(/f x -> x)` gave back the arrow", "(/f x -> x) 1", REFUSED),
        ("`((x, y.z) -> x)`", "((x, y.z) -> x) (1, 2)", REFUSED),
        ("inside an arrow's body", "(a -> ((x @int, y) -> x + y)) 1", REFUSED),
        ("inside a record", "{ f: ((x, _) -> x) }.f", REFUSED),
        ("inside a list", "[((x, 1) -> x)]", REFUSED),
        ("a table's body", "({ @{ @int }: (x y @int -> x), _: 0 }) 1", REFUSED),
        ("on the right of `&`", "(z -> z) & ((x @int, y) -> x)", REFUSED),
        ("piped into", "(1, 2) |> ((x @int, y) -> x + y)", REFUSED),
    ];
    let (mut bad, mut n) = evals(cells, "r1");
    n += files(r1_files(), "r1f", &mut bad);
    report(bad, n);
}

fn r2_files() -> Vec<FileCell> {
    vec![
        ("a tuple of names", vec!["f: ((x, y) -> x + y)\nk: f (1, 2)", "z: 1"], vec![("_.k", "3"), ("_.f (3, 4)", "7")],
         "e0/c0[evolved; committed] e0/c0[evolved; committed]", "032cf9ac063584a5"),
        ("names juxtaposed", vec!["f: (x y -> x + y)\nk: f 1 2", "z: 1"], vec![("_.k", "3"), ("_.f 3 4", "7")],
         "e0/c0[evolved; committed] e0/c0[evolved; committed]", "e636016fc4567c45"),
        ("each name its own arrow, typed", vec!["f: (x @int -> y @int -> x + y)\nk: f 1 2", "z: 1"],
         vec![("_.k", "3"), ("_.f \"a\" 2", "_|_ #no_matching_branch")], "e0/c0[evolved; committed] e0/c0[evolved; committed]", "3e69878e0d9e15e0"),
        ("one name and a tuple pattern", vec!["f: (p @{ (@int, _) } -> p.0 + p.1)\nk: f (1, 2)", "z: 1"],
         vec![("_.k", "3"), ("_.f (\"a\", 2)", "_|_ #no_matching_branch")], "e0/c0[evolved; committed] e0/c0[evolved; committed]", "a595c5c0f1698760"),
        ("the table row", vec!["t: { @{ (@int, _) }: ((x, y) -> x + y) }\nk: t (1, 2)", "z: 1"],
         vec![("_.k", "3"), ("_.t (\"a\", 2)", "_|_ #no_matching_branch")], "e0/c0[evolved; committed] e0/c0[evolved; committed]", "19d1e6cc9fad4af1"),
        ("`x @{ 4.. }` and `x @(1 | 2)`", vec!["f: (x @{ 4.. } -> x)\ng: (x @(1 | 2) -> x)\nk: f 5\nm: g 2", "z: 1"],
         vec![("_.k", "5"), ("_.m", "2"), ("_.f 3", "_|_ #no_matching_branch")], "e0/c0[evolved; committed] e0/c0[evolved; committed]", "1a6d4c005cda670c"),
        ("a pattern tuple with no name", vec!["f: ((@int, @str) -> 1)\nk: f (1, \"a\")", "z: 1"],
         vec![("_.k", "1"), ("_.f (\"a\", \"a\")", "_|_ #no_matching_branch")], "e0/c0[evolved; committed] e0/c0[evolved; committed]", "4c9126f4d08ba5e7"),
        ("a recipe applying a typed arrow, read again", vec!["g: (x @int -> y @int -> x * 10 + y)\nr: g 3 4", "z: 1"],
         vec![("_.r", "34")], "e0/c0[evolved; committed] e0/c0[evolved; committed]", "ddb49d74b4dce3f2"),
        ("a record of typed arrows, then a later reader", vec!["c: { b: 2, f: (x @int -> y @int -> x + y), g: ((x, y) -> x) }", "c: { d: c.b + 1 }"],
         vec![("_.c.d", "3"), ("_.c.f 1 2", "3"), ("_.c.g (5, 6)", "5")], "e0/c0[evolved; committed] e0/c0[evolved; committed]", "e6002cf2454f483a"), // AMENDED 2026-12-18 for Q-185 (the store form): was 2f31cddd68367558
    ]
}

#[test]
fn r2_the_other_half_is_as_it_was() {
    let cells: &[(&str, &str, &str)] = &[
        ("`((x, y) -> …)`", "((x, y) -> x + y) (1, 2)", "3"),
        ("`((x, y, z) -> …)`", "((x, y, z) -> x + z) (1, 2, 3)", "4"),
        ("`(x y -> …)`", "(x y -> x + y) 1 2", "3"),
        ("`(x y z -> …)`", "(x y z -> x + z) 1 2 3", "4"),
        ("`(x @int -> x) 4`", "(x @int -> x) 4", "4"),
        ("`(x @int -> x) \"s\"`", "(x @int -> x) \"s\"", "_|_ #no_matching_branch"),
        ("`(x @{ 4.. } -> x) 5`", "(x @{ 4.. } -> x) 5", "5"),
        ("`(x @(1 | 2) -> x) 2`", "(x @(1 | 2) -> x) 2", "2"),
        ("`((x @int) -> x) 4`", "((x @int) -> x) 4", "4"),
        ("`(_ @{ 4.. } -> 1) 5`", "(_ @{ 4.. } -> 1) 5", "1"),
        ("`(x @int -> y @int -> …)`", "(x @int -> y @int -> x + y) 1 2", "3"),
        ("`(x @int -> y @int -> …)` given `\"a\"`", "(x @int -> y @int -> x + y) \"a\" 2", "_|_ #no_matching_branch"),
        ("`(p @{ (@int, _) } -> …)`", "(p @{ (@int, _) } -> p.0 + p.1) (1, 2)", "3"),
        ("the table row", "({ @{ (@int, _) }: ((x, y) -> x + y) }) (1, 2)", "3"),
        ("a table on `$`", "{ @{ (@int, @int) }: $.0 + $.1 } (1, 2)", "3"),
        ("`((@int, @str) -> 1)`", "((@int, @str) -> 1) (1, \"a\")", "1"),
        ("`((@int, @str) -> 1)` given `\"a\"`", "((@int, @str) -> 1) (\"a\", \"a\")", "_|_ #no_matching_branch"),
        ("`((_, _) -> 1)`", "((_, _) -> 1) (1, 2)", "1"),
        ("`((1, 2) -> #y)`", "((1, 2) -> #y) (1, 2)", "#y"),
        ("`((_, @int) -> 1)`", "((_, @int) -> 1) (\"a\", 2)", "1"),
        ("`(_ -> 1)`", "(_ -> 1) 5", "1"),
        ("`(@int -> 7) \"s\"`", "(@int -> 7) \"s\"", "_|_ #no_matching_branch"),
        ("`(#a -> 1)`", "(#a -> 1) #a", "1"),
        ("`(1 | 2 -> #y)`", "(1 | 2 -> #y) 2", "#y"),
        ("`(4.. -> #big)`", "(4.. -> #big) 9", "#big"),
        ("`({ a: 1 } -> #r)`", "({ a: 1 } -> #r) { a: 1 }", "#r"),
        ("`(x -> x + 1)`", "(x -> x + 1) 1", "2"),
        ("`((x) -> x)`", "((x) -> x) 3", "3"),
        ("a curried arrow given a tuple binds the whole", "(x y -> y) (3, 5) 9", "9"),
        ("a tuple of names given a non-tuple", "((x, y) -> x) 5", "_|_ #conflict"),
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

fn copy_dir(src: &std::path::Path, dst: &std::path::Path) {
    fs::create_dir_all(dst).unwrap();
    for e in fs::read_dir(src).unwrap() {
        let e = e.unwrap();
        let to = dst.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &to);
        } else {
            fs::copy(e.path(), &to).unwrap();
        }
    }
}

/// A workspace holding the store v0.177.0 wrote.
fn v177(tag: &str) -> Ws {
    let w = Ws::new(tag);
    copy_dir(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v177_mixed_parameters_repo/oo_dir"), &w.ws.join(".oo"));
    w
}

#[test]
fn r4_a_store_v0_177_0_wrote_reads_as_it_did() {
    let mut bad = Vec::new();
    // (what is written next, if anything; reads; what evolve and the commit said and the readings; root tail)
    let cells: &[(Option<&str>, &[&str], &str, &str)] = &[
        (None, &["_.n", "(_.g 1) (1, (2, 3))", "(_.h 7) 1 2", "_.f (1, 2)", "_.c.b"], "5 ; _ ; _|_ #conflict ; _ ; 2", "90f6fae4498299af"),
        (Some("z: 1"), &["_.n", "_.c.b", "_.z"], "e0/c0[evolved; committed] | 5 ; 2 ; 1", "81f97d083c4885cf"), // AMENDED 2026-12-18 for Q-185 (ruling 8): written after the migrate; was 90f6fae4498299af
        (Some("c: { d: c.b + 1 }"), &["_.c.d", "_.c.b"], "e0/c0[evolved; committed] | 3 ; 2", "eba685e81a17ed37"), // AMENDED 2026-12-18 for Q-185 (ruling 8): written after the migrate; was 90f6fae4498299af
    ];
    for (i, (src, qs, want, root)) in cells.iter().enumerate() {
        let w = v177(&format!("r4-{i}"));
        if src.is_some() {
            // AMENDED 2026-12-18 for Q-185 (ruling 8): the old store is migrated before it is written.
            let (o, rc) = w.oo(&["migrate", "--grant", "migrate"]);
            assert_eq!(rc, 0, "migrate: {o}");
        }
        let said = src.map(|s| w.write(s));
        let reads = qs.iter().map(|q| w.read(q)).collect::<Vec<_>>().join(" ; ");
        let got = match said {
            Some(s) => format!("{s} | {reads}"),
            None => reads,
        };
        let label = format!("{src:?}");
        if print() {
            println!("r4\t{label}\t{got}\t{}", w.root_tail());
        }
        check(&mut bad, &label, got, want);
        check(&mut bad, &format!("{label} root"), w.root_tail(), root);
    }
    report(bad, cells.len() * 2);
}
