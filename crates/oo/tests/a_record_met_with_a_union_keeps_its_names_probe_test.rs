// Q-190 (I-431, SPEC_10 §2.3.1, D110, D118): a record or a list met with a
// union written in place keeps its definitions. The meet used to be worked
// out branch by branch, and the names in it stayed at that day's answers:
// `w: { s: 3, y: { a: s } & ({ m: 1 } | { m: 2 }) }`, then `w.s: 30`, still
// read 3.
//
// The oracle needs no older engine: a name changed later reads as if the
// new value had been written from the start; and however the two writes are
// grouped, the answer is one.
//
// Every `oo` here runs under a 3 GB address-space cap and a kill inside
// the probe (90 s). The delivery may NOT edit this file.

#![allow(dead_code)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const KILL_AFTER: Duration = Duration::from_secs(90);

struct Ws {
    _scratch: nlang_interpreter::ScratchDir,
    root: PathBuf,
    ws: PathBuf,
}

impl Ws {
    fn new(tag: &str) -> Self {
        let scratch = nlang_interpreter::ScratchDir::new(&format!("met-union-{tag}"));
        let root = scratch.path().to_path_buf();
        let ws = root.join("ws");
        fs::create_dir_all(&ws).unwrap();
        Ws { _scratch: scratch, root, ws }
    }

