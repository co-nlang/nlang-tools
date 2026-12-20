// Q-177 probe: a function in a record does not refuse a later reader.
// Inbox I-126 (Q-092's close, 2026-10-19; narrowed by the v0.173.0 inventory).
//
// SPEC_10 §2.3.1, the Q-105 clause: a record read back is the node it was
// written as, and a later write is a meet on that node; written as one file,
// as two evolves or as two commits, in any grouping, the reading is the same
// and what is left in the root does not depend on the grouping. The Q-092
// clause refuses only an answer that does not print back as what it reads
// (one an older engine stored; two writes that read nothing meeting into a
// value with a framed function — a function a call made, whose frame binds the
// call's names).
//
// v0.176.0: `c: { b: 2, f: (y -> y + 1) }` committed, then `c: { d: c.b + 1 }`
// is refused at evolve, `#conflict at c`. The same two writes as one file, or
// evolved twice and committed once, are taken and read `3`, one root. The
// committed record holds `f` as an answer, an arrow whose closure frame
// captured nothing (`%closure: { 0: {} }`); it was judged "a function a call
// made", and the printer writes an arrow value in its inner form, so the meet
// judged it "does not print back". Every kind of arrow does it — a tuple
// parameter, `x @int`, `x @{ 4.. }`, a `/f` rule, an arrow that returns one —
// and so does every reader: dotted, a call, a list, a name at the root, three
// commits. Three writes `c: { b: 2 }`, `c: { f: … }`, `c: { d: c.b + 1 }` are
// refused even in one file.
//
// r1 — each shape written three ways (one file; each evolved, one commit; each
//      committed): every step rc 0, the reading wanted, one root.
// r2 — a store v0.93.0 wrote (`tests/fixtures/v093_dotted_functions_repo`):
//      `api` and `s` hold only arrows from a literal; a later reader of each
//      is taken and reads.
// g1 — the other half, three ways as in r1, already one root on v0.176.0:
//      a plain record, a later constant or function, a function at the root,
//      one level down, in a list, reading its node (D120), `^`, a table, a
//      builtin, functions a call made (stored as their recipe), deeper
//      coordinates, a spread of it, the function written after the reader.
// g2 — collisions: a value written twice is refused at its key; two arrows at
//      one key meet to bottom as they did; the same arrow again commits
//      nothing (rc 1, `already in HEAD`); in the v0.93.0 store, `r` holds a
//      call's function (its frame
//      binds `x`) and a later reader of it is still refused; an arrow that
//      does an effect, written later, is refused or reads and roots as
//      written at once — never a third answer.
// g3 — roots of single writes do not move.
// g4 — cost: the later reader, against the same writes evolved twice and
//      committed once, within a factor.
//
// Not here: that an arrow that does an effect (`f: (y -> ~%Env.get "HOME")`)
// be taken — the reference still refuses it: read back from the store it
// carries `%effect` fields at each layer that a fresh arrow does not (Inbox
// I-383). g2 asks only that it never be taken with another reading or root.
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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("fn-later-reader-{tag}"));
        let root = scratch.path().to_path_buf();
        let ws = root.join("ws");
        fs::create_dir_all(&ws).unwrap();
        Ws { _scratch: scratch, root, ws }
    }

    /// Run `oo` capped at 3 GB, killed after 120 s: (output, rc, seconds).
    fn oo(&self, args: &[&str]) -> (String, i32, f64) {
        let out_path = self.root.join("out.txt");
        let out = fs::File::create(&out_path).expect("output file");
        let err = out.try_clone().expect("output file");
        let start = Instant::now();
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
        loop {
            if child.try_wait().expect("wait").is_some() {
                break;
            }
            if start.elapsed() > Duration::from_secs(120) {
                let _ = child.kill();
                let _ = child.wait();
                return ("DID NOT RETURN".into(), -1, start.elapsed().as_secs_f64());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let status = child.wait().expect("wait");
        let secs = start.elapsed().as_secs_f64();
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
        let (o, rc, _) = self.oo(&["eval", "--", q]);
        if rc != 0 {
            return format!("rc {rc}: {}", short(&squash(&o)));
        }
        short(&squash(&o))
    }

    fn evolve(&self, src: &str) -> (String, i32, f64) {
        fs::write(self.ws.join("f.n"), format!("{src}\n")).unwrap();
        self.oo(&["evolve", "f.n"])
    }

    fn commit(&self) -> (String, i32, f64) {
        self.oo(&["commit", "-m", "c"])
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

/// A bottom reduced to its kind and cause when it is the whole answer;
/// anything else cut to 60 bytes.
fn short(got: &str) -> String {
    for cause in ["#conflict", "#no_matching_branch", "#fuel_exhausted", "#max_depth_exceeded"] {
        if (got.starts_with("_|_") || got.starts_with("#blur")) && !got.contains(" | ") && got.contains(cause) {
            return format!("{} {cause}", got.split_whitespace().next().unwrap_or(""));
        }
    }
    got.chars().take(60).collect()
}

fn print() -> bool {
    std::env::var_os("Q177_PRINT").is_some()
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

/// The writes grouped one way: `one` (one file), `ev` (each evolved, one
/// commit), `com` (each evolved and committed). Returns the rc of each step,
/// the first refusal's `#conflict at …`, the readings and the root.
fn grouped(tag: &str, way: &str, writes: &[&str], qs: &[&str]) -> (String, String, String) {
    let w = Ws::new(tag);
    let mut steps = String::new();
    let mut said = String::new();
    let mut note = |o: &str, rc: i32| {
        if rc != 0 && said.is_empty() {
            said = o.split_whitespace().skip_while(|t| *t != "#conflict").take(3).collect::<Vec<_>>().join(" ");
            if said.is_empty() {
                said = short(&squash(o));
            }
        }
    };
    match way {
        "one" => {
            let (o, rc, _) = w.evolve(&writes.join("\n"));
            note(&o, rc);
            let (_, cr, _) = w.commit();
            steps = format!("e{rc}c{cr}");
        }
        "ev" => {
            for src in writes {
                let (o, rc, _) = w.evolve(src);
                note(&o, rc);
                steps.push_str(&format!("e{rc}"));
            }
            let (_, cr, _) = w.commit();
            steps.push_str(&format!("c{cr}"));
        }
        _ => {
            for src in writes {
                let (o, rc, _) = w.evolve(src);
                note(&o, rc);
                let (_, cr, _) = w.commit();
                steps.push_str(&format!("e{rc}c{cr}"));
            }
        }
    }
    let reads = qs.iter().map(|q| w.read(q)).collect::<Vec<_>>().join(" ; ");
    let steps = if said.is_empty() { steps } else { format!("{steps} [{said}]") };
    (steps, reads, w.root_tail())
}

/// One shape, three ways: each way's steps all rc 0 and its readings `want`;
/// and the three roots are one.
fn three_ways(bad: &mut Vec<String>, label: &str, writes: &[&str], qs: &[&str], want: &str) {
    let ways = ["one", "ev", "com"];
    let got: Vec<(String, String, String)> = ways.iter().map(|w| grouped(label, w, writes, qs)).collect();
    for (way, (steps, reads, _)) in ways.iter().zip(&got) {
        let ok = steps.chars().filter(|c| c.is_ascii_digit()).all(|c| c == '0');
        let want_steps = if ok { steps.clone() } else { "every step rc 0".into() };
        check(bad, &format!("{label} [{way}]"), format!("{steps} | {reads}"), &format!("{want_steps} | {want}"));
    }
    let roots = got.iter().map(|g| g.2.clone()).collect::<Vec<_>>();
    check(bad, &format!("{label} [roots one ev com]"), roots.join(" "), &[roots[0].clone(), roots[0].clone(), roots[0].clone()].join(" "));
}

const F: &str = "(y -> y + 1)";

#[test]
fn r1_written_later_as_written_at_once() {
    let mut bad = Vec::new();
    let rec = format!("c: {{ b: 2, f: {F} }}");
    let cells: Vec<(&str, Vec<String>, Vec<&str>, &str)> = vec![
        ("a reader of a sibling", vec![rec.clone(), "c: { d: c.b + 1 }".into()], vec!["_.c.d", "_.c.f 1"], "3 ; 2"),
        ("dotted", vec![rec.clone(), "c.d: c.b + 1".into()], vec!["_.c.d", "_.c.f 1"], "3 ; 2"),
        ("the reader applies the function", vec![rec.clone(), "c: { d: c.f 5 }".into()], vec!["_.c.d"], "6"),
        ("a configuration", vec!["cfg: { port: 80, url: (p -> p + 1) }".into(), "cfg: { next: cfg.port + 1 }".into()], vec!["_.cfg.next", "_.cfg.url 1"], "81 ; 2"),
        ("a reader of a name at the root", vec![format!("n: 5\n{rec}"), "c: { d: n + 1 }".into()], vec!["_.c.d"], "6"),
        ("two functions", vec![format!("c: {{ b: 2, f: {F}, g: (z -> z) }}"), "c: { d: c.b + 1 }".into()], vec!["_.c.d", "_.c.g 4"], "3 ; 4"),
        ("a reader and a constant", vec![rec.clone(), "c: { d: c.b + 1, e: 1 }".into()], vec!["_.c.d", "_.c.e"], "3 ; 1"),
        ("a tuple parameter", vec!["c: { b: 2, f: ((x, y) -> x + y) }".into(), "c: { d: c.b + 1 }".into()], vec!["_.c.d", "_.c.f (1, 2)"], "3 ; 3"),
        ("`x @int`", vec!["c: { b: 2, f: (x @int -> x + 1) }".into(), "c: { d: c.b + 1 }".into()], vec!["_.c.d", "_.c.f 1"], "3 ; 2"),
        ("`x @{ 4.. }`", vec!["c: { b: 2, f: (x @{ 4.. } -> x) }".into(), "c: { d: c.b + 1 }".into()], vec!["_.c.d", "_.c.f 5"], "3 ; 5"),
        ("a `/f` rule", vec![format!("c: {{ b: 2, /f: {F} }}"), "c: { d: c.b + 1 }".into()], vec!["_.c.d", "_.c./f 1"], "3 ; 2"),
        ("an arrow returning an arrow", vec!["c: { b: 2, f: (x -> (y -> x + y)) }".into(), "c: { d: c.b + 1 }".into()], vec!["_.c.d", "(_.c.f 1) 2"], "3 ; 3"),
        ("an arrow reading a root name", vec!["n: 7\nc: { b: 2, f: (y -> y + n) }".into(), "c: { d: c.b + 1 }".into()], vec!["_.c.d", "_.c.f 1"], "3 ; 8"),
        ("the reader is a call", vec![rec.clone(), "c: { d: c.f c.b }".into()], vec!["_.c.d"], "3"),
        ("the reader in a list", vec![rec.clone(), "c: { l: [c.b] }".into()], vec!["_.c.l.0"], "2"),
        ("the reader reads bottom (the writer's own, D56)", vec![rec.clone(), "c: { d: c.b & 5 }".into()], vec!["_.c.d"], "_|_ #conflict"),
        ("three writes: the function, a reader, a reader of it", vec![rec.clone(), "c: { d: c.b + 1 }".into(), "c: { e: c.d + 1 }".into()], vec!["_.c.e"], "4"),
        ("three writes: a record, the function, a reader", vec!["c: { b: 2 }".into(), format!("c: {{ f: {F} }}"), "c: { d: c.b + 1 }".into()], vec!["_.c.d", "_.c.f 1"], "3 ; 2"),
    ];
    for (label, writes, qs, want) in &cells {
        let ws: Vec<&str> = writes.iter().map(|s| s.as_str()).collect();
        three_ways(&mut bad, label, &ws, qs, want);
    }
    report(bad, cells.len() * 4);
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

/// A workspace holding the store v0.93.0 wrote.
/// AMENDED 2026-12-18 for Q-185 (ruling 8): migrated first; a write into a store declaring less than
/// encoding 12 is refused by name until `oo migrate`.
fn v093(tag: &str) -> Ws {
    let w = Ws::new(tag);
    copy_dir(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v093_dotted_functions_repo/oo_dir"), &w.ws.join(".oo"));
    let (o, rc, _) = w.oo(&["migrate", "--grant", "migrate"]);
    assert_eq!(rc, 0, "migrate: {o}");
    w
}

#[test]
fn r2_a_store_v0_93_0_wrote_takes_a_later_reader() {
    let mut bad = Vec::new();
    let cells: &[(&str, &[&str], &str)] = &[
        ("api: { d: n + 1 }", &["_.api.d", "_.api.f 1", "_.api.g 4"], "e0/c0 | 6 ; 2 ; 4"),
        ("api: { d: api.f n }", &["_.api.d"], "e0/c0 | 6"),
        ("api.d: n + 1", &["_.api.d"], "e0/c0 | 6"),
        ("s: { y: s.k + 1 }", &["_.s.y", "_.s.w 3"], "e0/c0 | 2 ; 3"),
    ];
    for (i, (src, qs, want)) in cells.iter().enumerate() {
        let w = v093(&format!("r2-{i}"));
        let (_, er, _) = w.evolve(src);
        let (_, cr, _) = w.commit();
        let reads = qs.iter().map(|q| w.read(q)).collect::<Vec<_>>().join(" ; ");
        check(&mut bad, src, format!("e{er}/c{cr} | {reads}"), want);
    }
    report(bad, cells.len());
}

#[test]
fn g1_the_other_half_one_root_as_before() {
    let mut bad = Vec::new();
    let rec = format!("c: {{ b: 2, f: {F} }}");
    let cells: Vec<(&str, Vec<String>, Vec<&str>, &str)> = vec![
        ("a plain record", vec!["c: { b: 2 }".into(), "c: { d: c.b + 1 }".into()], vec!["_.c.d"], "3"),
        ("a later constant", vec![rec.clone(), "c: { d: 3 }".into()], vec!["_.c.d", "_.c.f 1"], "3 ; 2"),
        ("a later function", vec![rec.clone(), "c: { g: (y -> y * 2) }".into()], vec!["_.c.g 3", "_.c.f 3"], "6 ; 4"),
        ("the reader elsewhere", vec![rec.clone(), "e: c.b + 1".into()], vec!["_.e"], "3"),
        ("the function at the root", vec![format!("f: {F}\nc: {{ b: 2 }}"), "c: { d: c.b + 1 }".into()], vec!["_.c.d"], "3"),
        ("the function one record down", vec![format!("c: {{ b: 2, g: {{ f: {F} }} }}"), "c: { d: c.b + 1 }".into()], vec!["_.c.d", "_.c.g.f 1"], "3 ; 2"),
        ("the function in a list", vec![format!("c: {{ b: 2, l: [{F}] }}"), "c: { d: c.b + 1 }".into()], vec!["_.c.d", "_.c.l.0 1"], "3 ; 2"),
        ("the function reads its node (D120)", vec!["c: { b: 2, f: (y -> y + b) }".into(), "c: { d: c.b + 1 }".into()], vec!["_.c.d", "_.c.f 1"], "3 ; 3"),
        ("the function reads `^`", vec!["c: { b: 2, f: (y -> ^.b) }".into(), "c: { d: c.b + 1 }".into()], vec!["_.c.d", "_.c.f 1"], "3 ; 2"),
        ("a table", vec!["c: { b: 2, t: { @{ 1 }: #one, _: #other } }".into(), "c: { d: c.b + 1 }".into()], vec!["_.c.d", "_.c.t 1"], "3 ; #one"),
        ("a builtin held", vec!["c: { b: 2, f: ~%List./len }".into(), "c: { d: c.b + 1 }".into()], vec!["_.c.d", "_.c.f [1, 2]"], "3 ; 2"),
        ("a call's function binding its argument", vec!["g: (x -> { b: x, f: (y -> y + x) })\nc: g 2".into(), "c: { d: c.b + 1 }".into()], vec!["_.c.d", "_.c.f 1"], "3 ; 3"),
        ("a call's function binding nothing", vec!["g: (x -> { b: x, f: (y -> y + 1) })\nc: g 2".into(), "c: { d: c.b + 1 }".into()], vec!["_.c.d", "_.c.f 1"], "3 ; 2"),
        ("the record one level down", vec![format!("s: {{ c: {{ b: 2, f: {F} }} }}"), "s: { c: { d: s.c.b + 1 } }".into()], vec!["_.s.c.d", "_.s.c.f 1"], "3 ; 2"),
        ("dotted one level down", vec![format!("s: {{ c: {{ b: 2, f: {F} }} }}"), "s.c.d: s.c.b + 1".into()], vec!["_.s.c.d"], "3"),
        ("a spread of it", vec![rec.clone(), "e: { ...c, d: 1 }".into()], vec!["_.e.b", "_.e.f 1"], "2 ; 2"),
        ("the function written after the reader", vec!["c: { b: 2, d: c.b + 1 }".into(), format!("c: {{ f: {F} }}")], vec!["_.c.d", "_.c.f 1"], "3 ; 2"),
    ];
    for (label, writes, qs, want) in &cells {
        let ws: Vec<&str> = writes.iter().map(|s| s.as_str()).collect();
        three_ways(&mut bad, label, &ws, qs, want);
    }
    report(bad, cells.len() * 4);
}

#[test]
fn g2_collisions_as_they_were() {
    let mut bad = Vec::new();
    let rec = format!("c: {{ b: 2, f: {F} }}");
    let cells: Vec<(&str, Vec<String>, Vec<&str>, &str, &str)> = vec![
        ("a value written twice", vec![rec.clone(), "c: { b: 3 }".into()], vec!["_.c.b"], "e1c1 [#conflict at c.b] | _", "e0c0e1c1 [#conflict at c.b] | 2"),
        ("two arrows at one key", vec![rec.clone(), "c: { f: (y -> y + 2) }".into()], vec!["_.c.f 1"], "e0c0 | _|_ #conflict", "e0c0e0c0 | _|_ #conflict"),
        ("the same arrow again", vec![rec.clone(), format!("c: {{ f: {F} }}")], vec!["_.c.f 1"], "e0c0 | 2", "e0c0e0c1 | 2"),
    ];
    for (label, writes, qs, want_one, want_com) in &cells {
        let ws: Vec<&str> = writes.iter().map(|s| s.as_str()).collect();
        let (s1, r1, _) = grouped(label, "one", &ws, qs);
        let (s3, r3, _) = grouped(label, "com", &ws, qs);
        check(&mut bad, &format!("{label} [one]"), format!("{s1} | {r1}"), want_one);
        check(&mut bad, &format!("{label} [com]"), format!("{s3} | {r3}"), want_com);
    }
    for src in ["r: { y: k }", "r.y: k", "r: { y: r.k + 1 }"] {
        let w = v093("g2-r");
        let (o, er, _) = w.evolve(src);
        let named = o.contains("#conflict at r");
        check(&mut bad, &format!("v0.93.0 store, `r` holds a call's function: {src}"), format!("e{er} names r: {named} | {}", w.read("_.r.z 2")), "e0 names r: false | 3"); // AMENDED 2026-12-18 for Q-185 (ruling 4): written down, so taken
    }
    // An arrow that does an effect (I-383): refused, or as written at once.
    let eff: &[&str] = &["c: { b: 2, f: (y -> ~%Env.get \"HOME\") }", "c: { d: c.b + 1 }"];
    let (s1, r1, t1) = grouped("eff", "one", eff, &["_.c.d"]);
    let (s3, r3, t3) = grouped("eff", "com", eff, &["_.c.d"]);
    let refused = s3.starts_with("e0c0e1");
    let same = s3 == "e0c0e0c0" && r3 == r1 && t3 == t1;
    let got = format!("one {s1} | {r1} {t1} ; com {s3} | {r3} {t3}");
    if print() {
        println!("an arrow that does an effect\t{got}");
    }
    if !(s1 == "e0c0" && (refused || same)) {
        bad.push(format!("an arrow that does an effect: want one e0c0, and com refused or as one\n      got:  {got}"));
    }
    report(bad, cells.len() * 2 + 3 + 1);
}

#[test]
fn g3_roots_of_single_writes_do_not_move() {
    let mut bad = Vec::new();
    let cells: &[(&str, &str)] = &[
        ("c: { b: 2, f: (y -> y + 1) }", "da243c14d2c2e759"),
        ("cfg: { port: 80, url: (p -> p + 1) }", "3598806b1ca5c44a"),
        ("c: { b: 2, f: ((x, y) -> x + y), p: (x @int -> x + 1), r: (x @{ 4.. } -> x), /s: (y -> y + 1) }", "7af04f2563b4c3ef"),
        ("g: (x -> { b: x, f: (y -> y + 1) })\nc: g 2", "cc9a50852b1985ac"),
        ("api.f: (x -> x + 1)\napi.g: (y -> y)", "7c2d488f4a12fe74"),
    ];
    for (i, (src, want)) in cells.iter().enumerate() {
        let w = Ws::new(&format!("g3-{i}"));
        let (_, er, _) = w.evolve(src);
        let (_, cr, _) = w.commit();
        check(&mut bad, src, format!("e{er}/c{cr} {}", w.root_tail()), &format!("e0/c0 {want}"));
    }
    report(bad, cells.len());
}

#[test]
fn g4_cost_against_two_evolves_and_one_commit() {
    let mut bad = Vec::new();
    for (label, first, later) in [
        (
            "one record, 1000 functions",
            format!("c: {{ b: 2, {} }}", (0..1000).map(|i| format!("f{i}: (y -> y + {i})")).collect::<Vec<_>>().join(", ")),
            "c: { d: c.b + 1 }".to_string(),
        ),
        (
            "200 records each holding a function",
            (0..200).map(|i| format!("r{i}: {{ b: {i}, f: (y -> y + 1) }}")).collect::<Vec<_>>().join("\n"),
            (0..200).map(|i| format!("r{i}: {{ d: r{i}.b + 1 }}")).collect::<Vec<_>>().join("\n"),
        ),
    ] {
        let a = Ws::new("g4-ev");
        let (_, _, t1) = a.evolve(&first);
        let (_, _, t2) = a.evolve(&later);
        let (_, _, t3) = a.commit();
        let ev = t1 + t2 + t3;
        let b = Ws::new("g4-com");
        let mut rcs = String::new();
        let mut com = 0.0;
        for src in [&first, &later] {
            let (_, er, te) = b.evolve(src);
            let (_, cr, tc) = b.commit();
            rcs.push_str(&format!("e{er}c{cr}"));
            com += te + tc;
        }
        let ok = rcs == "e0c0e0c0" && com < 4.0 * ev + 1.0;
        let got = format!("{rcs} {com:.2}s against {ev:.2}s");
        if print() {
            println!("{label}\t{got}");
        }
        if !ok {
            bad.push(format!("{label}: want every step rc 0, under 4x + 1 s\n      got:  {got}"));
        }
    }
    report(bad, 2);
}
