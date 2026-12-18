// Q-185 probe: a committed field has one stored form. Structural
// evaluation Q-184 (`nlang-spec/meta/oo/store_form.md`), rulings 1-8.
//
// SPEC_10 §2.3.1, the Q-105 clause: the same writes, written as one file,
// as several evolves or as several commits, in any grouping, read the same
// and store one root. v0.183.0 stores a committed field in one of six forms
// depending on how it was grouped (a value, an effect's answer, syntax with
// a frame, a Q-092 two-sided recipe, `e1 & e2`, a stored ⊥); the gauge
// (`scripts/model/oracle0.py`, 1024 closed programs) finds 331 programs whose
// root depends on the grouping and 253 a grouping refuses.
//
// r1 — the same writes, every way: each shape written as the groupings
//      listed; every step rc 0, the readings alike, one root.
// r2 — effects as written: an effect application written in a record is
//      done once per write (Q-126 clauses 2, 3; D109), whatever the order
//      the members are folded in (repeated).
// r3 — ruling 6: reading a field carries that field's own effect and what
//      forcing a step did; an open record walked through adds no label of
//      its own. The record's own `.%effect` is unchanged.
// r4 — ruling 7: a record literal spread into a record keeps its own
//      lexical scope (as v0.183.0).
// r5 — R-1 (2026-12-18, I-400): an effect whose input reads a name not yet
//      written does nothing and is not an answer; committed before its input,
//      it reads, does and stores what one file does. v0.183.0 and the first
//      delivery (f024d97) store a cocoon of the unapplied builtin and never do
//      the effect.
// g1 — ruling 8: the store form is encoding 12, by the encoding-epoch
//      practice: a new store declares 12; a store declaring less is read,
//      a write into it is refused by name naming `oo migrate`, the migrate
//      advances it to 12; a store declaring 13 is refused at open.
// g2 — roots that do not move (the identity red line less its one planned
//      move) and the planned one.
// g3 — cost: the same writes committed one by one against one file.
//
// The delivery may NOT edit this file. `rustfmt` must not touch it.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

struct Ws {
    _scratch: nlang_interpreter::ScratchDir,
    root: std::path::PathBuf,
    ws: std::path::PathBuf,
}

impl Ws {
    fn new(tag: &str) -> Self {
        let scratch = nlang_interpreter::ScratchDir::new(&format!("one-stored-form-{tag}"));
        let root = scratch.path().to_path_buf();
        let ws = root.join("ws");
        fs::create_dir_all(&ws).unwrap();
        Ws { _scratch: scratch, root, ws }
    }

