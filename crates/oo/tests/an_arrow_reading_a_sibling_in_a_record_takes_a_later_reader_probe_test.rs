// Q-181 probe: an arrow that reads a sibling, held in a record, takes a later
// reader. Inbox I-387 (Q-180 recon, 2026-12-14).
//
// SPEC_10 §2.3.1, the Q-105 clause: written as one file, as two evolves or as
// two commits, in any grouping, the reading is the same and the root does not
// depend on the grouping.
//
// v0.180.0: `c: { b: 2, g: (s -> s + 1), f: (y -> g y) }` committed, then
// `c: { d: c.b + 1 }` is refused at evolve, `#conflict at c`; one file and two
// evolves take it, read `3`, one root. Any arrow whose frame binds a field of
// the record that holds it does it, pure or not: a sibling function, one that
// reads the environment, a sibling value read from the environment, two
// sibling functions, a sibling and a root function, the outer record's
// sibling, a sibling called twice, a sibling of two arguments, a sibling
// handed to a builtin; and so do a status before the reader's commit, the
// reader evolved twice, evolved again once in HEAD, another reader, a pin
// before it or in its session. Whether the committed record prints back
// (Q-177's third spelling) writes only arrows whose frames bind nothing; this
// arrow's frame binds `g`, so the record does not print back and holds a
// function with a frame (as a call's function would): refused.
//
// r1 — each shape written three ways (one file; each evolved, one commit;
//      each committed): every step rc 0, the reading wanted, one root.
// r2 — the other meets, on a sibling pure function and a sibling function
//      that reads the environment: a status before the reader's commit, the
//      reader evolved twice, evolved again once in HEAD, another reader, a
//      pin before it, a pin in its session, the landing meet under the Q-170
//      shadow: every step rc 0, the reading and the root of the same writes
//      in one file.
// r3 — the other half, three ways, already one root on v0.180.0: a sibling
//      value, the record's own field, a sibling record, a sibling list, a
//      sibling function that reads a sibling value, the same functions at the
//      root, a reader elsewhere, an unrelated write. Readings alike every way,
//      the root v0.180.0's.
// r4 — the label: an arrow that calls a sibling with an effect is labelled
//      with that effect, as the same arrow calling a root function is
//      (v0.180.0 labels it pure where the record is built, `#io` once
//      stored).
// g1 — collisions as they were (a value written twice is refused at its
//      key); a function a call made, written again once in HEAD, is taken
//      (its call frame stays: it is not one of these); a function a call
//      made beside an effect answer, then a reader, is refused as before (it
//      does not print back: SPEC_10 §2.3.1, the Q-092 clause); and neighbours not
//      this card (Inbox), each refused or as written at once, never a third
//      answer: the sibling pinned pure after the arrow, then a reader; `g` at
//      the root pinned pure, then a reader.
// g2 — roots of single writes do not move.
// g3 — cost: the later reader, against the same writes evolved twice and
//      committed once, within a factor.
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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("sibling-later-reader-{tag}"));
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
    std::env::var_os("Q181_PRINT").is_some()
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

/// One shape, three ways, where today's reading is not the point: every step
/// rc 0, the readings alike in every way, one root, and that root `root`.
fn three_ways_alike(bad: &mut Vec<String>, label: &str, writes: &[&str], qs: &[&str], root: &str) {
    let ways = ["one", "ev", "com"];
    let got: Vec<(String, String, String)> = ways.iter().map(|w| grouped(label, w, writes, qs)).collect();
    for (way, (steps, reads, _)) in ways.iter().zip(&got) {
        let ok = steps.chars().filter(|c| c.is_ascii_digit()).all(|c| c == '0');
        let want_steps = if ok { steps.clone() } else { "every step rc 0".into() };
        check(bad, &format!("{label} [{way}]"), format!("{steps} | {reads}"), &format!("{want_steps} | {}", got[0].1));
    }
    let roots = got.iter().map(|g| g.2.clone()).collect::<Vec<_>>();
    check(bad, &format!("{label} [roots one ev com]"), roots.join(" "), &[root, root, root].join(" "));
}

const GP: &str = "g: (s -> s + 1)";
const GE: &str = "g: (s -> ~%Env.get s)";
const GA: &str = "g: (s -> ~%Io./append_file (\"a.log\", s))";
const R: &str = "c: { d: c.b + 1 }";

fn rec(g: &str) -> String {
    format!("c: {{ b: 2, {g}, f: (y -> g y) }}")
}

