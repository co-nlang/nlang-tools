// Q-193 R-2 (I-438; D144): a closed record that spreads a NAME takes what the
// name is now, as it did before. The R-1 reference kept such a record
// unspread in the store, so `b: { q: s, j: _ }`, `y: {{ ...b }}`,
// `y: { j: 1 }`, each committed, refused the last (v0.186.0 to v0.192.0 took
// it). And the first delivery let what the name brings read the record it
// was brought into: `b: { e: m }`, `y: {{ m: 1, ...b }}` read `e: 1`.
//
// The oracle needs no older engine: every wanted reading is written out; the
// roots of g1 are of R-3 (25 of 35), the others v0.192.0's. The delivery may NOT edit this file.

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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("namein-{tag}"));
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
            .env("NLM", "env")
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
            std::thread::sleep(Duration::from_millis(4));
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

    /// Evolve `src`: the coordinate it is refused at, or `None` when taken.
    fn evolve(&self, src: &str) -> Option<String> {
        fs::write(self.ws.join("f.n"), src).unwrap();
        let (o, rc) = self.oo(&["evolve", "f.n"]);
        if rc == 0 {
            return None;
        }
        Some(match o.split("#conflict at ").nth(1) {
            Some(p) => p.split_whitespace().next().unwrap_or("").to_string(),
            None => format!("not a named conflict: {}", squash(&o)),
        })
    }

    /// `src` run as one file, `out` read on one line with no comments.
    fn run(&self, src: &str) -> String {
        fs::write(self.ws.join("r.n"), src).unwrap();
        let (o, _) = self.oo(&["run", "r.n", "--observe", "out"]);
        plain(&o)
    }

    fn commit(&self) -> i32 {
        self.oo(&["commit", "-m", "a"]).1
    }

    /// `path` read, on one line, with no comments.
    fn read(&self, path: &str) -> String {
        let (o, _) = self.oo(&["eval", "--", path]);
        squash(&o.lines().map(|l| l.split(";;").next().unwrap_or("")).collect::<Vec<_>>().join(" "))
    }

    /// Pin `src`; what it is refused for, if it is.
    fn pin(&self, src: &str) -> Option<String> {
        fs::write(self.ws.join("p.n"), src).unwrap();
        let (o, rc) = self.oo(&["evolve", "--pin", "--grant", "pin", "p.n"]);
        self.oo(&["commit", "-m", "p", "--grant", "pin"]);
        (rc != 0).then(|| squash(&o))
    }

    fn root(&self) -> String {
        let head = fs::read_to_string(self.ws.join(".oo/HEAD")).unwrap_or_default();
        let (o, _) = self.oo(&["inspect", head.trim()]);
        o.lines().find(|l| l.trim_start().starts_with("root:")).map(|l| l.trim().rsplit(':').next().unwrap_or("").to_string()).unwrap_or_default()
    }
}

/// A reading on one line, with no comments; a type by its name.
fn plain(o: &str) -> String {
    squash(&o.lines().map(|l| l.split(";;").next().unwrap_or("")).collect::<Vec<_>>().join(" ")).replace("{{ %kind: #type %name: \"int\" }}", "@int")
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Every cell of `cells` judged by `f` on four threads; the wrong ones shown.
fn each<T: Sync + std::fmt::Debug>(name: &str, cells: &[T], f: impl Fn(usize, &T) -> Option<String> + Sync) {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let wrong = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let Some(c) = cells.get(i) else { break };
                if let Some(w) = f(i, c) {
                    wrong.lock().unwrap().push(format!("{c:?}\n      {w}"));
                }
            });
        }
    });
    let mut wrong = wrong.into_inner().unwrap();
    wrong.sort();
    assert!(wrong.is_empty(), "{name}: {} of {} wrong:\n  {}", wrong.len(), cells.len(), wrong.iter().take(12).cloned().collect::<Vec<_>>().join("\n  "));
}

