// Q-179 probe: an arrow with an effect, held in a record, takes a later reader.
// Inbox I-383 (Q-177 recon, 2026-12-13); the root's side of it, I-017
// (Q-125 recon, 2026-11-06).
//
// SPEC_10 §2.3.1, the Q-105 clause: written as one file, as two evolves or as
// two commits, in any grouping, the reading is the same and the root does not
// depend on the grouping. O61: a propagated effect is the hashed `%effect`
// field in the store; a value with that field and the same value carrying the
// effect only in its slot are one value.
//
// v0.178.0: `c: { b: 2, f: (y -> ~%Env.get "HOME") }` committed, then
// `c: { d: c.b + 1 }` is refused at evolve, `#conflict at c`; one file and two
// evolves take it, read `3`, one root. Any arrow with an effect held directly
// in the record does it (reading the environment, writing a file, a random
// draw, calling a root function that writes, typed), with any reader of a
// sibling (dotted, in a list). Read back from the store, the record and the
// arrow carry `%effect` fields at each layer (written by the commit, O61) that
// the same value worked out now does not, so deciding whether the answer
// prints back compared two hashes of one value and refused. Taking it by the
// stored form alone is not enough: the kept recipe then carried the answer's
// effect, and the root kept the parent's `%effect`, so the root moved
// (`;; %effect: #io` on the reading, another root).
//
// r1 — each shape written three ways (one file; each evolved, one commit; each
//      committed): every step rc 0, the reading wanted, one root.
// r3 — the root's own effect, the same class (Inbox I-017): a value with an
//      effect pinned to a pure one, committed or in the same session, leaves
//      the root as the pure value written directly — reading and root.
//      v0.178.0 keeps `#io` on the root and on every reading (the workset
//      root's mark is only ever a union).
// r2 — the other half, three ways, already one root on v0.178.0: an arrow in
//      a list, two deep, a table row, one level down, a constant, a reader
//      elsewhere, an unrelated write, the arrow after the reader, an answer
//      with an effect (Q-146), a root function that writes (I-327), a
//      `%effect` written at the root. Readings alike in every way (their text
//      is not pinned: the `;; %effect` marks some carry are I-327's), the root
//      v0.178.0's.
// g1 — collisions: a value written twice is refused at its key; the same
//      record again commits nothing; an arrow whose body calls a root
//      function that writes (`y -> g y`), written later, is refused or reads
//      and roots as written at once — never a third answer (taking it is not
//      this card: committed, it is labelled `#io` from `g`; read back in the
//      meet it is not — Inbox).
// g2 — roots of single writes do not move.
// g3 — cost: the later reader, against the same writes evolved twice and
//      committed once, within a factor.
//
// Not here (Inbox): a `%effect: #io` written at the root beside a record
// holding such an arrow, then a reader of a sibling. After the first commit
// that universe is the same value, one root, as the one without the written
// field (O61); the same next write in one file gives two roots. No grouping
// rule can match both. v0.178.0 refuses it. Also not here: an answer with an
// effect and two readers in one later write (I-342), and the same reader
// again making a new commit (I-330) — another path.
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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("effect-later-reader-{tag}"));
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
    std::env::var_os("Q179_PRINT").is_some()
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

const ENV: &str = "(y -> ~%Env.get \"HOME\")";
const GA: &str = "g: (s -> ~%Io./append_file (\"a.log\", s))";
const R: &str = "c: { d: c.b + 1 }";