    /// Run `oo` capped at 3 GB, killed after 90 s: (output, rc). A run
    /// that is killed or dies without a word says so.
    fn oo(&self, args: &[&str]) -> (String, i32) {
        let mut child = Command::new("sh")
            .arg("-c")
            .arg("ulimit -v 3000000; exec \"$0\" \"$@\"")
            .arg(env!("CARGO_BIN_EXE_oo"))
            .args(args)
            .current_dir(&self.ws)
            .env("OO_IDENTITY", self.root.join("identity"))
            .env("OO_NODE_HOME", self.root.join("node-home"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("oo runs");
        // Drain both pipes while waiting: a root printed past the pipe's
        // buffer would otherwise block the child until the kill.
        let drain = |r: Option<Box<dyn std::io::Read + Send>>| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                if let Some(mut r) = r {
                    let _ = r.read_to_end(&mut buf);
                }
                buf
            })
        };
        let out = drain(child.stdout.take().map(|r| Box::new(r) as Box<dyn std::io::Read + Send>));
        let err = drain(child.stderr.take().map(|r| Box::new(r) as Box<dyn std::io::Read + Send>));
        let start = Instant::now();
        let status = loop {
            if let Some(st) = child.try_wait().expect("wait") {
                break st;
            }
            if start.elapsed() > KILL_AFTER {
                let _ = child.kill();
                let _ = child.wait();
                return ("DID NOT RETURN".into(), -1);
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
        let text = format!("{}{}", String::from_utf8_lossy(&out), String::from_utf8_lossy(&err));
        let rc = status.code().unwrap_or(-1);
        if text.contains("panicked") {
            return ("PANIC".into(), rc);
        }
        if text.contains("stack overflow") || text.contains("memory allocation") || (rc != 0 && text.trim().is_empty()) {
            return ("CRASHED".into(), rc);
        }
        (text.trim().to_string(), rc)
    }

    /// Evolve `src` from a new file: (output, rc).
    fn evolve(&self, src: &str) -> (String, i32) {
        let n = fs::read_dir(&self.ws).map(|d| d.count()).unwrap_or(0);
        let f = format!("f{n}.n");
        fs::write(self.ws.join(&f), src).unwrap();
        self.oo(&["evolve", &f])
    }

    /// `oo commit`: (what it says before `Commit successful`, rc).
    fn commit(&self) -> (String, i32) {
        let (o, rc) = self.oo(&["commit", "-m", "a"]);
        let said = o.split("Commit successful").next().unwrap_or("").trim().to_string();
        (squash(&said), rc)
    }

    /// Evolve then commit `src`; "e0 c0" when both succeed.
    fn write(&self, src: &str) -> String {
        let (eo, er) = self.evolve(src);
        if eo == "DID NOT RETURN" || eo == "CRASHED" || eo == "PANIC" {
            return eo;
        }
        let (co, cr) = self.commit();
        if co == "DID NOT RETURN" || co == "CRASHED" || co == "PANIC" {
            return co;
        }
        format!("e{er} c{cr}")
    }

    /// `oo eval`, the trailing effect note dropped, whitespace collapsed.
    fn eval(&self, e: &str) -> String {
        let s = self.oo(&["eval", e]).0;
        let s = match s.find(";; %effect") {
            Some(i) => s[..i].trim().to_string(),
            None => s,
        };
        squash(&s)
    }

    fn root(&self) -> String {
        let head = fs::read_to_string(self.ws.join(".oo").join("HEAD")).unwrap_or_default();
        if head.trim().is_empty() {
            return String::new();
        }
        let (o, _) = self.oo(&["inspect", head.trim()]);
        o.lines()
            .find(|l| l.contains("root:"))
            .and_then(|l| l.rsplit(':').next())
            .unwrap_or("")
            .trim()
            .to_string()
    }

    /// The committed root as `oo inspect` prints it.
    fn stored(&self) -> String {
        let head = fs::read_to_string(self.ws.join(".oo").join("HEAD")).unwrap_or_default();
        if head.trim().is_empty() {
            return String::new();
        }
        let (o, _) = self.oo(&["inspect", head.trim()]);
        let caid = o.lines().find(|l| l.starts_with("root:")).and_then(|l| l.split_whitespace().last()).unwrap_or("").to_string();
        self.oo(&["inspect", &caid]).0
    }

    /// The committed root object's bytes, as the store holds them.
    fn root_object(&self) -> String {
        let r = self.root();
        if r.len() < 3 {
            return String::new();
        }
        let p = self.ws.join(".oo").join("objects").join("sha256").join(&r[..2]).join(&r[2..]);
        fs::read_to_string(p).unwrap_or_default()
    }

    /// How many fields the committed root stores as a fuel horizon.
    fn stored_out_of_fuel(&self) -> usize {
        self.stored().matches("#fuel_exhausted").count()
    }

    /// The first line the committed root prints for `name`, cut to 12 bytes.
    fn stored_form(&self, name: &str) -> String {
        let s = self.stored();
        let key = format!("  {name}:");
        s.lines().find(|l| l.starts_with(&key)).map(|l| l.trim().chars().take(12).collect()).unwrap_or_default()
    }
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn check(bad: &mut Vec<String>, label: &str, got: String, want: &str) {
    if got != want {
        bad.push(format!("  {label}\n    want {want}\n    got  {}", got.chars().take(200).collect::<String>()));
    }
}

fn verdict(bad: Vec<String>, n: usize) {
    assert!(bad.is_empty(), "{} of {} wrong:\n{}", bad.len(), n, bad.join("\n"));
}


impl Ws {
    /// `oo evolve --pin --grant pin` from a new file: (output, rc).
    fn pin(&self, src: &str) -> (String, i32) {
        let n = fs::read_dir(&self.ws).map(|d| d.count()).unwrap_or(0);
        let f = format!("f{n}.n");
        fs::write(self.ws.join(&f), src).unwrap();
        self.oo(&["evolve", "--pin", "--grant", "pin", &f])
    }

    /// `oo commit --grant pin`: (output, rc).
    fn commit_pin(&self) -> (String, i32) {
        let (o, rc) = self.oo(&["commit", "-m", "p", "--grant", "pin"]);
        (squash(&o), rc)
    }

    /// What `oo status` says, squashed, the standard-root line dropped.
    fn status(&self) -> String {
        let (o, _) = self.oo(&["status"]);
        squash(&o.lines().filter(|l| !l.starts_with("Standard root")).collect::<Vec<_>>().join(" "))
    }

    /// Working-set member files on disk.
    fn members(&self) -> usize {
        fs::read_dir(self.ws.join(".oo").join("injections")).map(|d| d.count()).unwrap_or(0)
    }
}

/// Run each cell in its own workspace, four at a time; a cell pushes what
/// is wrong.
fn cells(bad: &mut Vec<String>, run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>>) -> usize {
    let n = run.len();
    let per = n.div_ceil(4).max(1);
    let mut out: Vec<Vec<String>> = vec![Vec::new(); n];
    std::thread::scope(|s| {
        for (o, r) in out.chunks_mut(per).zip(run.chunks(per)) {
            s.spawn(move || {
                for (o, f) in o.iter_mut().zip(r) {
                    *o = f();
                }
            });
        }
    });
    for o in out {
        bad.extend(o);
    }
    n
}

const HELD: &[&str] = &[
    "{ a: s }",
    "{ a: s, m: 1 }",
    "{ a: s, c: a }",
    "{ a: s + n }",
    "{ a: n }",
    "{ i: { a: s }, m: 1 }",
    "[s]",
    "[n, s]",
    "[{ a: s }]",
    "{ l: [s], m: 1 }",
    "{ a: s, u: 1 | 2 }",
    "{ a: (x -> x & s) }",
    "{ ...b, a: s }",
];
const UNION: &[&str] = &[
    "{ m: 1 } | { m: 2 }",
    "{ z: 1 } | { z: 2 } | { z: 3 }",
    "{ m: 1 } | { z: [1] }",
    "{ z: 1 } | 5",
    "{ z: s } | { m: 1 }",
    "{ l: [_] } | { l: [_, _] }",
    "({ m: 1 } | { m: 2 }) & ({ z: 1 } | { z: 2 })",
    "v",
];
const GROUP: &[&str] = &["one", "turned", "one file", "one set", "apart", "union first", "written again"];

/// The writes of `held` met with `union` at `w.y` (or `y`), grouped.
fn write_it(w: &Ws, held: &str, union: &str, group: &str, top: bool, s: u32, n: u32) -> Vec<String> {
    let mut bad = Vec::new();
    let mut put = |src: &str, commit: bool| {
        let (o, rc) = w.evolve(src);
        if rc != 0 {
            bad.push(format!("refused {src}: {o}"));
        }
        if commit {
            w.commit();
        }
    };
    let outer = if top { s } else { 1 };
    put(&format!("s: {outer}\nn: {n}\nb: {{ k: n }}\nv: {{ m: 1 }} | {{ m: 2 }}"), true);
    let first = |v: &str| if top { format!("y: {v}") } else { format!("w: {{ s: {s}, y: {v} }}") };
    let y = if top { "y" } else { "w.y" };
    match group {
        "one" => put(&first(&format!("{held} & ({union})")), true),
        "turned" => put(&first(&format!("({union}) & {held}")), true),
        "one file" => put(&format!("{}\n{y}: {union}", first(held)), true),
        "one set" => {
            put(&first(held), false);
            put(&format!("{y}: {union}"), true);
        }
        "apart" => {
            put(&first(held), true);
            put(&format!("{y}: {union}"), true);
        }
        "union first" => {
            put(&first(union), true);
            put(&format!("{y}: {held}"), true);
        }
        _ => {
            put(&first(&format!("{held} & ({union})")), true);
            put(&format!("{y}.q: 1"), true);
        }
    }
    bad
}

/// Every held shape by every union by every grouping, at one level.
fn sweep(tag: &'static str, top: bool, groups: &'static [&'static str]) -> (Vec<String>, usize) {
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    let whole = if top { "_.y" } else { "_.w" };
    for held in HELD {
        for union in UNION {
            run.push(Box::new(move || {
                let mut bad = Vec::new();
                let from_start = Ws::new(tag);
                write_it(&from_start, held, union, "one", top, 30, 60);
                let later = from_start.eval(whole);
                let from_start = Ws::new(tag);
                write_it(&from_start, held, union, "written again", top, 30, 60);
                let later_again = from_start.eval(whole);
                let mut answer: Option<String> = None;
                for group in groups {
                    let label = format!("{held} & ({union}), {group}");
                    let w = Ws::new(tag);
                    for b in write_it(&w, held, union, group, top, 3, 6) {
                        bad.push(format!("  {label}: {b}"));
                    }
                    let again = *group == "written again";
                    if !again {
                        let got = w.eval(whole);
                        match &answer {
                            None => answer = Some(got),
                            Some(a) => check(&mut bad, &label, got, a),
                        }
                    }
                    w.pin(if top { "s: 30\nn: 60" } else { "w.s: 30\nn: 60" });
                    w.commit_pin();
                    let want = if again { &later_again } else { &later };
                    check(&mut bad, &format!("{label}, the names changed later"), w.eval(whole), want);
                }
                bad
            }));
        }
    }
    let n = cells(&mut bad, run) * groups.len();
    (bad, n)
}

// ── r1 ── the names of a record in a record are read later, too ─────────

#[test]
fn r1_the_names_follow_in_a_record() {
    let (bad, n) = sweep("r1", false, GROUP);
    verdict(bad, n);
}

// ── r2 ── and of a record at the top, a field that reads its sibling ────

#[test]
fn r2_the_names_follow_at_the_top() {
    let (bad, n) = sweep("r2", true, GROUP);
    verdict(bad, n);
}

// ── r3 ── the everyday shape, as text ───────────────────────────────────

#[test]
fn r3_a_mode_written_in_place() {
    let mut bad = Vec::new();
    for (def, want) in [
        ("{ port: base, mode: \"dev\" } & ({ mode: \"dev\" } | { mode: \"prod\" })", "{ mode: \"dev\" port: 81 }"),
        ("{ port: base } & ({ mode: \"dev\" } | { mode: \"prod\" })", "{ mode: \"dev\" port: 81 } | { mode: \"prod\" port: 81 }"),
        ("[base] & ({ mode: \"dev\" } | { mode: \"prod\" })", "[81] | [81]"),
        ("{ port: base } & ({ port: @number } | { port: @string })", "{ port: 81 }"),
        ("{ port: base } & ({ port: 80 } | { port: 81 })", "{ port: 81 }"),
    ] {
        let w = Ws::new("r3");
        w.write("base: 1");
        check(&mut bad, def, w.write(&format!("w: {{ base: 80, srv: {def} }}")), "e0 c0");
        w.pin("w.base: 81");
        w.commit_pin();
        let got = w.eval("_.w.srv");
        // The list prints without the field; its element is what matters.
        let (got, want) = if def.starts_with('[') { (w.eval("_.w.srv.0"), "81") } else { (got, want) };
        check(&mut bad, &format!("{def}, the base changed"), got, want);
    }
    verdict(bad, 5);
}

// ── r4 ── a field already written to twice, and then a union ────────────

#[test]
fn r4_a_write_between_the_two() {
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    // (written first, where the second write goes, the second write)
    let pairs: &[(&str, &str, &str)] = &[
        ("{ a: s }", ".q", "1"),
        ("{ a: s }", ".q", "s"),
        ("{ a: n }", ".q", "{ b: s }"),
        ("{ a: s, c: a }", ".q", "1"),
        ("{ l: [s] }", ".q", "1"),
        ("[s]", ".q", "1"),
        ("[n, s]", ".q", "1"),
        ("[{ a: s }]", ".q", "1"),
        ("[[s]]", ".q", "1"),
        ("[n]", ".1", "s"),
        ("[s]", ".1", "7"),
        ("[n]", ".1", "{ a: s }"),
        ("{ u: [n] }", ".u.1", "s"),
        ("{ u: [s] }", ".u.1", "7"),
        ("{ u: { x: n } }", ".u.k", "s"),
        ("{ u: { x: s } }", ".u.k", "7"),
        ("{ u: [[n]] }", ".u.0.1", "s"),
    ];
    for (held, at, second) in pairs {
        for union in ["{ m: 1 } | { m: 2 }", "{ z: 1 } | 5", "{ z: s } | { m: 1 }"] {
            run.push(Box::new(move || {
                let mut bad = Vec::new();
                let writes = |s: u32| [format!("w: {{ s: {s}, y: {held} }}"), format!("w.y{at}: {second}"), format!("w.y: {union}")];
                let put = |s: u32, order: [usize; 3], how: &str| {
                    let w = Ws::new("r4");
                    w.write("s: 1\nn: 6");
                    let all = writes(s);
                    if how == "one file" {
                        w.evolve(&order.map(|i| all[i].clone()).join("\n"));
                    } else {
                        for i in order {
                            w.evolve(&all[i]);
                            if how == "apart" {
                                w.commit();
                            }
                        }
                    }
                    w.commit();
                    w
                };
                let first = put(3, [0, 1, 2], "apart").eval("_.w");
                let later = put(30, [0, 1, 2], "apart").eval("_.w");
                if first.contains(": _") || first.contains("[_") || first.contains("#") {
                    bad.push(format!("  {held}, y{at}: {second}, {union}: reads {first}"));
                }
                for order in [[0, 1, 2], [0, 2, 1]] {
                    for how in ["one file", "one set", "apart"] {
                        let label = format!("{held}, y{at}: {second}, {union}, {order:?}, {how}");
                        let w = put(3, order, how);
                        check(&mut bad, &label, w.eval("_.w"), &first);
                        w.pin("w.s: 30");
                        w.commit_pin();
                        check(&mut bad, &format!("{label}, the name changed later"), w.eval("_.w"), &later);
                    }
                }
                bad
            }));
        }
    }
    let n = cells(&mut bad, run) * 6;
    verdict(bad, n);
}

// ── g1 ── what leaves no branch is refused where it was ─────────────────

#[test]
fn g1_no_branch_left_is_refused() {
    let mut bad = Vec::new();
    let mut n = 0;
    for top in [false, true] {
        for (held, union) in [
            ("{ a: s }", "{ a: 4 } | { a: 5 }"),
            ("{ a: (x -> x & s) }", "{ a: 3 } | { a: 30 }"),
            ("{ a: (x -> x) }", "{ a: 3 } | { a: 30 }"),
            ("[s]", "[4] | [5]"),
            ("{ a: s, m: 1 }", "{ m: 2 } | { m: 3 }"),
        ] {
            for apart in [false, true] {
                let w = Ws::new("g1");
                w.write(if top { "s: 3" } else { "s: 1" });
                let (first, y) = if top { (format!("y: {held}"), "y") } else { (format!("w: {{ s: 3, y: {held} }}"), "w.y") };
                w.evolve(&first);
                if apart {
                    w.commit();
                }
                let (said, rc) = w.evolve(&format!("{y}: {union}"));
                n += 1;
                check(&mut bad, &format!("{held} & ({union}) at {y}, apart {apart}: rc"), format!("{rc}"), "1");
                if !said.contains(&format!("#conflict at {y}")) {
                    bad.push(format!("  {held} & ({union}) at {y}: says {said}"));
                }
            }
        }
    }
    verdict(bad, n);
}

// ── g2 ── one content, one root, where it was one ───────────────────────

#[test]
fn g2_one_root_however_written() {
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    // At the top, `{ a: s }` in one expression has a root of its own (I-414).
    let shapes: Vec<(&str, &str, bool)> = ["{ a: s }", "{ a: s, m: 1 }", "{ a: s, c: a }", "[s]", "[{ a: s }]", "{ l: [s], m: 1 }", "{ a: (x -> x & s) }"]
        .iter()
        .flat_map(|h| ["{ m: 1 } | { m: 2 }", "{ z: 1 } | { z: 2 } | { z: 3 }", "{ z: 1 } | 5"].iter().map(move |u| (*h, *u, false)))
        .chain(["{ m: 1 } | { m: 2 }", "{ z: 1 } | 5"].iter().map(|u| ("{ a: (x -> x & s) }", *u, true)))
        .collect();
    for (held, union, top) in shapes {
        run.push(Box::new(move || {
            let mut bad = Vec::new();
            let mut one: Option<String> = None;
            for group in &GROUP[..6] {
                let w = Ws::new("g2");
                write_it(&w, held, union, group, top, 3, 6);
                let got = w.root();
                match &one {
                    None => one = Some(got),
                    Some(r) => check(&mut bad, &format!("{held} & ({union}), top {top}, {group}: the root"), got, r),
                }
            }
            bad
        }));
    }
    let n = cells(&mut bad, run) * 6;
    verdict(bad, n);
}

// ── g3 ── many such fields cost what they are many ──────────────────────

#[test]
fn g3_many_fields_cost_their_number() {
    let mut bad = Vec::new();
    let took = |n: usize| {
        let w = Ws::new("g3");
        let fields: Vec<String> = (0..n).map(|i| format!("y{i}: {{ a: s }} & ({{ m: 1 }} | {{ m: 2 }})")).collect();
        // The commit alone: the evolve of `n` such fields was quadratic
        // before this card, and is not its matter.
        w.evolve(&format!("w: {{ s: 3, {} }}", fields.join(", ")));
        let t = Instant::now();
        w.commit();
        let t = t.elapsed().as_secs_f64();
        (t, w.eval(&format!("_.w.y{}.a", n - 1)))
    };
    let turns: Vec<_> = (0..3).map(|_| (took(200), took(800))).collect();
    let least = |xs: Vec<(f64, String)>| xs.into_iter().min_by(|x, y| x.0.total_cmp(&y.0)).unwrap();
    let (small, a) = least(turns.iter().map(|t| t.0.clone()).collect());
    let (large, b) = least(turns.iter().map(|t| t.1.clone()).collect());
    check(&mut bad, "200, the last", a, "3");
    check(&mut bad, "800, the last", b, "3");
    if large > small * 8.0 {
        bad.push(format!("800 took {large:.2} s, 200 took {small:.2} s"));
    }
    verdict(bad, 3);
}

// ════ R-1 ═══════════════════════════════════════════════════════════════
// The first delivery answered r1–r4. What it missed: a spread waiting inside
// the record, a place written by its path, and one more write after the
// union (order §0).

/// `writes` at `w`, in the given order and grouping, the outer names first.
fn placed(tag: &str, outer: &str, writes: &[String], how: &str) -> (Ws, Vec<String>) {
    let mut bad = Vec::new();
    let w = Ws::new(tag);
    if w.write(outer) != "e0 c0" {
        bad.push(format!("refused {outer}"));
    }
    let mut put = |src: &str| {
        let (o, rc) = w.evolve(src);
        if rc != 0 {
            bad.push(format!("refused {src}: {o}"));
        }
    };
    if how == "one file" {
        put(&writes.join("\n"));
    } else {
        for x in writes {
            put(x);
            if how == "apart" {
                w.commit();
            }
        }
    }
    w.commit();
    (w, bad)
}

/// Each history read now and with `w.s` and `n` changed later: one answer
/// each, and the later one is what `30` and `60` written first give.
fn one_answer(tag: &'static str, label: &str, histories: &[(String, Vec<usize>, &str)], parts: &dyn Fn(u32) -> Vec<String>, more: &str) -> Vec<String> {
    let outer = |n: u32| format!("s: 1\nn: {n}\nb: {{ r: n, e: 2 }}\nf: (x -> x + 1)\nk: {{ z: 99 }}{more}");
    let mut bad = Vec::new();
    let all = parts(30);
    let (w, _) = placed(tag, &outer(60), &all, "apart");
    let later = w.eval("_.w");
    if later.contains(" _ ") || later.contains("[_") || later.contains('#') {
        bad.push(format!("  {label}: written with 30 reads {later}"));
    }
    let mut first: Option<String> = None;
    for (name, order, how) in histories {
        let all = parts(3);
        let writes: Vec<String> = order.iter().map(|i| all[*i].clone()).collect();
        let (w, refused) = placed(tag, &outer(6), &writes, how);
        bad.extend(refused.into_iter().map(|r| format!("  {label}, {name}: {r}")));
        let got = w.eval("_.w");
        match &first {
            None => first = Some(got),
            Some(a) => check(&mut bad, &format!("{label}, {name}"), got, a),
        }
        w.pin("w.s: 30\nn: 60");
        w.commit_pin();
        check(&mut bad, &format!("{label}, {name}, the names changed later"), w.eval("_.w"), &later);
    }
    bad
}

// ── r5 ── every small shape, a union, and one more write ────────────────

fn small_shapes(tag: &'static str, at: &'static str) {
    const SMALL: &[&str] = &[
        "{ ...b }",
        "{ ...b, a: s }",
        "{ ...b, a: { c: s } }",
        "{ k: { ...b } }",
        "{ k: { ...b, a: s } }",
        "{ k: { ...b, a: s, d: a } }",
        "[{ ...b }]",
        "[{ ...b }, 1]",
        "[{ ...b, a: n }]",
        "{ a: s, d: a }",
        "{ c: { a: s }, d: c }",
        "{ b: s, c: { a: b } }",
        "{ a: s | 0 }",
        "{ a: f s }",
    ];
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    for held in SMALL {
        for union in ["{ m: 0 } | { m: 1 }", "{ m: 0 } | 5"] {
            for third in ["{ q: 1 }", "{ i: { j: s } }"] {
                run.push(Box::new(move || {
                    let parts = |s: u32| vec![format!("w: {{ s: {s}, t: {{ u: s }} }}"), format!("w.{at}: {held}"), format!("w.{at}: {union}"), format!("w.{at}: {third}")];
                    let histories = [
                        ("in order, apart".to_string(), vec![0, 1, 2, 3], "apart"),
                        ("the union last, apart".to_string(), vec![0, 1, 3, 2], "apart"),
                        ("the union first, one set".to_string(), vec![0, 2, 3, 1], "one set"),
                        ("in order, one file".to_string(), vec![0, 1, 2, 3], "one file"),
                    ];
                    one_answer(tag, &format!("{held}, {union}, {third} at {at}"), &histories, &parts, "")
                }));
            }
        }
    }
    let n = cells(&mut bad, run) * 4;
    verdict(bad, n);
}

#[test]
fn r5_small_shapes_in_a_record() {
    small_shapes("r5", "y");
}

#[test]
fn r5_small_shapes_at_a_path() {
    small_shapes("r5p", "u.y");
}

// ── r6 ── a record that spreads a field beside it, no union needed ──────

#[test]
fn r6_a_spread_of_a_neighbour_follows() {
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    for (at, held) in [("k", "{ ...g, z: 1 }"), ("k", "{ a: { ...g, z: 1 } }"), ("u.y", "{ a: { ...g, z: 1 } }"), ("u.y", "{ ...g, z: s }"), ("k", "[{ ...g }]")] {
        for second in ["{ m: 0 }", "{ m: 0 } | { m: 1 }", "{ i: { j: s } }"] {
            run.push(Box::new(move || {
                let parts = |s: u32| vec![format!("w: {{ s: {s}, g: {{ h: s }} }}"), format!("w.{at}: {held}"), format!("w.{at}: {second}")];
                let histories = [
                    ("apart".to_string(), vec![0, 1, 2], "apart"),
                    ("turned, apart".to_string(), vec![0, 2, 1], "apart"),
                    ("one file".to_string(), vec![0, 1, 2], "one file"),
                ];
                one_answer("r6", &format!("{held}, {second} at {at}"), &histories, &parts, "")
            }));
        }
        run.push(Box::new(move || {
            let parts = |s: u32| vec![format!("w: {{ s: {s}, g: {{ h: s }} }}"), format!("w.{at}: {held}")];
            one_answer("r6", &format!("{held} alone at {at}"), &[("apart".to_string(), vec![0, 1], "apart"), ("one set".to_string(), vec![0, 1], "one set")], &parts, "")
        }));
    }
    let n = cells(&mut bad, run) * 3;
    verdict(bad, n);
}

// ── r7 ── a sibling is read, though the root has the name too ───────────

#[test]
fn r7_the_sibling_not_the_name_outside() {
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    for at in ["y", "u.y"] {
        for (held, reads) in [
            ("{ ...b, k: s, d: k }", "d"),
            ("{ a: { ...b, k: s, d: k } }", "a.d"),
            ("{ a: { ...k, k: s, d: k } }", "a.d"),
            ("{ k: s, d: k }", "d"),
        ] {
            run.push(Box::new(move || {
                let mut bad = Vec::new();
                for how in ["apart", "one set", "one file"] {
                    let writes = vec!["w: { s: 3 }".to_string(), format!("w.{at}: {held}"), format!("w.{at}: {{ m: 0 }}"), format!("w.{at}: {{ m: 0 }} | {{ m: 1 }}")];
                    let (w, _) = placed("r7", "n: 6\nb: { r: n }\nk: { z: 99 }", &writes, how);
                    check(&mut bad, &format!("{held} at {at}, {how}: {reads}"), w.eval(&format!("_.w.{at}.{reads}")), "3");
                    w.pin("w.s: 30");
                    w.commit_pin();
                    check(&mut bad, &format!("{held} at {at}, {how}, changed later: {reads}"), w.eval(&format!("_.w.{at}.{reads}")), "30");
                }
                bad
            }));
        }
    }
    let n = cells(&mut bad, run) * 6;
    verdict(bad, n);
}

// ── r8 ── a field beside a list's elements is kept, though not printed ──

#[test]
fn r8_a_field_beside_a_list_is_kept() {
    let mut bad = Vec::new();
    let mut n = 0;
    for held in ["[s]", "[{ ...b }]"] {
        for order in [[0, 1, 2], [0, 2, 1], [2, 1, 0]] {
            let all = [format!("w.y: {held}"), "w.y: { m: 0 } | { m: 1 }".to_string(), "w.y: { i: s }".to_string()];
            let mut writes = vec!["w: { s: 3 }".to_string()];
            writes.extend(order.iter().map(|i| all[*i].clone()));
            let (w, _) = placed("r8", "n: 6\nb: { r: n }", &writes, "apart");
            n += 1;
            check(&mut bad, &format!("{held}, {order:?}: the field beside it"), w.eval("_.w.y.i"), "3");
        }
    }
    verdict(bad, n);
}

// ── r9 ── the same writes give one root, however often they are made ────

/// A write's place in the working set is drawn at random, so the same set
/// made again and again is folded in every order there is.
#[test]
fn r9_the_same_writes_one_root() {
    const SETS: &[&[&str]] = &[
        &["w: { s: 3 }", "w.u.y: { q: 1 }", "w.u.y: { i: { j: s } }", "w.u.y: { m: 0 } | { m: 1 }", "w.u.y: { c: { b: n } }"],
        &["w: { s: 3 }", "w.y: { a: s }", "w.y: { m: 0 } | { m: 1 }", "w.y: { a: _ }"],
        &["w: { s: 3 }", "w.y: { a: s }", "w.y: { a: _ } | { m: 1 }", "w.y: { q: 1 }"],
        &["w: { s: 3 }", "w.y: [s]", "w.y: { m: 0 } | { m: 1 }", "w.y: { a: _ }"],
        &["w: { s: 3 }", "w.y: { a: s }", "w.y: { a: _ }", "w.y: { q: 1 }"],
    ];
    let seen: Vec<_> = SETS.iter().map(|_| std::sync::Mutex::new((std::collections::BTreeMap::<String, usize>::new(), std::collections::BTreeMap::<String, usize>::new()))).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if i >= SETS.len() * 60 {
                    break;
                }
                let k = i % SETS.len();
                let writes: Vec<String> = SETS[k].iter().map(|x| x.to_string()).collect();
                let (w, _) = placed("r9", "s: 1\nn: 6", &writes, "one set");
                let root = w.root();
                w.pin("w.s: 30");
                w.commit_pin();
                let mut t = seen[k].lock().unwrap();
                *t.0.entry(root).or_default() += 1;
                *t.1.entry(w.eval("_.w")).or_default() += 1;
            });
        }
    });
    let mut bad = Vec::new();
    for (k, t) in seen.into_iter().enumerate() {
        let (roots, answers) = t.into_inner().unwrap();
        if roots.len() != 1 {
            bad.push(format!("  {:?}, 60 times: {} roots, {:?}", SETS[k], roots.len(), roots.values().collect::<Vec<_>>()));
        }
        if answers.len() != 1 || answers.keys().any(|a| a.contains("[3]") || a.contains("a: 3 ") || a.contains("j: 3 ")) {
            bad.push(format!("  {:?}, 60 times, the name changed later: {:?}", SETS[k], answers));
        }
    }
    verdict(bad, SETS.len() * 2);
}

