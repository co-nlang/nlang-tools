// Q-183 probe: a record written as several literals takes later writes.
// Inbox I-397 (one-page model, layer 0, rounds 1 and 2, 2026-12-15).
//
// SPEC_10 §2.3.1, the Q-105 clause: a record read back is the node its fields
// were written in; a later write to it is a meet on that node; fields that
// read the node's names read the met node. Written as one file, as evolves,
// as commits, in any grouping, the reading is the same.
//
// v0.182.0: `c: { b: 2 }` committed, then one file writing
// `c: { h: (y -> y + b) }` and `c: { z: 7 }`: `_.c.h 1` reads `_`; written as
// one file, or `{ h, z }` as one literal, it reads `3`. A field kept as its
// syntax stores, as its frame, the literal it was written in. When that
// literal is the whole record the frame reads as the record read back and
// takes its node; when the record is made of several literals it does not,
// and the field reads its names in its own literal only. An arrow alone with
// its sibling written later, two arrows written apart, dotted writes, an
// arrow in a nested record, a sibling reading the environment: the same.
//
// r1 — each shape written three ways (one file; each evolved, one commit;
//      each committed): every step rc 0 and the reading wanted. Where the
//      roots are one, one root; where the reference still gives a root by
//      the grouping (the shapes whose arrow is written alone; Inbox I-391's
//      family, not this card), the readings only.
// r2 — the other meets of the main shape: a status before the commit, the
//      two literals evolved twice, the landing meet under the Q-170 shadow,
//      a reader after it: every step rc 0, the reading and the root of the
//      same writes in one file.
// g1 — what does not move: a record written as several literals in one
//      file and then written to; single writes' roots; a record written
//      again is already in HEAD (a frame with no keys is no literal of the
//      record).
// g2 — the scheduled root moves: a record holding an effect's answer and a
//      reader written later, as one file, stores the whole record as the
//      reader's frame; pinned to the new roots.
// g3 — cost: 200 literals of one record, their sibling written later, each
//      committed against the same writes evolved and committed once.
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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("several-literals-{tag}"));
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
    std::env::var_os("Q183_PRINT").is_some()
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

/// One shape, the given ways: each way's steps all rc 0 and its readings
/// `want` (`None`: the one-file reading); with `roots`, the roots of those
/// ways are one.
fn ways_alike(bad: &mut Vec<String>, label: &str, ways: &[&str], writes: &[&str], qs: &[&str], want: Option<&str>, roots: bool) {
    let got: Vec<(String, String, String)> = ways.iter().map(|w| grouped(label, w, writes, qs)).collect();
    let want = want.map(|w| w.to_string()).unwrap_or_else(|| got[0].1.clone());
    for (way, (steps, reads, _)) in ways.iter().zip(&got) {
        let ok = steps.chars().filter(|c| c.is_ascii_digit()).all(|c| c == '0');
        let want_steps = if ok { steps.clone() } else { "every step rc 0".into() };
        check(bad, &format!("{label} [{way}]"), format!("{steps} | {reads}"), &format!("{want_steps} | {want}"));
    }
    if roots {
        let rs = got.iter().map(|g| g.2.clone()).collect::<Vec<_>>();
        let one = vec![rs[0].clone(); rs.len()];
        check(bad, &format!("{label} [roots {}]", ways.join(" ")), rs.join(" "), &one.join(" "));
    }
}

const THREE: &[&str] = &["one", "ev", "com"];
const B2: &str = "c: { b: 2 }";
const HZ: &str = "c: { h: (y -> y + b) }\nc: { z: 7 }";
const GE: &str = "g: (s -> ~%Env.get s)";