/// The record has the fields the name brought: they are written again, in the
/// same commit or later, wherever the record is.
#[test]
fn t1_a_field_a_name_brought_is_written_again() {
    let mut cells = Vec::new();
    for (b, lit) in [
        ("b: { q: s, j: _ }", "...b"),
        ("b: { q: s, j: _ }", "...b, k: 1"),
        ("b: { q: s, j: _ }", "...b, k: q"),
        ("b: { q: s, j: _ }", "...b, k: s"),
        ("b: {{ q: s, j: _ }}", "...b"),
        ("b: { d: { q: s, j: _ } }", "...b.d"),
        ("@B: { q: s, j: _ }", "...@B"),
        ("b: (z -> { q: s, j: _ })", "...(b 0)"),
        ("b: { q: s, j: _, o: { e: m } }", "...b"),
        ("b: { ...{ q: s, j: _ } }", "...b"),
        ("b: { j: _ }", "...b, ...{ q: s }"),
        ("b: { q: s }", "...{ j: _ }, ...b"),
        ("b: { n: 1 }", "...b, ...{ q: s, j: _ }"),
        ("b: { n: s }", "...b, ...{ q: s, j: _ }"),
    ] {
        for (second, given) in [("{ j: 1 }", "1"), ("{ j: s }", "30"), ("{ ...{ j: 1 } }", "1"), ("{ j: 1 } | { j: 2 }", "1 | 2")] {
            for (at, path) in [("y: #", "y"), ("w: { y: # }", "w.y"), ("y: [#]", "y.0"), ("y: (#, 1)", "y.0"), ("y: {{ a: {{ d: # }} }}", "y.a.d")] {
                let fill = at.replace("{{", "{").replace("}}", "}").replace(", 1)", ", _)").replace('#', &format!("({second})"));
                let writes = [format!("s: 30\n{b}\n"), format!("{}\n", at.replace('#', &format!("{{{{ {lit} }}}}"))), format!("{fill}\n")];
                for commits in [true, false] {
                    cells.push((writes.clone(), commits, format!("{path}.q"), "30"));
                    cells.push((writes.clone(), commits, format!("{path}.j"), given));
                }
            }
        }
    }
    each("t1", &cells, |_, (writes, commits, read, want)| {
        let ws = Ws::new("t1");
        let mut refused = None;
        for w in writes {
            refused = refused.or(ws.evolve(w));
            if *commits {
                ws.commit();
            }
        }
        ws.commit();
        let got = plain(&ws.read(read));
        (refused.is_some() || got != *want).then(|| format!("refused {refused:?}, reads {got}, wanted {want}"))
    });
}

/// What a name brings reads where it was written, not the record it is
/// brought into, whether the record is committed or met.
#[test]
fn t2_what_a_name_brings_reads_where_it_was_written() {
    let mut cells = Vec::new();
    // Read with no `m` outside, and with `m: 5` there.
    for (field, read, none, five) in [
        ("e: m", ".e", "_", "5"),
        ("e: m + 1", ".e", "_", "6"),
        ("e: { u: m }", ".e.u", "_", "5"),
        ("%e: m", ".%e", "_", "5"),
        ("@E: m", ".@E", "_", "5"),
        ("e: (x -> x + m)", ".e 1", "_", "6"),
        ("q: e, e: m", ".q", "_", "5"),
    ] {
        for lit in ["m: 1, ...b", "...b, m: 1", "...{ m: 1 }, ...b", "m: 1, ...{ q0: m }, ...b", "...{ m: 1, q0: m }, ...b", "m: 1, ...c.d", "m: 1, ...(g 0)", "m: _, ...b", "m: 1, q0: m, ...b", "m: 1, ...{ ...b }"] {
            for (n, (at, path)) in [("y: #", "y"), ("w: { y: # }", "w.y"), ("y: [#]", "y.0")].into_iter().enumerate() {
                for (outer, want) in [("", none), ("m: 5\n", five)] {
                    let again = if n % 2 == 0 { format!("{}\n", at.replace('#', "{ m: 1 }")) } else { "z: 1\n".to_string() };
                    let writes = [format!("{outer}b: {{ {field} }}\nc: {{ d: {{ {field} }} }}\ng: (z -> {{ {field} }})\n"), format!("{}\n", at.replace('#', &format!("{{{{ {lit} }}}}"))), again];
                    for commits in [true, false] {
                        cells.push((writes.clone(), commits, format!("({path}){read}"), want));
                    }
                }
            }
        }
    }
    each("t2", &cells, |_, (writes, commits, read, want)| {
        let ws = Ws::new("t2");
        let mut refused = None;
        for w in writes {
            refused = refused.or(ws.evolve(w));
            if *commits {
                ws.commit();
            }
        }
        ws.commit();
        let got = plain(&ws.read(read));
        (refused.is_some() || got != *want).then(|| format!("refused {refused:?}, reads {got}, wanted {want}"))
    });
}

