// Q-193 R-1 (I-438, I-451; D144, D118): an open record inside a closed one may
// still be given the names it reads. The first delivery (and its reference)
// asked whether a field of that name was there already:
// `{{ a: { e: m } }} & { a: { m: 30 } }` lost `e`, and with an outer `m: 5` it
// read `{ e: 5 m: 30 }`. Nothing said so.
//
// The oracle needs no older engine: every wanted reading is written out.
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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("openin-{tag}"));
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

/// The fields of the open record, what to read of it, and the answer once
/// `m` is 30. Outside there is another `m: 5`, `b2: { e: m }`, `h` adds 5.
const FIELDS: &[(&str, &str, &str)] = &[
    ("e: m", ".e", "30"),
    ("e: m + 1", ".e", "31"),
    ("e: [m]", ".e", "[30]"),
    ("e: (m, 1)", ".e", "{{ 0: 30 1: 1 }}"),
    ("e: { u: m }", ".e", "{ u: 30 }"),
    ("e: {{ u: m }}", ".e", "{{ u: 30 }}"),
    ("e: { u: ^.m }", ".e", "{ u: 30 }"),
    ("e: (x -> x + m) 1", ".e", "31"),
    ("e: (x -> x + m)", ".e 1", "31"),
    ("q: e, e: m", ".q", "30"),
    ("%e: m", ".%e", "30"),
    ("@E: m", ".@E", "30"),
    ("~r: m, e: ~r", ".e", "30"),
    ("e: h m", ".e", "35"),
    ("...{ e: m }", ".e", "30"),
    // Spread from elsewhere, it reads where it was written, as in an open one.
    ("...b2", ".e", "5"),
    ("e: m & @int", ".e", "30"),
    ("e.u: m", ".e.u", "30"),
    ("z: 1, e: m", ".e", "30"),
    ("m: _, e: m", ".e", "30"),
    ("/g: (x -> x + m)", "./g 1", "31"),
];

/// Where the open record `{ # }` is held: what is written before, the holder,
/// the write that gives it `m`, and the path it is read at.
const HOLDERS: &[(&str, &str, &str, &str)] = &[
    ("", "{{ a: { # } }}", "{ a: { m: 30 } }", ".a"),
    ("", "{{ a: { d: { # } } }}", "{ a: { d: { m: 30 } } }", ".a.d"),
    ("", "{{ a: { d: { # } } }}", "{ a: { m: 30 } }", ".a.d"),
    ("", "{{ a: {{ b: { # } }} }}", "{ a: { b: { m: 30 } } }", ".a.b"),
    ("", "{ a: {{ b: { # } }} }", "{ a: { b: { m: 30 } } }", ".a.b"),
    ("", "{{ a: [{ # }, 1] }}", "{ a: [{ m: 30 }, _] }", ".a.0"),
    ("", "({ # }, 1)", "({ m: 30 }, _)", ".0"),
    ("", "{{ %a: { # } }}", "{ %a: { m: 30 } }", ".%a"),
    ("", "{{ @A: { # } }}", "{ @A: { m: 30 } }", ".@A"),
    ("", "{{ a: { # } & { j: 1 } }}", "{ a: { m: 30 } }", ".a"),
    ("", "{{ ...{ a: { # } } }}", "{ a: { m: 30 } }", ".a"),
    ("", "{{ a.d: { # } }}", "{ a: { d: { m: 30 } } }", ".a.d"),
    ("b1: { # }\n", "{{ a: b1 }}", "{ a: { m: 30 } }", ".a"),
    ("", "{{ a: (z -> { # }) 0 }}", "{ a: { m: 30 } }", ".a"),
    ("", "{{ a: {{ b: (z -> { # }) 0 }} }}", "{ a: { b: { m: 30 } } }", ".a.b"),
    ("", "{{ a: { b: (z -> { # }) 0 } }}", "{ a: { b: { m: 30 } } }", ".a.b"),
    // What the name comes to holds the open record further in.
    ("b1: {{ d: { # } }}\n", "{{ a: b1 }}", "{ a: { d: { m: 30 } } }", ".a.d"),
    ("b0: { # }\nf1: (x -> { d: x })\n", "{{ a: f1 b0 }}", "{ a: { d: { m: 30 } } }", ".a.d"),
    ("b0: { # }\nb1: {{ d: b0 }}\n", "{{ a: { u: b1 } }}", "{ a: { u: { d: { m: 30 } } } }", ".a.u.d"),
    ("b1: { #, k: 1 } | { k: 2 }\n", "{{ a: b1 }}", "{ a: { m: 30, k: 1 } }", ".a"),
];