#[test]
fn r1_a_record_of_several_literals_takes_a_later_write() {
    let mut bad = Vec::new();
    let cells: Vec<(&str, Vec<String>, Vec<&str>, Option<&str>, bool)> = vec![
        // One root.
        ("two literals written later", vec![B2.into(), HZ.into()], vec!["_.c.h 1", "_.c.z"], Some("3 ; 7"), true),
        ("two literals written later, the other first", vec![B2.into(), "c: { z: 7 }\nc: { h: (y -> y + b) }".into()], vec!["_.c.h 1"], Some("3"), true),
        ("dotted writes", vec![B2.into(), "c.y: 4\nc.p: (y -> y + b)".into()], vec!["_.c.p 1", "_.c.y"], Some("3 ; 4"), true),
        ("an arrow in a nested record", vec![B2.into(), "c: { e: { f: (y -> y + b) } }\nc: { z: 7 }".into()], vec!["_.c.e.f 1"], Some("3"), true),
        // The readings only.
        ("an arrow alone, its sibling later", vec![B2.into(), "c: { f: (y -> g y) }".into(), "c: { g: (s -> s + 1) }".into()], vec!["_.c.f 1"], Some("2"), false),
        ("two arrows written apart, their sibling later", vec!["c: { h: (y -> y + b) }".into(), "c: { p: (y -> y * b) }".into(), B2.into()], vec!["_.c.h 1", "_.c.p 1"], Some("3 ; 2"), false),
        ("a sibling that reads the environment, later", vec![B2.into(), "c: { f: (y -> g y) }\nc: { z: 7 }".into(), format!("c: {{ {GE} }}")], vec!["_.c.f \"HOME\""], None, false),
        ("a sibling function, then two literals", vec!["c: { g: (s -> s + 1) }".into(), "c: { b: 2 }\nc: { f: (y -> g y) }".into()], vec!["_.c.f 1"], Some("2"), false),
    ];
    for (label, writes, qs, want, roots) in &cells {
        let ws: Vec<&str> = writes.iter().map(|s| s.as_str()).collect();
        ways_alike(&mut bad, label, THREE, &ws, qs, *want, *roots);
    }
    report(bad, cells.iter().map(|c| 3 + c.4 as usize).sum());
}

#[test]
fn r2_the_other_meets_of_the_record() {
    let mut bad = Vec::new();
    let reader = "c: { d: c.h 1 }";
    let both = format!("{B2}\n{HZ}");
    let three = format!("{both}\n{reader}");
    let cells: Vec<(&str, Vec<(&str, &str)>, Vec<(&str, &str)>, Vec<&str>)> = vec![
        ("a status before the commit", vec![("c", B2), ("e", HZ), ("s", ""), ("C", "")], vec![("c", &both)], vec!["_.c.h 1"]),
        ("the literals evolved twice, one commit", vec![("c", B2), ("e", HZ), ("e", HZ), ("C", "")], vec![("c", &both)], vec!["_.c.h 1"]),
        ("the literals evolved again once in HEAD", vec![("c", B2), ("c", HZ), ("e", HZ)], vec![("c", &both)], vec!["_.c.h 1"]),
        ("a reader after them", vec![("c", B2), ("c", HZ), ("c", reader)], vec![("c", &three)], vec!["_.c.d"]),
        ("the literals under the Q-170 shadow", vec![("c", B2), ("S", HZ), ("C", "")], vec![("c", &both)], vec!["_.c.h 1"]),
    ];
    for (i, (label, steps, direct, qs)) in cells.iter().enumerate() {
        let w = Ws::new(&format!("r2-{i}"));
        let rcs = stepped(&w, steps);
        let ok = rcs.chars().filter(|c| c.is_ascii_digit()).all(|c| c == '0');
        let reads = qs.iter().map(|q| w.read(q)).collect::<Vec<_>>().join(" ; ");
        let d = Ws::new(&format!("r2-{i}-direct"));
        stepped(&d, direct);
        let want = qs.iter().map(|q| d.read(q)).collect::<Vec<_>>().join(" ; ");
        check(&mut bad, label, format!("{} | {reads}", if ok { "every step rc 0".to_string() } else { rcs.clone() }), &format!("every step rc 0 | {want}"));
        check(&mut bad, &format!("{label} [root as written in one file]"), w.root_tail(), &d.root_tail());
    }
    report(bad, cells.len() * 2);
}

