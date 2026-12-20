// Q-165 probe: a name on another frame is another coordinate. A bare name
// is looked up on the frames around it and is the coordinate of the frame
// it is found on; the same spelling found on another record, another call's
// frame or a list's record is another coordinate. Following one to the
// other is a chain and reads what the chain ends at; only coming back to a
// coordinate already being read is a ring.
//
// SPEC_12 §1.1 rule 1: a cycle is the node path being observed already on
// the observation stack. Rule 2: a ring whose every hop is a pure reference
// is Top, `%cause` `#static_cycle`; a ring with a transform hop is
// `#divergent` (§2.2). Rule 3: the same at the root and at any depth. Since
// v0.164.0 the same section says the same reference is the same path
// resolved in the same frames.
//
// v0.164.0 (Inbox I-367; the same since v0.150.0 at least): a name being
// read is remembered by its spelling alone. `p: { b: 5, a: b }`,
// `r: { b: p.a, x: b }`: `_.r.x` reads `_ ;; %cause: #static_cycle`
// (r.x → r.b → p.a → p.b = 5); renamed, `p: { c: 5, a: c }`, it reads 5.
// The same with three records, a record inside the one read, a field of a
// field, records in a list, and in `oo eval`. With a transform on the way —
// `p.a` is `b + 1`, `b` is a function's parameter, `b` is read inside a
// function on the other record — it reads `_|_ ;; %cause: #divergent`, and
// commit prints `#divergent at r.x` and stores the bottom.
//
// r1 — a false ring of pure hops: two and three records, an inner record, a
//      field of a field, records in a list, `oo eval`; read whole, as an
//      operand, compared, met, in a list, stored. Beside them, shapes of
//      one spelling that v0.164.0 already reads right.
// r2 — a false ring with a transform hop: arithmetic, a parameter of the
//      same spelling, a function on the other record; commit says nothing.
// r3 — true rings stay rings: in a record, across two records, through
//      paths, in a record a call made, in a list's record, at the root, in
//      `oo eval`; a reader's own transform, list or call outside a ring
//      leaves the ring static; a transform ring and a ring through a call
//      are divergent.
// r4 — roots: a file holding a false ring keeps its root; a file where
//      commit stored the false `#divergent` moves to the value's root. An
//      effect reached through a false ring is done once.
//
// Not here: a ring of references (Q-164); what members a static cycle
// lists (display).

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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("nameframe-{tag}"));
        let root = scratch.path().to_path_buf();
        let ws = root.join("ws");
        fs::create_dir_all(&ws).unwrap();
        Ws { _scratch: scratch, root, ws }
    }

    /// Run `oo` capped at 3 GB, killed after 60 s: (output, rc). The output
    /// goes to a file, not a pipe.
    fn oo(&self, args: &[&str]) -> (String, i32) {
        let out_path = self.root.join("out.txt");
        let out = fs::File::create(&out_path).expect("output file");
        let err = out.try_clone().expect("output file");
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg("ulimit -v 3000000; exec \"$0\" \"$@\"")
            .arg(env!("CARGO_BIN_EXE_oo"))
            .args(args)
            .current_dir(&self.ws)
            .env("OO_IDENTITY", self.root.join("identity"))
            .env("OO_NODE_HOME", self.root.join("node-home"))
            .env_remove("OO_Q117_SHADOW")
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err));
        let mut child = cmd.spawn().expect("oo runs");
        let start = Instant::now();
        loop {
            if child.try_wait().expect("wait").is_some() {
                break;
            }
            if start.elapsed() > Duration::from_secs(60) {
                let _ = child.kill();
                let _ = child.wait();
                return ("DID NOT RETURN".into(), -1);
            }
            std::thread::sleep(Duration::from_millis(10));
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
        squash(&self.oo(&["eval", "--", q]).0)
    }

    /// The source evolved and committed: "e<rc>/c<rc>", and whether commit
    /// printed a bottom (`#divergent`, `#conflict`, `#static_cycle`).
    fn write(&self, name: &str, src: &str) -> (String, bool) {
        fs::write(self.ws.join(name), format!("{src}\n")).unwrap();
        let (_, er) = self.oo(&["evolve", name]);
        let (said, cr) = self.oo(&["commit", "-m", "c"]);
        let bottom = said.contains("#divergent") || said.contains("#conflict") || said.contains("#static_cycle");
        (format!("e{er}/c{cr}"), bottom)
    }

    /// The bytes the effect has written.
    fn bytes(&self) -> usize {
        fs::read(self.ws.join("a.log")).map(|b| b.len()).unwrap_or(0)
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

fn print() -> bool {
    std::env::var_os("Q165_PRINT").is_some()
}

/// What a reading must be. `TOP`: Top read whole — it starts with `_`, is
/// not `_|_`, and holds no reference (a caused Top prints `_` or
/// `_ ;; %cause: …`; which of the two is display, not this card).
const TOP: &str = "TOP";

fn check(bad: &mut Vec<String>, label: &str, got: String, want: &str) {
    let ok = if want == TOP {
        got.starts_with('_') && !got.starts_with("_|_") && !got.contains("<<") && !got.contains("#blur")
    } else {
        got == want
    };
    if !ok {
        bad.push(format!("{label}\n      got:  {got}\n      want: {want}"));
    }
}

fn report(bad: Vec<String>, of: usize) {
    assert!(bad.is_empty(), "{} of {} wrong:\n{}", bad.len(), of, bad.join("\n"));
}

// (a file; its readings: (label, what is read, the reading))
type Group = (&'static str, Vec<(&'static str, &'static str, &'static str)>);

