// Q-189 (I-012, D143, SPEC_10 §2.2.3): a pin of one field below a definition
// that is not held as an open record is refused, and says why. It used to
// overwrite the definition whole: `base: { host, port, tls }`,
// `prod: { ...base, name }`, pin `prod.port: 443` left `{ port: 443 }`.
//
// A pin of the whole coordinate, of a field of a record literal, and of the
// field where it is written land as before.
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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("pin-below-{tag}"));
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

const B: &str = "b: { k: 5, r: 6 }";

/// Definitions of `h` that only evaluating shows to be a record, or whose
/// text is a closed one: (label, the other writes, `h`'s definition, its value).
fn not_open() -> Vec<(&'static str, Vec<&'static str>, &'static str, &'static str)> {
    let v = "{ k: 5 r: 6 }";
    vec![
        ("a name", vec![B], "b", v),
        ("a root path", vec![B], "_.b", v),
        ("a path into a record", vec!["o: { b: { k: 5, r: 6 } }"], "o.b", v),
        ("a spread", vec![B], "{ ...b }", v),
        ("a spread and its own fields", vec!["b: { r: 6 }"], "{ ...b, k: 5 }", v),
        ("a name met with a record", vec!["b: { r: 6 }"], "b & { k: 5 }", v),
        ("a call", vec!["f: (n -> { k: n, r: 6 })"], "f 5", v),
        ("a pipe", vec!["f: (n -> { k: n, r: 6 })"], "5 |> f", v),
        ("a choice", vec![B], "#true ? b : {}", v),
        ("a type met with a record", vec!["@T: { k: @int, r: @int }"], "@T & { k: 5, r: 6 }", v),
        ("a closed record", vec![], "{{ k: 5, r: 6 }}", "{{ k: 5 r: 6 }}"),
        ("a union of records", vec![], "{ k: 5, r: 6 } | { k: 1 }", "{ k: 1 } | { k: 5 r: 6 }"),
    ]
}

fn at(deep: bool, def: &str) -> String {
    if deep { format!("w: {{ h: {def} }}") } else { format!("h: {def}") }
}

// ── r1 ── one field below a definition that is no open record: refused ──

#[test]
fn r1_a_field_below_what_is_no_open_record_is_refused() {
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    for (label, others, def, value) in not_open() {
        for deep in [false, true] {
            for committed in [true, false] {
                let others = others.clone();
                run.push(Box::new(move || {
                    let mut bad = Vec::new();
                    let w = Ws::new("r1");
                    let place = if deep { "w.h" } else { "h" };
                    let label = format!("{label}, {place}, {}", if committed { "committed" } else { "one working set" });
                    for s in others.iter().map(|s| s.to_string()).chain([at(deep, def)]) {
                        let (_, rc) = w.evolve(&s);
                        check(&mut bad, &format!("{label}: write {s}"), format!("{rc}"), "0");
                    }
                    if committed {
                        w.commit();
                    }
                    let nested = |s: &str| at(deep, s);
                    for p in [
                        format!("{place}.k: 7"),
                        format!("{place}.k: 5"),
                        format!("{place}.new: 1"),
                        nested("{ k: 7 }"),
                        nested("{ k: 7, r: 6 }"),
                    ] {
                        let (o, rc) = w.pin(&p);
                        check(&mut bad, &format!("{label}: pin {p}"), format!("{rc}"), "1");
                        let said = o.contains(&format!("at {place}:")) && o.contains("`--pin` cannot write one field of");
                        check(&mut bad, &format!("{label}: pin {p} says where and why"), format!("{said}"), "true");
                    }
                    if !committed {
                        w.commit();
                    }
                    check(&mut bad, &format!("{label}: the value stands"), w.eval(&format!("_.{place}")), value);
                    bad
                }));
            }
        }
    }
    let n = cells(&mut bad, run);
    verdict(bad, n);
}

// ── r2 ── a field two records down: the refusal names the definition ──

#[test]
fn r2_the_refusal_names_the_definition_it_would_have_overwritten() {
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    let rows: Vec<(&str, Vec<&str>, &str, &str, &str)> = vec![
        ("the name is above", vec!["b: { d: { k: 5, r: 6 }, e: 1 }", "h: b"], "h.d.k: 7", "h", "{ d: { k: 5 r: 6 } e: 1 }"),
        ("the name is below", vec![B, "h: { d: b, e: 1 }"], "h.d.k: 7", "h.d", "{ d: { k: 5 r: 6 } e: 1 }"),
        ("a list by a name", vec!["m: [1, 2, 3]", "h: m"], "h.1: 9", "h", "[1, 2, 3]"),
        ("a field beside it in the same file", vec![B, "h: b"], "h.k: 7\nzz: 1", "h", "{ k: 5 r: 6 }"),
    ];
    for (label, writes, pin, place, value) in rows {
        run.push(Box::new(move || {
            let mut bad = Vec::new();
            let w = Ws::new("r2");
            for s in &writes {
                w.write(s);
            }
            let root = w.root();
            let (o, rc) = w.pin(pin);
            check(&mut bad, &format!("{label}: refused"), format!("{rc} {}", o.contains(&format!("at {place}:"))), "1 true");
            let (_, rc) = w.commit_pin();
            check(&mut bad, &format!("{label}: nothing to commit"), format!("{rc} {}", w.root() == root), "1 true");
            check(&mut bad, &format!("{label}: the value stands"), w.eval("_.h"), value);
            check(&mut bad, &format!("{label}: nor what was beside it"), w.eval("_.zz"), "_");
            bad
        }));
    }
    let n = cells(&mut bad, run);
    verdict(bad, n);
}