#[test]
fn r1_written_later_as_written_at_once() {
    let mut bad = Vec::new();
    let p = rec(GP);
    let cells: Vec<(&str, Vec<String>, Vec<&str>, &str)> = vec![
        ("a sibling function", vec![p.clone(), R.into()], vec!["_.c.d", "_.c.f 1"], "3 ; 2"),
        ("a sibling that reads the environment", vec![rec(GE), R.into()], vec!["_.c.d"], "3"),
        ("a sibling that writes a file", vec![rec(GA), R.into()], vec!["_.c.d"], "3"),
        ("a sibling value read from the environment", vec!["c: { b: 2, k: ~%Env.get \"HOME\", f: (y -> k) }".into(), R.into()], vec!["_.c.d"], "3"), // AMENDED 2026-12-18 for Q-185 (ruling 6): a field read carries its own effect
        ("two sibling functions", vec!["c: { b: 2, h: (s -> s * 2), g: (s -> h s), f: (y -> g y) }".into(), R.into()], vec!["_.c.d", "_.c.f 1"], "3 ; 2"),
        ("a sibling and a root function", vec!["r: (s -> s * 10)\nc: { b: 2, g: (s -> s + 1), f: (y -> r (g y)) }".into(), R.into()], vec!["_.c.d", "_.c.f 1"], "3 ; 20"),
        ("the outer record's sibling", vec!["c: { b: 2, g: (s -> s + 1), e: { f: (y -> g y) } }".into(), R.into()], vec!["_.c.d", "_.c.e.f 1"], "3 ; 2"),
        ("a sibling called twice", vec!["c: { b: 2, g: (s -> s + 1), f: (y -> g (g y)) }".into(), R.into()], vec!["_.c.d", "_.c.f 1"], "3 ; 3"),
        ("a sibling of two arguments", vec!["c: { b: 2, g: (s -> t -> s + t), f: (y -> g y 1) }".into(), R.into()], vec!["_.c.d", "_.c.f 1"], "3 ; 2"),
        ("dotted", vec![p.clone(), "c.d: c.b + 1".into()], vec!["_.c.d"], "3"),
        ("the reader in a list", vec![p.clone(), "c: { l: [c.b] }".into()], vec!["_.c.l.0"], "2"),
        ("a reader that calls the arrow", vec![p.clone(), "c: { d: c.f 4 }".into()], vec!["_.c.d"], "5"),
    ];
    for (label, writes, qs, want) in &cells {
        let ws: Vec<&str> = writes.iter().map(|s| s.as_str()).collect();
        three_ways(&mut bad, label, &ws, qs, want);
    }
    report(bad, cells.len() * 4);
}

/// `oo evolve f.n` under the Q-170 shadow (the landing meet worked out twice
/// and compared). Returns the rc.
fn shadow_evolve(w: &Ws) -> i32 {
    let out = Command::new("sh")
        .arg("-c")
        .arg("ulimit -v 3000000; exec timeout -s KILL 120 \"$0\" \"$@\"")
        .arg(env!("CARGO_BIN_EXE_oo"))
        .args(["evolve", "f.n"])
        .current_dir(&w.ws)
        .env("OO_IDENTITY", w.root.join("identity"))
        .env("OO_NODE_HOME", w.root.join("node-home"))
        .env_remove("OO_Q117_SHADOW")
        .env("OO_Q170_SHADOW", "1")
        .stdin(Stdio::null())
        .output()
        .expect("oo runs");
    let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    if text.contains("panicked") || text.contains("Q-170 shadow") {
        return 101;
    }
    out.status.code().unwrap_or(-1)
}

/// Steps on one workspace: `c` evolve and commit, `e` evolve, `S` evolve
/// under the Q-170 shadow, `s` status, `C` commit, `p` evolve with `--pin`,
/// `P` commit a pin. Returns the rc of each step.
fn stepped(w: &Ws, steps: &[(&str, &str)]) -> String {
    let mut out = Vec::new();
    for (k, src) in steps {
        if !src.is_empty() {
            fs::write(w.ws.join("f.n"), format!("{src}\n")).unwrap();
        }
        match *k {
            "c" => {
                let (_, er, _) = w.oo(&["evolve", "f.n"]);
                let (_, cr, _) = w.commit();
                out.push(format!("e{er}c{cr}"));
            }
            "e" => out.push(format!("e{}", w.oo(&["evolve", "f.n"]).1)),
            "S" => out.push(format!("S{}", shadow_evolve(w))),
            "s" => out.push(format!("s{}", w.oo(&["status"]).1)),
            "C" => out.push(format!("C{}", w.commit().1)),
            "p" => out.push(format!("p{}", w.oo(&["evolve", "--pin", "--grant", "pin", "f.n"]).1)),
            _ => out.push(format!("P{}", w.oo(&["commit", "-m", "p", "--grant", "pin"]).1)),
        }
    }
    out.join(" ")
}