    /// Run `oo` capped at 3 GB, killed after 120 s: (output, rc, seconds).
    fn oo_env(&self, args: &[&str], shadow: bool) -> (String, i32, f64) {
        let out_path = self.root.join("out.txt");
        let out = fs::File::create(&out_path).expect("output file");
        let err = out.try_clone().expect("output file");
        let start = Instant::now();
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg("ulimit -v 3000000; exec \"$0\" \"$@\"")
            .arg(env!("CARGO_BIN_EXE_oo"))
            .args(args)
            .current_dir(&self.ws)
            .env("OO_IDENTITY", self.root.join("identity"))
            .env("OO_NODE_HOME", self.root.join("node-home"))
            .env("NLM", "nlm-value")
            .env_remove("OO_Q117_SHADOW")
            .env_remove("OO_Q170_SHADOW")
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err));
        if shadow {
            cmd.env("OO_Q170_SHADOW", "1");
        }
        let mut child = cmd.spawn().expect("oo runs");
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

    fn oo(&self, args: &[&str]) -> (String, i32, f64) {
        self.oo_env(args, false)
    }

    fn read(&self, q: &str) -> String {
        let (o, rc, _) = self.oo(&["eval", "--", q]);
        if rc != 0 {
            return format!("rc {rc}: {}", squash(&o));
        }
        squash(&o)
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

    fn bytes(&self) -> u64 {
        fs::metadata(self.ws.join("a.log")).map(|m| m.len()).unwrap_or(0)
    }

    /// Steps, each `K:src` (src lines joined by `;`) or `K`: `c` evolve and
    /// commit, `e` evolve, `C` commit, `p` evolve --pin, `P` commit --grant
    /// pin, `S` evolve under the Q-170 shadow. "e0c0 …" when all succeed.
    fn steps(&self, steps: &[&str]) -> String {
        let mut out = Vec::new();
        for s in steps {
            let (k, src) = s.split_once(':').unwrap_or((s, ""));
            if !src.is_empty() {
                fs::write(self.ws.join("f.n"), format!("{}\n", src.replace(';', "\n"))).unwrap();
            }
            match k {
                "c" => {
                    let e = self.oo(&["evolve", "f.n"]).1;
                    let c = self.oo(&["commit", "-m", "c"]).1;
                    out.push(format!("e{e}c{c}"));
                }
                "e" => out.push(format!("e{}", self.oo(&["evolve", "f.n"]).1)),
                "C" => out.push(format!("C{}", self.oo(&["commit", "-m", "c"]).1)),
                "p" => out.push(format!("p{}", self.oo(&["evolve", "--pin", "--grant", "pin", "f.n"]).1)),
                "P" => out.push(format!("P{}", self.oo(&["commit", "-m", "p", "--grant", "pin"]).1)),
                "S" => out.push(format!("S{}", self.oo_env(&["evolve", "f.n"], true).1)),
                other => panic!("step {other}"),
            }
        }
        out.join(" ")
    }
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn check(bad: &mut Vec<String>, label: &str, got: String, want: &str) {
    if got != want {
        bad.push(format!("{label}\n      got:  {got}\n      want: {want}"));
    }
}

fn report(bad: Vec<String>, n: usize) {
    assert!(bad.is_empty(), "{} of {n} wrong:\n{}", bad.len(), bad.join("\n"));
}

fn all_ok(rcs: &str) -> bool {
    rcs.chars().filter(|c| c.is_ascii_digit()).all(|c| c == '0')
}

const GE: &str = "g: (s -> ~%Env.get s)";
const GA: &str = "g: (s -> ~%Io./append_file (\"a.log\", s))";
const V: &str = "c: { v: ~%Env.get \"NLM\" }";
const R: &str = "c: { d: c.b + 1 }";
const H: &str = "/f: (x -> x == 0 ? 0 : /f (x - 1))";
const W: &str = "c: { w: ~%Io./append_file (\"a.log\", \"x\") }";

/// (label, groupings, questions). Every grouping is the same writes.
fn shapes() -> Vec<(&'static str, Vec<Vec<String>>, Vec<&'static str>)> {
    let rc = "c: { b: 2, g: (s -> s + 1), f: (y -> g y) }".to_string();
    let rg = format!("{GE};c: {{ b: 2, f: (y -> g y) }}");
    let f = "c: { b: 2, f: (y -> g y) }".to_string();
    let w2 = format!("c: {{ {GE} }};c: {{ d: f \"HOME\" }}");
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
    vec![
        ("a pin of c.b, the reader in HEAD or in the session", vec![
            s(&[&format!("c:{rc};{R}"), "p:c.b: 5", "P"]),
            s(&[&format!("c:{rc}"), &format!("e:{R}"), "p:c.b: 5", "P"]),
        ], vec!["_.c.d", "_.c.b"]),
        ("a pin of c.b, an arrow reading a root name", vec![
            s(&[&format!("c:{rg};{R}"), "p:c.b: 5", "P"]),
            s(&[&format!("c:{rg}"), &format!("e:{R}"), "p:c.b: 5", "P"]),
            s(&[&format!("c:{rg}"), "p:c.b: 5", "P", &format!("c:{R}")]),
        ], vec!["_.c.d"]),
        ("two writes of a coordinate in either order", vec![
            s(&["c:c: { b: 2 };r.x: c;r.x.z: 9"]),
            s(&["c:c: { b: 2 };r.x.z: 9;r.x: c"]),
        ], vec!["_.r.x"]),
        ("a sibling that reads the environment and a reader written later", vec![
            s(&[&format!("c:{f};{w2}")]),
            s(&[&format!("c:{f}"), &format!("c:{w2}")]),
        ], vec!["_.c.d"]),
        ("a depth horizon in a record and a value", vec![
            s(&[&format!("c:{H};h: {{ a: /f 5000 }}"), "c:h: { a: 77777 }"]),
            s(&[&format!("c:{H};h: {{ a: 77777 }}"), "c:h: { a: /f 5000 }"]),
            s(&[&format!("c:{H};h: {{ a: 77777 }};h: {{ a: /f 5000 }}")]),
        ], vec!["_.h.a"]),
        ("a type and its reader, then a value for the reader", vec![
            s(&["c:h: { k: @int, r: k };h: { r: 6 }"]),
            s(&["e:h: { k: @int, r: k }", "e:h: { r: 6 }", "C"]),
            s(&["c:h: { k: @int, r: k }", "c:h: { r: 6 }"]),
        ], vec!["_.h.r"]),
        ("a call's answer beside a type, then a value", vec![
            s(&["c:h: { k: @int, f: (k -> (x -> k)) 7 };h: { k: 5 }"]),
            s(&["c:h: { k: @int, f: (k -> (x -> k)) 7 }", "c:h: { k: 5 }"]),
            s(&["e:h: { k: @int, f: (k -> (x -> k)) 7 }", "e:h: { k: 5 }", "C"]),
        ], vec!["_.h.f 1"]),
        ("a root arrow reading a record's field beside an effect", vec![
            s(&[&format!("c:c: {{ b: 2 }};ra: (y -> c.b + y);{V}")]),
            s(&["c:c: { b: 2 }", &format!("c:ra: (y -> c.b + y);{V}")]),
            s(&[&format!("c:ra: (y -> c.b + y);{V}"), "c:c: { b: 2 }"]),
        ], vec!["_.ra 1", "_.c.b"]),
        ("a root reader of a record's field beside an effect", vec![
            s(&[&format!("c:c: {{ b: 2 }};r: c.b;{V}")]),
            s(&["e:c: { b: 2 };r: c.b", &format!("e:{V}"), "C"]),
            s(&["c:c: { b: 2 };r: c.b", &format!("c:{V}")]),
        ], vec!["_.r"]),
        ("a reader of an effect's answer", vec![
            s(&["c:p: { v: ~%Env.get \"Q185_UNSET\" }", "c:a: [p.v % 2]"]),
            s(&["c:p: { v: ~%Env.get \"Q185_UNSET\" };a: [p.v % 2]"]),
        ], vec!["_.a"]),
        // Ruling 4 takes it (v0.183.0 refused it): as the same writes at once.
        ("a sibling pinned pure after the arrow, then a reader", vec![
            s(&[&format!("c:c: {{ b: 2, g: (s -> s), f: (y -> g y) }};{R}")]),
            s(&[&format!("c:c: {{ b: 2, {GE}, f: (y -> g y) }}"), "p:c.g: (s -> s)", "P", &format!("c:{R}")]),
        ], vec!["_.c.d", "_.c.f 1"]),
        ("a reader of a reader of an effect's answer", vec![
            s(&[&format!("c:{GA};q: {{ a: g \"x\", b: 1, m: a, n: m }}")]),
            s(&[&format!("c:{GA};q: {{ a: g \"x\", b: 1 }}"), "c:q: { m: a }", "c:q: { n: m }"]),
            s(&[&format!("c:{GA};q: {{ a: g \"x\", b: 1 }}"), "c:q: { m: a, n: m }"]),
        ], vec!["_.q.n", "_.q"]),
        ("a reader of an effect's answer in a record in a list", vec![
            s(&[&format!("c:{GA};l: [{{ a: g \"x\", m: a }}]")]),
            s(&[&format!("c:{GA};l: [{{ a: g \"x\" }}]"), "c:l: [{ m: a }]"]),
        ], vec!["_.l"]),
        ("a function beside an effect field (the frame it captures)", vec![
            s(&[&format!("c:c: {{ g: (s -> s) }};{V}")]),
            s(&["e:c: { g: (s -> s) }", &format!("e:{V}"), "C"]),
            s(&["c:c: { g: (s -> s) }", &format!("c:{V}")]),
        ], vec!["_.c.g 1", "_.c.v"]),
        // Committed before the effect function it reaches (v0.183.0: the label predicted then is stored).
        ("a root reader of a reader, the function written later", vec![
            s(&[&format!("c:{GA};k: g \"x\";r: k")]),
            s(&["c:k: g \"x\";r: k", &format!("c:{GA}")]),
        ], vec!["_.r"]),
        ("a reader of an effect field, the function written later", vec![
            s(&[&format!("c:{GA};k: {{ a: g \"x\", b: g \"y\" }};r: k.a")]),
            s(&["c:k: { a: g \"x\", b: g \"y\" };r: k.a", &format!("c:{GA}")]),
        ], vec!["_.r"]),
        ("a function whose body reads a name written later", vec![
            s(&[&format!("c:{GA};mk: (s -> {{ e: g s }});k: mk \"x\";k2: mk \"x\"")]),
            s(&["c:mk: (s -> { e: g s });k: mk \"x\";k2: mk \"x\"", &format!("c:{GA}")]),
        ], vec!["_.k2.e"]),
        ("an alias, then its field, the function written later", vec![
            s(&[&format!("c:{GA};q: {{ r: {{ a: g \"x\" }} }};k: q.r;m: k.a")]),
            s(&["c:q: { r: { a: g \"x\" } };k: q.r;m: k.a", &format!("c:{GA}")]),
        ], vec!["_.m"]),
        ("a record and its field both read in a list, the function written later", vec![
            s(&[&format!("c:{GA};k: g \"x\";a: {{ p: k }};b: a.p;c: [a, b]")]),
            s(&["c:k: g \"x\";a: { p: k };b: a.p;c: [a, b]", &format!("c:{GA}")]),
        ], vec!["_.c.1"]),
        // Q-184's own (v0.183.0: committed one by one, refused `#conflict at c`).
        ("a reader of a sibling not yet written beside an effect field", vec![
            s(&[&format!("c:c: {{ d: b + 1 }};{W};c: {{ b: 2 }}")]),
            s(&[&format!("c:c: {{ d: b + 1 }};{W}"), "c:c: { b: 2 }"]),
        ], vec!["_.c.d", "_.c.w"]),
        // Q-184's own (v0.183.0: committed apart, the effect field reads `_`, 0 bytes).
        ("a record written as several literals, an effect field among them", vec![
            s(&[&format!("c:c: {{ b: 2 }};c: {{ d: b + 1 }};c: {{ g: (s -> s + 1) }};{W}")]),
            s(&["c:c: { b: 2 }", &format!("c:c: {{ d: b + 1 }};c: {{ g: (s -> s + 1) }};{W}")]),
        ], vec!["_.c.d", "_.c.w"]),
        ("a spread of a record literal and a sibling reader", vec![
            s(&[&format!("c:{GA};q: {{ ...{{ a: g \"x\" }}, m: a }};k: q.m")]),
            s(&[&format!("c:{GA}"), "c:q: { ...{ a: g \"x\" }, m: a };k: q.m"]),
        ], vec!["_.q.m", "_.k"]),
    ]
}

#[test]
fn r1_the_same_writes_one_root_every_way() {
    let mut bad = Vec::new();
    let mut n = 0;
    for (i, (label, ways, qs)) in shapes().into_iter().enumerate() {
        let mut seen: Vec<(String, String, String)> = Vec::new();
        for (j, way) in ways.iter().enumerate() {
            let w = Ws::new(&format!("r1-{i}-{j}"));
            let st: Vec<&str> = way.iter().map(|s| s.as_str()).collect();
            let rcs = w.steps(&st);
            let reads = qs.iter().map(|q| w.read(q)).collect::<Vec<_>>().join(" ; ");
            seen.push((format!("{way:?}"), format!("{} | {reads} | bytes {}", if all_ok(&rcs) { "every step rc 0".to_string() } else { rcs }, w.bytes()), w.root_tail()));
        }
        let (w0, r0, root0) = seen[0].clone();
        for (w, r, root) in &seen {
            check(&mut bad, &format!("{label}: {w}: steps and readings (as {w0})"), r.clone(), &r0);
            check(&mut bad, &format!("{label}: {w}: root (as {w0})"), root.clone(), &root0);
            n += 2;
        }
        check(&mut bad, &format!("{label}: every step rc 0"), r0.split(" | ").next().unwrap_or("").to_string(), "every step rc 0");
        n += 1;
    }
    report(bad, n);
}

#[test]
fn r2_effects_as_written() {
    let mut bad = Vec::new();
    let mk = "mk: (s -> { a: g s })";
    let cells: Vec<(&str, Vec<String>, u64, usize)> = vec![
        ("a call spread and a field of its own written alike", vec![format!("c:{GA};{mk};q: {{ ...(mk \"x\") }};q: {{ s: \"zz\", z: g s }}")], 3, 1),
        ("written before g, g, written again: three evolves", vec!["e:q: { a: g \"x\" }".into(), format!("e:{GA}"), "e:q: { a: g \"x\" }".into(), "C".into()], 2, 5),
        ("the same, the record a spread literal", vec!["e:q: { ...{ a: g \"x\" } }".into(), format!("e:{GA}"), "e:q: { ...{ a: g \"x\" } }".into(), "C".into()], 2, 5),
        ("two holders written alike", vec![format!("c:{GA};q1: {{ a: g \"x\", m: a }};q2: {{ a: g \"x\", m: a }}")], 2, 1),
        ("two holders written alike, a spread literal each", vec![format!("c:{GA};q1: {{ ...{{ a: g \"x\" }}, m: a }};q2: {{ ...{{ a: g \"x\" }}, m: a }}")], 2, 1),
        ("one holder read from outside", vec![format!("c:{GA};q: {{ a: g \"x\", m: a }};k: q.m")], 1, 1),
        // A list literal: an element that is an application is not its own syntax (the commit does it).
        ("a list of a function body applied twice alike", vec![format!("c:{GA};{mk};l: [mk \"x\", mk \"x\"]")], 2, 1),
        ("a list of two record literals written alike", vec![format!("c:{GA};l: [{{ a: g \"x\", m: a }}, {{ a: g \"x\", m: a }}]")], 2, 1),
        ("a list of a record literal and an application", vec![format!("c:{GA};{mk};l: [{{ a: g \"x\", m: a }}, mk \"x\"]")], 2, 1),
    ];
    let mut n = 0;
    for (i, (label, steps, want, times)) in cells.iter().enumerate() {
        for t in 0..*times {
            let w = Ws::new(&format!("r2-{i}-{t}"));
            let st: Vec<&str> = steps.iter().map(|s| s.as_str()).collect();
            let rcs = w.steps(&st);
            check(&mut bad, &format!("{label} (run {t}): every step rc 0, bytes"), format!("{} | {}", all_ok(&rcs), w.bytes()), &format!("true | {want}"));
            n += 1;
        }
    }
    report(bad, n);
}

#[test]
fn r3_a_field_read_carries_its_own_effect() {
    let mut bad = Vec::new();
    let w = Ws::new("r3a");
    let rcs = w.steps(&[&format!("c:c: {{ b: 2 }};{V}")]);
    check(&mut bad, "a record with an effect field: steps", rcs, "e0c0");
    check(&mut bad, "_.c.b (a pure field beside it)", w.read("_.c.b"), "2");
    check(&mut bad, "_.c.v (the effect's answer)", w.read("_.c.v"), "\"nlm-value\" ;; %effect: #io");
    check(&mut bad, "_.c.%effect (the record itself)", w.read("_.c.%effect"), "#io");
    let w = Ws::new("r3b");
    let rcs = w.steps(&[&format!("c:c: {{ b: 2, {GE}, f: (y -> g y), d: c.b + 1 }}")]);
    check(&mut bad, "a record holding a function that reads the environment: steps", rcs, "e0c0");
    check(&mut bad, "_.c.b", w.read("_.c.b"), "2");
    check(&mut bad, "_.c.d (reads c.b)", w.read("_.c.d"), "3");
    check(&mut bad, "_.c.f \"NLM\" (applying the function)", w.read("_.c.f \"NLM\""), "\"nlm-value\" ;; %effect: #io");
    let w = Ws::new("r3d");
    let rcs = w.steps(&[&format!("c:c: {{ b: 2 }};{V};k: {{ x: c }}.x.b")]);
    check(&mut bad, "a field read through a record literal: steps", rcs, "e0c0");
    check(&mut bad, "_.k (stored: { x: c }.x.b)", w.read("_.k"), "2");
    check(&mut bad, "{ x: _.c }.x.b (asked)", w.read("{ x: _.c }.x.b"), "2");
    check(&mut bad, "{ x: _.c }.x.v (the effect's answer)", w.read("{ x: _.c }.x.v"), "\"nlm-value\" ;; %effect: #io");
    check(&mut bad, "{ x: _.c }.x.%effect (the record itself)", w.read("{ x: _.c }.x.%effect"), "#io");
    let w = Ws::new("r3e");
    let rcs = w.steps(&["c:c: { b: 2 };k: { x: c }.x.b", &format!("c:{V}")]);
    check(&mut bad, "a lens reader, the effect field committed after it: steps | _.k", format!("{rcs} | {}", w.read("_.k")), "e0c0 e0c0 | 2");
    let w = Ws::new("r3c");
    let rcs = w.steps(&[&format!("c:c: {{ b: 2 }};ra: (y -> c.b + y);{V}")]);
    check(&mut bad, "a root arrow reading c.b: steps", rcs, "e0c0");
    check(&mut bad, "_.ra 1", w.read("_.ra 1"), "3");
    report(bad, 16);
}

#[test]
fn r4_a_spread_literal_keeps_its_scope() {
    let mut bad = Vec::new();
    let w = Ws::new("r4");
    check(&mut bad, "{ k: 2, ...{ k: 1, q: k } }.q", w.read("{ k: 2, ...{ k: 1, q: k } }.q"), "1");
    check(&mut bad, "{ ...{ ~h: 3, k: 1 }, q: h }.q", w.read("{ ...{ ~h: 3, k: 1 }, q: h }.q"), "_");
    let w = Ws::new("r4b");
    let rcs = w.steps(&["c:h: { ...{ k: @int, r: k } }", "c:h: { k: 5, r: 6 }"]);
    check(&mut bad, "a spread literal's reader reads its own type, then a value: steps | _.h.r", format!("{rcs} | {}", w.read("_.h.r")), "e0c0 e0c0 | 6");
    report(bad, 3);
}

/// R-1 (I-400): (label, writes, questions); each written as one file, each
/// committed, and evolved one by one then committed once.
fn waiting_effects() -> Vec<(&'static str, Vec<&'static str>, Vec<&'static str>)> {
    vec![
        ("a record's effect, its input later", vec!["c: { w: ~%Io./append_file (\"a.log\", s) }", "c: { s: \"xy\" }"], vec!["_.c.w"]),
        ("a root effect, its input later", vec!["w: ~%Io./append_file (\"a.log\", s)", "s: \"xy\""], vec!["_.w"]),
        ("an environment read, its name later", vec!["c: { v: ~%Env.get s }", "c: { s: \"NLM\" }"], vec!["_.c.v"]),
        ("two inputs, each later", vec!["c: { w: ~%Io./append_file (p, s) }", "c: { p: \"a.log\" }", "c: { s: \"xy\" }"], vec!["_.c.w"]),
        ("an input read from another record", vec!["c: { w: ~%Io./append_file (\"a.log\", k.s) }", "k: { s: \"xy\" }"], vec!["_.c.w"]),
        ("an input a function written later makes", vec!["c: { w: ~%Io./append_file (\"a.log\", t \"x\") }", "c: { t: (y -> y + \"y\") }"], vec!["_.c.w"]),
        ("a type first, then the value", vec!["c: { s: @str, w: ~%Io./append_file (\"a.log\", s) }", "c: { s: \"xy\" }"], vec!["_.c.w"]),
        ("an effect a function reaches, its input later", vec!["c: { f: (y -> ~%Io./append_file (\"a.log\", y)) }", "c: { w: f s }", "c: { s: \"xy\" }"], vec!["_.c.w"]),
        // Control: a whole input is done once, when it is committed; a later write does not redo it.
        ("a whole input, then another field", vec!["c: { w: ~%Io./append_file (\"a.log\", \"xy\") }", "c: { s: \"zz\" }"], vec!["_.c.w", "_.c.s"]),
    ]
}

#[test]
fn r5_an_effect_waits_for_its_input() {
    let mut bad = Vec::new();
    let mut n = 0;
    for (i, (label, writes, qs)) in waiting_effects().into_iter().enumerate() {
        let one = vec![format!("c:{}", writes.join(";"))];
        let each: Vec<String> = writes.iter().map(|w| format!("c:{w}")).collect();
        let mut evolves: Vec<String> = writes[..writes.len() - 1].iter().map(|w| format!("e:{w}")).collect();
        evolves.push(format!("c:{}", writes[writes.len() - 1]));
        let mut seen: Vec<(String, String, String)> = Vec::new();
        for (j, (name, way)) in [("one file", one), ("each committed", each), ("evolves, one commit", evolves)].into_iter().enumerate() {
            let w = Ws::new(&format!("r5-{i}-{j}"));
            let st: Vec<&str> = way.iter().map(|s| s.as_str()).collect();
            let rcs = w.steps(&st);
            let reads = qs.iter().map(|q| w.read(q)).collect::<Vec<_>>().join(" ; ");
            seen.push((name.to_string(), format!("{} | {reads} | bytes {}", if all_ok(&rcs) { "every step rc 0".to_string() } else { rcs }, w.bytes()), w.root_tail()));
        }
        let (_, r0, root0) = seen[0].clone();
        for (name, r, root) in &seen[1..] {
            check(&mut bad, &format!("{label}: {name}: steps, readings, bytes (as one file)"), r.clone(), &r0);
            check(&mut bad, &format!("{label}: {name}: root (as one file)"), root.clone(), &root0);
            n += 2;
        }
        check(&mut bad, &format!("{label}: one file, every step rc 0"), r0.split(" | ").next().unwrap_or("").to_string(), "every step rc 0");
        n += 1;
    }
    report(bad, n);
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let t = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() { copy_dir(&e.path(), &t) } else { fs::copy(e.path(), &t).unwrap(); }
    }
}