#[test]
fn r1_written_later_as_written_at_once() {
    let mut bad = Vec::new();
    let rec = format!("c: {{ b: 2, f: {ENV} }}");
    let cells: Vec<(&str, Vec<String>, Vec<&str>, &str)> = vec![
        ("an arrow reading the environment", vec![rec.clone(), R.into()], vec!["_.c.d", "_.%effect"], "3 ; #io"), // AMENDED 2026-12-18 for Q-185 (ruling 6, SPEC_08 §4.2.1): a record's label is its fields' join and `f` reads the environment; was #pure (v0.183.0 dropped the label when the pure reader `d` was written: `acc/q184/rootlabel.sh`)
        ("an arrow writing a file", vec!["c: { b: 2, f: (y -> ~%Io./append_file (\"a.log\", y)) }".into(), R.into()], vec!["_.c.d"], "3"),
        ("an arrow drawing a random number", vec!["c: { b: 2, f: (y -> ~%Math./random ()) }".into(), R.into()], vec!["_.c.d"], "3"),
        ("a typed arrow reading the environment", vec!["c: { b: 2, f: (y @str -> ~%Env.get y) }".into(), R.into()], vec!["_.c.d"], "3"),
        ("beside a pure arrow", vec![format!("c: {{ b: 2, f: {ENV}, p: (y -> y + 1) }}"), R.into()], vec!["_.c.d", "_.c.p 1"], "3 ; 2"),
        ("dotted", vec![rec.clone(), "c.d: c.b + 1".into()], vec!["_.c.d"], "3"),
        ("the reader in a list", vec![rec.clone(), "c: { l: [c.b] }".into()], vec!["_.c.l.0"], "2"),
        ("three writes: the record, a reader, a reader of it", vec![rec.clone(), R.into(), "c: { e: c.d + 1 }".into()], vec!["_.c.e"], "4"),
        ("a root function that writes, beside it", vec![format!("{GA}\n{rec}"), R.into()], vec!["_.c.d"], "3"),
        ("two records each holding one, a reader on one", vec![format!("{rec}\ne: {{ f: {ENV} }}"), R.into()], vec!["_.c.d", "_.%effect"], "3 ; #io"), // AMENDED 2026-12-18 for Q-185 (ruling 6): reading `%effect` carries no label of the record it is read from; was `#io ;; %effect: #io`
    ];
    for (label, writes, qs, want) in &cells {
        let ws: Vec<&str> = writes.iter().map(|s| s.as_str()).collect();
        three_ways(&mut bad, label, &ws, qs, want);
    }
    report(bad, cells.len() * 4);
}

#[test]
fn r2_the_other_half_one_root_as_before() {
    let mut bad = Vec::new();
    let rec = format!("c: {{ b: 2, f: {ENV} }}");
    let cells: Vec<(&str, Vec<String>, Vec<&str>, &str)> = vec![
        ("an arrow in a list", vec![format!("c: {{ b: 2, l: [{ENV}] }}"), R.into()], vec!["_.c.d"], "be19d82e7890318f"), // AMENDED 2026-12-18 for Q-185 (the store form): was 1a1476378c1a364a
        ("two deep", vec![format!("c: {{ b: 2, g: {{ h: {ENV} }} }}"), R.into()], vec!["_.c.d"], "8d499bca87dbf7a0"), // AMENDED 2026-12-18 for Q-185 (the store form): was e346160bb40762e9
        ("a table row", vec!["c: { b: 2, t: { @{ @str }: ~%Env.get $ } }".into(), R.into()], vec!["_.c.d"], "eb18e7fbeec3bacd"), // Q-183: a record of several literals stores the whole record as the frame; was 9ac93fdc0be4; AMENDED 2026-12-18 for Q-185 (the store form): was 525e064c6162c3f2
        ("the record one level down", vec![format!("s: {{ c: {{ b: 2, f: {ENV} }} }}"), "s: { c: { d: s.c.b + 1 } }".into()], vec!["_.s.c.d"], "d718ec1d53f2a494"), // AMENDED 2026-12-18 for Q-185 (the store form): was d54b8e3a4d3ea933
        ("a constant into the record", vec![rec.clone(), "c: { d: 5 }".into()], vec!["_.c.d"], "1f2f5e0d39c34a5b"),
        ("a reader elsewhere", vec![rec.clone(), "e: c.b + 1".into()], vec!["_.e"], "d6ccf3aeb02818a1"),
        ("an unrelated write", vec![rec.clone(), "z: 1".into()], vec!["_.z", "_.c.b"], "aa3ed0b531ac6336"),
        ("the arrow written after the reader", vec!["c: { b: 2, d: c.b + 1 }".into(), format!("c: {{ f: {ENV} }}")], vec!["_.c.d"], "9b06ba48b0fedfd9"), // AMENDED 2026-12-18 for Q-185 (the store form): was cb6ce618085326f2
        ("an answer read from the environment, a later reader of a sibling", vec!["c: { b: 2, h: ~%Env.get \"HOME\" }".into(), R.into()], vec!["_.c.d"], "eab2b8718c3445c6"), // Q-183: a record of several literals stores the whole record as the frame; was f486aba59e8e; AMENDED 2026-12-18 for Q-185 (the store form): was a797e12b7e7301fd
        ("an answer read from the environment at the root, then z", vec!["h: ~%Env.get \"HOME\"".into(), "z: 1".into()], vec!["_.%effect", "_.z"], "2aabb6aac9771b71"),
        ("a root function that writes, then x", vec![GA.into(), "x: 1".into()], vec!["_.x"], "70d3d974b7527cb8"),
        ("a %effect written at the root, then z", vec!["%effect: #io\nx: 1".into(), "z: 1".into()], vec!["_.%effect", "_.x"], "4e1e8cfc9c19cb2f"),
        ("x, then a %effect written at the root", vec!["x: 1".into(), "%effect: #io".into()], vec!["_.%effect"], "a544952b530ce9ff"),
        ("a %effect written at the root and an answer read from the environment, then a reader", vec!["%effect: #io\nc: { b: 2, h: ~%Env.get \"HOME\" }".into(), R.into()], vec!["_.%effect", "_.c.d"], "eab2b8718c3445c6"), // Q-183: a record of several literals stores the whole record as the frame; was f486aba59e8e; AMENDED 2026-12-18 for Q-185 (the store form): was a797e12b7e7301fd
    ];
    for (label, writes, qs, root) in &cells {
        let ws: Vec<&str> = writes.iter().map(|s| s.as_str()).collect();
        three_ways_alike(&mut bad, label, &ws, qs, root);
    }
    report(bad, cells.len() * 4);
}