// ── r10 ── whatever the field is called ─────────────────────────────────

/// One set is folded in one order, and what the field is called may decide
/// which. Twenty-four names see the orders of four writes.
#[test]
fn r10_whatever_the_field_is_called() {
    const HELD: &[&str] = &["{ a: s }", "[s]", "{ i: { j: s } }", "{ a: s, d: a }", "{ ...g }"];
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    for held in HELD {
        for (union, third) in [("{ m: 0 } | { m: 1 }", "{ a: _ }"), ("{ a: _ } | { m: 1 }", "{ m: 1 }"), ("{ m: 0 } | 5", "{ q: s }")] {
            for (up, names) in [("", 0..12), ("u.", 12..24)] {
                run.push(Box::new(move || {
                    let mut bad = Vec::new();
                    // `a: _` says nothing, and is printed or not.
                    let said = |t: String| t.replace("a: _ ", "");
                    let mut first = None;
                    for k in names.clone() {
                        let of = |s: u32| [format!("w: {{ s: {s}, g: {{ h: s }} }}"), format!("w.{up}y{k}: {held}"), format!("w.{up}y{k}: {union}"), format!("w.{up}y{k}: {third}")];
                        let (w, _) = placed("r10", "s: 1", &of(3), "one set");
                        w.pin("w.s: 30");
                        w.commit_pin();
                        let want = first.get_or_insert_with(|| said(placed("r10", "s: 1", &of(30), "apart").0.eval("_.w")).replace(&format!("y{k}: "), "Y: "));
                        check(&mut bad, &format!("{held}, {union}, {third} at w.{up}y{k}, one set, the name changed later"), said(w.eval("_.w")).replace(&format!("y{k}: "), "Y: "), want);
                    }
                    bad
                }));
            }
        }
    }
    let n = cells(&mut bad, run) * 12;
    verdict(bad, n);
}