#[test]
fn g1_the_store_form_is_encoding_twelve() {
    let mut bad = Vec::new();
    let w = Ws::new("g1");
    let rcs = w.steps(&["c:x: 1;c: { b: 2, f: (y -> y + b) }"]);
    check(&mut bad, "a new store: steps", rcs, "e0c0");
    let objects = w.ws.join(".oo").join("objects.format");
    check(&mut bad, "a new store declares", fs::read_to_string(&objects).unwrap_or_default().trim().to_string(), "encoding=12");
    // The same store declaring encoding 11: read as before.
    fs::write(&objects, "encoding=11\n").unwrap();
    check(&mut bad, "declaring 11: _.c.f 1", w.read("_.c.f 1"), "3");
    fs::write(w.ws.join("g.n"), "y: 2\n").unwrap();
    let (o, rc, _) = w.oo(&["evolve", "g.n"]);
    check(&mut bad, "declaring 11: a write is refused, naming the migrate", format!("rc {rc} | {}", o.contains("oo migrate --grant migrate")), "rc 1 | true");
    let (o, rc, _) = w.oo(&["migrate", "--grant", "migrate"]);
    check(&mut bad, "the migrate: rc | declares | names whom it locks out", format!("rc {rc} | {} | {}", fs::read_to_string(&objects).unwrap_or_default().trim(), o.contains("oo v0.119.0 through v0.183.0")), "rc 0 | encoding=12 | true");
    let e = w.oo(&["evolve", "g.n"]).1;
    let c = w.oo(&["commit", "-m", "y"]).1;
    check(&mut bad, "after the migrate: the write | _.y | _.c.f 1", format!("e{e}c{c} | {} | {}", w.read("_.y"), w.read("_.c.f 1")), "e0c0 | 2 | 3");
    // encoding=3 (migrate does not advance it, O63): refused, and no migrate is named.
    let w3 = Ws::new("g1-3");
    copy_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/epoch1_encoding3_repo/oo_dir"), &w3.ws.join(".oo"));
    fs::write(w3.ws.join("g.n"), "y: 2\n").unwrap();
    let (o, rc, _) = w3.oo(&["evolve", "g.n"]);
    check(&mut bad, "declaring 3: a write is refused | names migrate as the way | says migrate does not advance it", format!("rc {rc} | {} | {}", o.contains("Run `oo migrate"), o.contains("does not advance")), "rc 1 | false | true");
    // A store from an engine after this one.
    fs::write(&objects, "encoding=13\n").unwrap();
    let (o, rc, _) = w.oo(&["eval", "--", "_.y"]);
    check(&mut bad, "declaring 13: refused at open", format!("rc {rc} | {}", o.contains("not supported")), "rc 1 | true");
    report(bad, 8);
}

