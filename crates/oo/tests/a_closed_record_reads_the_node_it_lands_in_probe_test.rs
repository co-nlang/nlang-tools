// Q-193 (I-438, I-451; D144, D118, D117): a closed record says which fields
// there are and nothing more. A name in it that reads one of its own fields
// reads the node the record lands in, as an open record's does. It read the
// record as it was written: `{{ m: _, e: m }} & { m: 30 }` gave `e: _`, a
// record in a tuple lost its definitions when a second write met it, and
// `{{ m: _, e: m }} & { m: 6, e: 5 }` was taken (v0.192.0). Nothing said so.
//
// The oracle needs no older engine: every wanted reading is written out, or is
// the same source with the value written where the name was.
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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("closed-{tag}"));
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


/// A body of the record: its fields, and what they read once `e` is 20.
/// `d` is a record of its own, so `^.e` is the record's `e`.
const BODIES: &[(&str, &str)] = &[
    ("q: e, e: _", "{{ e: 20 q: 20 }}"),
    ("q: e, e: @int", "{{ e: 20 q: 20 }}"),
    ("e: @int, q: e & @int", "{{ e: 20 q: 20 }}"),
    ("q: e + 1, e: @int", "{{ e: 20 q: 21 }}"),
    ("q: t, t: e, e: _", "{{ e: 20 q: 20 t: 20 }}"),
    ("q: (x -> x) e, e: _", "{{ e: 20 q: 20 }}"),
    ("q: { u: e }, e: _", "{{ e: 20 q: { u: 20 } }}"),
    ("q: { u: ^.e }, e: _", "{{ e: 20 q: { u: 20 } }}"),
    ("q: {{ u: ^.e }}, e: _", "{{ e: 20 q: {{ u: 20 }} }}"),
    ("q: d.v, d: {{ v: ^.e }}, e: _", "{{ d: {{ v: 20 }} e: 20 q: 20 }}"),
    ("q: [e, 1], e: _", "{{ e: 20 q: [20, 1] }}"),
    ("q: (e, 1), e: _", "{{ e: 20 q: {{ 0: 20 1: 1 }} }}"),
    ("...{ q: e }, e: _", "{{ e: 20 q: 20 }}"),
    ("...{ e: _ }, q: e", "{{ e: 20 q: 20 }}"),
    ("e: _, d: { q: t, ...{ t: e } }", "{{ d: { q: 20 t: 20 } e: 20 }}"),
    ("e: _, d: { t: ^.e, z: _ } & ({ z: 1 } | { z: 2 }) & { q: t }", "{{ d: { q: 20 t: 20 z: 1 } | { q: 20 t: 20 z: 2 } e: 20 }}"),
];

/// How the record `#` and `{ e: 20 }` come to meet, and how the answer `$`
/// is read. `pre` is written before `out`.
const MEETS: &[(&str, &str, &str)] = &[
    ("", "# & { e: 20 }", "$"),
    ("", "{ e: 20 } & #", "$"),
    ("", "# & { e: _ } & { e: 20 }", "$"),
    ("", "# & ({ e: _ } & { e: 20 })", "$"),
    ("b: #\n", "b & { e: 20 }", "$"),
    ("@B: #\n", "{ e: 20 } |> @B", "$"),
    ("f: (z -> #)\n", "(f 0) & { e: 20 }", "$"),
    ("f: (z -> z & { e: 20 })\n", "f #", "$"),
    ("b: #\nc: b & { e: 20 }\n", "{ a: c }", "{ a: $ }"),
    ("b: #\n", "{ a: b } & { a: { e: 20 } }", "{ a: $ }"),
    ("", "{{ a: # }} & { a: { e: 20 } }", "{{ a: $ }}"),
    ("", "(#, 1) & ({ e: 20 }, _)", "{{ 0: $ 1: 1 }}"),
    ("", "[#] & [{ e: 20 }]", "[$]"),
    ("", "# & ({ e: 20 } | { e: \"t\", z: 1 })", "$"),
];