const OUTSIDE: &str = "m: 5\nh: (x -> x + 5)\nb2: { e: m }\n";

/// A name read two levels up is not read below `m`'s own `_`.
fn asked(holder: usize, fields: &str) -> bool {
    holder != 2 || !(fields.starts_with("m: _") || fields.contains("^."))
}

#[test]
fn t1_an_open_record_in_a_closed_one_reads_what_it_is_given() {
    let mut cells = Vec::new();
    for (h, (pre, holder, fill, at)) in HOLDERS.iter().enumerate() {
        for (fields, read, want) in FIELDS {
            if !asked(h, fields) {
                continue;
            }
            let (pre, holder) = (pre.replace('#', fields), holder.replace('#', fields));
            for (defs, y) in [
                (String::new(), format!("{holder} & {fill}")),
                (format!("b: {holder}\n"), format!("{fill} & b")),
                (format!("f: (z -> {holder})\n"), format!("(f 0) & {fill}")),
                (format!("f: (z -> z & {fill})\n"), format!("f ({holder})")),
                (format!("@B: {holder}\n"), format!("{fill} |> @B")),
            ] {
                cells.push((format!("{OUTSIDE}{pre}{defs}y: {y}\nout: (y{at}){read}\n"), want.to_string()));
            }
        }
    }
    each("t1", &cells, |_, (src, want)| {
        let got = Ws::new("t1").run(src);
        (got != *want).then(|| format!("reads {got}, wanted {want}"))
    });
}

#[test]
fn t2_written_apart_it_is_the_same() {
    let mut cells = Vec::new();
    for (h, (pre, holder, fill, at)) in HOLDERS.iter().enumerate() {
        for (i, (fields, read, want)) in FIELDS.iter().enumerate() {
            if !asked(h, fields) {
                continue;
            }
            let base = format!("y: {}\n", holder.replace('#', fields));
            // A neighbour first, a union, and the name given as a name.
            let near = fill.replace("m: 30", if i % 2 == 0 { "z: 1" } else { "m: _" });
            let named = fill.replace("m: 30", "m: s");
            let mut writes = vec![base, format!("y: {near}\n"), format!("y: {named}\n")];
            writes.rotate_left((h + i) % 3);
            for commits in [true, false] {
                cells.push((format!("s: 30\n{OUTSIDE}{}", pre.replace('#', fields)), writes.clone(), commits, format!("(y{at}){read}"), want.to_string()));
            }
        }
    }
    each("t2", &cells, |_, (pre, writes, commits, read, want)| {
        let ws = Ws::new("t2");
        let mut refused = ws.evolve(pre);
        for w in writes {
            if *commits {
                ws.commit();
            }
            refused = refused.or(ws.evolve(w));
        }
        ws.commit();
        let got = plain(&ws.read(read));
        (refused.is_some() || got != *want).then(|| format!("refused {refused:?}, reads {got}, wanted {want}"))
    });
}

