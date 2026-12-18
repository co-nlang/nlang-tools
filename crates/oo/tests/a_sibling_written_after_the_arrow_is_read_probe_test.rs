// Q-182 probe: a sibling written after the arrow that reads it is committed
// is read. Inbox I-392 (Q-181 recon, 2026-12-14). Ruling D141 (2026-12-15,
// the user chose 甲): D120's test widens — an arrow in a record whose body
// reads any bare name of its own (not a system path, not a builtin type) is
// stored as its syntax in the node's frame, not forced to a value.
//
// SPEC_10 §2.3.1, the Q-105 clause: written as one file, as two evolves or as
// two commits, in any grouping, the reading is the same and the root does not
// depend on the grouping. D120: an arrow kept as its syntax reads the met node.
//
// v0.181.0: `c: { b: 2, f: (y -> g y) }` committed, then
// `c: { g: (s -> s + 1) }`: `_.c.f 1` reads `_`; one file and two evolves read
// `2`, one root. When the arrow is committed, `g` is in no frame it closes
// over, so D120 (it reads none of its node's names) forces it to a value whose
// frame is a snapshot of the record without `g`; the later meet of the node
// cannot reach it. A sibling value, an arrow returning a sibling, a sibling
// that reads the environment, a dotted later write, two arrows, an arrow
// reading an arrow that reads the later one, an arrow reached through another
// record, a reader written with the sibling: the same. A sibling written later that shadows a root name reads
// the root's (`100` where one file reads `2`).
//
// r1 — each shape written three ways (one file; each evolved, one commit;
//      each committed): every step rc 0, the reading wanted, one root.
//      Where two evolves give a root that varies run to run on v0.181.0 too
//      (Inbox I-393), only one file and two commits are compared.
// r2 — the other meets, on a pure and an environment sibling written later:
//      a status before the commit, the sibling evolved twice, evolved again
//      once in HEAD, a reader after it, the landing meet under the Q-170
//      shadow: every step rc 0, the reading and the root of the same writes
//      in one file. (A pin before it is not this card: the pin leaves the
//      other fields' frames as they were; Inbox I-389.)
// r3 — a name read at the root, written later at the root (Inbox I-388's
//      roots): three ways, one reading, one root.
// r4 — the ruling's scheduled root moves: arrows in a record that read a root
//      name are kept as their syntax; three ways, one root, the new root.
// g1 — lexical scope as it was: an arrow a call made, an arrow taken from
//      another record, an arrow taken from the root, each with the record's
//      `g` written later: `_` every way (the body was written where there is
//      no `g`). A value written twice is refused at its key.
// g2 — roots of single writes: those the ruling leaves do not move; those it
//      moves are pinned to the new root.
// g3 — cost: the later sibling, against the same writes evolved twice and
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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("sibling-written-later-{tag}"));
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
    std::env::var_os("Q182_PRINT").is_some()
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
/// `want` (`None`: the one-file reading); and the roots of those ways are one.
fn ways_alike(bad: &mut Vec<String>, label: &str, ways: &[&str], writes: &[&str], qs: &[&str], want: Option<&str>) {
    let got: Vec<(String, String, String)> = ways.iter().map(|w| grouped(label, w, writes, qs)).collect();
    let want = want.map(|w| w.to_string()).unwrap_or_else(|| got[0].1.clone());
    for (way, (steps, reads, _)) in ways.iter().zip(&got) {
        let ok = steps.chars().filter(|c| c.is_ascii_digit()).all(|c| c == '0');
        let want_steps = if ok { steps.clone() } else { "every step rc 0".into() };
        check(bad, &format!("{label} [{way}]"), format!("{steps} | {reads}"), &format!("{want_steps} | {want}"));
    }
    let roots = got.iter().map(|g| g.2.clone()).collect::<Vec<_>>();
    let one = vec![roots[0].clone(); roots.len()];
    check(bad, &format!("{label} [roots {}]", ways.join(" ")), roots.join(" "), &one.join(" "));
}

const THREE: &[&str] = &["one", "ev", "com"];
const TWO: &[&str] = &["one", "com"];
const F: &str = "c: { b: 2, f: (y -> g y) }";
const GP: &str = "c: { g: (s -> s + 1) }";
const GE: &str = "g: (s -> ~%Env.get s)";