#[test]
fn r1_a_closed_record_reads_the_node_it_lands_in() {
    let mut cells = Vec::new();
    for (body, want) in BODIES {
        for (pre, meet, read) in MEETS {
            let rec = format!("{{{{ {body} }}}}");
            cells.push((format!("{}out: {}\n", pre.replace('#', &rec), meet.replace('#', &rec)), read.replace('$', want)));
        }
    }
    each("closed, in one expression", &cells, |_, (src, want)| {
        let got = Ws::new("r1").run(src);
        (got != *want).then(|| format!("got {got}"))
    });
}

/// Places a record of several writes is in: what is written (`#` the
/// record), and how the whole reads.
const HOLDS: &[(&str, &str)] = &[
    ("#", "$"),
    ("(#, 1)", "{{ 0: $ 1: 1 }}"),
    ("{{ a: # }}", "{{ a: $ }}"),
    ("{ a: (#, 1) }", "{ a: {{ 0: $ 1: 1 }} }"),
    ("{{ a: (#, 1) }}", "{{ a: {{ 0: $ 1: 1 }} }}"),
    ("[(#, 1)]", "[{{ 0: $ 1: 1 }}]"),
];

/// Three writes into `w`, each its own commit or all in one, in both orders,
/// with the source read from outside the record and re-pinned after.
#[test]
fn r2_writes_that_meet_keep_the_definitions() {
    let mut cells = Vec::new();
    for (hold, read) in HOLDS {
        for (o, c) in [("{{", "}}"), ("{", "}")] {
            // An open record beside no closed one is another card's.
            if o == "{" && *hold == "#" {
                continue;
            }
            for body in ["q: e, e: @int", "q: t, t: e, e: @int", "q: d.v, d: { v: ^.e }, e: _"] {
                for apart in [false, true] {
                    for order in [[0usize, 1], [1, 0]] {
                        cells.push((*hold, *read, o, c, body, apart, order));
                    }
                }
            }
        }
    }
    each("closed, across writes", &cells, |_, (hold, read, o, c, body, apart, order)| {
        let ws = Ws::new("r2");
        let writes = [format!("{o} {body} {c}"), "{ e: s }".to_string()];
        let mut said = ws.evolve("w: { s: 20 }\n").map(|x| format!("source refused: {x}; ")).unwrap_or_default();
        for i in order {
            if *apart {
                ws.commit();
            }
            if let Some(x) = ws.evolve(&format!("w: {{ y: {} }}\n", hold.replace('#', &writes[*i]))) {
                said += &format!("write {i} refused at {x}; ");
            }
        }
        ws.commit();
        let want = |v: &str| {
            let rest = if body.contains("t: e") {
                format!("e: {v} q: {v} t: {v}")
            } else if body.contains("d.v") {
                format!("d: {{ v: {v} }} e: {v} q: {v}")
            } else {
                format!("e: {v} q: {v}")
            };
            read.replace('$', &format!("{o} {rest} {c}"))
        };
        let got = ws.read("_.w.y");
        if got != want("20") {
            said += &format!("want {}, got {got}; ", want("20"));
        }
        if let Some(x) = ws.pin("w: { s: 30 }\n") {
            said += &format!("pin refused: {x}; ");
        }
        let got = ws.read("_.w.y");
        if got != want("30") {
            said += &format!("after the pin want {}, got {got}", want("30"));
        }
        (!said.is_empty()).then_some(said)
    });
}

