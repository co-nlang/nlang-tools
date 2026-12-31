// Q-193 R-3 (I-438; D144): a closed record that spreads a NAME follows it. The
// store kept what such a record read when it was committed, not what was
// written: `s: @int`, `b: { t: s }`, `y: {{ q: s, ...b }}`, then `s: 5`, and
// `y` still read `@int` in both fields, its own `q` too (v0.186.0 to
// v0.192.0; the open record, and the same record in a list, read 5). And the
// same writes in another order had another root.
//
// The oracle needs no older engine: every wanted reading is written out. The
// delivery may NOT edit this file.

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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("follow-{tag}"));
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

/// What each spread brings: `t: s` and `n: @int`.
const SOURCES: &str = "s: @int\nb: { t: s, n: @int }\nc: { d: { t: s, n: @int } }\n@B: { t: s, n: @int }\nf0: (z -> { t: s, n: @int })\np: b\n";
const SPREADS: [&str; 8] = ["...b", "...c.d", "...@B", "...(f0 0)", "...(b & { k: 1 })", "...{ t: s, n: @int }", "...{ ...b }", "...p"];
/// Where the record is, and how it is reached.
const PLACES: [(&str, &str); 9] = [
    ("y: #", "y"),
    ("y: { a: # }", "y.a"),
    ("y: {{ a: # }}", "y.a"),
    ("y: { a: { d: # } }", "y.a.d"),
    ("y: [#]", "(y 0)"),
    ("y: (#, 1)", "(y 0)"),
    ("~y: #", "~y"),
    ("@Y: #", "@Y"),
    ("y: { %p: # }", "y.%p"),
];

/// The name's own source is narrowed, or pinned, after the record is there:
/// what the name brought and what the record says itself both follow.
#[test]
fn t1_a_source_that_changes_is_followed() {
    let mut cells = Vec::new();
    for sp in SPREADS {
        for (at, path) in PLACES {
            for (own, field) in [("", "t"), ("q: s, ", "q"), ("q: s, ", "t"), ("o: { r: s }, ", "o.r")] {
                for pin in [false, true] {
                    cells.push((at.replace('#', &format!("{{{{ {own}{sp} }}}}")), format!("{path}.{field}"), pin));
                }
            }
        }
    }
    each("t1", &cells, |_, (y, path, pin)| {
        let ws = Ws::new("t1");
        ws.evolve(SOURCES);
        ws.commit();
        if let Some(c) = ws.evolve(&format!("{y}\n")) {
            return Some(format!("refused at {c}"));
        }
        ws.commit();
        if *pin {
            if let Some(c) = ws.pin("s: 7\n") {
                return Some(format!("pin refused: {c}"));
            }
        } else {
            ws.evolve("s: 7\n");
            ws.commit();
        }
        let got = plain(&ws.oo(&["eval", "--", path]).0);
        (got != "7").then(|| format!("reads {got}"))
    });
}

/// It is written again in between, once or twice, in one commit or its own.
#[test]
fn t2_written_again_in_between_it_still_follows() {
    let mut cells = Vec::new();
    for sp in SPREADS {
        for (at, up) in [("y: #", "y: #"), ("y: { a: # }", "y: { a: # }"), ("y: [#]", "y: [#]"), ("y: (#, 1)", "y: (#, _)")] {
            for ws in [&["{ n: 2 }"][..], &["{ n: 2 }", "{ n: 2 }"], &["{ ...{ n: 2 } }"], &["{ n: 2 } & { q: _ }"]] {
                for together in [false, true] {
                    let y = at.replace('#', &format!("{{{{ q: s, {sp} }}}}"));
                    cells.push((y, ws.iter().map(|w| up.replace('#', &format!("({w})"))).collect::<Vec<_>>(), together));
                }
            }
        }
    }
    each("t2", &cells, |_, (y, writes, together)| {
        let ws = Ws::new("t2");
        ws.evolve(SOURCES);
        ws.commit();
        for w in std::iter::once(y).chain(writes) {
            if let Some(c) = ws.evolve(&format!("{w}\n")) {
                return Some(format!("`{w}` refused at {c}"));
            }
            if !together {
                ws.commit();
            }
        }
        ws.commit();
        ws.evolve("s: 7\n");
        ws.commit();
        let path = if y.starts_with("y: {{") { "y" } else if y.starts_with("y: {") { "y.a" } else { "(y 0)" };
        let got: Vec<String> = ["q", "t", "n"].iter().map(|f| plain(&ws.oo(&["eval", "--", &format!("{path}.{f}")]).0)).collect();
        (got != ["7", "7", "2"]).then(|| format!("reads {got:?}"))
    });
}