#[test]
fn r1_a_sibling_written_later_is_read() {
    let mut bad = Vec::new();
    let cells: Vec<(&str, &[&str], Vec<String>, Vec<&str>, Option<&str>)> = vec![
        ("a sibling function", THREE, vec![F.into(), GP.into()], vec!["_.c.f 1"], Some("2")),
        ("a sibling value", THREE, vec!["c: { b: 2, f: (y -> y + k) }".into(), "c: { k: 5 }".into()], vec!["_.c.f 1"], Some("6")),
        ("an arrow returning a sibling", THREE, vec!["c: { t: (y -> a) }".into(), "c: { a: 7 }".into()], vec!["_.c.t 1"], Some("7")),
        ("a sibling that reads the environment", THREE, vec![F.into(), format!("c: {{ {GE} }}")], vec!["_.c.f \"HOME\""], None),
        ("a dotted later write", THREE, vec![F.into(), "c.g: (s -> s + 1)".into()], vec!["_.c.f 1"], Some("2")),
        ("a sibling that shadows a root function", THREE, vec![format!("g: (s -> s * 100)\n{F}"), GP.into()], vec!["_.c.f 1"], Some("2")),
        ("a sibling that shadows a root value", THREE, vec!["k: 100\nc: { b: 2, f: (y -> y + k) }".into(), "c: { k: 5 }".into()], vec!["_.c.f 1"], Some("6")),
        ("two arrows reading it", THREE, vec!["c: { f: (y -> g y), h: (y -> g (g y)) }".into(), GP.into()], vec!["_.c.f 1", "_.c.h 1"], Some("2 ; 3")),
        ("an arrow reading an arrow that reads it", THREE, vec!["c: { f: (y -> h y), h: (y -> g y) }".into(), GP.into()], vec!["_.c.f 1"], Some("2")),
        ("an arrow taken from a record that gets the sibling", TWO, vec!["r: { h: (y -> g y) }\nc: { f: r.h }".into(), "r: { g: (s -> s + 1) }".into()], vec!["_.c.f 1", "_.r.h 1"], Some("2 ; 2")),
        ("the sibling and a reader calling the arrow", TWO, vec![F.into(), "c: { g: (s -> s + 1), d: f 1 }".into()], vec!["_.c.f 1", "_.c.d"], Some("2 ; 2")),
        ("a sibling that reads the environment and a reader", TWO, vec![F.into(), format!("c: {{ {GE} }}\nc: {{ d: f \"HOME\" }}")], vec!["_.c.d"], None),
    ];
    for (label, ways, writes, qs, want) in &cells {
        let ws: Vec<&str> = writes.iter().map(|s| s.as_str()).collect();
        ways_alike(&mut bad, label, ways, &ws, qs, *want);
    }
    report(bad, cells.iter().map(|c| c.1.len() + 1).sum());
}

