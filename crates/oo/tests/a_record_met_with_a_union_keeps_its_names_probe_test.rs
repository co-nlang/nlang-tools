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