/// Beside a name spread, the record's own fields still wait for the names they
/// read; what the name brings does not, but an open record it brings does.
#[test]
fn t3_beside_a_name_the_own_fields_still_wait() {
    let mut cells = Vec::new();
    // Own fields, what gives `m`, how read, the answer.
    for (own, fill, read, want) in [
        ("m: _, e: m", "{ m: 30 }", ".e", "30"),
        ("m: _, @E: m", "{ m: 30 }", ".@E", "30"),
        ("m: _, %e: m", "{ m: 30 }", ".%e", "30"),
        ("m: _, e: (x -> x + m)", "{ m: 30 }", ".e 1", "31"),
        ("m: _, ...{ e: m }", "{ m: 30 }", ".e", "30"),
        ("m: _, ...{ @E: m }", "{ m: 30 }", ".@E", "30"),
        ("a: { e: m }", "{ a: { m: 30 } }", ".a.e", "30"),
        ("@A: { e: m }", "{ @A: { m: 30 } }", ".@A.e", "30"),
        ("...{ a: { e: m } }", "{ a: { m: 30 } }", ".a.e", "30"),
        // Brought by the name: a field reads where it was written, an open
        // record it brings the node it lands in, as from an open one.
        ("m: _", "{ m: 30 }", ".p", "_"),
        ("m: _", "{ m: 30 }", ".@P", "_"),
        ("k: 1", "{ o: { m: 30 } }", ".o.e", "30"),
        ("k: 1", "{ @O: { m: 30 } }", ".@O.e", "30"),
    ] {
        for spread in ["...b", "...c.d", "...(g 0)", "...@B"] {
            for lit in [format!("{own}, {spread}"), format!("{spread}, {own}")] {
                // With an open record that waits, and without: then only what
                // reads by itself is left waiting.
                for b in ["{ n: 1, p: m, @P: m, o: { e: m }, @O: { e: m } }", "{ n: 1, p: m, @P: m, o: h, @O: h }", "{ n: 1, p: m, @P: m }"] {
                    if read.contains('o') && !b.contains("o:") || read.contains('O') && !b.contains("O:") {
                        continue;
                    }
                    let defs = format!("h: {{ e: m }}\nb: {b}\nc: {{ d: {b} }}\ng: (z -> {b})\n@B: {b}\n");
                    let apart = vec![defs.clone(), format!("y: {{{{ {lit} }}}}\n"), format!("y: {fill}\n")];
                    let one = vec![defs.clone(), format!("y: {{{{ {lit} }}}} & {fill}\n")];
                    let named = vec![format!("{defs}b1: {{{{ {lit} }}}}\n"), format!("y: {fill} & b1\n")];
                    for writes in [apart, one, named] {
                        cells.push((writes, match read.split_once(' ') {
                            Some((f, x)) => format!("(y{f}) {x}"),
                            None => format!("(y{read})"),
                        }, want));
                    }
                }
            }
        }
    }
    each("t3", &cells, |_, (writes, read, want)| {
        let ws = Ws::new("t3");
        let mut refused = None;
        for w in writes {
            refused = refused.or(ws.evolve(w));
            ws.commit();
        }
        let got = plain(&ws.read(read));
        (refused.is_some() || got != *want).then(|| format!("refused {refused:?}, reads {got}, wanted {want}"))
    });
}