/// Each file written and committed in its own directory, then read. `quiet`:
/// commit must print no bottom.
fn readings(groups: &[Group], tag: &str, quiet: bool) -> (Vec<String>, usize) {
    let mut bad = Vec::new();
    let mut n = 0;
    for (i, (src, cells)) in groups.iter().enumerate() {
        let w = Ws::new(&format!("{tag}-{i}"));
        let (st, bottom) = w.write("f.n", src);
        let short: String = src.chars().take(60).collect();
        check(&mut bad, &format!("`{short}` evolve/commit"), st, "e0/c0");
        if quiet {
            n += 1;
            let said = if bottom { "commit printed a bottom" } else { "quiet" };
            check(&mut bad, &format!("`{short}` commit"), said.into(), "quiet");
        }
        for (label, q, want) in cells.iter() {
            n += 1;
            let got = w.read(q);
            if print() {
                println!("{tag}\t{label}\t{q}\t{got}");
            }
            check(&mut bad, &format!("{label}: `{short}` | {q}"), got, want);
        }
    }
    (bad, n)
}

const TWO: &str = "p: { b: 5, a: b }\nr: { b: p.a, x: b }\nk: r.x + 1\nm: [r.x]";

#[test]
fn r1_a_false_ring_of_pure_hops_is_a_chain() {
    let groups: Vec<Group> = vec![
        (TWO, vec![
            ("two records", "_.r.x", "5"),
            ("its %cause", "_.r.x.%cause", "_"),
            ("as an operand", "_.r.x + 1", "6"),
            ("compared", "_.r.x = 5", "#true"),
            ("in a meet", "_.r.x & 5", "5"),
            ("in a list", "[_.r.x]", "[5]"),
            ("stored, computed", "_.k", "6"),
            ("stored in a list", "_.m", "[5]"),
            ("the hop itself", "_.r.b", "5"),
            ("the other record", "_.p.a", "5"),
        ]),
        ("p: { b: 5, a: b }\nq: { b: p.a, a: b }\nr: { b: q.a, x: b }", vec![
            ("three records", "_.r.x", "5"),
            ("the middle one", "_.q.a", "5"),
        ]),
        ("r: { b: s.a, s: { b: 5, a: b }, x: b }", vec![
            ("an inner record", "_.r.x", "5"),
            ("its %cause", "_.r.x.%cause", "_"),
        ]),
        ("p: { b: { v: 5 }, a: b.v }\nr: { b: p.a, x: b }", vec![
            ("a field of a field", "_.r.x", "5"),
        ]),
        ("l: [{ b: 5, a: b }, { b: l.0.a, a: b }]", vec![
            ("records in a list", "_.l.1.a", "5"),
            ("its %cause", "_.l.1.a.%cause", "_"),
        ]),
        ("x: 1", vec![
            ("in oo eval", "{ p: { b: 5, a: b }, r: { b: p.a, x: b } }.r.x", "5"),
            ("in oo eval, as an operand", "{ p: { b: 5, a: b }, r: { b: p.a, x: b } }.r.x + 0", "5"),
        ]),
        // One spelling in two places that v0.164.0 reads right already.
        ("p: { c: 5, a: c }\nr: { b: p.a, x: b }", vec![("renamed", "_.r.x", "5")]),
        ("b: 5\nq: b\nr: { b: q, x: b }", vec![("the root's b and a record's b", "_.r.x", "5")]),
        ("mk: (s -> { b: s, a: b })\nq: mk 5\np: mk (q.a)", vec![("two calls' records", "_.p.a", "5")]),
        ("get: (t -> t.a)\nq: { a: 5 }\np: { a: get q }\nw: get p", vec![("a parameter's path twice", "_.w", "5")]),
        ("mk: (v -> (u -> v))\nf: mk 5\ng: mk (f 0)", vec![("a closure's name twice", "_.g 0", "5")]),
        ("r: { b: 5, s: { b: r.b, a: b }, x: s.a }", vec![("an inner b reading the outer", "_.r.x", "5")]),
    ];
    let (bad, n) = readings(&groups, "r1", false);
    report(bad, n);
}