// ── g4 ── no branch left after three writes is refused, too ─────────────

#[test]
fn g4_no_branch_left_at_the_third_write() {
    let mut bad = Vec::new();
    let mut n = 0;
    for (held, union, third) in [
        ("{ a: s }", "{ m: 0 } | { m: 1 }", "{ m: 2 }"),
        ("{ i: { j: s } }", "{ m: 0 } | { m: 1 }", "{ m: 2 }"),
        ("{ a: s }", "{ m: 0 } | { m: 1 }", "{ m: s }"),
        ("{ k: { ...b } }", "{ m: 0 } | { m: 1 }", "{ m: 2 }"),
    ] {
        for at in ["y", "u.y"] {
            for apart in [false, true] {
                let w = Ws::new("g4");
                w.write("b: { r: 1 }");
                for x in ["w: { s: 3 }".to_string(), format!("w.{at}: {held}"), format!("w.{at}: {union}")] {
                    w.evolve(&x);
                    if apart {
                        w.commit();
                    }
                }
                let (said, rc) = w.evolve(&format!("w.{at}: {third}"));
                n += 1;
                check(&mut bad, &format!("{held}, {union}, {third} at {at}, apart {apart}: rc"), format!("{rc}"), "1");
                if !said.contains("#conflict") {
                    bad.push(format!("  {held}, {union}, {third} at {at}, apart {apart}: says {}", said.chars().take(120).collect::<String>()));
                }
            }
        }
    }
    verdict(bad, n);
}

// ── g5 ── many writes to one record in one set ──────────────────────────