#[test]
fn r2_the_other_meets_of_the_record_and_the_sibling() {
    let mut bad = Vec::new();
    let mut n = 0;
    for (kind, g, q) in [("pure", "g: (s -> s + 1)", "_.c.f 1"), ("env", GE, "_.c.f \"HOME\"")] {
        let later = format!("c: {{ {g} }}");
        let both = format!("{F}\n{later}");
        let reader = "c: { d: c.b + 1 }";
        let three = format!("{both}\n{reader}");
        let cells: Vec<(&str, Vec<(&str, &str)>, Vec<(&str, &str)>, Vec<&str>)> = vec![
            ("a status before the sibling's commit", vec![("c", F), ("e", &later), ("s", ""), ("C", "")], vec![("c", &both)], vec![q]),
            ("the sibling evolved twice, one commit", vec![("c", F), ("e", &later), ("e", &later), ("C", "")], vec![("c", &both)], vec![q]),
            ("the sibling evolved again once it is in HEAD", vec![("c", F), ("c", &later), ("e", &later)], vec![("c", &both)], vec![q]),
            ("a reader after it", vec![("c", F), ("c", &later), ("c", reader)], vec![("c", &three)], vec!["_.c.d"]),
            ("the sibling under the Q-170 shadow", vec![("c", F), ("S", &later), ("C", "")], vec![("c", &both)], vec![q]),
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
fn r3_a_root_name_written_later_one_root() {
    let mut bad = Vec::new();
    let cells: Vec<(&str, Vec<String>, Vec<&str>)> = vec![
        ("a root function that reads the environment", vec![F.into(), GE.into()], vec!["_.c.b", "_.c.f \"HOME\""]),
        ("a root value that reads the environment", vec!["c: { f: (y -> e) }".into(), "e: ~%Env.get \"HOME\"".into()], vec!["_.c.f 1"]),
        ("a pure root function", vec![F.into(), "g: (s -> s + 1)".into()], vec!["_.c.f 1"]),
    ];
    for (label, writes, qs) in &cells {
        let ws: Vec<&str> = writes.iter().map(|s| s.as_str()).collect();
        ways_alike(&mut bad, label, THREE, &ws, qs, None);
    }
    report(bad, cells.len() * 4);
}

#[test]
fn r4_an_arrow_reading_a_root_name_is_kept_as_written() {
    let mut bad = Vec::new();
    let r = "c: { d: c.b + 1 }";
    let cells: Vec<(&str, Vec<String>, Vec<&str>, &str)> = vec![
        // Moved by the ruling.
        ("a constant into the record", vec![format!("{GE}\n{F}"), "c: { d: 5 }".into()], vec!["_.c.d"], "697138803f56ab01"), // Q-183: a record of several literals stores the whole record as the frame; was 2c06e0fc84b2; AMENDED 2026-12-18 for Q-185 (the store form): was d1fe50bc64254723
        ("a reader elsewhere", vec![format!("{GE}\n{F}"), "e: c.b + 1".into()], vec!["_.e"], "00be56681ad17c42"), // AMENDED 2026-12-18 for Q-185 (the store form): was 57fef73df21f2959
        ("an unrelated write", vec![format!("g: (s -> s + 1)\n{F}"), "z: 1".into()], vec!["_.z", "_.c.f 1"], "312015976259f412"), // AMENDED 2026-12-18 for Q-185 (the store form): was e5917fb66fb392d6
        // Not moved: a reader of the record's own field beside it.
        ("a reader in the record", vec![format!("{GE}\n{F}"), r.into()], vec!["_.c.d"], "91f1b8848d91c121"), // AMENDED 2026-12-18 for Q-185 (the store form): was 9397f11695311d96
    ];
    for (label, writes, qs, root) in &cells {
        let ws: Vec<&str> = writes.iter().map(|s| s.as_str()).collect();
        three_ways_alike(&mut bad, label, &ws, qs, root);
    }
    report(bad, cells.len() * 4);
}

#[test]
fn g1_lexical_scope_and_collisions_as_they_were() {
    let mut bad = Vec::new();
    // The body was written where there is no `g`: the record's `g`, written
    // later, is not its name, any way.
    let cells: Vec<(&str, Vec<&str>)> = vec![
        ("an arrow a call made", vec!["mk: (x -> (y -> g y))\nc: { f: mk 1 }", GP]),
        ("an arrow a call made that reads its parameter", vec!["mk: (x -> (y -> g (y + x)))\nc: { f: mk 1 }", GP]),
        ("an arrow taken from another record", vec!["r: { h: (y -> g y) }\nc: { f: r.h }", GP]),
        ("an arrow taken from the root", vec!["h: (y -> g y)\nc: { f: h }", GP]),
    ];
    for (label, writes) in &cells {
        ways_alike(&mut bad, label, THREE, writes, &["_.c.f 1"], Some("_"));
    }
    // A value written twice is refused at its key, at once or later.
    for way in ["one", "com"] {
        let (steps, _, _) = grouped("g1-clash", way, &["c: { b: 2, g: (s -> s + 1), f: (y -> g y) }", "c: { b: 3 }"], &[]);
        check(&mut bad, &format!("c.b written twice [{way}]"), steps.contains("#conflict at c").to_string(), "true");
    }
    report(bad, cells.len() * 4 + 2);
}

#[test]
fn g2_roots_of_single_writes() {
    let mut bad = Vec::new();
    let cells: &[(&str, &str)] = &[
        // Not moved by the ruling.
        ("c: { b: 2, f: (y -> y + 1) }", "da243c14d2c2e759"),
        ("c: { b: 2, f: ((x, y) -> x + y), p: (x @int -> x + 1), r: (x @{ 4.. } -> x), /s: (y -> y + 1) }", "7af04f2563b4c3ef"),
        ("c: { b: 2, g: (s -> s + 1), f: (y -> g y) }", "2ae9cdad0713f57f"), // AMENDED 2026-12-18 for Q-185 (the store form): was d18b28d208ea2cea
        ("c: { f: (y -> ~%Env.get y) }", "906dd6152c742b48"),
        ("...~%Math", "23679d91e020fe14"),
        // Moved by the ruling (D141): an arrow reading a name its record does not hold.
        ("c: { b: 2, f: (y -> g y) }", "39e7c3fe51ce2196"), // AMENDED 2026-12-18 for Q-185 (the store form): was c2b586fca140c817
        ("g: (s -> ~%Env.get s)\nc: { b: 2, f: (y -> g y) }", "276a2243cd17e0ea"), // AMENDED 2026-12-18 for Q-185 (the store form): was feddbb8238d23174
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
            "one record, 1000 arrows calling a sibling written later",
            format!("c: {{ b: 2, {} }}", (0..1000).map(|i| format!("f{i}: (y -> g \"V{i}\")")).collect::<Vec<_>>().join(", ")),
            format!("c: {{ {GE} }}"),
        ),
        (
            "200 records each holding an arrow, each sibling written later",
            (0..200).map(|i| format!("r{i}: {{ b: {i}, f: (y -> g y) }}")).collect::<Vec<_>>().join("\n"),
            (0..200).map(|i| format!("r{i}: {{ {GE} }}")).collect::<Vec<_>>().join("\n"),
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