#[test]
fn r2_a_false_ring_with_a_transform_is_a_chain() {
    let groups: Vec<Group> = vec![
        ("p: { b: 5, a: b + 1 }\nr: { b: p.a, x: b }", vec![
            ("arithmetic on the way", "_.r.x", "6"),
            ("its %cause", "_.r.x.%cause", "_"),
            ("as an operand", "_.r.x + 1", "7"),
        ]),
        ("g: (b -> b)\nr: { b: g (1 + 1), x: b }", vec![
            ("a parameter of the same spelling", "_.r.x", "2"),
            ("its %cause", "_.r.x.%cause", "_"),
        ]),
        ("p: { b: 5, f: (u -> b) }\nr: { b: p.f 0, x: b }", vec![
            ("a function on the other record", "_.r.x", "5"),
            ("its %cause", "_.r.x.%cause", "_"),
        ]),
    ];
    let (bad, n) = readings(&groups, "r2", true);
    report(bad, n);
}

#[test]
fn r3_a_true_ring_stays_a_ring() {
    let groups: Vec<Group> = vec![
        ("r: { a: b, b: a }", vec![("in a record", "_.r.a", TOP), ("its %cause", "_.r.a.%cause", "#static_cycle")]),
        ("r: { a: a }", vec![("of one", "_.r.a.%cause", "#static_cycle")]),
        ("p: { a: b, b: r.x }\nr: { x: p.a }", vec![
            ("across two records", "_.p.a", TOP),
            ("its %cause", "_.p.a.%cause", "#static_cycle"),
            ("from the other side", "_.r.x.%cause", "#static_cycle"),
        ]),
        ("p: { b: r.b }\nr: { b: p.b, x: b }", vec![("through paths", "_.r.x.%cause", "#static_cycle")]),
        ("p: { b: r.b, a: b }\nr: { b: p.a, x: b }", vec![
            ("one spelling, two records, a true ring", "_.r.x", TOP),
            ("its %cause", "_.r.x.%cause", "#static_cycle"),
        ]),
        ("r: { b: s.a, s: { a: r.b }, x: b }", vec![("an inner record", "_.r.x.%cause", "#static_cycle")]),
        ("mk: (s -> { a: b, b: a, c: s })\np: mk 1", vec![
            ("in a record a call made", "_.p.a.%cause", "#static_cycle"),
            ("a sibling of it", "_.p.c", "1"),
        ]),
        ("l: [{ a: b, b: a }]", vec![("in a list's record", "_.l.0.a.%cause", "#static_cycle")]),
        ("a: b\nb: a", vec![("at the root", "_.a", TOP), ("its %cause", "_.a.%cause", "#static_cycle")]),
        // A reader's own transform is not on the ring (SPEC_12 §1.1, Q-091).
        ("r: { a: b, b: a, x: a + 1 }", vec![
            ("a transform outside the ring", "_.r.x", "_"),
            ("its %cause", "_.r.x.%cause", "_"),
            ("the ring's own %cause", "_.r.a.%cause", "#static_cycle"),
        ]),
        ("r: { a: b, b: a, x: [a] }", vec![("a list of the ring", "_.r.x.0.%cause", "#static_cycle")]),
        ("f: (t -> t)\nr: { a: b, b: a, x: f a }", vec![
            ("a call on the ring", "_.r.x", TOP),
            ("its %cause", "_.r.x.%cause", "#static_cycle"),
        ]),
        ("r: { a: b + 1, b: a }", vec![("a transform ring", "_.r.a", "_|_ ;; %cause: #divergent")]),
        ("f: (t -> t.a)\nr: { a: f r }", vec![("a ring through a call", "_.r.a", "_|_ ;; %cause: #divergent")]),
        ("x: 1", vec![
            ("in oo eval", "({ r: { a: b, b: a } }.r.a).%cause", "#static_cycle"),
            ("in oo eval, at the top", "({ a: b, b: a }.a).%cause", "#static_cycle"),
        ]),
    ];
    let (bad, n) = readings(&groups, "r3", false);
    report(bad, n);
}