// ── g3 ── a pin of the whole coordinate lands, whatever was there ──

#[test]
fn g3_a_pin_of_the_whole_coordinate_lands() {
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    let whole: Vec<(&str, &str)> = vec![
        ("alt", "{ k: 7 }"),
        ("_.alt", "{ k: 7 }"),
        ("{ ...alt }", "{ k: 7 }"),
        ("{ ...alt, x: 1 }", "{ k: 7 x: 1 }"),
        ("{{ k: 7 }}", "{{ k: 7 }}"),
        ("g 7", "{ k: 7 }"),
        ("#true ? alt : 1", "{ k: 7 }"),
        ("~%Json./parse \"\"\"{\"k\":7}\"\"\"", "{ k: 7 }"),
        ("[7]", "[7]"),
        ("7", "7"),
    ];
    for (pin, value) in whole {
        for (label, others, def, _) in not_open().into_iter().filter(|x| ["a name", "a spread", "a call", "a closed record"].contains(&x.0)) {
            for deep in [false, true] {
                let others = others.clone();
                run.push(Box::new(move || {
                    let mut bad = Vec::new();
                    let w = Ws::new("g3");
                    for s in others.iter().map(|s| s.to_string()).chain(["alt: { k: 7 }".into(), "g: (n -> { k: n })".into(), at(deep, def)]) {
                        w.write(&s);
                    }
                    let place = if deep { "w.h" } else { "h" };
                    let (_, rc) = w.pin(&format!("{place}: {pin}"));
                    let (_, cc) = w.commit_pin();
                    check(&mut bad, &format!("{label}, pin {place}: {pin}"), format!("{rc}{cc} {}", w.eval(&format!("_.{place}"))), &format!("00 {value}"));
                    bad
                }));
            }
        }
    }
    let n = cells(&mut bad, run);
    verdict(bad, n);
}

// ── r4 ── a list literal is a record held as written, at any depth ──

#[test]
fn r4_an_element_of_a_list_literal() {
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    for deep in [false, true] {
        for committed in [true, false] {
            run.push(Box::new(move || {
                let mut bad = Vec::new();
                let w = Ws::new("r4");
                let place = if deep { "w.h" } else { "h" };
                w.evolve(&at(deep, "[1, 2, 3]"));
                if committed {
                    w.commit();
                }
                w.pin(&format!("{place}.1: 9"));
                w.commit_pin();
                check(&mut bad, &format!("{place}, committed {committed}"), w.eval(&format!("_.{place}")), "[1, 9, 3]");
                bad
            }));
        }
    }
    let n = cells(&mut bad, run);
    verdict(bad, n);
}

// ── g5 ── what the author does instead, and what never lost a neighbour ──

#[test]
fn g5_the_ways_that_land_as_before() {
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    let s = ["base: { host: \"l\", port: 80 }", "prod: { ...base, name: \"p\" }", "dev: { ...base }"];
    let rows: Vec<(&str, Vec<&str>, Vec<(char, &str)>, &str, &str)> = vec![
        ("pin the source", s.to_vec(), vec![('p', "base.port: 443")], "_.prod", "{ host: \"l\" name: \"p\" port: 443 }"),
        ("relax the source, constrain one reader", s.to_vec(), vec![('p', "base.port: _"), ('c', "prod.port: 443")], "_.prod", "{ host: \"l\" name: \"p\" port: 443 }"),
        ("relax the source, constrain the other", s.to_vec(), vec![('p', "base.port: _"), ('c', "dev.port: 80")], "_.dev", "{ host: \"l\" port: 80 }"),
        ("a plain write below", s.to_vec(), vec![('c', "prod.zone: 1")], "_.prod", "{ host: \"l\" name: \"p\" port: 80 zone: 1 }"),
        ("a record literal", vec!["h: { k: 5, r: 6 }"], vec![('p', "h.k: 7")], "_.h", "{ k: 7 r: 6 }"),
        ("two literals met", vec!["h: { k: 5 } & { r: 6 }"], vec![('p', "h.k: 7")], "_.h", "{ k: 7 r: 6 }"),
        ("a literal reading a name", vec!["n: 6", "h: { k: 5, r: n }"], vec![('p', "h.k: 7")], "_.h", "{ k: 7 r: 6 }"),
        ("a literal reading its sibling", vec!["h: { k: 5, r: k }"], vec![('p', "h.k: 7")], "_.h", "{ k: 7 r: 7 }"),
        ("below a number", vec!["h: 5"], vec![('p', "h.k: 7")], "_.h", "{ k: 7 }"),
        ("below a number, a record down", vec!["w: { h: 5 }"], vec![('p', "w.h.k: 7")], "_.w", "{ h: { k: 7 } }"),
        ("below a type, a record down", vec!["w: { h: @int }"], vec![('p', "w.h.k: 7")], "_.w", "{ h: { k: 7 } }"),
        ("a library's list", vec!["h: ~%List./range (0, 3)"], vec![('p', "h.1: 9")], "_.h", "[0, 9, 2]"),
    ];
    for (label, writes, steps, q, want) in rows {
        run.push(Box::new(move || {
            let mut bad = Vec::new();
            let w = Ws::new("g5");
            for s in &writes {
                w.write(s);
            }
            for (k, s) in &steps {
                if *k == 'p' {
                    w.pin(s);
                    w.commit_pin();
                } else {
                    w.write(s);
                }
            }
            check(&mut bad, label, w.eval(q), want);
            bad
        }));
    }
    let n = cells(&mut bad, run);
    verdict(bad, n);
}