/// I-451: a record in a tuple, a neighbour written and committed before the
/// name. The store drops `m: _`, so what is read back names a field not there.
#[test]
fn t3_a_neighbour_written_first_takes_nothing() {
    let mut cells = Vec::new();
    for (holder, near, fill, at) in [
        ("({ # }, 1)", "({ @ }, _)", "({ @ }, _)", ".0"),
        ("(1, ({ # }, 2))", "(_, ({ @ }, _))", "(_, ({ @ }, _))", ".1.0"),
        ("{{ a: { # } }}", "{ a: { @ } }", "{ a: { @ } }", ".a"),
        ("{{ a: { # }, b: 1 }}", "{{ a: { @ }, b: _ }}", "{ a: { @ } }", ".a"),
    ] {
        for (fields, read, want) in [("m: _, e: m", ".e", "30"), ("m: _, q: e, e: m", ".q", "30"), ("m: _, e: h m", ".e", "35"), ("e: m", ".e", "30")] {
            for beside in ["z: 1", "j: s", "m: _", "m: @int"] {
                for given in ["m: 30", "m: s", "m: s & @int", "m: s + 0", "...{ m: s }"] {
                    cells.push(([holder.replace('#', fields), near.replace('@', beside), fill.replace('@', given)], format!("(y{at}){read}"), want));
                }
            }
        }
    }
    each("t3", &cells, |_, (writes, read, want)| {
        let ws = Ws::new("t3");
        let mut refused = ws.evolve("s: 30\nh: (x -> x + 5)\n");
        for w in writes {
            ws.commit();
            refused = refused.or(ws.evolve(&format!("y: {w}\n")));
        }
        ws.commit();
        let got = plain(&ws.read(read));
        (refused.is_some() || got != *want).then(|| format!("refused {refused:?}, reads {got}, wanted {want}"))
    });
}

/// A closed record that spreads a literal says the literal's fields: a later
/// write into one of them is taken, and what the literal reads is kept.
#[test]
fn t4_a_field_spread_in_place_is_one_of_its_fields() {
    let mut cells: Vec<(Vec<String>, String, String)> = vec![];
    for (a, b, read, want) in [
        ("{{ ...{ a: { e: (x -> x + m) } } }}", "{ a: { m: 30 } }", "y.a.e 1", "31"),
        ("{{ ...{ a: { e: (x -> x + m) }, j: _ }, k: 1 }}", "{ j: 7 }", "y.j", "7"),
        ("{{ ...{ a: _, e: [1, (x -> x + s)] } }}", "{ a: 30 }", "y.a", "30"),
        ("{{ ...{ e: (x -> x + m), j: _ }, m: _ }}", "{ m: 30 }", "y.e 1", "31"),
        ("[{{ ...{ m: s }, e: m }}]", "[{ ...{ m: 30 } }]", "y.0.e", "30"),
    ] {
        cells.push((vec!["s: 30\n".into(), format!("y: {a}\n"), format!("y: {b}\n")], read.into(), want.into()));
    }
    for (lit, j, q) in [
        ("...{ q: s, j: _ }", "j", ".q"),
        ("...{ q: s, j: _ }, k: _", "j", ".q"),
        ("...{ q: s, @j: _ }", "@j", ".q"),
        ("...{ q: s, %j: _ }", "%j", ".q"),
        ("...{ d: { e: s, u: _ }, j: _ }", "j", ".d.e"),
        ("...{ q: s, j: @int }", "j", ".q"),
        ("...{ q: s }, ...{ j: _ }", "j", ".q"),
    ] {
        for (second, given) in [("{ J: 1 }", "1"), ("{ J: 1 } | { J: 2 }", "1 | 2"), ("{ J: s }", "30"), ("{ ...{ J: 1 } }", "1")] {
            let second = second.replace('J', j);
            for (at, path) in [("y: #", "y"), ("w: { y: # }", "w.y"), ("y: [#]", "y.0")] {
                let (a, b) = (format!("{}\n", at.replace('#', &format!("{{{{ {lit} }}}}"))), format!("{}\n", at.replace('#', &second)));
                let src = "s: 30\n".to_string();
                for writes in [vec![src.clone(), a.clone(), b.clone()], vec![a.clone(), b.clone(), src.clone()], vec![src.clone(), b, a.clone()], vec![src.clone(), format!("{}\n", at.replace('#', &format!("({{{{ {lit} }}}}) & ({second})")))]] {
                    cells.push((writes.clone(), format!("{path}{q}"), "30".into()));
                    cells.push((writes, format!("{path}.{j}"), given.into()));
                }
            }
        }
    }
    each("t4", &cells, |i, (writes, read, want)| {
        let ws = Ws::new("t4");
        let mut refused = None;
        for w in writes {
            refused = refused.or(ws.evolve(w));
            if i % 4 < 2 {
                ws.commit();
            }
        }
        ws.commit();
        let got = plain(&ws.read(read));
        (refused.is_some() || got != *want).then(|| format!("refused {refused:?}, reads {got}, wanted {want}"))
    });
}