/// Folded over a record that has the name already, each field that reads it
/// is worked out again: three times the cost of thirty plain numbers.
#[test]
fn g5_many_writes_in_one_set_cost_as_plain_ones() {
    let commit = |value: &str| {
        let w = Ws::new("g5");
        w.write("s: 1");
        w.evolve("w: { s: 3 }");
        for i in 0..30 {
            w.evolve(&format!("w.y.k{i}: {}", if value.is_empty() { i.to_string() } else { value.to_string() }));
        }
        let t = std::time::Instant::now();
        w.commit();
        (t.elapsed().as_secs_f64(), w.eval("_.w.y.k29"))
    };
    let mut bad = Vec::new();
    let mut seen = Vec::new();
    // Load moves a time; the best of three pairs is judged.
    for _ in 0..3 {
        let ((plain, a), (reads, b)) = (commit(""), commit("s"));
        check(&mut bad, "the last number", a, "29");
        check(&mut bad, "the last name", b, "3");
        seen.push(reads / plain);
    }
    if seen.iter().cloned().fold(f64::MAX, f64::min) > 2.0 {
        bad.push(format!("  thirty fields that read a name cost {seen:.1?} times thirty numbers"));
    }
    verdict(bad, 1);
}

/// Q-190 R-2: a record spread where it is written (`{ ...{ e: s } }`) reads
/// the names its fields read, as `{ ...g }` does. Three writes on one
/// coordinate beside the record that has the name, in one set (their order
/// in the fold follows what they write, so the field has four names), each
/// committed alone, and with the name written last.
#[test]
fn r11_a_record_spread_in_place_follows() {
    const HELD: &[&str] = &[
        "{ ...{ e: s } }", "{ ...{ k: s, e: k } }", "{ ...{ e: s }, c: e }", "{ ...{ e: { d: s } } }", "{ ...{ e: [s] } }",
        "{ k: { ...{ e: s } } }", "{ k: [{ ...{ e: s } }] }", "{ ...{ ...g } }", "{ ...{ e: s, ...g } }", "{ e: s }", "{ ...g }",
    ];
    const THIRD: &[&str] = &["{ q: s }", "{ q: 1 }", "{ q: s | 0 }", "{ ...{ v: s } }"];
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    for held in HELD {
        for union in ["{ m: 0 } | { m: 1 }", "{ m: s } | { m: 1 }"] {
            for third in THIRD {
                if !held.contains("...{") && !third.contains("...{") {
                    continue;
                }
                run.push(Box::new(move || {
                    let mut bad = Vec::new();
                    let of = |y: &str, s: u32| vec![format!("w: {{ s: {s}, g: {{ h: s }} }}"), format!("w.{y}: {held}"), format!("w.{y}: {union}"), format!("w.{y}: {third}")];
                    let want = placed("r11", "s: 1", &of("y", 30), "one file").0.eval("_.w");
                    let mut one = |how: &str, y: &str, writes: Vec<String>| {
                        let (w, _) = placed("r11", "s: 1", &writes, if how == "one set" { "one set" } else { "apart" });
                        w.pin("w.s: 30");
                        w.commit_pin();
                        check(&mut bad, &format!("{held}, {union}, {third} at w.{y}, {how}, the name changed later"), w.eval("_.w").replace(&format!("{y}: "), "y: "), &want);
                    };
                    for y in ["y", "y1", "y2", "y3"] {
                        one("one set", y, of(y, 3));
                    }
                    one("apart", "y", of("y", 3));
                    let mut last = of("y", 3);
                    last.rotate_left(1);
                    one("the name last", "y", last);
                    bad
                }));
            }
        }
    }
    let n = cells(&mut bad, run) * 6;
    verdict(bad, n);
}

/// r11's shapes, each write committed alone, in every order: the name may
/// be written last, or the union first.
#[test]
fn r12_a_record_spread_in_place_in_every_order() {
    const HELD: &[&str] = &["{ ...{ e: s } }", "{ k: { ...{ e: s } } }", "{ k: [{ ...{ e: s } }] }", "{ ...{ e: s }, ...g }"];
    let mut orders: Vec<Vec<usize>> = vec![vec![]];
    for _ in 0..4 {
        orders = orders.iter().flat_map(|o| (0..4).filter(|i| !o.contains(i)).map(|i| [o.clone(), vec![i]].concat()).collect::<Vec<_>>()).collect();
    }
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    for held in HELD {
        for (union, third) in [("{ m: 0 } | { m: 1 }", "{ q: s | 0 }"), ("{ m: s } | { m: 1 }", "{ ...{ v: s } }")] {
            for order in &orders {
                let order = order.clone();
                run.push(Box::new(move || {
                    let mut bad = Vec::new();
                    let of = |s: u32| vec![format!("w: {{ s: {s}, g: {{ h: s }} }}"), format!("w.y: {held}"), format!("w.y: {union}"), format!("w.y: {third}")];
                    let want = placed("r12", "s: 1", &of(30), "one file").0.eval("_.w");
                    let writes: Vec<String> = order.iter().map(|i| of(3)[*i].clone()).collect();
                    let (w, _) = placed("r12", "s: 1", &writes, "apart");
                    w.pin("w.s: 30");
                    w.commit_pin();
                    check(&mut bad, &format!("{held}, {union}, {third}, order {order:?}, the name changed later"), w.eval("_.w"), &want);
                    bad
                }));
            }
        }
    }
    let n = cells(&mut bad, run);
    verdict(bad, n);
}

/// What waits does no effect later: a call in a record spread in place is
/// done by the write, and reading it does none.
#[test]
fn g7_an_effect_in_it_is_done_by_the_write() {
    let mut bad = Vec::new();
    let mut n = 0;
    for held in ["{ ...{ a: h s, e: s } }", "{ ...{ f: (x -> h x), a: f s } }", "{ ...{ e: { d: h s } } }", "{ ...{ e: [h s, s] } }"] {
        for more in [&[][..], &["w.y: { q: s }"][..], &["w.y: { m: 0 } | { m: 1 }"][..]] {
            for how in ["one set", "apart"] {
                let mut writes = vec!["w: { s: 3 }".to_string(), format!("w.y: {held}")];
                writes.extend(more.iter().map(|x| x.to_string()));
                let (w, refused) = placed("g7", "h: (s -> ~%Io./append_file (\"a.log\", \"x\"))\ns: 1", &writes, how);
                bad.extend(refused);
                let bytes = || fs::metadata(w.ws.join("a.log")).map(|m| m.len()).unwrap_or(0);
                let before = bytes();
                w.eval("_.w.y");
                w.eval("_.w.y");
                n += 1;
                check(&mut bad, &format!("{held}, {more:?}, {how}: written, then read twice"), format!("{} {}", before > 0, bytes() - before), "true 0");
            }
        }
    }
    verdict(bad, n);
}

/// A name that reads an effect's answer reads as the same name written
/// `#true` does: three or four writes on one coordinate, one of them plain
/// data, keep what each says (`w.y: { a: 1 }`, `{ q: s }`, `{ r: s }` in one
/// set lost the `a: 1`), and two fields waiting in one record are two.
#[test]
fn r13_a_name_that_reads_an_effect_loses_nothing() {
    const HELD: &[&str] = &["{ a: 1 }", "{ a: s }", "{ k: { a: s } }", "{ ...{ a: s } }", "{ ...g }"];
    const MORE: &[&[&str]] = &[
        &["{ q: s }", "{ r: s }"],
        &["{ m: 0 } | { m: 1 }", "{ q: s }"],
        &["{ q: s }", "{ m: 0 } | { m: 1 }"],
        &["{ q: s | 0 }", "{ m: s } | { m: 1 }"],
        &["{ q: s }", "{ r: s }", "{ t: 2 }"],
    ];
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    for held in HELD {
        for more in MORE {
            for two in [false, true] {
                for how in ["one set", "apart", "one file"] {
                    run.push(Box::new(move || {
                        let mut bad = Vec::new();
                        let read = |s: &str| {
                            let mut writes = vec![format!("w: {{ s: {s}, g: {{ h: s }} }}"), format!("w.y: {held}")];
                            writes.extend(more.iter().map(|x| format!("w.y: {x}")));
                            if two {
                                writes.extend(["w.z: { b: s }", "w.z: { c: 3 }", "w.z: { d: s }"].map(String::from));
                            }
                            let (w, refused) = placed("r13", "s: 1", &writes, how);
                            let got = ["_.w.y", "_.w.z"].map(|e| w.oo(&["eval", "--", e]).0).join(" ; ");
                            let bytes = fs::metadata(w.ws.join("a.log")).map(|m| m.len()).unwrap_or(0);
                            // The label is said or not; what is read is the same.
                            let words: Vec<&str> = got.split_whitespace().filter(|t| !t.starts_with(";;") && *t != "%effect:" && *t != "#io" && *t != "#cached").collect();
                            (refused, words.join(" "), bytes)
                        };
                        let (refused, got, bytes) = read("~%Io./append_file (\"a.log\", \"x\")");
                        bad.extend(refused);
                        let label = format!("{held}, {more:?}, two fields {two}, {how}");
                        check(&mut bad, &label, got, &read("#true").1);
                        check(&mut bad, &format!("{label}: the effect done"), bytes.to_string(), "1");
                        bad
                    }));
                }
            }
        }
    }
    let n = cells(&mut bad, run) * 2;
    verdict(bad, n);
}