// ── r6 ── the HEAD the commit lands on is judged, not the one at the pin ──

#[test]
fn r6_a_pin_whose_head_moved_is_judged_again_at_the_commit() {
    let mut bad = Vec::new();
    let w = Ws::new("r6");
    w.write(B);
    w.write("h: { k: 5, r: 6 }");
    let (_, rc) = w.pin("h.k: 7");
    check(&mut bad, "the pin over a literal", format!("{rc}"), "0");
    let dir = w.ws.join(".oo").join("injections");
    let aside = w.root.join("aside");
    fs::rename(&dir, &aside).unwrap();
    fs::create_dir_all(&dir).unwrap();
    w.pin("h: b");
    w.commit_pin();
    for f in fs::read_dir(&aside).unwrap() {
        let f = f.unwrap();
        fs::copy(f.path(), dir.join(f.file_name())).unwrap();
    }
    let (o, rc) = w.commit_pin();
    check(&mut bad, "the commit refuses", format!("{rc} {}", o.contains("`--pin` cannot write one field of `h`")), "1 true");
    check(&mut bad, "HEAD stands", w.eval("(_.b).r"), "6");
    verdict(bad, 3);
}

// ── r7 ── a field of what an earlier pin put there whole ──
//
// The name HEAD holds there is overwritten already: whether the first pin is
// committed or still in the working set, the second reads what it wrote.

#[test]
fn r7_a_field_of_what_an_earlier_pin_put_there() {
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    let rows: Vec<(&str, &str, &str, &str)> = vec![
        ("5", ".k: 7", "0", "{ k: 7 }"),
        ("[1, 2, 3]", ".1: 9", "0", "[1, 9, 3]"),
        ("{{ k: 1 }}", ".k: 7", "1", "{{ k: 1 }}"),
        ("alt", ".k: 7", "1", "{ z: 1 }"),
    ];
    for (first, second, want, value) in rows {
        for deep in [false, true] {
            for committed in [true, false] {
                run.push(Box::new(move || {
                    let mut bad = Vec::new();
                    let w = Ws::new("r7");
                    w.write(&format!("{B}\nalt: {{ z: 1 }}"));
                    w.write(&at(deep, "b"));
                    let place = if deep { "w.h" } else { "h" };
                    let label = format!("{place}: {first}, then {second}, committed {committed}");
                    w.pin(&format!("{place}: {first}"));
                    if committed {
                        w.commit_pin();
                    }
                    let (_, rc) = w.pin(&format!("{place}{second}"));
                    w.commit_pin();
                    check(&mut bad, &label, format!("{rc} {}", w.eval(&format!("_.{place}"))), &format!("{want} {value}"));
                    bad
                }));
            }
        }
    }
    // A library's list, pinned over the name, is a list: its elements are known.
    run.push(Box::new(|| {
        let mut bad = Vec::new();
        let w = Ws::new("r7");
        w.write(B);
        w.write("h: b");
        w.pin("h: ~%List./range (0, 3)");
        w.commit_pin();
        w.pin("h.1: 9");
        w.commit_pin();
        check(&mut bad, "a library's list", w.eval("_.h"), "[0, 9, 2]");
        bad
    }));
    let n = cells(&mut bad, run);
    verdict(bad, n);
}

// ── R-1 ── a list is written as what it is: its elements read names too ──

const L: [&str; 4] = ["m: [1, 2]", "n: 6", "f: (x -> x + 1)", B];

/// Steps: every write in its own working set, or all in the pin's.
fn over(tag: &str, writes: &[String], committed: bool, pin: &str) -> (Ws, String, i32, i32) {
    let w = Ws::new(tag);
    for s in writes {
        w.evolve(s);
        if committed {
            w.commit();
        }
    }
    let (o, rc) = w.pin(pin);
    let (_, cc) = w.commit_pin();
    (w, o, rc, cc)
}