/// The name itself is written again: a field narrowed, a field more.
#[test]
fn t3_a_name_written_again_is_followed() {
    let mut cells = Vec::new();
    for (b, lit, more, field) in [
        ("b: { t: s, n: @int }", "...b", "b: { t: 5 }", "t"),
        ("b: { t: s, n: @int }", "...b", "b: { z: 5 }", "z"),
        ("b: { t: s, n: @int }", "q: s, ...b", "b: { n: 5 }", "n"),
        ("b: { d: { t: s } }", "...b.d", "b: { d: { z: 5 } }", "z"),
        ("@B: { t: s }", "...@B", "@B: { t: 5 }", "t"),
        ("b: { t: s }\np: b", "...p", "b: { z: 5 }", "z"),
        ("b: { t: s }", "...{ ...b }", "b: { z: 5 }", "z"),
        ("b: { t: _ }", "k: t, ...b", "b: { t: 5 }", "k"),
    ] {
        for (at, path) in PLACES {
            cells.push((b, at.replace('#', &format!("{{{{ {lit} }}}}")), more, format!("{path}.{field}")));
        }
    }
    each("t3", &cells, |_, (b, y, more, path)| {
        let ws = Ws::new("t3");
        ws.evolve(&format!("s: @int\n{b}\n"));
        ws.commit();
        ws.evolve(&format!("{y}\n"));
        ws.commit();
        ws.evolve(&format!("{more}\n"));
        ws.commit();
        let got = plain(&ws.oo(&["eval", "--", path]).0);
        (got != "5").then(|| format!("reads {got}"))
    });
}

/// The same writes, in any order, one commit or several: one root.
#[test]
fn t4_the_order_of_the_writes_is_not_in_the_root() {
    let mut cells = Vec::new();
    for lit in ["...b", "...b, k: 1", "...b, k: s", "m: 1, ...b", "q: s, ...b, ...{ z: s }"] {
        for at in ["y: #", "y: { a: # }", "@Y: #", "y: {{ a: # }}"] {
            for b in ["b: { t: s, j: _ }", "b: { t: 1 }", "b: {{ t: s, j: _ }}"] {
                cells.push([format!("s: 30\n"), format!("{b}\n"), format!("{}\n", at.replace('#', &format!("{{{{ {lit} }}}}")))]);
            }
        }
    }
    each("t4", &cells, |_, w| {
        let mut roots: Vec<(String, String)> = Vec::new();
        for (name, order, together) in [
            ("in turn", [0, 1, 2], false),
            ("record first", [2, 1, 0], false),
            ("source last", [1, 2, 0], false),
            ("record first, one commit", [2, 1, 0], true),
            ("in turn, one commit", [0, 1, 2], true),
        ] {
            let ws = Ws::new("t4");
            for i in order {
                if let Some(c) = ws.evolve(&w[i]) {
                    return Some(format!("{name}: refused at {c}"));
                }
                if !together {
                    ws.commit();
                }
            }
            ws.commit();
            roots.push((name.to_string(), ws.root().chars().take(12).collect()));
        }
        roots.iter().any(|r| r.1 != roots[0].1 || r.1.is_empty()).then(|| format!("{roots:?}"))
    });
}