/// What r11 keeps waiting costs what a name spread costs: twenty fields in
/// a record spread in place, beside a union; written, committed and read.
#[test]
fn g6_a_record_spread_in_place_costs_as_by_name() {
    let mut bad = Vec::new();
    let fields = (0..20).map(|i| format!("a{i}: s")).collect::<Vec<_>>().join(", ");
    let took = |y: &str| {
        let t = Instant::now();
        let writes: Vec<String> = [format!("w: {{ s: 3, g: {{ {fields} }}, y: {y} }}"), "w.y: { q: s }".into(), "w.y: { m: 1 } | { m: 2 }".into()].into();
        let (w, _) = placed("g6", "s: 1", &writes, "apart");
        let got = w.eval("_.w.y");
        (t.elapsed().as_secs_f64(), got)
    };
    let turns: Vec<_> = (0..3).map(|_| (took("{ ...g }"), took(&format!("{{ ...{{ {fields} }} }}")))).collect();
    let least = |xs: Vec<f64>| xs.into_iter().fold(f64::INFINITY, f64::min);
    let (name, place) = (least(turns.iter().map(|t| t.0 .0).collect()), least(turns.iter().map(|t| t.1 .0).collect()));
    check(&mut bad, "both read alike", turns[0].1 .1.clone(), &turns[0].0 .1);
    if place > name * 4.0 {
        bad.push(format!("in place {place:.2} s, by name {name:.2} s"));
    }
    verdict(bad, 2);
}

// ════ R-3 ═══════════════════════════════════════════════════════════════
// The third delivery answered r11-r13. What it missed: a record written as
// `{ .. } & { .. }`, a spread of anything but a name or a plain literal, and
// a record that does an effect, met with other writes in one set
// (`w: { s: 3 }`, `w.y: { e: s } & { k: 1 }`, `w.y: { q: 1 }` read `e` as the
// outermost `s`, order §0).

/// However a record that reads a name is written - met with another where it
/// is written, or spread from an expression - and whatever is written beside
/// it: in one set, apart, the name last, with and without a field of that
/// name outside, the name changed later reads as if it were written so.
#[test]
fn r14_a_record_written_as_a_meet_follows() {
    const HELD: &[&str] = &[
        "{ e: s } & { k: 1 }", "{ k: s } & { e: s }", "{ e: s } & _", "{ e: s } & g", "{ d: { e: s } & { k: 1 } }",
        "{ ...({ e: s } & { k: 1 }) }", "{ ...({ e: s } & g) }", "{ ...({ d: { e: s } }.d) }", "{ ...({ e: s, z: 1 } \\ { z: 2 }) }",
        "{ ...(f s) }", "{ d: { ...({ e: s } & { k: 1 }) } }", "{ e: s } & { ...{ k: s } }", "{ e: s }",
    ];
    const MORE: &[&[&str]] = &[
        &["{ q: 1 }"],
        &["{ q: s }"],
        &["{ q: 1 } & { r: s }"],
        &["{ m: 0 } | { m: 1 }", "{ q: 1 }"],
        &["{ m: s } | { m: 1 }", "{ q: s | 0 }"],
    ];
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    for held in HELD {
        for more in MORE {
            for outer in ["s: 1", "o: 1"] {
                run.push(Box::new(move || {
                    let mut bad = Vec::new();
                    let of = |y: &str, s: u32| {
                        let mut writes = vec![format!("w: {{ s: {s} }}"), format!("w.{y}: {held}")];
                        writes.extend(more.iter().map(|x| format!("w.{y}: {x}")));
                        writes.push("w.g: { h: s }".into());
                        writes.push("w.f: (x -> { e: x })".into());
                        writes
                    };
                    let want = placed("r14", outer, &of("y", 30), "one file").0.eval("_.w.y");
                    let mut one = |how: &str, y: &str, writes: Vec<String>| {
                        let (w, _) = placed("r14", outer, &writes, if how == "apart" { "apart" } else { "one set" });
                        w.pin("w.s: 30");
                        w.commit_pin();
                        check(&mut bad, &format!("{held}, {more:?} at w.{y}, {how}, outside {outer}, the name changed later"), w.eval(&format!("_.w.{y}")), &want);
                    };
                    for y in ["y", "y1"] {
                        one("one set", y, of(y, 3));
                    }
                    one("apart", "y", of("y", 3));
                    bad
                }));
            }
        }
    }
    let n = cells(&mut bad, run) * 3;
    verdict(bad, n);
}

/// A record that does an effect reads its names where it is written too: as
/// the same record made by a function that answers `#true`; and the effect is
/// done once, by the commit: read twice, it does none.
#[test]
fn r15_a_record_that_does_an_effect_reads_its_own_names() {
    const HELD: &[&str] = &[
        "{ a: h s, e: s }", "{ ...{ a: h s, e: s } }", "{ a: h s } & { e: s }", "{ ...({ a: h s } & { e: s }) }", "{ ...{ a: h s } } & { e: s }",
        "{ ...(c s) }", "{ ...(c s), z: 2 }", "{ ...({ d: { a: h s, e: s } }.d) }", "{ k: { ...(c s) } }", "{ k: [{ ...(c s) }] }",
        "{ ...{ ...{ a: h s, e: s } } }", "{ ...{ ...(c s), z: 2 } }",
    ];
    const MORE: &[&[&str]] = &[&["{ q: s }"], &["{ q: s }", "{ m: 0 } | { m: 1 }"], &["{ q: s | 0 }", "{ m: s } | { m: 1 }"], &["{ q: s } & { r: 1 }", "{ n: s }"], &["{ k2: { m: 1 } | { m: 2 } }", "{ q: s }"]];
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    for held in HELD {
        for more in MORE {
            // A record that reads a name is folded before one that reads none.
            for first in ["{ s: 3 }", "{ s: 3, i: s }"] {
                run.push(Box::new(move || {
                    let mut bad = Vec::new();
                    let read = |h: &str, y: &str, how: &str| {
                        let mut writes = vec![format!("w: {first}"), format!("w.{y}: {held}")];
                        writes.extend(more.iter().map(|x| format!("w.{y}: {x}")));
                        let (w, refused) = placed("r15", &format!("h: {h}\nc: (x -> {{ a: h x, e: x }})\ns: 1"), &writes, how);
                        let got = w.oo(&["eval", "--", &format!("_.w.{y}")]).0;
                        w.oo(&["eval", "--", &format!("_.w.{y}")]);
                        let bytes = fs::metadata(w.ws.join("a.log")).map(|m| m.len()).unwrap_or(0);
                        let got = got.replace(";; %effect: #io", " ").replace("%effect: #io", " ");
                        let words: Vec<&str> = got.split_whitespace().collect();
                        (refused, words.join(" ").replace(" ]", "]"), bytes)
                    };
                    let want = read("(x -> #true)", "y", "one file").1;
                    for (y, how) in [("y", "one set"), ("y1", "one set"), ("y2", "one set"), ("y", "apart")] {
                        let (refused, got, bytes) = read("(x -> ~%Io./append_file (\"a.log\", \"x\"))", y, how);
                        bad.extend(refused);
                        let label = format!("{held}, {more:?} at w.{y} beside {first}, {how}");
                        check(&mut bad, &label, got, &want);
                        check(&mut bad, &format!("{label}: the effect done"), bytes.to_string(), "1");
                    }
                    bad
                }));
            }
        }
    }
    let n = cells(&mut bad, run) * 8;
    verdict(bad, n);
}

/// A spread of a calculation waits through a union: the writes in every
/// order, each committed alone; and in one set, beside records and unions
/// that read a name or read none, which are folded in another order.
#[test]
fn r16_a_spread_of_a_calculation_in_every_order() {
    const HELD: &[&str] = &["{ ...({ e: s } & { k: 1 }) }", "{ ...({ d: { e: s } }.d) }", "{ ...({ e: s, z: 1 } \\ { z: 2 }) }"];
    let mut orders: Vec<Vec<usize>> = vec![vec![]];
    for _ in 0..4 {
        orders = orders.iter().flat_map(|o| (0..4).filter(|i| !o.contains(i)).map(|i| [o.clone(), vec![i]].concat()).collect::<Vec<_>>()).collect();
    }
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    for held in HELD {
        for third in ["{ q: s }", "{ q: 1 }"] {
            for order in &orders {
                let order = order.clone();
                run.push(Box::new(move || {
                    let mut bad = Vec::new();
                    let of = |s: u32| vec![format!("w: {{ s: {s} }}"), format!("w.y: {held}"), "w.y: { m: 0 } | { m: 1 }".to_string(), format!("w.y: {third}")];
                    let want = placed("r16", "s: 1", &of(30), "one file").0.eval("_.w");
                    let writes: Vec<String> = order.iter().map(|i| of(3)[*i].clone()).collect();
                    let (w, _) = placed("r16", "s: 1", &writes, "apart");
                    w.pin("w.s: 30");
                    w.commit_pin();
                    check(&mut bad, &format!("{held}, {third}, order {order:?}, the name changed later"), w.eval("_.w"), &want);
                    bad
                }));
            }
        }
        for first in ["s: @S", "s: @S, i: s", "s: @S, i: { j: s }"] {
            for union in ["{ m: 0 } | { m: 1 }", "{ m: s } | { m: 1 }", "{ m: { n: s } } | { m: 5 }"] {
                for third in ["{ q: 1 }", "{ q: s }", "{ a: s, q: 1 }", "{ q: s } & { r: 1 }"] {
                    run.push(Box::new(move || {
                        let mut bad = Vec::new();
                        let of = |s: &str| vec![format!("w: {{ {} }}", first.replace("@S", s)), format!("w.y: {held}"), format!("w.y: {union}"), format!("w.y: {third}")];
                        let want = placed("r16", "s: 1", &of("30"), "one file").0.eval("_.w");
                        let (w, refused) = placed("r16", "s: 1", &of("3"), "one set");
                        bad.extend(refused);
                        w.pin("w.s: 30");
                        w.commit_pin();
                        check(&mut bad, &format!("{held}, {union}, {third} beside {first}, one set, the name changed later"), w.eval("_.w"), &want);
                        bad
                    }));
                }
            }
        }
    }
    let n = cells(&mut bad, run);
    verdict(bad, n);
}