// ── r8 ── a list pinned as a whole is the list that was written; over a
// list literal it writes the elements it has and the rest stay (D128) ──

#[test]
fn r8_a_pinned_list_is_the_list_written() {
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    // (the pin, its value, its value over a list literal of four 7s)
    let news = [
        ("[9]", "[9]", "[9, 7, 7, 7]"),
        ("[]", "[]", "[7, 7, 7, 7]"),
        ("[n]", "[6]", "[6, 7, 7, 7]"),
        ("[n + 1, 3]", "[7, 3]", "[7, 3, 7, 7]"),
        ("[_.n]", "[6]", "[6, 7, 7, 7]"),
        ("[f 1]", "[2]", "[2, 7, 7, 7]"),
        ("[b, 1]", "[{ k: 5 r: 6 }, 1]", "[{ k: 5 r: 6 }, 1, 7, 7]"),
        ("[...m]", "[1, 2]", "[1, 2]"),
        ("[...m, 3]", "[1, 2, 3]", "[1, 2, 3]"),
        ("[...[n, 1], 3]", "[6, 1, 3]", "[6, 1, 3, 7]"),
        ("[[n], 3]", "[[6], 3]", "[[6], 3, 7, 7]"),
        ("[n, 3] & [@int, @int]", "[6, 3]", "[6, 3, 7, 7]"),
    ];
    for (new, alone, over_list) in news {
        for old in ["5", "[7, 7, 7, 7]", "[s, s, s, s]", "[...m, ...m]", "m", "f 1"] {
            let value = if old.contains("7, 7") || old.contains("s, s") { over_list } else { alone };
            for deep in [false, true] {
                for committed in [true, false] {
                    run.push(Box::new(move || {
                        let mut bad = Vec::new();
                        // `[]` writes no element: over a list there is nothing to commit.
                        let held = committed && new == "[]" && value != "[]";
                        let place = if deep { "w.h" } else { "h" };
                        let writes: Vec<String> = L.iter().map(|s| s.to_string()).chain(["s: 7".into(), at(deep, old)]).collect();
                        let (w, _, rc, cc) = over("r8", &writes, committed, &format!("{place}: {new}"));
                        check(&mut bad, &format!("{old}, committed {committed}, pin {place}: {new}"), format!("{rc}{cc} {}", w.eval(&format!("_.{place}"))), &format!("0{} {value}", held as u8));
                        bad
                    }));
                }
            }
        }
    }
    let n = cells(&mut bad, run);
    verdict(bad, n);
}

// ── r11 ── over what is no record, the root is the one a plain write gives ──

#[test]
fn r11_a_list_pinned_over_no_record_is_stored_as_written() {
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    for list in ["[9]", "[n, 3]", "[n + 1]", "[[n], 3]", "[b, 1]", "[...m, 3]", "[...[n, 1], 3]", "[n, 3] & [@int, @int]", "[{ k: n }, 1]"] {
        for deep in [false, true] {
            for old in ["5", "m", "f 1", "[...m]"] {
                run.push(Box::new(move || {
                    let mut bad = Vec::new();
                    let place = if deep { "w.h" } else { "h" };
                    let base = L.join("\n");
                    let plain = Ws::new("r11");
                    plain.write(&format!("{base}\n{}", at(deep, list)));
                    let (w, _, rc, cc) = over("r11", &[format!("{base}\n{}", at(deep, old))], true, &format!("{place}: {list}"));
                    check(&mut bad, &format!("{old}, pin {place}: {list}"), format!("{rc}{cc} {}", w.root() == plain.root()), "00 true");
                    bad
                }));
            }
        }
    }
    let n = cells(&mut bad, run);
    verdict(bad, n);
}

// ── r9 ── one element of a list literal: the others stay as written ──

#[test]
fn r9_an_element_of_a_list_that_reads_names() {
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    // (the list, the pin below it, its value, its value once `n` is 8)
    let rows = [
        ("[n, 2]", "1: 9", "[6, 9]", "[8, 9]"),
        ("[2, n]", "0: 9", "[9, 6]", "[9, 8]"),
        ("[2, n + 1, 3]", "0: 9", "[9, 7, 3]", "[9, 9, 3]"),
        ("[2, _.n]", "0: 9", "[9, 6]", "[9, 8]"),
        ("[f n, 2]", "1: 9", "[7, 9]", "[9, 9]"),
        ("[m, 3]", "1: 9", "[[1, 2], 9]", "[[1, 2], 9]"),
        ("[b, 2]", "1: 9", "[{ k: 5 r: 6 }, 9]", "[{ k: 5 r: 6 }, 9]"),
        ("[[...m, 5], 3]", "1: 9", "[[1, 2, 5], 9]", "[[1, 2, 5], 9]"),
        ("[...[n, 1], 3]", "2: 9", "[6, 1, 9]", "[8, 1, 9]"),
        ("[n, 2] & [@int, @int]", "1: 9", "[6, 9]", "[8, 9]"),
    ];
    for (list, pin, value, later) in rows {
        for deep in [false, true] {
            for committed in [true, false] {
                run.push(Box::new(move || {
                    let mut bad = Vec::new();
                    let place = if deep { "w.h" } else { "h" };
                    let writes: Vec<String> = L.iter().map(|s| s.to_string()).chain([at(deep, list)]).collect();
                    let (w, _, rc, cc) = over("r9", &writes, committed, &format!("{place}.{pin}"));
                    let label = format!("{place}: {list}, committed {committed}, pin {pin}");
                    check(&mut bad, &label, format!("{rc}{cc} {}", w.eval(&format!("_.{place}"))), &format!("00 {value}"));
                    w.pin("n: 8");
                    w.commit_pin();
                    check(&mut bad, &format!("{label}: it still reads `n`"), w.eval(&format!("_.{place}")), later);
                    bad
                }));
            }
        }
    }
    let n = cells(&mut bad, run);
    verdict(bad, n);
}