#[test]
fn g1_what_does_not_move() {
    let mut bad = Vec::new();
    // Several literals in one file, then a write: as before.
    ways_alike(&mut bad, "three literals in one file, then a write", THREE, &[&format!("{B2}\n{HZ}"), "c: { b2: 9 }"], &["_.c.h 1"], Some("3"), true);
    // Single writes' roots.
    let cells: &[(&str, &str)] = &[
        ("c: { b: 2, f: (y -> y + 1) }", "da243c14d2c2e759"),
        ("c: { b: 2, g: (s -> s + 1), f: (y -> g y) }", "2ae9cdad0713f57f"), // AMENDED 2026-12-18 for Q-185 (the store form): was d18b28d208ea2cea
        ("c: { b: 2 }\nc: { h: (y -> y + b) }\nc: { z: 7 }", "d6a71d7e119d7870"), // AMENDED 2026-12-18 for Q-185 (the store form): was 98d90dc3f7e26ed6
    ];
    for (i, (src, want)) in cells.iter().enumerate() {
        let w = Ws::new(&format!("g1-{i}"));
        let (_, er, _) = w.evolve(src);
        let (_, cr, _) = w.commit();
        check(&mut bad, src, format!("e{er}/c{cr} {}", w.root_tail()), &format!("e0/c0 {want}"));
        // Written again: already in HEAD.
        let (_, er2, _) = w.evolve(src);
        let (o, cr2, _) = w.commit();
        check(&mut bad, &format!("{src} [written again]"), format!("e{er2}/c{cr2} already in HEAD: {}", o.contains("already in HEAD")), "e0/c1 already in HEAD: true");
    }
    report(bad, 4 + cells.len() * 2);
}

#[test]
fn g2_the_scheduled_root_moves() {
    let mut bad = Vec::new();
    let cells: &[(&str, &str)] = &[
        ("c: { b: 2, t: { @{ @str }: ~%Env.get $ } }\nc: { d: c.b + 1 }", "eb18e7fbeec3bacd"), // AMENDED 2026-12-18 for Q-185 (the store form): was 525e064c6162c3f2
        ("c: { b: 2, h: ~%Env.get \"HOME\" }\nc: { d: c.b + 1 }", "eab2b8718c3445c6"), // AMENDED 2026-12-18 for Q-185 (the store form): was a797e12b7e7301fd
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
fn g3_cost_against_one_evolve_and_one_commit() {
    let mut bad = Vec::new();
    let literals = (0..200).map(|i| format!("c: {{ f{i}: (y -> y + b) }}")).collect::<Vec<_>>().join("\n");
    let a = Ws::new("g3-one");
    let (_, _, t1) = a.evolve(&format!("{literals}\n{B2}"));
    let (_, _, t2) = a.commit();
    let one = t1 + t2;
    let b = Ws::new("g3-com");
    let mut rcs = String::new();
    let mut com = 0.0;
    for src in [literals.as_str(), B2] {
        let (_, er, te) = b.evolve(src);
        let (_, cr, tc) = b.commit();
        rcs.push_str(&format!("e{er}c{cr}"));
        com += te + tc;
    }
    let reads = format!("{} ; {}", b.read("_.c.f0 1"), b.read("_.c.f199 1"));
    let ok = rcs == "e0c0e0c0" && reads == "3 ; 3" && com < 4.0 * one + 1.0;
    let got = format!("{rcs} {reads} {com:.2}s against {one:.2}s");
    if print() {
        println!("200 literals of one record, their sibling later\t{got}");
    }
    if !ok {
        bad.push(format!("200 literals of one record, their sibling later: want e0c0e0c0 3 ; 3, under 4x + 1 s\n      got:  {got}"));
    }
    report(bad, 1);
}