/// Steps on one workspace: `c` evolve and commit, `e` evolve, `p` evolve
/// with `--pin`, `P` commit a pin. Returns the rc of each step.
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
            "p" => out.push(format!("p{}", w.oo(&["evolve", "--pin", "--grant", "pin", "f.n"]).1)),
            _ => out.push(format!("P{}", w.oo(&["commit", "-m", "p", "--grant", "pin"]).1)),
        }
    }
    out.join(" ")
}

#[test]
fn r3_a_pin_to_a_pure_value_leaves_no_effect_on_the_root() {
    let mut bad = Vec::new();
    let g = "g: (n -> ~%Env.get \"HOME\")\nx: 1";
    let p = "z: 1\np: ~%Env.get \"HOME\"";
    let cells: Vec<(&str, Vec<(&str, &str)>, &str, Vec<&str>, &str)> = vec![
        ("an arrow reading the environment, committed, pinned to a pure one", vec![("c", g), ("p", "g: (n -> n)"), ("P", "")], "g: (n -> n)\nx: 1", vec!["_.g 3", "_.x", "_.%effect"], "3 ; 1 ; #pure"),
        ("a value read from the environment, pinned in the same session", vec![("e", p), ("p", "p: 7"), ("P", "")], "z: 1\np: 7", vec!["_.p", "_.z", "_.%effect"], "7 ; 1 ; #pure"),
        ("a value read from the environment, committed, then pinned", vec![("c", p), ("p", "p: 7"), ("P", "")], "z: 1\np: 7", vec!["_.p", "_.z", "_.%effect"], "7 ; 1 ; #pure"),
        ("beside a list", vec![("c", "z: [1]\np: ~%Env.get \"HOME\""), ("p", "p: 7"), ("P", "")], "z: [1]\np: 7", vec!["_.p", "_.%effect"], "7 ; #pure"),
    ];
    for (i, (label, steps, direct, qs, want)) in cells.iter().enumerate() {
        let w = Ws::new(&format!("r3-{i}"));
        let rcs = stepped(&w, steps);
        let ok = rcs.chars().filter(|c| c.is_ascii_digit()).all(|c| c == '0');
        let reads = qs.iter().map(|q| w.read(q)).collect::<Vec<_>>().join(" ; ");
        check(&mut bad, label, format!("{} | {reads}", if ok { "every step rc 0".to_string() } else { rcs.clone() }), &format!("every step rc 0 | {want}"));
        let d = Ws::new(&format!("r3-{i}-direct"));
        stepped(&d, &[("c", direct)]);
        check(&mut bad, &format!("{label} [root as written directly]"), w.root_tail(), &d.root_tail());
    }
    report(bad, cells.len() * 2);
}