/// The record written before the name it spreads, and before what its own
/// fields read: nothing is worked out to `_` meanwhile.
#[test]
fn t4_written_before_the_name_it_loses_nothing() {
    let mut cells = Vec::new();
    for (own, read, want) in [("z: s", ".z", "30"), ("%p: s", ".%p", "30"), ("@Z: s", ".@Z", "30"), ("z: s & @int", ".z", "30"), ("z: [s]", ".z", "[30]"), ("m: _, z: s", ".z", "30"), ("z: 1", ".k", "7"), ("z: 1", ".g", "30")] {
        for spread in ["...b", "...c.d", "...(f 0)", "...@B", "...{ ...b }"] {
            for (at, path) in [("y: #", "y"), ("w: { y: # }", "w.y"), ("y: {{ a: # }}", "y.a"), ("y: [#]", "y.0"), ("y: (#, 1)", "y.0")] {
                let b = "{ k: 7, g: s }";
                let writes = [
                    format!("{}\n", at.replace('#', &format!("{{{{ {own}, {spread} }}}}"))),
                    format!("s: 30\nb: {b}\nc: {{ d: {b} }}\nf: (z -> {b})\n@B: {b}\n"),
                    "zz: 1\n".to_string(),
                ];
                for commits in [true, false] {
                    cells.push((writes.clone(), commits, format!("{path}{read}"), want));
                }
            }
        }
    }
    each("t4", &cells, |_, (writes, commits, read, want)| {
        let ws = Ws::new("t4");
        let mut refused = None;
        for w in writes {
            refused = refused.or(ws.evolve(w));
            if *commits {
                ws.commit();
            }
        }
        ws.commit();
        let got = plain(&ws.read(read));
        (refused.is_some() || got != *want).then(|| format!("refused {refused:?}, reads {got}, wanted {want}"))
    });
}

/// A record in a list, written again by an element that spreads: its fields
/// are not worked out where the universe's names are not.
#[test]
fn t5_an_element_that_spreads_writes_a_record_that_reads() {
    let mut cells = Vec::new();
    for (own, read, want) in [("q: s", ".q", "30"), ("q: s & @int", ".q", "30"), ("q: [s]", ".q", "[30]"), ("%p: s", ".%p", "30"), ("q: s, r: q", ".r", "30"), ("o: { u: s }", ".o.u", "30"), ("q: (x -> x + s) 1", ".q", "31"), ("q: s, ...b", ".q", "30")] {
        for fill in ["{ ...{ m: 3 } }", "{ m: 3, ...{ m: 3 } }", "{ ...{ m: 3 } } & { m: _ }"] {
            for (at, path) in [("[#]", "0"), ("[#, 1]", "0"), ("[[#]]", "0.0"), ("[(#, 1)]", "0.0"), ("{{ a: [#] }}", "a.0"), ("[{{ a: # }}]", "0.a"), ("[# | #]", "0"), ("[# & #]", "0")] {
                let at = at.replace("{{", "{").replace("}}", "}");
                let first = format!("y: {}\n", at.replace('#', &format!("{{{{ {own}, m: _ }}}}")));
                let names = "s: 30\nb: { m: _ }\n".to_string();
                let then = format!("y: {}\n", at.replace(", 1", ", _").replace("# | #", "#").replace("# & #", "#").replace('#', &format!("({fill})")));
                for writes in [[names.clone(), first.clone(), then.clone()], [first, names, then]] {
                    cells.push((writes.clone(), format!("y.{path}{read}"), want));
                    cells.push((writes, format!("y.{path}.m"), "3"));
                }
            }
        }
    }
    each("t5", &cells, |_, (writes, read, want)| {
        let ws = Ws::new("t5");
        let mut refused = None;
        for w in writes {
            refused = refused.or(ws.evolve(w));
            ws.commit();
        }
        let got = plain(&ws.read(read));
        (refused.is_some() || got != *want).then(|| format!("refused {refused:?}, reads {got}, wanted {want}"))
    });
}

