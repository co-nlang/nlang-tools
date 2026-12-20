// Q-180 probe: an arrow that reads a root name, held in a record, takes a
// later reader. Inbox I-386 (Q-179 recon, 2026-12-14).
//
// SPEC_10 §2.3.1, the Q-105 clause: written as one file, as two evolves or as
// two commits, in any grouping, the reading is the same and the root does not
// depend on the grouping.
//
// v0.179.0: `g: (s -> ~%Env.get s)`, `c: { b: 2, f: (y -> g y) }` committed,
// then `c: { d: c.b + 1 }` is refused at evolve, `#conflict at c`; one file
// and two evolves take it, read `3`, one root. Any arrow whose effect label is
// read from a name of the universe does it: calling a root function that
// reads the environment, writes a file or draws, through `_.g`, a chain of
// two root functions, a pipe, an arrow returning `g` uncalled, an arrow
// reading a root value read from the environment. An arrow's label is what
// the names it reads say (predicted where it is built). Committed, the arrow
// is labelled from `g`; whether the answer prints back (Q-177's third
// spelling) was judged by reading the written arrow again where no universe
// is: there `g` is not found, the label is pure, the two differ, refused. The
// commit makes that meet in the write's universe (the root and the working
// set); the check at evolve, the late-bottom view and the other meets of the
// root and a write did not.
//
// r1 — each shape written three ways (one file; each evolved, one commit;
//      each committed): every step rc 0, the reading wanted, one root.
// r2 — the other meets: the reader with a status before its commit, evolved
//      twice in one session, evolved again once in HEAD, another reader
//      after it, a pin before it, a pin in its session, and the landing meet
//      under the Q-170 shadow: every step rc 0, the reading and the root of
//      the same writes in one file. And the same record written again once
//      it is in HEAD commits nothing and keeps the root (v0.179.0 makes a new
//      commit and another root: the arrow met with itself is built where `g`
//      is not seen, a pure body beside the labelled one).
// r3 — the other half, three ways, already one root on v0.179.0: a pure root
//      function, a function in another record, handed to a builtin, a
//      function of two arguments, a reader that calls the arrow, a constant,
//      a reader elsewhere, an unrelated write. Readings alike in every way
//      (the `;; %effect` marks some carry are I-327's), the root v0.179.0's.
// g1 — collisions as they were (a value written twice is refused at its
//      key); and three neighbours not this card (Inbox). Refused or as
//      written at once, never a third answer: an arrow whose frame holds a
//      sibling function (Q-177's spelling writes only arrows that bind
//      nothing); `g` pinned pure after the arrow, then a reader (the stored
//      label is the prediction made from the old `g`). Taken and read alike
//      every way (roots not pinned): the arrow committed before `g` is
//      written (its label is the prediction made then).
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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("root-name-later-reader-{tag}"));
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
    std::env::var_os("Q180_PRINT").is_some()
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

const GE: &str = "g: (s -> ~%Env.get s)";
const GA: &str = "g: (s -> ~%Io./append_file (\"a.log\", s))";
const R: &str = "c: { d: c.b + 1 }";

fn rec_g() -> String {
    format!("{GE}\nc: {{ b: 2, f: (y -> g y) }}")
}