/// What it followed is still closed, and its fields still judge a write.
#[test]
fn g1_it_is_still_closed_and_still_judged() {
    let mut cells = Vec::new();
    for sp in SPREADS {
        for (at, up) in [("y: #", "y: #"), ("y: { a: # }", "y: { a: # }"), ("y: [#]", "y: [#]"), ("y: (#, 1)", "y: (#, _)")] {
            for (w, taken) in [("{ zz: 1 }", false), ("{ t: 8 }", false), ("{ t: 7 }", true), ("{ n: 2 }", true)] {
                cells.push((at.replace('#', &format!("{{{{ q: s, {sp} }}}}")), up.replace('#', w), taken));
            }
        }
    }
    each("g1", &cells, |_, (y, w, taken)| {
        let ws = Ws::new("g1");
        for x in [SOURCES, y, "s: 7\n"] {
            ws.evolve(x);
            ws.commit();
        }
        let r = ws.evolve(&format!("{w}\n"));
        (r.is_none() != *taken).then(|| format!("{}", r.unwrap_or("taken".into())))
    });
}

/// Records that spread a name, each written again: the cost of their number.
#[test]
fn g2_the_cost_is_their_number() {
    let time = |n: usize| {
        let ws = Ws::new("g2");
        ws.evolve("s: 30\nb: { q: s, j: _ }\n");
        ws.commit();
        let (mut a, mut b) = (String::new(), String::new());
        for i in 0..n {
            a += &format!("y{i}: {{{{ ...b, k: {i} }}}}\n");
            b += &format!("y{i}: {{ j: 1 }}\n");
        }
        let t = Instant::now();
        ws.evolve(&a);
        ws.commit();
        ws.evolve(&b);
        ws.commit();
        assert_eq!(ws.read(&format!("y{}", n - 1)), format!("{{{{ j: 1 k: {} q: 30 }}}}", n - 1));
        t.elapsed().as_secs_f64()
    };
    // The best of three: the machine may be busy.
    let best = |n| (0..3).map(|_| time(n)).fold(f64::MAX, f64::min);
    let (small, large) = (best(50), best(200));
    assert!(large < small * 9.0, "50 took {small:.2} s, 200 took {large:.2} s");
}

/// How an open record that spreads a name is stored does not move, nor a
/// closed one that spreads none: these roots are v0.192.0's.
#[test]
fn g3_an_open_record_keeps_its_root() {
    let cells: &[(&str, &str, &str)] = &[
        ("b: { q: s, j: _ }", "y: { ...b }", "1ae50ecf2c9ecdd1"),
        ("b: { q: s, j: _ }", "y: { a: { ...b } }", "7071459a554add25"),
        ("b: { q: s, j: _ }", "y: [{ ...b }]", "2020f163db838050"),
        ("b: { q: s, j: _ }", "y: { ...b, k: s }", "331ef5e12b7eb5c0"),
        ("b: { q: s, j: _ }", "y: { a: { ...b, k: s } }", "cd4bc358ff5a453c"),
        ("b: { q: s, j: _ }", "y: [{ ...b, k: s }]", "14a61c5307897d58"),
        ("b: { q: 1 }", "y: { ...b }", "d41404b3672b5bc4"),
        ("b: { q: 1 }", "y: { a: { ...b } }", "a6a3c4d461d704ee"),
        ("b: { q: 1 }", "y: [{ ...b }]", "2c3fe4605592c4a8"),
        ("b: { q: 1 }", "y: { ...b, k: s }", "417313a7c852d3b8"),
        ("b: { q: 1 }", "y: { a: { ...b, k: s } }", "40a314d4ed8a1b9b"),
        ("b: { q: 1 }", "y: [{ ...b, k: s }]", "a4f95e8518e75156"),
        ("b: { q: s }", "y: {{ q: s, k: 1 }}", "43d31b62565dfd9a"),
        ("b: { q: s }", "y: {{ q: s, ...{ k: 1 } }}", "a8a405dae275bc43"),
    ];
    each("g3", cells, |_, (b, y, want)| {
        let ws = Ws::new("g3");
        ws.evolve(&format!("s: 30\n{b}\n"));
        ws.commit();
        ws.evolve(&format!("{y}\n"));
        ws.commit();
        let got = ws.root();
        (!got.starts_with(want)).then(|| format!("root {got}, wanted {want}"))
    });
}