#[test]
fn r4_roots_and_an_effect() {
    let mut bad = Vec::new();
    let mut n = 0;
    // A file holding a false ring keeps v0.164.0's root; where commit stored
    // the false `#divergent`, the root is the value's.
    let roots: &[(&str, &str)] = &[
        ("p: { b: 5, a: b }\nr: { b: p.a, x: b }", "5a0c6f467dd80cd7"), // AMENDED 2026-12-18 for Q-185 (the store form): was b124dd68bb3414b2
        ("p: { b: 5, a: b }\nr: { b: p.a, x: b }\nk: r.x + 1", "5e02e5d8f58a76f0"), // AMENDED 2026-12-18 for Q-185 (the store form): was 11244c8b31a4297f
        ("l: [{ b: 5, a: b }, { b: l.0.a, a: b }]", "68adcaa4227bc4f0"), // AMENDED 2026-12-18 for Q-185 (ruling 5): a reader in a record in a list is stored as the reader; was f0371742af0d8557
        ("r: { a: b, b: a }", "d14416022592cad0"), // AMENDED 2026-12-18 for Q-185 (the store form): was 5bb80059365566ee
        ("r: { a: b + 1, b: a }", "2d257de28a67f2d6"), // AMENDED 2026-12-18 for Q-185 (the store form): was 1e498c0b2ee90764
        ("p: { c: 5, a: c }\nr: { b: p.a, x: b }", "20dc9a16ec91864d"), // AMENDED 2026-12-18 for Q-185 (the store form): was ab76e2bc831da59d
        ("g: (b -> b)\nr: { b: g (1 + 1), x: b }", "6137d12da5adc5fa"), // AMENDED 2026-12-18 for Q-185 (the store form): was 773edad856515ca8
        ("p: { b: 5, a: b + 1 }\nr: { b: p.a, x: b }", "0b3d51b472683a5f"), // AMENDED 2026-12-18 for Q-185 (the store form): was 654a983b7893a023
        ("p: { b: 5, f: (u -> b) }\nr: { b: p.f 0, x: b }", "3b33f81fb931d3e8"), // AMENDED 2026-12-18 for Q-185 (the store form): was 3047e624b9bc783b
    ];
    for (i, (src, want)) in roots.iter().enumerate() {
        n += 1;
        let w = Ws::new(&format!("r4-root-{i}"));
        let (st, _) = w.write("f.n", src);
        let got = format!("{st} {}", w.root_tail());
        if print() {
            println!("r4\troot {i}\t{got}");
        }
        let short: String = src.chars().take(60).collect();
        check(&mut bad, &format!("root of `{short}`"), got, &format!("e0/c0 {want}"));
    }
    // An effect reached through a false ring: done once (at commit, as
    // v0.164.0 does it), and read.
    let effects: &[(&str, &str)] = &[
        ("p: { b: ~%Io./append_file (\"a.log\", \"x\"), a: b }\nr: { b: p.a, x: b }", "_.r.x"),
        ("g: (b -> b)\nr: { b: g (~%Io./append_file (\"a.log\", \"x\")), x: b }", "_.r.x"),
    ];
    for (i, (src, q)) in effects.iter().enumerate() {
        n += 1;
        let w = Ws::new(&format!("r4-effect-{i}"));
        fs::write(w.ws.join("f.n"), format!("{src}\n")).unwrap();
        let (_, er) = w.oo(&["evolve", "f.n"]);
        let after_evolve = w.bytes();
        let (_, cr) = w.oo(&["commit", "-m", "c"]);
        let after_commit = w.bytes();
        let r = w.read(q);
        let got = format!("e{er}/c{cr} bytes {after_evolve} {after_commit} {} | {r}", w.bytes());
        if print() {
            println!("r4\teffect {i}\t{got}");
        }
        check(&mut bad, &format!("an effect through a false ring {i}"), got, "e0/c0 bytes 0 1 1 | #true ;; %effect: #io");
    }
    report(bad, n);
}