#[test]
fn r1_written_later_as_written_at_once() {
    let mut bad = Vec::new();
    let rec = rec_g();
    let cells: Vec<(&str, Vec<String>, Vec<&str>, &str)> = vec![
        ("calling a root function that reads the environment", vec![rec.clone(), R.into()], vec!["_.c.d"], "3"),
        ("calling a root function that writes a file", vec![format!("{GA}\nc: {{ b: 2, f: (y -> g y) }}"), R.into()], vec!["_.c.d"], "3"),
        ("calling a root function that draws", vec!["g: (s -> ~%Math./random ())\nc: { b: 2, f: (y -> g y) }".into(), R.into()], vec!["_.c.d"], "3"),
        ("calling it through _.g", vec![format!("{GE}\nc: {{ b: 2, f: (y -> _.g y) }}"), R.into()], vec!["_.c.d"], "3"),
        ("a chain of two root functions", vec![format!("{GE}\ng2: (s -> g s)\nc: {{ b: 2, f: (y -> g2 y) }}"), R.into()], vec!["_.c.d"], "3"),
        ("a pipe into it", vec![format!("{GE}\nc: {{ b: 2, f: (y -> y |> g) }}"), R.into()], vec!["_.c.d"], "3"),
        ("returning it uncalled", vec![format!("{GE}\nc: {{ b: 2, f: (y -> g) }}"), R.into()], vec!["_.c.d"], "3"),
        ("reading a root value read from the environment", vec!["e: ~%Env.get \"HOME\"\nc: { b: 2, f: (y -> e) }".into(), R.into()], vec!["_.c.d"], "3"),
        ("dotted", vec![rec.clone(), "c.d: c.b + 1".into()], vec!["_.c.d"], "3"),
        ("the reader in a list", vec![rec.clone(), "c: { l: [c.b] }".into()], vec!["_.c.l.0"], "2"),
        ("three writes: the record, a reader, a reader of it", vec![rec.clone(), R.into(), "c: { e: c.d + 1 }".into()], vec!["_.c.e"], "4"),
        ("the later write also writes elsewhere", vec![rec.clone(), format!("{R}\nz: 0")], vec!["_.c.d"], "3"),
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
fn r2_the_other_meets_of_the_root_and_a_write() {
    let mut bad = Vec::new();
    let rec = rec_g();
    let both = format!("{rec}\n{R}");
    let at_five = format!("{GE}\nc: {{ b: 5, f: (y -> g y) }}\n{R}");
    let three = format!("{both}\nc: {{ e: c.d + 1 }}");
    let cells: Vec<(&str, Vec<(&str, &str)>, Vec<(&str, &str)>, Vec<&str>)> = vec![
        ("a status before the reader's commit", vec![("c", &rec), ("e", R), ("s", ""), ("C", "")], vec![("c", &both)], vec!["_.c.d"]),
        ("the reader evolved twice, one commit", vec![("c", &rec), ("e", R), ("e", R), ("C", "")], vec![("c", &both)], vec!["_.c.d"]),
        ("the reader evolved again once it is in HEAD", vec![("c", &rec), ("c", R), ("e", R)], vec![("c", &both)], vec!["_.c.d"]),
        ("another reader after it", vec![("c", &rec), ("c", R), ("c", "c: { e: c.d + 1 }")], vec![("c", &three)], vec!["_.c.e"]),
        ("a pin of c.b before it", vec![("c", &rec), ("p", "c.b: 5"), ("P", ""), ("c", R)], vec![("c", &at_five)], vec!["_.c.d"]),
        ("a pin of c.b in its session", vec![("c", &rec), ("e", R), ("p", "c.b: 5"), ("P", "")], vec![("c", &both), ("p", "c.b: 5"), ("P", "")], vec!["_.c.d", "_.c.b"]),
        ("the reader under the Q-170 shadow", vec![("c", &rec), ("S", R), ("C", "")], vec![("c", &both)], vec!["_.c.d"]),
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
    // The same record written again once it is in HEAD: nothing to commit,
    // the root stays (v0.179.0: a new commit and another root — the arrow
    // met with itself is built where `g` is not seen).
    let w = Ws::new("r2-again");
    w.evolve(&rec);
    w.commit();
    let before = w.root_tail();
    let (_, er, _) = w.evolve(&rec);
    let (o, cr, _) = w.commit();
    let said = o.contains("already in HEAD") || o.contains("Nothing to commit");
    check(&mut bad, "the same record written again", format!("e{er} c{cr} {said} {}", w.root_tail()), &format!("e0 c1 true {before}"));
    report(bad, cells.len() * 2 + 1);
}

#[test]
fn r3_the_other_half_one_root_as_before() {
    let mut bad = Vec::new();
    let rec = rec_g();
    let cells: Vec<(&str, Vec<String>, Vec<&str>, &str)> = vec![
        ("calling a pure root function", vec!["g: (s -> s + 1)\nc: { b: 2, f: (y -> g y) }".into(), R.into()], vec!["_.c.d", "_.c.f 1"], "177158933708fb03"), // AMENDED 2026-12-18 for Q-185 (the store form): was fe043a4fd0d72a4f
        ("calling a function held in another record", vec!["h: { g: (s -> ~%Env.get s) }\nc: { b: 2, f: (y -> h.g y) }".into(), R.into()], vec!["_.c.d"], "ef5f450b33668da9"), // AMENDED 2026-12-18 for Q-185 (the store form): was d3adc26980232ddd
        ("handing the root function to a builtin", vec![format!("{GE}\nc: {{ b: 2, f: (y -> ~%List./map ([y], g)) }}"), R.into()], vec!["_.c.d"], "3bbe5cb355f8a5ce"), // AMENDED 2026-12-18 for Q-185 (the store form): was 8cd3814f02f5714d
        ("a root function of two arguments", vec!["g: (s -> t -> ~%Env.get s)\nc: { b: 2, f: (y -> g y 1) }".into(), R.into()], vec!["_.c.d"], "62917acc63b3b65b"), // AMENDED 2026-12-18 for Q-185 (the store form): was 06c6b67f8fe5269b
        ("a reader that calls the arrow", vec![rec.clone(), "c: { d: c.f \"HOME\" }".into()], vec!["_.c.b"], "65e36d7d356d45a3"), // AMENDED 2026-12-18 for Q-185 (the store form): was 5ed895603befdc53
        ("a constant into the record", vec![rec.clone(), "c: { d: 5 }".into()], vec!["_.c.d"], "697138803f56ab01"), // Q-182 (D141): an arrow reading a name its record does not hold is kept as written; was 3685e0e87c07 / Q-183: a record of several literals stores the whole record as the frame; was 2c06e0fc84b2; AMENDED 2026-12-18 for Q-185 (the store form): was d1fe50bc64254723
        ("a reader elsewhere", vec![rec.clone(), "e: c.b + 1".into()], vec!["_.e"], "00be56681ad17c42"), // Q-182 (D141): an arrow reading a name its record does not hold is kept as written; was 773359ecd7af; AMENDED 2026-12-18 for Q-185 (the store form): was 57fef73df21f2959
        ("an unrelated write", vec![rec.clone(), "z: 1".into()], vec!["_.z", "_.c.b"], "d3c155f4ba2e76c2"), // Q-182 (D141): an arrow reading a name its record does not hold is kept as written; was f8d412575fc6; AMENDED 2026-12-18 for Q-185 (the store form): was 7541261024255e67
        ("the arrow written after the reader", vec![format!("{GE}\nc: {{ b: 2, d: c.b + 1 }}"), "c: { f: (y -> g y) }".into()], vec!["_.c.d"], "91f1b8848d91c121"), // AMENDED 2026-12-18 for Q-185 (the store form): was 47e17f2412596902
    ];
    for (label, writes, qs, root) in &cells {
        let ws: Vec<&str> = writes.iter().map(|s| s.as_str()).collect();
        three_ways_alike(&mut bad, label, &ws, qs, root);
    }
    report(bad, cells.len() * 4);
}

#[test]
fn g1_collisions_and_neighbours_as_they_were() {
    let mut bad = Vec::new();
    let rec = rec_g();
    // A value written twice is refused at its key, at once or later.
    for way in ["one", "com"] {
        let (steps, _, _) = grouped("g1-clash", way, &[&rec, "c: { b: 3 }"], &[]);
        check(&mut bad, &format!("c.b written twice [{way}]"), steps.contains("#conflict at c").to_string(), "true");
    }
    // Not this card (Inbox), each refused or as written at once — never a
    // third answer. An arrow whose frame holds a sibling function:
    let ws = ["c: { b: 2, g: (s -> ~%Env.get s), f: (y -> g y) }", R];
    let (one, _, one_root) = grouped("g1-sib-one", "one", &ws, &["_.c.d"]);
    let (com, com_reads, com_root) = grouped("g1-sib-com", "com", &ws, &["_.c.d"]);
    let refused = com.contains("#conflict at c");
    let as_once = com == "e0c0e0c0" && com_reads == "3" && com_root == one_root && one == "e0c0";
    check(&mut bad, "an arrow whose frame holds a sibling function, a later reader", (refused || as_once).to_string(), "true");
    // `g` pinned to a pure function after the arrow, then the reader: its
    // label is still the one predicted from the old `g`.
    let w = Ws::new("g1-pin-g");
    let rcs = stepped(&w, &[("c", &rec), ("p", "g: (s -> s)"), ("P", ""), ("c", R)]);
    let d = Ws::new("g1-pin-g-direct");
    stepped(&d, &[("c", &format!("g: (s -> s)\nc: {{ b: 2, f: (y -> g y) }}\n{R}"))]);
    let refused = rcs.ends_with("e1c1");
    let as_once = rcs == "e0c0 p0 P0 e0c0" && w.read("_.c.d") == "3" && w.root_tail() == d.root_tail();
    check(&mut bad, "g pinned pure after the arrow, then a reader", (refused || as_once).to_string(), "true");
    // The arrow committed before `g` is written: each way takes it and reads
    // alike (the roots are not this card's).
    let ws = ["c: { b: 2, f: (y -> g y) }", GE];
    let reads: Vec<String> = ["one", "ev", "com"].iter().map(|way| {
        let (steps, reads, _) = grouped("g1-g-later", way, &ws, &["_.c.b", "_.c.f \"HOME\""]);
        format!("{} {reads}", steps.chars().filter(|c| c.is_ascii_digit()).all(|c| c == '0'))
    }).collect();
    check(&mut bad, "the arrow before g is written [readings one ev com]", reads.join(" | "), &[reads[0].clone(), reads[0].clone(), reads[0].clone()].join(" | "));
    report(bad, 5);
}

#[test]
fn g2_roots_of_single_writes_do_not_move() {
    let mut bad = Vec::new();
    let cells: &[(&str, &str)] = &[
        ("g: (s -> ~%Env.get s)\nc: { b: 2, f: (y -> g y) }", "276a2243cd17e0ea"), // Q-182 (D141): an arrow reading a name its record does not hold is kept as written; was 3f7c83a268c6; AMENDED 2026-12-18 for Q-185 (the store form): was feddbb8238d23174
        ("g: (s -> ~%Io./append_file (\"a.log\", s))\nc: { b: 2, f: (y -> g y) }", "af2e432d1786a305"), // Q-182 (D141): an arrow reading a name its record does not hold is kept as written; was 1e9493e9795d; AMENDED 2026-12-18 for Q-185 (the store form): was d1ae6b4bc9fef19a
        ("e: ~%Env.get \"HOME\"\nc: { b: 2, f: (y -> e) }", "daafef04359f2f38"), // Q-182 (D141): an arrow reading a name its record does not hold is kept as written; was ca94184a63ab; AMENDED 2026-12-18 for Q-185 (the store form): was f1e7bb86c5cf54de
        ("g: (s -> s + 1)\nc: { b: 2, f: (y -> g y) }", "71269df661d39e96"), // Q-182 (D141): an arrow reading a name its record does not hold is kept as written; was 985bb6164643; AMENDED 2026-12-18 for Q-185 (the store form): was 17a48b425240b797
        ("g: (s -> ~%Env.get s)\nf: (y -> g y)", "71372fccea0c5452"),
        ("c: { b: 2, f: (y -> g y) }", "39e7c3fe51ce2196"), // Q-182 (D141): an arrow reading a name its record does not hold is kept as written; was 0050d7d09f91; AMENDED 2026-12-18 for Q-185 (the store form): was c2b586fca140c817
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
            "one record, 1000 arrows calling a root function that reads the environment",
            format!("{GE}\nc: {{ b: 2, {} }}", (0..1000).map(|i| format!("f{i}: (y -> g \"V{i}\")")).collect::<Vec<_>>().join(", ")),
            "c: { d: c.b + 1 }".to_string(),
        ),
        (
            "200 records each holding one",
            format!("{GE}\n{}", (0..200).map(|i| format!("r{i}: {{ b: {i}, f: (y -> g y) }}")).collect::<Vec<_>>().join("\n")),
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