/// A field neither the record nor what it spreads has is refused still.
#[test]
fn g2_a_field_nobody_declared_is_refused() {
    let mut cells = Vec::new();
    for lit in ["...b", "...c.d", "...(f 0)", "...@B", "...b, ...{ v: s }", "...r", "...r, k: s"] {
        for (at, _) in [("y: #", ""), ("w: { y: # }", ""), ("y: {{ a: # }}", ""), ("y: [#]", ""), ("y: (#, 1)", "")] {
            for bad in ["{ x: 1 }", "{ k: 7, x: 1 }", "{ @X: 1 }", "{ x: 1 } | { x: 2 }"] {
                for commits in [true, false] {
                    let fill = at.replace("{{", "{").replace("}}", "}").replace(", 1)", ", _)").replace('#', &format!("({bad})"));
                    cells.push((format!("{}\n", at.replace('#', &format!("{{{{ {lit} }}}}"))), format!("{fill}\n"), commits));
                }
            }
        }
    }
    each("g2", &cells, |_, (first, then, commits)| {
        let ws = Ws::new("g2");
        let b = "{ k: 7, g: s }";
        let mut early = ws.evolve(&format!("s: 30\nb: {b}\nr: {{ k: 7, o: {{ e: m }} }}\nc: {{ d: {b} }}\nf: (z -> {b})\n@B: {b}\n"));
        ws.commit();
        early = early.or(ws.evolve(first));
        if *commits {
            ws.commit();
        }
        let last = ws.evolve(then);
        (early.is_some() || last.is_none()).then(|| format!("first {early:?}, the undeclared one {last:?}"))
    });
}