#[test]
fn g2_roots_that_do_not_move_and_the_one_that_does() {
    let mut bad = Vec::new();
    // The identity red line (`acc/q132/r1/red127.sh`): as v0.183.0 but one.
    let cells: &[(&str, &str)] = &[
        ("x: 0", "b74d775816f6b5be6cc152577b7556f6c8fdcc63433b0e31068cc2484a94ae0f"),
        ("v: 1 + 1", "df91a8ad239ea8727c3a03a71eb4b0a787312b92306db4d8b124a73faaf40199"),
        ("f: (x -> x + 1)", "258a1a08adfd0340cdbe103e4f4851bea107a67e298e72d6679badc0595bfd1f"),
        ("k: { a: 1, _: 9 }", "420a0c9f4592b49ace8c8aacec690fd0a70953b1bd2158260e68c3acce710d9e"),
        // Planned: the field's frame is stored as the path marker
        // (v0.183.0 a3b26d08258e009a474583ee1da1b76935aae0f11cb134ba541eecba7b185945).
        ("q: { a: 1 + 1 }", "e92a4e90ce8cecb5f4da268e316fe86917d1678bac05c6fd012b3a567795763f"),
    ];
    for (i, (src, want)) in cells.iter().enumerate() {
        let w = Ws::new(&format!("g2-{i}"));
        let rcs = w.steps(&[&format!("c:{src}")]);
        let head = fs::read_to_string(w.ws.join(".oo").join("HEAD")).unwrap_or_default();
        let full = w.oo(&["inspect", head.trim()]).0;
        let root = full.lines().find(|l| l.contains("root:")).and_then(|l| l.split_whitespace().last()).unwrap_or("-");
        let root = root.rsplit(':').next().unwrap_or("-").to_string();
        check(&mut bad, &format!("{src}: steps | root"), format!("{rcs} | {root}"), &format!("e0c0 | {want}"));
    }
    report(bad, cells.len());
}