#[test]
fn g1_collisions_as_they_were() {
    let mut bad = Vec::new();
    let rec = format!("c: {{ b: 2, f: {ENV} }}");
    // A value written twice is refused at its key, at once or later.
    for way in ["one", "com"] {
        let (steps, _, _) = grouped("g1-clash", way, &[&rec, "c: { b: 3 }"], &[]);
        check(&mut bad, &format!("c.b written twice [{way}]"), steps.contains("#conflict at c").to_string(), "true");
    }
    // The same record again commits nothing.
    let w = Ws::new("g1-again");
    w.evolve(&rec);
    w.commit();
    let (_, er, _) = w.evolve(&rec);
    let (o, cr, _) = w.commit();
    check(&mut bad, "the same record again", format!("e{er} c{cr} {}", o.contains("already in HEAD") || o.contains("Nothing to commit")), "e0 c1 true");
    // An arrow whose body calls a root function that writes (`y -> g y`): out
    // of this card (Inbox). Written later it is refused, or it reads and roots
    // as written at once — never a third answer.
    let ws = [format!("{GA}\nc: {{ b: 2, f: (y -> g y) }}"), R.to_string()];
    let ws: Vec<&str> = ws.iter().map(|s| s.as_str()).collect();
    let (one, _, one_root) = grouped("g1-gy-one", "one", &ws, &["_.c.d"]);
    let (com, com_reads, com_root) = grouped("g1-gy-com", "com", &ws, &["_.c.d"]);
    let refused = com.contains("#conflict at c");
    let as_once = com == "e0c0e0c0" && com_reads == "3" && com_root == one_root && one == "e0c0";
    check(&mut bad, "an arrow calling a root function that writes, written later", (refused || as_once).to_string(), "true");
    report(bad, 4);
}

#[test]
fn g2_roots_of_single_writes_do_not_move() {
    let mut bad = Vec::new();
    let cells: &[(&str, &str)] = &[
        ("c: { b: 2, f: (y -> ~%Env.get \"HOME\") }", "a10501adab2d6b6a"),
        ("c: { b: 2, f: (y -> ~%Io./append_file (\"a.log\", y)) }", "cc18ff265d72130a"),
        ("g: (s -> ~%Io./append_file (\"a.log\", s))", "d4d839f138e193c4"),
        ("h: ~%Env.get \"HOME\"", "c7e2145261862fa5"),
        ("%effect: #io\nx: 1", "a544952b530ce9ff"),
        // A spread whose fields carry effects the root does not (the
        // library's `random`): the root rule only drops, never adds.
        ("...~%Math", "23679d91e020fe14"),
        ("c: { b: 2, f: (y -> ~%Env.get \"HOME\") }\ne: { f: (y -> ~%Env.get \"HOME\") }", "e392cfd3f06e1f79"),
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
            "one record, 1000 arrows reading the environment",
            format!("c: {{ b: 2, {} }}", (0..1000).map(|i| format!("f{i}: (y -> ~%Env.get \"V{i}\")")).collect::<Vec<_>>().join(", ")),
            "c: { d: c.b + 1 }".to_string(),
        ),
        (
            "200 records each holding one",
            (0..200).map(|i| format!("r{i}: {{ b: {i}, f: (y -> ~%Env.get \"HOME\") }}")).collect::<Vec<_>>().join("\n"),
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