// ── r10 ── a list that spreads what is no list literal: refused ──

#[test]
fn r10_an_element_of_a_list_with_a_spread_is_refused() {
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    // (the list, the pin below it, the place refused, its value)
    let rows = [
        ("[...m, 3]", "0: 9", "", "[1, 2, 3]"),
        ("[...m, 3]", "2: 9", "", "[1, 2, 3]"),
        ("[3, ...m]", "0: 9", "", "[3, 1, 2]"),
        ("[...(g 1), 3]", "0: 9", "", "[1, 2, 3]"),
        ("[...[...m], 3]", "0: 9", "", "[1, 2, 3]"),
        ("[...m, 3] & [@int, @int, @int]", "0: 9", "", "[1, 2, 3]"),
        ("[[...m], 3]", "0.1: 9", ".0", "[[1, 2], 3]"),
        ("[b, 2]", "0.k: 9", ".0", "[{ k: 5 r: 6 }, 2]"),
    ];
    for (list, pin, below, value) in rows {
        for deep in [false, true] {
            for committed in [true, false] {
                run.push(Box::new(move || {
                    let mut bad = Vec::new();
                    let place = if deep { "w.h" } else { "h" };
                    let writes: Vec<String> = L.iter().map(|s| s.to_string()).chain(["g: (x -> [x, 2])".into(), at(deep, list)]).collect();
                    let (w, o, rc, _) = over("r10", &writes, committed, &format!("{place}.{pin}"));
                    let label = format!("{place}: {list}, committed {committed}, pin {pin}");
                    let named = o.contains(&format!("at {place}{below}:")) && o.contains("`--pin` cannot write one field of");
                    check(&mut bad, &label, format!("{rc} {named} {}", w.eval(&format!("_.{place}"))), &format!("1 true {value}"));
                    bad
                }));
            }
        }
    }
    let n = cells(&mut bad, run);
    verdict(bad, n);
}

// ── R-2 ── a list answers a pin as the record of the same fields does ──

/// `{ f0: …, f1: … }` or `[…]`, and the coordinate of its field `i`.
fn as_text(list: bool, es: &[&str]) -> String {
    if list {
        format!("[{}]", es.join(", "))
    } else {
        format!("{{ {} }}", es.iter().enumerate().map(|(i, e)| format!("f{i}: {e}")).collect::<Vec<_>>().join(", "))
    }
}

/// `s` is `h`'s sibling: in the record around it, or at the root.
fn beside(deep: bool, h: &str) -> String {
    if deep { format!("w: {{ s: 3, h: {h} }}") } else { format!("s: 3\nh: {h}") }
}

// ── r12 ── every way to pin, committed or not, list and record alike ──