#[test]
fn g3_cost_against_one_evolve_and_one_commit() {
    // As Q-183's g3: 200 literals of one record, each an arrow reading a
    // sibling written after them.
    let literals = (0..200).map(|i| format!("c: {{ f{i}: (y -> y + b) }}")).collect::<Vec<_>>().join("\n");
    let b2 = "c: { b: 2 }";
    let a = Ws::new("g3-one");
    fs::write(a.ws.join("f.n"), format!("{literals}\n{b2}\n")).unwrap();
    let (_, _, t1) = a.oo(&["evolve", "f.n"]);
    let (_, _, t2) = a.oo(&["commit", "-m", "one"]);
    let one = t1 + t2;
    let b = Ws::new("g3-com");
    let mut rcs = String::new();
    let mut com = 0.0;
    for src in [literals.as_str(), b2] {
        fs::write(b.ws.join("f.n"), format!("{src}\n")).unwrap();
        let (_, er, te) = b.oo(&["evolve", "f.n"]);
        let (_, cr, tc) = b.oo(&["commit", "-m", "c"]);
        rcs.push_str(&format!("e{er}c{cr}"));
        com += te + tc;
    }
    let reads = format!("{} ; {}", b.read("_.c.f0 1"), b.read("_.c.f199 1"));
    let got = format!("{rcs} {reads} {com:.2}s against {one:.2}s");
    assert!(rcs == "e0c0e0c0" && reads == "3 ; 3" && com < 4.0 * one + 1.0,
        "200 literals of one record, their sibling later: want e0c0e0c0 3 ; 3, under 4x + 1 s\n      got:  {got}");
}