#[test]
fn r3_every_axis_of_a_closed_record_reads_its_node() {
    let cells = [
        ("out: {{ ~m: _, e: ~m }} & { ~m: 30 }", "{{ e: 30 }}"),
        ("out: {{ %m: _, e: %m }} & { %m: 30 }", "{{ %m: 30 e: 30 }}"),
        ("out: {{ m: _, %g: m }} & { m: 30 }", "{{ %g: 30 m: 30 }}"),
        ("out: {{ m: _, d: { %g: ^.m } }} & { m: 30 }", "{{ d: { %g: 30 } m: 30 }}"),
        ("b: {{ m: _, f: (x -> x + m) }}\nout: (b & { m: 30 }).f 1", "31"),
        ("b: {{ m: _, /g: (x -> x + m) }}\nout: (b & { m: 30 })./g 1", "31"),
        ("b: {{ /g: (x -> x + m), m: _ }}\nout: (b & { m: 30 })./g 1", "31"),
        ("b: {{ m: _, d: { /g: (x -> x + m) } }}\nout: (b & { m: 30 }).d./g 1", "31"),
        ("b: {{ m: _, e: m }}\nout: { ...b } & { m: 30 }", "{ e: _ m: 30 }"),
        ("b: {{ m: _, e: m }}\nout: { ...(b & { m: 30 }) }", "{ e: 30 m: 30 }"),
        ("out: {{ m: _, @T: m }} & { m: 30 }", "{{ @T: 30 m: 30 }}"),
    ];
    each("the axes", &cells, |_, (src, want)| {
        let got = Ws::new("r3").run(&format!("{src}\n"));
        (got != *want).then(|| format!("want {want}, got {got}"))
    });
}

/// D117: what two writes make of one field of a closed record is the whole
/// record's; what one field's own words make stays in it, as it does in the
/// record written with the value there.
#[test]
fn r4_a_conflict_the_meet_makes_is_the_whole_records() {
    let cells = [
        ("out: {{ m: _, e: m }} & { m: 6, e: 5 }", "_|_"),
        ("out: { m: 6, e: 5 } & {{ m: _, e: m }}", "_|_"),
        ("out: {{ m: _, e: m }} & {{ m: _, e: 5 }} & { m: 6 }", "_|_"),
        ("out: {{ m: _, e: m }} & { m: 6 } & {{ m: _, e: 5 }}", "_|_"),
        ("out: {{ q: e, e: @int }} & { q: 2 } & { e: 1 }", "_|_"),
        ("out: {{ d: {{ q: e, e: _ }} }} & { d: { q: 2, e: 1 } }", "_|_"),
        ("b: {{ m: _, e: m }}\nout: (b & { m: 6, e: 5 }).m", "_|_"),
        // The branch that clashes is dropped, the other stays.
        ("out: {{ m: _, e: m }} & ({ m: 6, e: 5 } | { m: 7 })", "{{ e: 7 m: 7 }}"),
        ("out: {{ m: _, e: m }} & { e: 5 } & ({ m: 5 } | { m: 6 })", "{{ e: 5 m: 5 }}"),
        ("out: {{ e: 1 & 2, m: 6 }}", "{{ e: _|_ m: 6 }}"),
        ("out: {{ m: 6, e: 5 & m }}", "{{ e: _|_ m: 6 }}"),
        ("out: {{ m: _, e: 5 & m }} & { m: 6 }", "{{ e: _|_ m: 6 }}"),
    ];
    each("conflicts", &cells, |_, (src, want)| {
        let got = Ws::new("r4").run(&format!("{src}\n"));
        (got != *want).then(|| format!("want {want}, got {got}"))
    });
}