#[test]
fn r2_the_other_meets_of_the_record_and_a_write() {
    let mut bad = Vec::new();
    let mut n = 0;
    for (kind, g) in [("pure", GP), ("env", GE)] {
        let r = rec(g);
        let both = format!("{r}\n{R}");
        let at_five = format!("c: {{ b: 5, {g}, f: (y -> g y) }}\n{R}");
        let three = format!("{both}\nc: {{ e: c.d + 1 }}");
        let cells: Vec<(&str, Vec<(&str, &str)>, Vec<(&str, &str)>, Vec<&str>)> = vec![
            ("a status before the reader's commit", vec![("c", &r), ("e", R), ("s", ""), ("C", "")], vec![("c", &both)], vec!["_.c.d"]),
            ("the reader evolved twice, one commit", vec![("c", &r), ("e", R), ("e", R), ("C", "")], vec![("c", &both)], vec!["_.c.d"]),
            ("the reader evolved again once it is in HEAD", vec![("c", &r), ("c", R), ("e", R)], vec![("c", &both)], vec!["_.c.d"]),
            ("another reader after it", vec![("c", &r), ("c", R), ("c", "c: { e: c.d + 1 }")], vec![("c", &three)], vec!["_.c.e"]),
            ("a pin of c.b before it", vec![("c", &r), ("p", "c.b: 5"), ("P", ""), ("c", R)], vec![("c", &at_five)], vec!["_.c.d"]),
            ("a pin of c.b in its session", vec![("c", &r), ("e", R), ("p", "c.b: 5"), ("P", "")], vec![("c", &both), ("p", "c.b: 5"), ("P", "")], vec!["_.c.d", "_.c.b"]),
            ("the reader under the Q-170 shadow", vec![("c", &r), ("S", R), ("C", "")], vec![("c", &both)], vec!["_.c.d"]),
        ];
        for (i, (label, steps, direct, qs)) in cells.iter().enumerate() {
            let label = format!("{label} [{kind}]");
            let w = Ws::new(&format!("r2-{kind}-{i}"));
            let rcs = stepped(&w, steps);
            let ok = rcs.chars().filter(|c| c.is_ascii_digit()).all(|c| c == '0');
            let reads = qs.iter().map(|q| w.read(q)).collect::<Vec<_>>().join(" ; ");
            let d = Ws::new(&format!("r2-{kind}-{i}-direct"));
            stepped(&d, direct);
            let want = qs.iter().map(|q| d.read(q)).collect::<Vec<_>>().join(" ; ");
            check(&mut bad, &label, format!("{} | {reads}", if ok { "every step rc 0".to_string() } else { rcs.clone() }), &format!("every step rc 0 | {want}"));
            check(&mut bad, &format!("{label} [root as written in one file]"), w.root_tail(), &d.root_tail());
            n += 2;
        }
    }
    report(bad, n);
}

#[test]
fn r3_the_other_half_one_root_as_before() {
    let mut bad = Vec::new();
    let p = rec(GP);
    let cells: Vec<(&str, Vec<String>, Vec<&str>, &str)> = vec![
        ("a sibling value", vec!["c: { b: 2, k: 5, f: (y -> y + k) }".into(), R.into()], vec!["_.c.d", "_.c.f 1"], "13e8b944ad0ade14"), // AMENDED 2026-12-18 for Q-185 (the store form): was 7ae32b35aa2986ca
        ("the record's own field", vec!["c: { b: 2, f: (y -> y + b) }".into(), R.into()], vec!["_.c.d", "_.c.f 1"], "dc37f420601805d1"), // AMENDED 2026-12-18 for Q-185 (the store form): was 13b8ba1987914747
        ("a sibling record", vec!["c: { b: 2, k: { z: 1 }, f: (y -> y + k.z) }".into(), R.into()], vec!["_.c.d", "_.c.f 1"], "8154dd88e8fd1f62"), // AMENDED 2026-12-18 for Q-185 (the store form): was e06d3ed35739b7b1
        ("a sibling list", vec!["c: { b: 2, k: [1, 2], f: (y -> y + k.0) }".into(), R.into()], vec!["_.c.d", "_.c.f 1"], "1c8edb9ddd938fae"), // AMENDED 2026-12-18 for Q-185 (the store form): was 89c46904e15c9f28
        ("a sibling function that reads a sibling value", vec!["c: { b: 2, k: 5, g: (s -> s + k), f: (y -> g y) }".into(), R.into()], vec!["_.c.d", "_.c.f 1"], "21a1bf908fc3792c"), // AMENDED 2026-12-18 for Q-185 (the store form): was 375b5751f1d1fc57
        ("the same functions at the root", vec!["b: 2\ng: (s -> s + 1)\nf: (y -> g y)".into(), "d: b + 1".into()], vec!["_.d", "_.f 1"], "f951f81fa21b82e7"),
        ("a reader elsewhere", vec![p.clone(), "e: c.b + 1".into()], vec!["_.e"], "7296a9cc2804234b"), // AMENDED 2026-12-18 for Q-185 (the store form): was afa0c6f3182ac04b
        ("an unrelated write", vec![p.clone(), "z: 1".into()], vec!["_.z", "_.c.f 1"], "a6b3846bd3680149"), // AMENDED 2026-12-18 for Q-185 (the store form): was c3c462062caabd5c
    ];
    for (label, writes, qs, root) in &cells {
        let ws: Vec<&str> = writes.iter().map(|s| s.as_str()).collect();
        three_ways_alike(&mut bad, label, &ws, qs, root);
    }
    report(bad, cells.len() * 4);
}