#[test]
fn r12_a_list_and_the_record_of_its_elements_answer_alike() {
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    // (an element, its value, its value once `s` is 30)
    let elements = [
        ("4", "4", "4"),
        ("s", "3", "30"),
        ("f s", "4", "31"),
        ("s |> f", "4", "31"),
        ("{ a: s, c: a }", "{ a: 3 c: 3 }", "{ a: 30 c: 30 }"),
        ("[s, 1]", "[3, 1]", "[30, 1]"),
        ("#true ? s : 0", "3", "30"),
    ];
    for (e, now, later) in elements {
        for deep in [false, true] {
            for way in ["one element", "to what reads a name", "two in turn", "whole over a literal", "whole, then one", "whole over a number, then one"] {
                run.push(Box::new(move || {
                    let mut bad = Vec::new();
                    let place = if deep { "w.h" } else { "h" };
                    for list in [true, false] {
                        for committed in [true, false] {
                            let key = |i: usize| if list { format!("{place}.{i}") } else { format!("{place}.f{i}") };
                            let t = |es: &[&str]| as_text(list, es);
                            let (old, pins, want): (String, Vec<String>, [&str; 3]) = match way {
                                "one element" => (t(&[e, "2", e]), vec![format!("{}: 9", key(1))], [now, "9", now]),
                                "to what reads a name" => (t(&["7", "2", "8"]), vec![format!("{}: {e}", key(0))], [now, "2", "8"]),
                                "two in turn" => (t(&["7", "2", "8"]), vec![format!("{}: 9", key(1)), format!("{}: {e}", key(0))], [now, "9", "8"]),
                                "whole over a literal" => (t(&["7", "8", e]), vec![format!("{place}: {}", t(&[e, "2"]))], [now, "2", now]),
                                "whole, then one" => (t(&["7", "8", "9"]), vec![format!("{place}: {}", t(&[e, "2", e])), format!("{}: 9", key(1))], [now, "9", now]),
                                _ => ("5".into(), vec![format!("{place}: {}", t(&[e, "2", e])), format!("{}: 9", key(1))], [now, "9", now]),
                            };
                            let w = Ws::new("r12");
                            w.write(&L.join("\n"));
                            w.evolve(&beside(deep, &old));
                            if committed {
                                w.commit();
                            }
                            for p in &pins {
                                w.pin(p);
                            }
                            w.commit_pin();
                            let label = format!("{way}, {e}, {place}, list {list}, committed {committed}");
                            let shown = |v: &[String]| if list { format!("[{}]", v.join(", ")) } else { format!("{{ {} }}", v.iter().enumerate().map(|(i, x)| format!("f{i}: {x}")).collect::<Vec<_>>().join(" ")) };
                            let first: Vec<String> = want.iter().map(|x| x.to_string()).collect();
                            check(&mut bad, &label, w.eval(&format!("_.{place}")), &shown(&first));
                            w.pin(if deep { "w.s: 30" } else { "s: 30" });
                            w.commit_pin();
                            let then: Vec<String> = first.iter().map(|x| if x == now { later.to_string() } else { x.clone() }).collect();
                            check(&mut bad, &format!("{label}: `s` moved"), w.eval(&format!("_.{place}")), &shown(&then));
                        }
                    }
                    bad
                }));
            }
        }
    }
    let n = cells(&mut bad, run);
    verdict(bad, n);
}

// ── r13 ── `^` does not count the list: such a list is one value ──

#[test]
fn r13_a_list_that_reads_upwards_is_one_value() {
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    for committed in [true, false] {
        run.push(Box::new(move || {
            let mut bad = Vec::new();
            let list = "[{ a: ^.s }, 2]";
            let (w, o, rc, _) = over("r13", &[beside(true, list)], committed, "w.h.1: 9");
            check(&mut bad, &format!("below, committed {committed}"), format!("{rc} {} {}", o.contains("at w.h:"), w.eval("_.w.h")), "1 true [{ a: 3 }, 2]");
            let (w, _, rc, cc) = over("r13", &[beside(true, "[7, 8, 9]")], committed, &format!("w.h: {list}"));
            check(&mut bad, &format!("whole, committed {committed}"), format!("{rc}{cc} {}", w.eval("_.w.h")), "00 [{ a: 3 }, 2]");
            bad
        }));
    }
    let n = cells(&mut bad, run);
    verdict(bad, n);
}

// ── r14 ── what a pin leaves keeps reading the names of its own record ──

/// Each shape eight times: which of its writes is met first changes from run
/// to run, and a reading that holds in one order only is wrong.
#[test]
fn r14_what_a_pin_leaves_reads_the_names_beside_it() {
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    // (`h` in `w: { s: 3, h }`, the pins, `w.h` once `w.s` is 30)
    let shapes: [(&str, &[&str], &str); 15] = [
        ("[s, 1]", &["w.h.1: n"], "[30, 6]"),
        ("[s + 1, 1]", &["w.h.1: n"], "[31, 6]"),
        ("[{ a: s }, 1]", &["w.h.1: n"], "[{ a: 30 }, 6]"),
        ("[{ a: s, z: 1 }, 2]", &["w.h.0.z: n"], "[{ a: 30 z: 6 }, 2]"),
        ("[[{ a: s }, 1], 2]", &["w.h.0.1: n"], "[[{ a: 30 }, 6], 2]"),
        ("[{ a: [s + n] }, 2]", &["w.h.1: n"], "[{ a: [36] }, 6]"),
        ("{ a: [s, 1], z: 1 }", &["w.h.a.1: n"], "{ a: [30, 6] z: 1 }"),
        ("[[s, 1, 2], 2]", &["w.h.0.3: 9", "w.h.1: n"], "[[30, 1, 2, 9], 6]"),
        ("[[s, 1, 2], 2]", &["w.h.0.3: 9", "w.h.0.4: 8", "w.h.1: n"], "[[30, 1, 2, 9, 8], 6]"),
        ("[[[s, 1], 2], 3]", &["w.h.0.0.2: 9", "w.h.1: n"], "[[[30, 1, 9], 2], 6]"),
        ("{ a: [s, 1, 2], z: 1 }", &["w.h.a.3: 9", "w.h.z: n"], "{ a: [30, 1, 2, 9] z: 6 }"),
        ("[{ a: 4, b: 5 }]", &["w.h.0.b: n", "w.h.0.a: [4, s]"], "[{ a: [4, 30] b: 6 }]"),
        ("[[s]]", &["w.h.0.0: s", "w.h.0.1: n"], "[[30, 6]]"),
        ("[[s + n, 1], 2]", &["w.h.0.1: n", "w.h.1: n"], "[[36, 6], 6]"),
        ("{ a: [4], c: 1 }", &["w.h.a.1: s + n", "w.h.c: n"], "{ a: [4, 36] c: 6 }"),
    ];
    for (h, pins, want) in shapes {
        for committed in [true, false] {
            run.push(Box::new(move || {
                let mut bad = Vec::new();
                for i in 0..8 {
                    let w = Ws::new("r14");
                    w.write("n: 6\ns: 3");
                    w.evolve(&format!("w: {{ s: 3, h: {h} }}"));
                    if committed {
                        w.commit();
                    }
                    for p in pins {
                        w.pin(p);
                    }
                    w.commit_pin();
                    w.pin("w.s: 30");
                    w.commit_pin();
                    check(&mut bad, &format!("{h}, {pins:?}, committed {committed}, run {i}"), w.eval("_.w.h"), want);
                }
                bad
            }));
        }
    }
    let n = cells(&mut bad, run);
    verdict(bad, n);
}