/// Every held form beside every other write: in one set, at three names (so
/// folded in more than one order), and each write committed alone; the name
/// changed later. Written from the start with the new value, it reads alike.
fn held_beside(test: &'static str, before: &'static str, held: &'static [&'static str], more: &'static [&'static [&'static str]]) {
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    for h in held {
        for m in more {
            run.push(Box::new(move || {
                let mut bad = Vec::new();
                let of = |s: u32, y: &str| {
                    let mut w = vec![format!("w: {{ s: {s} }}"), format!("w.{y}: {h}")];
                    w.extend(m.iter().map(|x| format!("w.{y}: {x}")));
                    w
                };
                let want = placed(test, before, &of(30, "y"), "apart").0.eval("_.w.y");
                if want.contains("e: _") || !want.contains("30") {
                    bad.push(format!("{h}, {m:?}: written from the start it reads {want}"));
                }
                for (y, how) in [("y", "one set"), ("y1", "one set"), ("y2", "one set"), ("y", "apart")] {
                    for s in [20, 22] {
                        let (w, refused) = placed(test, before, &of(s, y), how);
                        bad.extend(refused);
                        w.pin("w.s: 30");
                        w.commit_pin();
                        check(&mut bad, &format!("{h}, {m:?} at w.{y}, {how}, {s} changed later"), w.eval(&format!("_.w.{y}")), &want);
                    }
                }
                bad
            }));
        }
    }
    let n = cells(&mut bad, run) * 8;
    verdict(bad, n);
}

const BESIDE: &[&[&str]] = &[
    &["{ q: 1 }"], &["{ q: s }"], &["{ m: 0 } | { m: 1 }"], &["{ m: s } | { m: 1 }", "{ q: s }"], &["{ q: s } & { r: 1 }", "{ r: _ }"], &["{ ...{ q: s } }"],
];

/// A closed record that reads a name keeps its fields when another write of
/// the set meets it before the record its name is in.
#[test]
fn r17_a_closed_record_keeps_its_fields() {
    held_beside(
        "r17",
        "s: 1\ng: { e: s }",
        &[
            "{{ e: s, q: _, m: _, r: _ }}", "{{ e: s, z: s, k: 1, q: _, m: _, r: _ }}", "{{ a: s, e: a, q: _, m: _, r: _ }}", "{{ e: [s, _], q: _, m: _, r: _ }}",
            "{{ ...{ e: s }, q: _, m: _, r: _ }}", "{{ d: {{ e: s, z: _ }}, q: _, m: _, r: _ }}", "{{ e: s, q: _, m: _, r: _ }} & {{ e: _, q: _, m: _, r: _ }}",
            "{{ e: ^.s, q: _, m: _, r: _ }}",
        ],
        BESIDE,
    );
}

/// `^.s` follows the record above as `s` does.
#[test]
fn r18_a_name_read_from_above_follows() {
    held_beside(
        "r18",
        "s: 1",
        &[
            "{ e: ^.s }", "{ e: ^.s } & { k: 1 }", "{ e: ^.s + 0 }", "{ d: { e: ^^.s } }", "{ d: { e: ^^.s } & { k: 1 } }", "{ ...{ e: ^^.s } }", "{ a: ^.s, e: a }",
            "{ e: [^.s, 1] }",
        ],
        BESIDE,
    );
}

/// What a closed record declares stays declared through a meet, also as `_`:
/// a later write of it is taken, one of what it does not declare refused.
#[test]
fn r19_a_declared_field_stays_declared() {
    let mut bad = Vec::new();
    let mut n = 0;
    for held in ["{{ e: s, q: _, m: _ }}", "{{ e: 5, q: _, m: _ }}", "{{ q: _, m: _ }}"] {
        for how in ["one set", "apart"] {
            let three = ["w: { s: 3 }".to_string(), format!("w.y: {held}"), "w.y: { q: 1 }".to_string()];
            let (w, refused) = placed("r19", "s: 1", &three, how);
            bad.extend(refused);
            let got = w.eval("_.w.y");
            if !got.contains("m: _") {
                bad.push(format!("{held}, {how}: `m` is gone: {got}"));
            }
            let (w, refused) = placed("r19", "s: 1", &[&three[..], &["w.y: { m: 7 }".to_string()][..]].concat(), how);
            bad.extend(refused);
            let got = w.eval("_.w.y");
            if !got.contains("m: 7") {
                bad.push(format!("{held}, {how}, then `m: 7`: {got}"));
            }
            let (_, refused) = placed("r19", "s: 1", &[&three[..], &["w.y: { x: 7 }".to_string()][..]].concat(), how);
            if refused.is_empty() {
                bad.push(format!("{held}, {how}, then `x: 7`: taken"));
            }
            n += 3;
        }
    }
    verdict(bad, n);
}

/// A closed record beside another write keeps a field that does an effect;
/// the effect is done when it is committed, once, and not again when read.
#[test]
fn r20_an_effect_in_a_closed_record_is_done_once() {
    let mut bad = Vec::new();
    let mut n = 0;
    for more in ["{ q: 1 }", "{ q: s }", "{ ...{ q: s } }"] {
        for how in ["one set", "apart"] {
            for s in [21, 22, 23, 24] {
                n += 1;
                let label = format!("{more}, {how}, {s}");
                let three = [format!("w: {{ s: {s} }}"), "w.y: {{ e: s, a: h s, q: _ }}".to_string(), format!("w.y: {more}")];
                let (w, refused) = placed("r20", "h: (x -> ~%Io./append_file (\"a.log\", \"x\"))", &three, how);
                bad.extend(refused);
                for _ in 0..2 {
                    let got = squash(&w.oo(&["eval", "_.w.y"]).0);
                    if !got.contains(&format!("e: {s}")) || !got.contains("a: #true") {
                        bad.push(format!("{label}: a field is gone: {got}"));
                    }
                }
                let done = fs::read_to_string(w.ws.join("a.log")).unwrap_or_default().len();
                if done != 1 {
                    bad.push(format!("{label}: the effect done {done} times"));
                }
            }
        }
    }
    verdict(bad, n);
}

/// A committed closed record met by another write keeps every field as its
/// definition; written again, it adds nothing.
#[test]
fn r21_a_committed_closed_record_keeps_its_definitions() {
    let mut bad = Vec::new();
    let mut n = 0;
    for held in ["{{ a: p, b: q }}", "{{ a: p, b: 5 }}", "{{ a: ^^.p, b: p }}", "{{ a: _.p, b: { d: q } }}", "{{ a: [p], b: q }}", "{{ a: p, b: _ }}"] {
        for more in ["{ a: _ }", "{ b: _ }", "{{ a: _, b: _ }}", "{ ...{ b: _ } }"] {
            n += 1;
            let label = format!("{held}, {more}");
            let two = [format!("s: {{ k: {held} }}"), format!("s: {{ k: {more} }}")];
            let (w, refused) = placed("r21", "p: \"z\"\nq: ~%Env./get \"HOME\"", &two, "apart");
            bad.extend(refused);
            let root = w.root();
            let (out, rc) = w.evolve(&two[0]);
            if rc != 0 {
                bad.push(format!("{label}: the first write again is refused: {out}"));
            }
            w.commit();
            if w.root() != root {
                bad.push(format!("{label}: the first write again moves the root"));
            }
            w.pin("p: \"y\"");
            w.commit_pin();
            let got = squash(&w.oo(&["eval", "_.s.k"]).0);
            if !got.contains("\"y\"") || !got.contains("b: ") {
                bad.push(format!("{label}: `p` changed later: {got}"));
            }
        }
    }
    verdict(bad, n);
}