/// The mark on the last line of a reading — the value's own `;; %effect: …`
/// — or `pure`; `rc …` when the read failed.
fn mark(w: &Ws, q: &str) -> String {
    let (o, rc, _) = w.oo(&["eval", "--", q]);
    if rc != 0 {
        return format!("rc {rc}: {}", short(&squash(&o)));
    }
    let last = o.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("");
    match last.split_once(";; %effect:") {
        Some((_, m)) => m.trim().to_string(),
        None => "pure".into(),
    }
}

#[test]
fn r4_an_arrow_calling_a_sibling_is_labelled_with_its_effect() {
    let mut bad = Vec::new();
    let w = Ws::new("r4");
    let cells: &[(&str, &str, &str)] = &[
        ("an arrow calling a sibling that reads the environment", "{ b: 2, g: (s -> ~%Env.get s), f: (y -> g y) }.f", "#io"),
        ("an arrow calling a sibling that writes a file", "{ b: 2, g: (s -> ~%Io./append_file (\"a.log\", s)), f: (y -> g y) }.f", "#io"),
        ("an arrow calling a sibling of a sibling that reads the environment", "{ h: (s -> ~%Env.get s), g: (s -> h s), f: (y -> g y) }.f", "#io"),
        ("an arrow calling a pure sibling", "{ b: 2, g: (s -> s + 1), f: (y -> g y) }.f", "pure"),
        ("an arrow calling itself", "{ f: (y -> f y) }.f", "pure"),
    ];
    for (label, q, want) in cells {
        check(&mut bad, label, mark(&w, q), want);
    }
    // Committed in one file with a cell that calls the arrow: the stored
    // arrow carries the label too.
    let c = Ws::new("r4-stored");
    c.evolve(&format!("c: {{ b: 2, {GA}, f: (y -> g y), d: f \"x\" }}"));
    c.commit();
    check(&mut bad, "stored, a cell calling the arrow beside it", mark(&c, "_.c.f"), "#io");
    report(bad, cells.len() + 1);
}