// ── r15 ── a plain write into a list is kept, as one into a record is ──

#[test]
fn r15_a_plain_write_into_a_list_is_kept() {
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    let shapes: [(&[&str], &str, &str, &str); 8] = [
        (&["h: [4]", "h.1: n", "h.2: 7"], "[4, 6, 7]", "", ""),
        (&["h: [4]", "h.1: n", "h.2: n", "h.3: 7"], "[4, 6, 6, 7]", "", ""),
        (&["h: { %kind: #list, 1: 4 }", "h.0: n"], "[6, 4]", "", ""),
        (&["h: { %kind: #list, 0: 1, 2: 4 }", "h.1: n"], "[1, 6, 4]", "", ""),
        // An element that is a list, a number and a record keeps all three.
        (&["h: [[4]]", "h.0: n + 1", "h.0: { a: 4 }"], "[7]", "_.h.0.a", "4"),
        (&["h: [1]", "h.1: { ...b }"], "[1, { k: 5 }]", "", ""),
        (&["h: [1]", "h.1: { ...b, z: 1 }"], "[1, { k: 5 z: 1 }]", "", ""),
        (&["h: [1]", "h.1: { z: n, ...b }"], "[1, { k: 5 z: 6 }]", "", ""),
    ];
    for (writes, want, path, there) in shapes {
        run.push(Box::new(move || {
            let mut bad = Vec::new();
            let mut roots = Vec::new();
            for apart in [true, false] {
                let w = Ws::new("r15");
                w.write("n: 6\nb: { k: 5 }");
                for x in writes {
                    w.evolve(x);
                    if apart {
                        w.commit();
                    }
                }
                w.commit();
                check(&mut bad, &format!("{writes:?}, committed apart {apart}"), w.eval("_.h"), want);
                if !path.is_empty() {
                    check(&mut bad, &format!("{writes:?}, committed apart {apart}, {path}"), w.eval(path), there);
                }
                roots.push(w.root());
            }
            check(&mut bad, &format!("{writes:?}, one root"), (roots[0] == roots[1]).to_string(), "true");
            bad
        }));
    }
    let n = cells(&mut bad, run);
    verdict(bad, n);
}

/// Grouped in any way, and run again, the writes of one list are one root. A
/// list met by element in one order and kept as syntax in another gave two.
#[test]
fn r16_the_writes_of_a_list_are_one_root() {
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    let shapes: [(&[&str], &str); 5] = [
        (&["h: [{ a: n }]", "h: b", "h.1: n"], "[{ a: 6 }, 6]"),
        (&["h: [{ a: n }]", "h: b", "h.1: { a: n }"], "[{ a: 6 }, { a: 6 }]"),
        (&["h: [4]", "h: b", "h.1: n | 0"], "[4, 0 | 6]"),
        (&["h: [{ a: n }]", "h: { k: 5 }", "h.1: n"], "[{ a: 6 }, 6]"),
        (&["h: [n]", "h.1: n + 1", "h.2: 7"], "[6, 7, 7]"),
    ];
    for (writes, want) in shapes {
        run.push(Box::new(move || {
            let mut bad = Vec::new();
            let mut roots = std::collections::BTreeSet::new();
            // Apart, in one file, and eight times in one set: the order a set
            // is folded in is not the written one.
            for way in 0..10 {
                let w = Ws::new("r16");
                w.write("n: 6\nb: { k: 5 }");
                if way == 1 {
                    w.evolve(&writes.join("\n"));
                } else {
                    for x in writes {
                        w.evolve(x);
                        if way == 0 {
                            w.commit();
                        }
                    }
                }
                w.commit();
                check(&mut bad, &format!("{writes:?}, way {way}"), w.eval("_.h"), want);
                roots.insert(w.root());
            }
            check(&mut bad, &format!("{writes:?}, roots"), roots.len().to_string(), "1");
            bad
        }));
    }
    // Names that read an effect's answer: the same writes again add no root.
    let read: [&[&str]; 4] = [
        &["h: [p]", "h.1: p"],
        &["h: [p, 1]", "h.2: 7"],
        &["h: [p]", "h: { a: p }", "h.1: 4"],
        &["h: [p]", "h: [@string]"],
    ];
    for writes in read {
        run.push(Box::new(move || {
            let mut bad = Vec::new();
            for apart in [true, false] {
                let w = Ws::new("r16-io");
                w.write("p: ~%Env./get \"NLM\"");
                for x in writes {
                    w.evolve(x);
                    if apart {
                        w.commit();
                    }
                }
                w.commit();
                let root = w.root();
                for x in writes {
                    w.evolve(x);
                }
                w.commit();
                check(&mut bad, &format!("{writes:?}, committed apart {apart}, again"), w.root(), &root);
            }
            bad
        }));
    }
    let n = cells(&mut bad, run);
    verdict(bad, n);
}