/// A closed record that declares less than the one held is not held already:
/// it refuses what it does not declare, as it does the other way round.
#[test]
fn g8_a_closed_record_that_declares_less_is_refused() {
    let mut bad = Vec::new();
    let mut n = 0;
    for (one, two) in [("{{ a: p, b: 5 }}", "{{ a: p }}"), ("{{ a: p, b: q }}", "{{ b: q }}"), ("{{ a: ^^.p, b: [p] }}", "{{ a: ^^.p }}")] {
        for (x, y) in [(one, two), (two, one)] {
            for how in ["one set", "apart"] {
                for between in ["", "{ a: _ }", "{ b: _ }"] {
                    // The one that declares less refuses `b` itself.
                    if between == "{ b: _ }" && x == two || between == "{ a: _ }" && one.starts_with("{{ a: p, b: q") {
                        continue;
                    }
                    n += 1;
                    let mut w = vec![format!("s: {{ k: {x} }}"), format!("s: {{ k: {y} }}")];
                    if !between.is_empty() {
                        w.insert(1, format!("s: {{ k: {between} }}"));
                    }
                    let (_, refused) = placed("g8", "p: 1\nq: 2", &w, how);
                    if refused.is_empty() {
                        bad.push(format!("{x} then {between} then {y}, {how}: taken"));
                    }
                }
            }
        }
    }
    verdict(bad, n);
}

/// `x` with `r` for `$`; the number takes the place of every name.
fn named(x: &str, r: &str) -> String {
    let x = x.replace('$', r);
    if r == "30" { x.replace("^^.s", r).replace("^.s", r) } else { x }
}

/// Writes of `w.y`, `$` in them a reading of `w.s`: in one set with four
/// values (the order the set is folded in is by what is written), at two
/// names, after `w` in a file of its own, and each committed alone; `w.s` changed to 30 later. It reads what
/// the same writes read with 30 written in the place of each name.
fn as_with_the_number(test: &'static str, outer: &'static str, sets: &'static [&'static [&'static str]], readings: &'static [&'static str]) {
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    for set in sets {
        for r in readings {
            run.push(Box::new(move || {
                let mut bad = Vec::new();
                let of = |v: u32, y: &str, r: &str| {
                    let mut w = vec![format!("w: {{ s: {v} }}")];
                    w.extend(set.iter().map(|x| format!("w.{y}: {}", named(x, r))));
                    w
                };
                let read = |w: &Ws, y: &str| squash(&w.oo(&["eval", &format!("_.w.{y}")]).0);
                let (w, refused) = placed(test, outer, &of(30, "y", "30"), "apart");
                bad.extend(refused);
                let want = read(&w, "y");
                if !want.contains("30") {
                    bad.push(format!("{set:?}: with the number it reads {want}"));
                }
                for (y, how, v) in
                    [("y", "one set", 20), ("y", "one set", 21), ("y", "one set", 22), ("y", "one set", 23), ("y1", "one set", 24), ("y", "apart", 25), ("y", "after w", 20), ("y", "after w", 27)]
                {
                    let mut writes = of(v, y, r);
                    if how == "after w" {
                        // `w` in a file of its own, the rest in one.
                        let rest = writes.split_off(1).join("\n");
                        writes.push(rest);
                    }
                    let (w, refused) = placed(test, outer, &writes, how);
                    bad.extend(refused);
                    w.pin("w.s: 30");
                    w.commit_pin();
                    check(&mut bad, &format!("{set:?}, `$` is {r}, at w.{y}, {how}, {v} changed later"), read(&w, y), &want);
                }
                bad
            }));
        }
    }
    let n = cells(&mut bad, run) * 8;
    verdict(bad, n);
}

/// A name read from above beside a closed record, on either side of it.
#[test]
fn r22_a_name_read_from_above_beside_a_closed_record() {
    as_with_the_number(
        "r22",
        "s: 1",
        &[
            &["{ e: $ }", "{{ q: $, e: _ }}"],
            &["{{ e: $, q: _ }} & { q: _ }", "{ q: 1 }"],
            &["{{ e: $, q: _, m: _ }} & { q: _ }", "{ q: @int }"],
            &["{{ e: $, q: _, m: _ }}", "{ q: s }", "{ m: $ }"],
            &["{{ e: [$, 1], q: _, m: _ }}", "{ q: s }", "{ m: $ }"],
            &["{{ e: $, q: _ }} | {{ e: $, q: _, k: 1 }}", "{ q: 1 }"],
            &["{ e: ($, 1) }", "{{ q: s, e: _ }}"],
            &["{ e: $ | #no }", "{{ q: 1, e: _ }}"],
            &["{{ e: $, q: @int }}", "{{ q: s, e: _ }}"],
        ],
        &["s", "^.s", "_.w.s", "^.s + 0"],
    );
}

/// A private field, a type or a rule of a record stays with the fields that
/// read it: beside a union, and as a `&` of its own beside another write.
#[test]
fn r23_a_field_of_another_axis_stays_with_its_record() {
    as_with_the_number(
        "r23",
        "s: 1",
        &[
            &["{ ~a: 7, e: a, k: $ }", "{ m: 0 } | { m: 1 }"],
            &["{ ~a: $, e: a }", "{ m: 0 } | { m: 1 }"],
            &["{ @A: $, e: @A }", "{ m: 0 } | { m: 1 }"],
            &["{ ~g: (x -> x), e: g ($) }", "{ m: 0 } | { m: 1 }"],
            &["{ ~a: { b: $ }, e: a.b }", "{ m: 0 } | { m: $ }"],
            &["{ m: 0 } | { m: 1 }", "{ ...{ q: $ } }", "{ ~g: (x -> x + 0), e: g ($) }"],
            &["{{ ~a: $, e: a, m: _ }}", "{ m: 0 } | { m: 1 }"],
            &["{ d: { ~a: 7, e: a }, k: $ }", "{ m: 0 } | { m: 1 }"],
            &["{ ~a: $ & @int, e: a }", "{ q: 1 }"],
            &["{ @A: $ & @int, e: @A }", "{ q: 1 }"],
            &["{{ ~a: $ & @int, e: a, q: _ }}", "{ q: s }"],
        ],
        &["s", "_.w.s", "s + 0"],
    );
}

/// `x & _` is x: a field another write leaves open is not worked out.
#[test]
fn r24_a_field_left_open_by_another_write_follows() {
    as_with_the_number(
        "r24",
        "s: 1",
        &[
            &["{ q: $ }", "{ q: _ }", "{ e: $ }"],
            &["{ q: $ }", "{ q: _ }", "{ e: [$, 1] }"],
            &["{ q: $ }", "{ m: 1 } & { q: _ }"],
            &["{ q: $ } & { m: 1 }", "{ q: _ }"],
            &["{{ e: $, q: _ }}", "{ e: _ }", "{ q: $ }"],
            &["{ e: $ }", "{ e: _ }", "{ q: $ & @int }"],
            &["{ e: $ }", "{ e: _, q: 1 }", "{ m: 0 } | { m: 1 }"],
        ],
        &["s", "^.s", "_.w.s", "s + 0"],
    );
}

/// A record held field by field (two writes, or a `&`), and a type or a
/// constraint for one of its fields written later.
#[test]
fn r25_a_type_written_later_does_not_fix_the_value() {
    as_with_the_number(
        "r25",
        "s: 1",
        &[
            &["{ q: $ }", "{ m: 1 }", "{ q: @int }"],
            &["{ q: $ } & { m: 1 }", "{ q: @int }"],
            &["{ q: $, m: @int }", "{ m: 1 }", "{ q: @N }"],
            &["{ q: $ } & { m: $ }", "{ q: @int }", "{ m: @int }"],
            &["{ d: { q: $ } }", "{ d: { m: 1 } }", "{ d: { q: @int } }"],
            &["{ q: $ }", "{ m: 1 }", "{ q: @int, m: @int }", "{ e: $ }"],
            &["{{ q: $, m: _ }}", "{ m: 1 }", "{ q: @int }"],
            &["{ q: [$, 1] }", "{ m: 1 }", "{ q: [@int, 1] }"],
            &["{ q: 1 | $ }", "{ m: 1 }", "{ q: @int }"],
        ],
        &["s", "_.w.s", "s + 0"],
    );
}

/// Three records as written, one of them reading from above: none of them is
/// met with another before the record they are written in is there.
#[test]
fn r26_three_records_as_written_one_reading_from_above() {
    as_with_the_number(
        "r26",
        "zz: 1",
        &[
            &["{ p: $, e: p }", "{ e: ^.s }", "{ e: @int }"],
            &["{ p: $, e: p }", "{ e: $ }", "{ d: ^.s }"],
            &["{ p: ^.s, e: p }", "{ e: $ }", "{ d: $ }"],
            &["{ p: $, m: 1 }", "{ m: ^.s | 1 }", "{ p: @int }"],
            &["{{ p: $, e: _, m: _ }}", "{ m: ^.s }", "{ e: 1 | $ }"],
            &["{{ p: $, e: _ }}", "{ e: ^.s }", "{ e: _ }"],
            &["{{ e: {{ z: ^^.s }}, q: _ }}", "{ q: $ }", "{ e: _ }"],
            &["{ e: {{ z: ^^.s }} }", "{{ e: _, q: $ }}"],
        ],
        &["s", "_.w.s", "s + 0"],
    );
}