/// An effect in a closed record is done once, whoever meets the record; the
/// fields beside it read the node all the same.
#[test]
fn r5_an_effect_is_done_once_and_its_neighbours_follow() {
    const P: &str = "~%Io./append_file (\"a.log\", \"x\")";
    let cells: Vec<(Vec<String>, bool, &str)> = vec![
        (vec![format!("out: {{{{ m: _, e: m, t: {P} }}}} & {{ m: 3 }}")], false, "{{ e: 3 m: 3 t: #true }}"),
        (vec![format!("a: {{{{ m: _, e: m, t: {P} }}}}\nout: {{ x: a & {{ m: 1 }}, y: a & {{ m: 2 }} }}")], false, "{ x: {{ e: 1 m: 1 t: #true }} y: {{ e: 2 m: 2 t: #true }} }"),
        (vec![format!("f: (s -> {P})\nout: {{{{ m: _, e: m, t: f 1 }}}} & {{ m: 3 }}")], false, "{{ e: 3 m: 3 t: #true }}"),
        (vec![format!("g: (h -> {{{{ m: _, e: m, t: h 1 }}}})\nout: (g (s -> {P})) & {{ m: 3 }}")], false, "{{ e: 3 m: 3 t: #true }}"),
        (vec![format!("g: (h -> {{{{ m: _, e: m, t: h 1, u: t }}}})\na: (g (s -> {P}))\nout: {{ x: a, y: a & {{ m: 3 }} }}")], false, "{ x: {{ e: _ m: _ t: #true u: #true }} y: {{ e: 3 m: 3 t: #true u: #true }} }"),
        (vec![format!("w: {{{{ m: _, e: m, t: {P} }}}}"), "w: { m: 3 }".into()], true, "{{ e: 3 m: 3 t: #true }}"),
        (vec![format!("f: (s -> {P})"), "w: {{ m: _, e: m, t: f 1 }}".into(), "w: { m: 3 }".into()], true, "{{ e: 3 m: 3 t: #true }}"),
        // Its count only: across writes `e` beside an effect is another card's.
        (vec![format!("g: (h -> {{{{ m: _, e: m, t: h 1, u: t }}}})"), format!("w: (g (s -> {P}))"), "w: { m: 3 }".into()], true, ""),
        (vec![format!("w: ({P}, 1)"), "w: (_, 1)".into()], true, "{{ 0: #true 1: 1 }}"),
    ];
    each("effects", &cells, |_, (srcs, store, want)| {
        let ws = Ws::new("r5");
        let got = if *store {
            for s in srcs {
                fs::write(ws.ws.join("f.n"), format!("{s}\n")).unwrap();
                ws.oo(&["evolve", "f.n"]);
            }
            ws.commit();
            plain(&ws.oo(&["eval", "--", "_.w"]).0)
        } else {
            ws.run(&format!("{}\n", srcs[0]))
        };
        let got = squash(&got.replace("%effect: #io", ""));
        let times = fs::read_to_string(ws.ws.join("a.log")).unwrap_or_default().len();
        ((!want.is_empty() && got != *want) || times != 1).then(|| format!("want {want} once, got {got}, done {times} times"))
    });
}