/// A list or a record that took a write reads the names beside it whatever it
/// meets next: a name, a call, an atom, another list. Written back as one
/// syntax its names read the root, or stayed at the answers of that day.
#[test]
fn r18_what_took_a_write_keeps_its_names() {
    let mut bad = Vec::new();
    let mut run: Vec<Box<dyn Fn() -> Vec<String> + Send + Sync>> = Vec::new();
    let held: [(&str, &str, &str, &str); 6] = [
        ("y: [s]", "w.y.1: 7", "w.y", "w.y.0"),
        ("y: [n]", "w.y.1: s", "w.y", "w.y.1"),
        ("y: [n]", "w.y.1: { a: s }", "w.y", "w.y.1.a"),
        ("y: [n]", "w.y.1: [s]", "w.y.1", "w.y.1.0"),
        ("y: { a: s }", "w.y.c: 7", "w.y", "w.y.a"),
        ("y: { x: n }", "w.y.k: { a: s }", "w.y", "w.y.k.a"),
    ];
    let met = ["9", "b", "f 5", "@T", "{ z: n }", "[_, _]", "b & { z: 1 }", "{ z: n } & b"];
    for (first, second, at, read) in held {
        for y in met {
            // A record is no list, and a number of its own is I-429.
            if first.contains('{') && y.starts_with('[') {
                continue;
            }
            run.push(Box::new(move || {
                let mut bad = Vec::new();
                // One set is folded in an order of its own each time.
                for way in 0..5 {
                    let w = Ws::new("r18");
                    w.write("s: 1\nn: 6\nb: { k: 5 }\nf: (x -> { k: x })\n@T: { k: 5 }");
                    for x in [format!("w: {{ s: 3, {first} }}"), second.to_string(), format!("{at}: {y}")] {
                        w.evolve(&x);
                        if way == 0 {
                            w.commit();
                        }
                    }
                    w.commit();
                    let label = format!("{first}, {second}, {at}: {y}, way {way}");
                    check(&mut bad, &label, w.eval(&format!("_.{read}")), "3");
                    w.pin("w.s: 30");
                    w.commit_pin();
                    check(&mut bad, &format!("{label}, later"), w.eval(&format!("_.{read}")), "30");
                }
                bad
            }));
        }
    }
    let n = cells(&mut bad, run);
    verdict(bad, n);
}

/// One element written into a list of calculations a record holds costs what
/// the list is long, not its square (3200 elements: 5.5 s, now 0.5 s).
#[test]
fn r17_an_element_costs_what_the_list_is_long() {
    let mut bad = Vec::new();
    let took = |n: usize| {
        let w = Ws::new("r17");
        let list = vec!["n + 1"; n].join(", ");
        w.write(&format!("n: 6\nw: {{ h: [{list}] }}"));
        w.evolve(&format!("w.h.{n}: 9"));
        let t = Instant::now();
        w.commit();
        let t = t.elapsed().as_secs_f64();
        (t, w.eval(&format!("_.w.h.{n}")))
    };
    // In turns: the other probes load the machine at first, not at the end.
    let turns: Vec<_> = (0..3).map(|_| (took(1600), took(6400))).collect();
    let least = |xs: Vec<(f64, String)>| xs.into_iter().min_by(|x, y| x.0.total_cmp(&y.0)).unwrap();
    let (small, a) = least(turns.iter().map(|t| t.0.clone()).collect());
    let (large, b) = least(turns.iter().map(|t| t.1.clone()).collect());
    check(&mut bad, "1600, the element", a, "9");
    check(&mut bad, "6400, the element", b, "9");
    // Four times as long: linear is 4, quadratic is over 12.
    if large > small * 8.0 {
        bad.push(format!("6400 took {large:.2} s, 1600 took {small:.2} s"));
    }
    verdict(bad, 3);
}