#[test]
fn g1_collisions_and_neighbours_as_they_were() {
    let mut bad = Vec::new();
    let p = rec(GP);
    // A value written twice is refused at its key, at once or later.
    for way in ["one", "com"] {
        let (steps, _, _) = grouped("g1-clash", way, &[&p, "c: { b: 3 }"], &[]);
        check(&mut bad, &format!("c.b written twice [{way}]"), steps.contains("#conflict at c").to_string(), "true");
    }
    // A function a call made, written again once it is in HEAD: taken (its
    // call frame is not a frame of the record that holds it).
    let src = "n: 5\nc: { b: 2 }\nr: c\nr: (x -> { z: (y -> y + n) }) 1";
    let w = Ws::new("g1-call");
    let first = stepped(&w, &[("c", src)]);
    let (_, er, _) = w.evolve(src);
    check(&mut bad, "a function a call made, written again", format!("{first} e{er} {}", w.read("_.r.z 1")), "e0c0 e0 6");
    // A function a call made (its frame binds the call's parameter) beside an
    // answer an effect gave, then a later reader: refused, as before — such a
    // function does not print back (SPEC_10 §2.3.1, the Q-092 clause); only a
    // record that fails to print back for its `%effect` notes is held (Q-146).
    let (steps, _, _) = grouped("g1-call-effect", "com", &["r: { a: ~%Env.get \"HOME\", b: 2, z: ((x -> (y -> y + x)) 1) }", "r: { d: r.b + 1 }"], &[]);
    check(&mut bad, "a function a call made beside an effect answer, a later reader", steps.contains("#conflict at r").to_string(), "false"); // AMENDED 2026-12-18 for Q-185 (ruling 4): written down, so taken
    // Not this card (Inbox), each refused or as written at once — never a
    // third answer. The sibling pinned to a pure function after the arrow,
    // then the reader; `g` at the root pinned the same way.
    for (label, first, pin, direct) in [
        ("the sibling pinned pure after the arrow, then a reader", rec(GE), "c.g: (s -> s)", format!("c: {{ b: 2, g: (s -> s), f: (y -> g y) }}\n{R}")),
        ("g at the root pinned pure after the arrow, then a reader", format!("{GE}\nc: {{ b: 2, f: (y -> g y) }}"), "g: (s -> s)", format!("g: (s -> s)\nc: {{ b: 2, f: (y -> g y) }}\n{R}")),
    ] {
        let w = Ws::new("g1-pin");
        let rcs = stepped(&w, &[("c", &first), ("p", pin), ("P", ""), ("c", R)]);
        let d = Ws::new("g1-pin-direct");
        stepped(&d, &[("c", &direct)]);
        let refused = rcs.ends_with("e1c1");
        let as_once = rcs == "e0c0 p0 P0 e0c0" && w.read("_.c.d") == "3" && w.root_tail() == d.root_tail();
        check(&mut bad, label, (refused || as_once).to_string(), "true");
    }
    report(bad, 6);
}

#[test]
fn g2_roots_of_single_writes_do_not_move() {
    let mut bad = Vec::new();
    let cells: &[(&str, &str)] = &[
        ("c: { b: 2, g: (s -> s + 1), f: (y -> g y) }", "2ae9cdad0713f57f"), // AMENDED 2026-12-18 for Q-185 (the store form): was d18b28d208ea2cea
        ("c: { b: 2, g: (s -> ~%Env.get s), f: (y -> g y) }", "94a3725a96ab2c55"), // AMENDED 2026-12-18 for Q-185 (the store form): was aeac81b1926c0912
        ("c: { b: 2, g: (s -> ~%Io./append_file (\"a.log\", s)), f: (y -> g y) }", "8a9579fbcfd34e46"), // AMENDED 2026-12-18 for Q-185 (the store form): was 26981d5cf280a06d
        ("c: { b: 2, k: ~%Env.get \"HOME\", f: (y -> k) }", "7488be76689fcea7"), // AMENDED 2026-12-18 for Q-185 (the store form): was 712905af8e5af435
        ("c: { b: 2, g: (s -> s + 1), e: { f: (y -> g y) } }", "a7b642e8894676e8"), // AMENDED 2026-12-18 for Q-185 (the store form): was 43c9a2bd0e3779a6
        ("n: 5\nc: { b: 2 }\nr: c\nr: (x -> { z: (y -> y + n) }) 1", "df7863ea9e2e0433"),
        ("...~%Math", "23679d91e020fe14"),
    ];
    for (i, (src, want)) in cells.iter().enumerate() {
        let w = Ws::new(&format!("g2-{i}"));
        let (_, er, _) = w.evolve(src);
        let (_, cr, _) = w.commit();
        check(&mut bad, src, format!("e{er}/c{cr} {}", w.root_tail()), &format!("e0/c0 {want}"));
    }
    report(bad, cells.len());
}

#[test]
fn g3_cost_against_two_evolves_and_one_commit() {
    let mut bad = Vec::new();
    for (label, first, later) in [
        (
            "one record, 1000 arrows calling a sibling that reads the environment",
            format!("c: {{ b: 2, {GE}, {} }}", (0..1000).map(|i| format!("f{i}: (y -> g \"V{i}\")")).collect::<Vec<_>>().join(", ")),
            "c: { d: c.b + 1 }".to_string(),
        ),
        (
            "200 records each holding a sibling and an arrow calling it",
            (0..200).map(|i| format!("r{i}: {{ b: {i}, {GE}, f: (y -> g y) }}")).collect::<Vec<_>>().join("\n"),
            (0..200).map(|i| format!("r{i}: {{ d: r{i}.b + 1 }}")).collect::<Vec<_>>().join("\n"),
        ),
    ] {
        let a = Ws::new("g3-ev");
        let (_, _, t1) = a.evolve(&first);
        let (_, _, t2) = a.evolve(&later);
        let (_, _, t3) = a.commit();
        let ev = t1 + t2 + t3;
        let b = Ws::new("g3-com");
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
