// Q-164 probe: a chain of references reads to its end; a ring of references
// is a static cycle. A field holding `<<_.b>>` read collapsed, as an
// operand, inside a list or a record, or through `<<…>>`, reads what the
// chain of references ends at, as the same chain written with names does;
// references that come round to one already followed are a ring of pure
// references, a caused Top `#static_cycle`, as a ring of names is.
//
// SYNTAX_07 §4 #7: `<<x>>.field` and `x.field` are equivalent. §2 #4: a path
// in `<<…>>` is a live reference; observing through it sees what the
// coordinate holds when observed. SPEC_12 §1.1: a ring whose every hop is a
// pure reference — a bare name or a pure path reference, alias chains and
// coordinate projections — is Top, its `%cause` `#static_cycle`; the same
// at the root and at any depth (rule 3). TAG_REGISTRY: `#no_coordinate` is
// the Top of a coordinate an open record does not define.
//
// v0.163.0 (Inbox I-365; rings the same since v0.161.0 at least, chains cut
// at 8 hops before Q-162): a reference is followed at most 64 times and
// remembers nothing it followed. A field read through a chain of 67 or
// more reads `_ ;; %cause: #no_coordinate`; a chain of three or more read
// whole prints a reference halfway (`_.a1` ⟹ `<<_.a3>>`), is not `=` to its
// end, and `+ 0` on four conflicts. A ring of references prints a
// reference, its `%cause` is `_`, a field of it reads `#no_coordinate`,
// `+ 1` and `& 5` conflict and `=` answers `#false`; a ring mixing a name
// and a reference reads `#blur` `#fuel_exhausted`. And the other way: two
// references spelled `<<b>>` in records two calls made read as one ring
// (`#static_cycle`) where they are a chain to `5`.
//
// r1 — a field read through a chain of 66 to 300 references, collapsed and
//      structural; a chain alternating references and names.
// r2 — a chain of three and four read whole: printed, as an operand, in a
//      list, in a record, `=`, through `<<…>>`, stored in a field.
// r3 — rings: of one, two, three references; a reference and a name either
//      way; inside a record; through a field; a chain into a ring; read
//      whole, consumed, and a field of it; a ring in a record a call made;
//      and not a ring: the same spelling in two calls' records.
// r4 — the roots of files holding chains and rings are v0.163.0's (a ring
//      consumed in a stored field excepted); an effect reached through a
//      chain is done once; a reference to an atom and rings of names read
//      as they did.
// r5 — a stored reference of two or more segments, called (I-065, the call
//      half): `q: <<f.h.i>>` then `_.q "x"`, `"x" |> _.q`, `<<_.f.h.i>> "x"`,
//      a call stored in a field and in a list; with an effect, in either
//      order of writing: one root, the effect done once. v0.163.0 answers
//      `_|_ ;; %cause: #conflict` and does the effect no times.
//
// Not here: a chain longer than the budget (it ends at the horizon, as a
// chain of names does; a chain of 4000 takes a minute to evolve); commit
// printing `#conflict at k` for a computation over a reference (I-066).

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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("refchain-{tag}"));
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

    /// The source evolved and committed: "e<rc>/c<rc>".
    fn write(&self, name: &str, src: &str) -> String {
        fs::write(self.ws.join(name), format!("{src}\n")).unwrap();
        let (_, er) = self.oo(&["evolve", name]);
        let (_, cr) = self.oo(&["commit", "-m", "c"]);
        format!("e{er}/c{cr}")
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
    std::env::var_os("Q164_PRINT").is_some()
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
type Group = (String, Vec<(&'static str, &'static str, &'static str)>);

/// Each file written and committed in its own directory, then read.
fn readings(groups: &[Group], tag: &str) -> (Vec<String>, usize) {
    let mut bad = Vec::new();
    let mut n = 0;
    for (i, (src, cells)) in groups.iter().enumerate() {
        let w = Ws::new(&format!("{tag}-{i}"));
        let st = w.write("f.n", src);
        let short: String = src.chars().take(60).collect();
        check(&mut bad, &format!("`{short}` evolve/commit"), st, "e0/c0");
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

/// `a1: <<_.a2>>` … `a{n-1}: <<_.a{n}>>`, `a{n}: end` (`names`: `a{i}: _.a{i+1}`;
/// `mixed`: references at odd `i`, names at even).
fn chain(n: usize, kind: &str, end: &str) -> String {
    let mut s = String::new();
    for i in 1..n {
        let r = match kind {
            "names" => format!("_.a{}", i + 1),
            "mixed" if i % 2 == 0 => format!("_.a{}", i + 1),
            _ => format!("<<_.a{}>>", i + 1),
        };
        s.push_str(&format!("a{i}: {r}\n"));
    }
    s.push_str(&format!("a{n}: {end}"));
    s
}

const FIELD: &[(&str, &str, &str)] = &[
    ("a field, collapsed", "_.a1.x", "1"),
    ("a field, structural", "<<_.a1>>.x", "1"),
    ("the field's %cause", "_.a1.x.%cause", "_"),
    ("the node's %kind", "_.a1.%kind", "#combo"),
    ("the node's %kind, structural", "<<_.a1>>.%kind", "#combo"),
];

#[test]
fn r1_a_field_read_through_a_long_chain_of_references() {
    let mut groups: Vec<Group> = Vec::new();
    for n in [2, 64, 66, 67, 100, 300] {
        groups.push((chain(n, "refs", "{ x: 1 }"), FIELD.to_vec()));
    }
    groups.push((chain(67, "mixed", "{ x: 1 }"), FIELD.to_vec()));
    groups.push((chain(67, "names", "{ x: 1 }"), FIELD.to_vec()));
    let (bad, n) = readings(&groups, "r1");
    report(bad, n);
}

const WHOLE_ATOM: &[(&str, &str, &str)] = &[
    ("read whole", "_.a1", "5"),
    ("through <<…>>", "<<_.a1>>", "5"),
    ("as an operand", "_.a1 + 0", "5"),
    ("in a meet", "_.a1 & 5", "5"),
    ("compared", "_.a1 = 5", "#true"),
    ("in a list", "[_.a1]", "[5]"),
    ("in a record", "{ k: _.a1 }.k", "5"),
    ("stored in a field", "_.k", "5"),
    ("stored in a list", "_.m", "[5]"),
];

const WHOLE_NODE: &[(&str, &str, &str)] = &[
    ("read whole", "_.a1", "{ x: 1 }"),
    ("through <<…>>", "<<_.a1>>", "{ x: 1 }"),
    ("in a list", "[_.a1]", "[{ x: 1 }]"),
    ("stored in a field", "_.k", "{ x: 1 }"),
];

#[test]
fn r2_a_chain_of_references_read_whole() {
    let mut groups: Vec<Group> = Vec::new();
    for n in [2, 3, 4] {
        groups.push((format!("{}\nk: _.a1\nm: [_.a1]", chain(n, "refs", "5")), WHOLE_ATOM.to_vec()));
        groups.push((format!("{}\nk: _.a1", chain(n, "refs", "{ x: 1 }")), WHOLE_NODE.to_vec()));
    }
    groups.push((format!("{}\nk: _.a1\nm: [_.a1]", chain(4, "names", "5")), WHOLE_ATOM.to_vec()));
    let (bad, n) = readings(&groups, "r2");
    report(bad, n);
}

const RING: &[(&str, &str, &str)] = &[
    ("read whole", "_.a", TOP),
    ("its %cause", "_.a.%cause", "#static_cycle"),
    ("as an operand", "_.a + 1", "_"),
    ("in a meet", "_.a & 5", "5"),
    ("compared", "_.a = _.b", "#true"),
    ("a field of it", "_.a.x", "_"),
    ("a field's %cause", "_.a.x.%cause", "_"),
    ("its %kind", "_.a.%kind", "_"),
];

#[test]
fn r3_a_ring_of_references_is_a_static_cycle() {
    let mut groups: Vec<Group> = vec![
        ("a: <<_.a>>\nb: <<_.a>>".into(), RING.to_vec()),
        ("a: <<_.b>>\nb: <<_.a>>".into(), RING.to_vec()),
        ("a: <<_.b>>\nb: <<_.c>>\nc: <<_.a>>".into(), RING.to_vec()),
        ("a: <<_.b>>\nb: _.a".into(), RING.to_vec()),
        ("a: _.b\nb: <<_.a>>".into(), RING.to_vec()),
        ("a: _.b\nb: _.a".into(), RING.to_vec()),
        ("z: <<_.a>>\na: <<_.b>>\nb: <<_.a>>".into(), vec![
            ("a chain into a ring", "_.z", TOP),
            ("its %cause", "_.z.%cause", "#static_cycle"),
            ("a field of it", "_.z.x.%cause", "_"),
        ]),
        ("c: { a: <<_.c.b>>, b: <<_.c.a>> }".into(), vec![
            ("a ring in a record", "_.c.a", TOP),
            ("its %cause", "_.c.a.%cause", "#static_cycle"),
            ("a field of it", "_.c.a.x.%cause", "_"),
        ]),
        ("a: <<_.b.x>>\nb: { x: <<_.a>> }".into(), vec![
            ("a ring through a field", "_.a", TOP),
            ("its %cause", "_.a.%cause", "#static_cycle"),
            ("the field", "_.b.x", TOP),
            ("the field's %cause", "_.b.x.%cause", "#static_cycle"),
        ]),
        ("a: <<_.b>>\nb: <<_.a>>\nk: { p: _.a, q: _.a + 1, r: [_.a] }".into(), vec![
            ("consumed in stored fields", "_.k.q", "_"),
            ("held in a stored field", "_.k.p.%cause", "#static_cycle"),
            ("held in a stored list", "_.k.r.0.%cause", "#static_cycle"),
        ]),
        // Two references of the same spelling, written in records two calls
        // made, are two coordinates: following one to the other is a chain.
        ("mk: (s -> { a: <<b>>, b: s })\nq: mk 5\np: mk (<<_.q.a>>)".into(), vec![
            ("the same spelling in two frames is a chain", "_.p.a", "5"),
            ("as an operand", "_.p.a + 1", "6"),
            ("its %cause", "_.p.a.%cause", "_"),
        ]),
        ("mk: (s -> { a: <<b>>, b: <<a>>, c: s })\np: mk 1".into(), vec![
            ("a ring in a record a call made", "_.p.a", TOP),
            ("its %cause", "_.p.a.%cause", "#static_cycle"),
            ("a sibling of the ring", "_.p.c", "1"),
        ]),
    ];
    groups.push(("x: 1".into(), vec![
        ("a ring in oo eval", "({ a: <<b>>, b: <<a>> }.a).%cause", "#static_cycle"),
        ("a ring of names in oo eval", "({ a: b, b: a }.a).%cause", "#static_cycle"),
    ]));
    let (bad, n) = readings(&groups, "r3");
    report(bad, n);
}

#[test]
fn r4_roots_an_effect_and_what_read_before() {
    let mut bad = Vec::new();
    let mut n = 0;
    // Roots of files holding chains and rings: as v0.163.0.
    let roots: &[(String, &str)] = &[
        ("a: <<_.b>>\nb: 5".into(), "3e95c5d98d00507b"),
        (format!("{}\nk: _.a1\nm: [_.a1]\ns: _.a1 + 1\ne: _.a1 = 5", chain(3, "refs", "5")), "7cd5d426d08de62e"),
        (chain(67, "refs", "{ x: 1 }"), "69c8f6b119c7f3bb"),
        (format!("{}\nk: _.a1.x", chain(67, "refs", "{ x: 1 }")), "84f958a50b94c172"),
        ("a: <<_.b>>\nb: <<_.a>>".into(), "9841cf1186626545"),
        ("a: <<_.b>>\nb: _.a".into(), "c2f8118637464c4a"),
        ("a: _.b\nb: _.a\nk: _.a\nq: _.a + 1\nm: _.a & 5".into(), "fbe5e1a492b838fa"), // AMENDED 2026-12-21 for Q-187 (a field's writes have one normal form): was 8b7881cbc6bf1e28
    ];
    for (i, (src, want)) in roots.iter().enumerate() {
        n += 1;
        let w = Ws::new(&format!("r4-root-{i}"));
        let st = w.write("f.n", src);
        let got = format!("{st} {}", w.root_tail());
        if print() {
            println!("r4\troot {i}\t{got}");
        }
        let short: String = src.chars().take(60).collect();
        check(&mut bad, &format!("root of `{short}`"), got, &format!("e0/c0 {want}"));
    }
    // An effect reached through a chain of references: done once (at evolve,
    // as v0.163.0 does it), and read through the chain.
    n += 1;
    let w = Ws::new("r4-effect");
    let src = "e: ~%Io./append_file (\"a.log\", \"x\")\na1: <<_.a2>>\na2: <<_.a3>>\na3: <<_.e>>\nk: _.a1";
    fs::write(w.ws.join("f.n"), format!("{src}\n")).unwrap();
    let (_, er) = w.oo(&["evolve", "f.n"]);
    let after_evolve = w.bytes();
    let (_, cr) = w.oo(&["commit", "-m", "c"]);
    let after_commit = w.bytes();
    let r1 = w.read("_.a1");
    let r2 = w.read("_.k");
    let after_reads = w.bytes();
    let got = format!("e{er}/c{cr} bytes {after_evolve} {after_commit} {after_reads} | {r1} | {r2}");
    if print() {
        println!("r4\teffect\t{got}");
    }
    check(&mut bad, "an effect through a chain", got, "e0/c0 bytes 1 1 1 | #true ;; %effect: #io | #true ;; %effect: #io");
    // What read before: a reference to an atom; rings of names.
    let (b2, n2) = readings(&[
        ("a: <<_.b>>\nb: 5\nk: _.a + 1".into(), vec![
            ("a reference to an atom", "_.a", "5"),
            ("in arithmetic", "_.a + 1", "6"),
            ("stored", "_.k", "6"),
        ]),
        ("a: _.b\nb: _.a".into(), vec![
            ("a ring of names", "_.a", "_ ;; %cause: #static_cycle"),
            ("consumed", "_.a + 1", "_"),
        ]),
        ("c: { a: b, b: a }".into(), vec![
            ("a ring of names in a record", "_.c.a.%cause", "#static_cycle"),
        ]),
    ], "r4");
    bad.extend(b2);
    report(bad, n + n2);
}

#[test]
fn r5_a_stored_reference_called() {
    let (mut bad, mut n) = readings(&[
        ("f: { h: { i: (s -> s) } }\nq: <<f.h.i>>\nu: <<_.f.h.i>>\nk: q \"x\"\nm: [q \"y\"]".into(), vec![
            ("called", "_.q \"x\"", "\"x\""),
            ("called, anchored", "_.u \"x\"", "\"x\""),
            ("piped", "\"x\" |> _.q", "\"x\""),
            ("the reference itself called", "<<_.f.h.i>> \"x\"", "\"x\""),
            ("a call stored in a field", "_.k", "\"x\""),
            ("a call stored in a list", "_.m", "[\"y\"]"),
            ("the path called (as v0.163.0)", "_.f.h.i \"x\"", "\"x\""),
        ]),
    ], "r5");
    // With an effect, written either way round: one root, done once.
    let g = "g: (s -> ~%Io./append_file (\"a.log\", s))\nf: { h: { i: g } }\nq: <<f.h.i>>";
    let mut seen = Vec::new();
    for (i, src) in [format!("{g}\nk: q \"x\""), format!("k: q \"x\"\n{g}")].iter().enumerate() {
        n += 1;
        let w = Ws::new(&format!("r5-effect-{i}"));
        fs::write(w.ws.join("f.n"), format!("{src}\n")).unwrap();
        let (_, er) = w.oo(&["evolve", "f.n"]);
        let (_, cr) = w.oo(&["commit", "-m", "c"]);
        let k = w.read("_.k");
        let got = format!("e{er}/c{cr} bytes {} | {k}", w.bytes());
        if print() {
            println!("r5\teffect {i}\t{got}");
        }
        check(&mut bad, &format!("an effect called through a stored reference, order {i}"), got, "e0/c0 bytes 1 | #true ;; %effect: #io");
        seen.push(w.root_tail());
    }
    n += 1;
    check(&mut bad, "the two orders of writing", format!("{}", seen[0] == seen[1]), "true");
    report(bad, n);
}