/// Three writes, one of them a union, in every order and grouping; and a
/// definition stored as a union beside the field that reads it.
#[test]
fn r8_a_closed_record_beside_a_union_keeps_its_names() {
    const HOLD: &[(&str, &str)] = &[("#", "$"), ("{ a: # }", "{ a: $ }"), ("{{ a: #, o: _ }}", "{{ a: $ o: _ }}")];
    let mut cells: Vec<(Vec<String>, bool, String)> = Vec::new();
    for (hold, read) in HOLD {
        for (body, q) in [("q: e, e: @int, m: _", 20), ("q: (x -> x) e, e: _, m: _", 20), ("q: e + 1, e: @int, m: _", 21)] {
            let w = [format!("{{{{ {body} }}}}"), "{ e: 20 }".to_string(), "{ m: 1 } | { m: 2 }".to_string()];
            let branch = |m: i32| format!("{{{{ e: 20 m: {m} q: {q} }}}}");
            for order in [[0usize, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
                for apart in [false, true] {
                    let writes = order.iter().map(|i| format!("w: {{ y: {} }}", hold.replace('#', &w[*i]))).collect();
                    let one = format!("{} | {}", branch(1), branch(2));
                    cells.push((writes, apart, read.replace('$', &one)));
                }
            }
        }
    }
    for y in ["F & {{ b: { q: e, e: @int } }} & { b: { m: 1 } | { m: 2 } }", "{{ b: { q: e, e: @int } }} & { b: { m: 1 } | { m: 2 } } & F"] {
        cells.push((vec!["F: { b: { e: 20 } }".into(), format!("w: {{ y: {y} }}")], true, "{{ b: { e: 20 m: 1 q: 20 } | { e: 20 m: 2 q: 20 } }}".into()));
    }
    each("beside a union", &cells, |_, (writes, apart, want)| {
        let ws = Ws::new("r8");
        let mut said = String::new();
        for w in writes {
            if let Some(x) = ws.evolve(&format!("{w}\n")) {
                said += &format!("refused at {x}; ");
            }
            if *apart {
                ws.commit();
            }
        }
        ws.commit();
        let got = ws.read("_.w.y");
        (!said.is_empty() || got != *want).then(|| format!("{said}want {want}, got {got}"))
    });
}

/// One content, one root: written in one record, or filled in later.
#[test]
fn r6_filled_in_later_is_the_same_content() {
    let cells = [
        ("w: {{ m: 3, e: m }}", ["w: {{ m: _, e: m }}", "w: { m: 3 }"]),
        ("w: {{ q: t, t: e, e: 3 }}", ["w: {{ q: t, t: e, e: @int }}", "w: { e: 3 }"]),
        ("w: ({{ m: 3, e: m }}, 1)", ["w: ({{ m: _, e: m }}, 1)", "w: ({ m: 3 }, _)"]),
        ("w: {{ d: 1, q: { u: e }, e: 3 }}", ["w: {{ d: 1, q: { u: e }, e: @int }}", "w: { e: 3 }"]),
    ];
    each("roots", &cells, |_, (whole, two)| {
        let one = Ws::new("r6");
        one.evolve(&format!("{whole}\n"));
        one.commit();
        let want = one.root();
        let mut said = String::new();
        for (apart, order) in [(false, [0usize, 1]), (true, [0, 1]), (false, [1, 0]), (true, [1, 0])] {
            let ws = Ws::new("r6b");
            for i in order {
                ws.evolve(&format!("{}\n", two[i]));
                if apart {
                    ws.commit();
                }
            }
            ws.commit();
            let got = ws.root();
            if got != want || got.is_empty() {
                said += &format!("apart {apart} order {order:?}: {got} against {want}; ");
            }
        }
        (!said.is_empty()).then_some(said)
    });
}

#[test]
fn r7_a_closed_record_filled_in_compares_as_its_value() {
    let cells = [
        ("out: ({{ m: _, e: m }} & { m: 3 }) = {{ m: 3, e: 3 }}", "#true"),
        ("out: ({{ m: _, e: m }} & { m: 3 }) = {{ m: 3, e: 4 }}", "#false"),
        ("out: ({{ m: _, e: m }} & { m: 3 }) <= {{ m: 3, e: 3 }}", "#true"),
        ("out: (({ q: e, e: _ }, 1) & ({ e: 3 }, _)) = ({ q: 3, e: 3 }, 1)", "#true"),
        ("out: {{ m: 3, e: m }} = {{ m: 3, e: 3 }}", "#true"),
        ("f: (r -> r.e)\nout: f ({{ m: _, e: m }} & { m: 3 })", "3"),
        ("b: {{ m: _, e: m }} & { m: 30 }\nout: b.e + 1", "31"),
    ];
    each("comparison", &cells, |_, (src, want)| {
        let got = Ws::new("r7").run(&format!("{src}\n"));
        (got != *want).then(|| format!("want {want}, got {got}"))
    });
}

/// Green before: which fields there are is what closed says, and a record
/// that reads no field of its own keeps its root.
#[test]
fn g1_closed_still_says_which_fields_there_are() {
    let cells = [
        ("out: ({{ m: _, e: m }} & { z: 1 })", "_|_"),
        ("b: {{ m: _, e: m }}\nout: b.z", "_|_"),
        ("z: 5\nout: {{ m: _, e: z }} & { m: 1 }", "{{ e: 5 m: 1 }}"),
        ("e: 7\nout: {{ m: _, d: { ...{{ q: e, e: @int }} } }} & { d: { e: 20 } }", "{{ d: { e: 20 q: @int } m: _ }}"),
        ("out: {{ %kind: #type, %name: \"int\" }} + 0", "_"),
        ("out: {{ m: 1, e: d, d: e }}", "{{ d: _ e: _ m: 1 }}"),
        ("out: ({{ m: _, e: _ }}) & { m: 3 }", "{{ e: _ m: 3 }}"),
    ];
    each("closed", &cells, |_, (src, want)| {
        let got = Ws::new("g1").run(&format!("{src}\n"));
        (got != *want).then(|| format!("want {want}, got {got}"))
    });
}

const ROOTS: &[(&str, &str)] = &[
    ("w: {{ a: 1, b: 2 }}", "0301b235"),
    ("w: (1, 2)", "4110ca4a"),
    ("w: ({ a: 1 }, _)", "68e604a1"),
    ("w: {{ a: @int, b: 1 | 2 }}", "2ec93122"),
    ("w: {{ a: { b: 1 } }}", "c2c880cb"),
    ("w: [{{ a: 1 }}, 2]", "86c3ccba"),
    ("w: {{ f: (x -> x + 1) }}", "d43c31a6"),
    ("w: {{ a: 1 + 1 }}", "6d6da00a"),
    ("w: {{ @T: @int, a: 1 }}", "e9180e48"),
    ("w: {{ a: {{ b: _ }} }}", "029c2de4"),
    ("k: 3 ; w: {{ a: k }}", "40b9cdfb"),
    ("k: 3 ; w: (k, 1)", "edd68046"),
    ("w: {{ }}", "da69d3be"),
    ("w: ({ q: e, e: 1 }, 1)", "25b02a9e"),
    ("w: ({ q: e, e: @int }, 1) ; w: ({ e: 3 }, _)", "da26a2bc"),
    ("w: ({ q: e, e: 3 }, 1)", "da26a2bc"),
];

#[test]
fn g2_a_closed_record_that_reads_no_field_of_its_own_keeps_its_root() {
    each("roots kept", ROOTS, |_, (src, want)| {
        let ws = Ws::new("g2");
        for l in src.split(" ; ") {
            ws.evolve(&format!("{l}\n"));
        }
        ws.commit();
        let got = ws.root();
        (!got.starts_with(want)).then(|| format!("want {want}, got {got}"))
    });
}

/// Four hundred readers in one closed record met twice, a hundred records of
/// a hundred writes, a chain, and a record closed at every depth.
#[test]
fn g3_waiting_does_not_cost() {
    let list = |n: usize, f: &dyn Fn(usize) -> String| (0..n).map(f).collect::<Vec<_>>().join(", ");
    let cells = [
        (format!("a: {{{{ m: _, {} }}}}\nout: (a & {{ m: 3 }} & {{ m: 3 }}).e1\n", list(400, &|i| format!("e{i}: m"))), "3"),
        (format!("a: {{{{ e0: _, {} }}}}\nout: (a & {{ e0: 3 }}).e99\n", list(99, &|i| format!("e{}: e{i}", i + 1))), "3"),
        (format!("a: {{{{ {} }}}}\nout: (a & {}).e1\n", list(100, &|i| format!("m{i}: _, e{i}: m{i}")), (0..100).map(|i| format!("{{ m{i}: 1 }}")).collect::<Vec<_>>().join(" & ")), "1"),
        (format!("a: [{}]\nout: a.1.e\n", list(400, &|i| format!("{{{{ m: {i}, e: m }}}}"))), "1"),
    ];
    each("cost", &cells, |_, (src, want)| {
        let t = Instant::now();
        let got = Ws::new("g3").run(src);
        (got != *want || t.elapsed() > Duration::from_secs(10)).then(|| format!("want {want}, got {got} in {:?}", t.elapsed()))
    });
}