/// AMENDED in R-3 (2026-12-31): those in a list or a tuple are v0.192.0's.
/// The others were too, and stored what the name was, so the record did not
/// follow it; it is now stored as it was written, and 25 roots are new.
#[test]
fn g1_a_closed_record_that_spreads_a_name_keeps_its_root() {
    let cells: &[(&str, &str, &str)] = &[
        ("s: 30\nb: { q: s, j: _ }\n", "y: {{ ...b }}\n", "93e6ce06054a1aba"),
        ("s: 30\nb: { q: s, j: _ }\n", "y: {{ ...b, k: 1 }}\n", "daec90645d8a312c"),
        ("s: 30\nb: { q: s, j: _ }\n", "y: {{ ...b, k: s }}\n", "479cb19048632d67"),
        ("s: 30\nb: { q: s, j: _ }\n", "y: {{ m: 1, ...b }}\n", "7aec942fcbd3cdfc"),
        ("s: 30\nb: { q: s, j: _ }\n", "w: { y: {{ ...b }} }\n", "dcc80b265e356f89"),
        ("s: 30\nb: { q: s, j: _ }\n", "y: [{{ ...b }}]\n", "9319d14244ea2b13"),
        ("s: 30\nb: { q: s, j: _ }\n", "y: ({{ ...b }}, 1)\n", "fbbd664809459d96"),
        ("s: 30\nb: { q: 1, j: _ }\n", "y: {{ ...b }}\n", "e020578c88aad22f"),
        ("s: 30\nb: { q: 1, j: _ }\n", "y: {{ ...b, k: 1 }}\n", "1901493cc7c1fd21"),
        ("s: 30\nb: { q: 1, j: _ }\n", "y: {{ ...b, k: s }}\n", "1894ec98400924a9"),
        ("s: 30\nb: { q: 1, j: _ }\n", "y: {{ m: 1, ...b }}\n", "64051d93b493eaef"),
        ("s: 30\nb: { q: 1, j: _ }\n", "w: { y: {{ ...b }} }\n", "8ef23cc1d69f1ad0"),
        ("s: 30\nb: { q: 1, j: _ }\n", "y: [{{ ...b }}]\n", "b19020ea57483be2"),
        ("s: 30\nb: { q: 1, j: _ }\n", "y: ({{ ...b }}, 1)\n", "53d0b60f49730ab6"),
        ("s: 30\nb: {{ q: s, j: _ }}\n", "y: {{ ...b }}\n", "e970b69cf7bc1b14"),
        ("s: 30\nb: {{ q: s, j: _ }}\n", "y: {{ ...b, k: 1 }}\n", "3aa4dd9371b1b6df"),
        ("s: 30\nb: {{ q: s, j: _ }}\n", "y: {{ ...b, k: s }}\n", "70031859efedcb66"),
        ("s: 30\nb: {{ q: s, j: _ }}\n", "y: {{ m: 1, ...b }}\n", "cde5fbf1ced757bb"),
        ("s: 30\nb: {{ q: s, j: _ }}\n", "w: { y: {{ ...b }} }\n", "5e90a72b0c60338b"),
        ("s: 30\nb: {{ q: s, j: _ }}\n", "y: [{{ ...b }}]\n", "c5c1bbbea9430c26"),
        ("s: 30\nb: {{ q: s, j: _ }}\n", "y: ({{ ...b }}, 1)\n", "feeebb42e246502d"),
        ("s: 30\nb: { e: m }\n", "y: {{ ...b }}\n", "f245b11bb5a74541"),
        ("s: 30\nb: { e: m }\n", "y: {{ ...b, k: 1 }}\n", "d3447aa067250e0b"),
        ("s: 30\nb: { e: m }\n", "y: {{ ...b, k: s }}\n", "a71f6100e3e86f61"),
        ("s: 30\nb: { e: m }\n", "y: {{ m: 1, ...b }}\n", "04e6709c77cc2d6c"),
        ("s: 30\nb: { e: m }\n", "w: { y: {{ ...b }} }\n", "73728026aa40cd98"),
        ("s: 30\nb: { e: m }\n", "y: [{{ ...b }}]\n", "8c99d4fb97e6fc2e"),
        ("s: 30\nb: { e: m }\n", "y: ({{ ...b }}, 1)\n", "d3fcda8010fa78db"),
        ("s: 30\nb: { q: (x -> x + s) }\n", "y: {{ ...b }}\n", "c83a347b3040e469"),
        ("s: 30\nb: { q: (x -> x + s) }\n", "y: {{ ...b, k: 1 }}\n", "185e5e402aa36e92"),
        ("s: 30\nb: { q: (x -> x + s) }\n", "y: {{ ...b, k: s }}\n", "75e49e31f507acb4"),
        ("s: 30\nb: { q: (x -> x + s) }\n", "y: {{ m: 1, ...b }}\n", "1a4b647b11559d42"),
        ("s: 30\nb: { q: (x -> x + s) }\n", "w: { y: {{ ...b }} }\n", "b28c93d4286d704c"),
        ("s: 30\nb: { q: (x -> x + s) }\n", "y: [{{ ...b }}]\n", "23a01ec522790628"),
        ("s: 30\nb: { q: (x -> x + s) }\n", "y: ({{ ...b }}, 1)\n", "fc93a16dd442c809"),
    ];
    each("g1", cells, |_, (first, then, want)| {
        let ws = Ws::new("g1");
        ws.evolve(first);
        ws.commit();
        ws.evolve(then);
        ws.commit();
        let got = ws.root();
        (!got.starts_with(want)).then(|| format!("root {got}, wanted {want}"))
    });
}