/// Asking what a field comes to does no effect twice, wherever it is done.
#[test]
fn g1_an_effect_in_what_a_field_names_is_done_once() {
    let eff = "~%Io./append_file (\"a.log\", \"x\")";
    let mut cells = Vec::new();
    for (pre, value) in [
        ("b1: { t: #, e: m }\n", "b1"),
        ("f: (z -> { t: #, e: m })\n", "f 0"),
        ("g: (z -> #)\nf: (z -> { t: g z, e: m })\n", "f 0"),
        ("g: (z -> { u: # })\nf: (z -> { t: (g z).u, e: m })\n", "f 0"),
        ("", "{ d: { t: # }, e: m }"),
        ("b1: { t: #, e: t }\n", "b1"),
        ("g: (z -> (w -> { e: m, r: w }) (#))\n", "g 0"),
    ] {
        for (holder, fill) in [("{{ a: $ }}", "{ a: { m: 30 } }"), ("{{ a: {{ b: $ }} }}", "{ a: { b: { m: 30 } } }"), ("($, 1)", "({ m: 30 }, _)"), ("{{ a: [$] }}", "{ a: [{ m: 30 }] }")] {
            for store in [false, true] {
                cells.push((pre.replace('#', eff), holder.replace('$', &format!("({})", value.replace('#', eff))), fill, store));
            }
        }
    }
    each("g1", &cells, |_, (pre, holder, fill, store)| {
        let ws = Ws::new("g1");
        if *store {
            for w in [pre.clone(), format!("y: {holder}\n"), format!("y: {fill}\n")] {
                ws.evolve(&w);
                ws.commit();
            }
            ws.read("y");
        } else {
            ws.run(&format!("{pre}out: {holder} & {fill}\n"));
        }
        let done = fs::read_to_string(ws.ws.join("a.log")).unwrap_or_default().len();
        (done != 1).then(|| format!("done {done} times"))
    });
}

/// What reads no name of the universe is worked out as before: these roots
/// are v0.192.0's.
#[test]
fn g2_a_closed_record_that_reads_nothing_keeps_its_root() {
    let cells: &[(&str, &str)] = &[
        ("w: {{ a: { b: 1 } }}\n", "c2c880cb95e37663"),
        ("w: {{ a: { b: 1, c: { d: 2 } } }}\n", "605c1e9ee26b8f4e"),
        ("w: ({ b: 1 }, [2, { c: 3 }])\n", "54dafc641a07b971"),
        ("w: {{ a: 1 + 1 }}\n", "6d6da00af07c35b3"),
        ("w: {{ a: (x -> x + 1) 1 }}\n", "6d6da00af07c35b3"),
        ("w: {{ a: (z -> { b: z }) 1 }}\n", "c2c880cb95e37663"),
        ("w: {{ a: { f: (x -> x + 1) } }}\n", "944b8a4264067acd"),
        ("w: {{ a: { b: @int } }}\n", "eb84ef749bd0a73e"),
        ("w: {{ ...{ a: 1, b: 2 } }}\n", "0301b235328ed296"),
        ("k: 3\nw: {{ a: k }}\n", "40b9cdfbb6371ff3"),
        ("f: (x -> x + 1)\nw: {{ a: f 1 }}\n", "e7746a6dd0dcb557"),
        ("k: { b: 1 }\nw: {{ a: k }}\n", "deeba9499e87452d"),
    ];
    each("g2", cells, |_, (src, want)| {
        let ws = Ws::new("g2");
        ws.evolve(src);
        ws.commit();
        let got = ws.root();
        (!got.starts_with(want)).then(|| format!("root {got}, wanted {want}"))
    });
}

/// Asking leaves nothing behind: a horizon met later is where it was, and
/// what it kept is what it was (v0.189.0's and v0.192.0's).
#[test]
fn g4_asking_moves_no_horizon() {
    let cells = [
        (3, "6c7ce14465f7566269d80d88c849f720f1bb718e967f233fe21d252f2dda1445", "{{ a: #blur"),
        (4, "86c9b4b8a059a9f2273ef884941ee56a40059d7ac66e85f3a38bb496df8866fa", "{{ a: {{ b: #blur"),
    ];
    each("g4", &cells, |_, (depth, caid, at)| {
        let got = Ws::new("g4").run(&format!("~%Config.max_unification_depth: {depth}\nk: 1\ny: {{{{ a: {{{{ b: {{{{ c: {{{{ d: k }}}} }}}} }}}} }}}}\nout: y\n"));
        (!got.starts_with(at) || !got.contains(caid)).then(|| format!("reads {got}"))
    });
}

/// Asking what each field comes to costs what working it out did.
#[test]
fn g3_asking_does_not_cost() {
    let list = |n: usize, f: &dyn Fn(usize) -> String| (0..n).map(f).collect::<Vec<_>>().join(", ");
    let cells = vec![
        (format!("b1: {{ m: _, {} }}\na: [{}]\nout: a.1.k\n", list(400, &|i| format!("e{i}: m")), list(100, &|i| format!("{{{{ x: b1, k: {i} }}}}"))), "1", 30),
        (format!("f: (z -> z + 1)\na: {{{{ {} }}}}\nout: a.x1\n", list(400, &|i| format!("x{i}: f {i}"))), "2", 30),
        (format!("b1: {{ m: _, e: m }}\na: {{{{ {} }}}}\nout: (a & {{ x1: {{ m: 3 }} }}).x1.e\n", list(400, &|i| format!("x{i}: b1"))), "3", 30),
        // Each closed record on the way asks again: asked once in all.
        (format!("k0: {{{{ a: 1 }}}}\n{}\nout: k119.b\n", (1..120).map(|i| format!("k{i}: {{{{ a: k{}, b: (x -> x) {i} }}}}", i - 1)).collect::<Vec<_>>().join("\n")), "119", 30),
        // A record with no end: the asking stops where working it out does.
        ("f: (n -> {{ v: n, rest: f (n + 1) }})\ny: {{ a: f 0 }}\nout: y.a.v\n".to_string(), "0", 30),
        // What met the horizon is kept as well.
        (format!("f: (n -> {{{{ v: n, rest: f (n + 1) }}}})\n{}\nout: y0.a.v\n", (0..12).map(|i| format!("y{i}: {{{{ a: f {} }}}}", i * 1000)).collect::<Vec<_>>().join("\n")), "0", 10),
        // A loop with fuel to spare: the depth stops it.
        (format!("~%Config.fuel: 10000000\nf: (n -> {{{{ v: n, rest: [f 0, 1] }}}})\n{}\nout: y0.a.v\n", (0..12).map(|i| format!("y{i}: {{{{ a: f {i} }}}}")).collect::<Vec<_>>().join("\n")), "0", 10),
        ("f: (n -> { v: n, rest: f (n + 1) })\ny: {{ a: f 0 }}\nout: y.a.v\n".to_string(), "0", 30),
    ];
    for (src, want, secs) in cells {
        let start = Instant::now();
        let got = Ws::new("g3").run(&src);
        assert_eq!(got, want);
        assert!(start.elapsed() < Duration::from_secs(secs), "took {:?}", start.elapsed());
    }
}
