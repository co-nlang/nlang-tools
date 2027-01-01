// Q-193 R-4 (I-438; D118): two records written alike, that spread different
// names, are two records. `b: { t: 1 }`, `c: { t: 2 }`,
// `x: { a: { ...b }, z: a.t }`, `y: { a: { ...c }, z: a.t }`: read alone, `x.z`
// is 1 and `y.z` is 2; read together, `[x.z, y.z]` was `[1, 1]`. What a read
// kept was told apart by the record it was read in, and what that record
// spreads was left out. Open records since v0.186.0, closed ones since the
// first delivery of this card (v0.192.0 read those right).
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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("beside-{tag}"));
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

const NAMES: &str = "b: { t: 1 }\nc: { t: 2 }\np: b\nq: c\ng: { b: { t: 1 }, c: { t: 2 } }\n@B: { t: 1 }\n@C: { t: 2 }\ncb: {{ t: 1 }}\ncc: {{ t: 2 }}\nls: [{ t: 1 }, { t: 2 }]\nfn: (n -> { t: n })\nub: { t: 1 } | { t: 1, u: 1 }\nuc: { t: 2 } | { t: 2, u: 1 }\nk0: { m: 1 }\na0: { m: 1 }\nb1: { t: 1 }\nc1: { t: 2 }\n";

/// What two records differ in: the first gives `t: 1`, the second `t: 2`.
const PAIRS: [(&str, &str); 17] = [
    ("...b", "...c"),
    ("...p", "...q"),
    ("...g.b", "...g.c"),
    ("...@B", "...@C"),
    ("...cb", "...cc"),
    ("...ls.0", "...ls.1"),
    ("...(fn 1)", "...(fn 2)"),
    ("...ub", "...uc"),
    ("...(b & { m: 1 })", "...(c & { m: 1 })"),
    ("...{ ...b }", "...{ ...c }"),
    ("m: 1, ...b", "m: 1, ...c"),
    ("t: _, ...b", "t: _, ...c"),
    ("...{ m: 1 }, ...b", "...{ m: 1 }, ...c"),
    ("...b, ...{ m: 1 }", "...c, ...{ m: 1 }"),
    ("...a0, ...b1", "...a0, ...c1"),
    ("...k0, ...b", "...k0, ...c"),
    ("...b, ...k0", "...c, ...k0"),
];
/// Where the record is that differs (`#`), and what reads it: `<` and `>` are
/// the braces of the outer record, open or closed.
const READERS: [(&str, &str); 14] = [
    ("< a: { # }, z: a.t >", "z"),
    ("< a: {{ # }}, z: a.t >", "z"),
    ("< #, z: t >", "z"),
    ("< ~a: { # }, z: ~a.t >", "z"),
    ("< @A: { # }, z: @A.t >", "z"),
    ("< a: { d: { # } }, z: a.d.t >", "z"),
    ("< a: { # }, m: { z: a.t } >", "m.z"),
    ("< a: { # }, i: { a: 9, z: ^.a.t } >", "i.z"),
    ("< a: { # }, l: [{ z: a.t }] >", "l.0.z"),
    ("< a: { # }, d: a, z: d.t >", "z"),
    ("< a: { # }, z: a.t + 0, u: z >", "u"),
    ("< ...{ a: { # } }, z: a.t >", "z"),
    ("< o: { a: { # }, z: a.t } >", "o.z"),
    ("< a: { # } & { t: _ }, z: a.t >", "z"),
];

fn written(reader: &str, closed: bool, what: &str) -> String {
    let (l, r) = if closed { ("{{", "}}") } else { ("{", "}") };
    reader.replace('<', l).replace('>', r).replace('#', what)
}

/// Every pair in every reader, open and closed: (pair, reader, closed).
fn cells() -> Vec<(usize, usize, bool)> {
    let mut v = Vec::new();
    for r in 0..READERS.len() {
        for closed in [false, true] {
            for p in 0..PAIRS.len() {
                v.push((p, r, closed));
            }
        }
    }
    v
}

/// One universe holds both records of every pair with one reader; `then` is
/// written after them, and each is read by `ask`.
fn judge(name: &str, first: &str, then: &str, ask: impl Fn(&str, &str) -> Vec<(String, String)> + Sync) {
    let all = cells();
    let groups: Vec<&[(usize, usize, bool)]> = all.chunks(PAIRS.len()).collect();
    each(name, &groups, |_, group| {
        let ws = Ws::new(name);
        ws.evolve(first);
        ws.commit();
        let mut src = String::new();
        for (i, (p, r, closed)) in group.iter().enumerate() {
            src += &format!("x{i}: {}\n", written(READERS[*r].0, *closed, PAIRS[*p].0));
            src += &format!("y{i}: {}\n", written(READERS[*r].0, *closed, PAIRS[*p].1));
        }
        if let Some(c) = ws.evolve(&src) {
            return Some(format!("refused at {c}"));
        }
        ws.commit();
        if !then.is_empty() {
            if let Some(c) = ws.evolve(then) {
                return Some(format!("then refused at {c}"));
            }
            ws.commit();
        }
        let mut wrong = Vec::new();
        for (i, (p, r, _)) in group.iter().enumerate() {
            let at = READERS[*r].1;
            for (q, want) in ask(&format!("x{i}.{at}"), &format!("y{i}.{at}")) {
                let got = plain(&ws.oo(&["eval", "--", &q]).0);
                if got != want {
                    wrong.push(format!("{:?}: `{q}` reads {got}, wanted {want}", PAIRS[*p]));
                }
            }
        }
        (!wrong.is_empty()).then(|| format!("{} wrong\n      {}", wrong.len(), wrong.join("\n      ")))
    });
}

/// Read together, in a list, either way round.
#[test]
fn t1_two_records_read_together_are_two() {
    judge("t1", NAMES, "", |x, y| {
        vec![
            (format!("[{x}, {y}]"), "[1, 2]".into()),
            (format!("[{y}, {x}]"), "[2, 1]".into()),
        ]
    });
}

/// The names are written after the records are there.
#[test]
fn t2_so_are_two_whose_names_come_later() {
    let first = NAMES.replace("b: { t: 1 }\nc: { t: 2 }\n", "b: { t: @int }\nc: { t: @int }\n");
    let first = first.replacen("g: { b: { t: 1 }, c: { t: 2 } }", "g: { b: { t: @int }, c: { t: @int } }", 1);
    judge("t2", &first, "b: { t: 1 }\nc: { t: 2 }\ng: { b: { t: 1 }, c: { t: 2 } }\n", |x, y| vec![(format!("[{x}, {y}]"), "[1, 2]".into())]);
}

/// Together in what is written, not only in what is asked: the elements of a
/// list, the fields of a record, what one function makes twice.
#[test]
fn t3_so_are_two_written_together() {
    let mut cells: Vec<(String, &str, String)> = Vec::new();
    for (l, r) in [("{", "}"), ("{{", "}}")] {
        let rec = |v: &str| format!("{l} a: {{ ...{v} }}, z: a.t {r}");
        let (x, y) = (rec("b"), rec("c"));
        let read = |n: u32| format!("{l} a: {{ t: {n} }} z: {n} {r}");
        let list = format!("[{}, {}]", read(1), read(2));
        cells.push((format!("o: [{x}, {y}]"), "o", list.clone()));
        cells.push((format!("x: {x}\ny: {y}\no: [x, y]"), "o", list.clone()));
        cells.push((format!("x: {x}\ny: {y}\no: {{ m: x, n: y }}"), "o", format!("{{ m: {} n: {} }}", read(1), read(2))));
        cells.push((format!("x: {x}\ny: {y}\no: {{ m: x.z, n: y.z }}"), "o", "{ m: 1 n: 2 }".into()));
        cells.push((format!("o: {{ m: {x}, n: {y} }}"), "[o.m.z, o.n.z]", "[1, 2]".into()));
        cells.push((format!("mk: (v -> {})", rec("v")), "[(mk b).z, (mk c).z]", "[1, 2]".into()));
        cells.push((format!("mk: (v -> {})\nx: mk b\ny: mk c", rec("v")), "[x.z, y.z]", "[1, 2]".into()));
        // Written once, made twice, and handed on: the text is the same.
        cells.push((format!("mk: (v -> {{ ...v }})\nrd: (h -> {l} a: h, z: a.t {r})"), "[(rd (mk b)).z, (rd (mk c)).z]", "[1, 2]".into()));
        cells.push((format!("mk: (v -> {{ ...v }})\nx: {{ h: mk b, w: {l} a: h, z: a.t {r} }}\ny: {{ h: mk c, w: {l} a: h, z: a.t {r} }}"), "[x.w.z, y.w.z]", "[1, 2]".into()));
        cells.push((format!("x: {{ v: b, w: {} }}\ny: {{ v: c, w: {} }}", rec("v"), rec("v")), "[x.w.z, y.w.z]", "[1, 2]".into()));
        cells.push((format!("x: {x}\ny: {y}"), "x.z * 10 + y.z", "12".into()));
        cells.push((format!("x: {x}\ny: {y}\nz: {}", rec("e")), "[x.z, y.z, z.z, x.z]", "[1, 2, 3, 1]".into()));
    }
    each("t3", &cells, |_, (src, ask, want)| {
        let ws = Ws::new("t3");
        ws.evolve("b: { t: 1 }\nc: { t: 2 }\ne: { t: 3 }\n");
        ws.commit();
        if let Some(c) = ws.evolve(&format!("{src}\n")) {
            return Some(format!("refused at {c}"));
        }
        ws.commit();
        let got = plain(&ws.oo(&["eval", "--", ask]).0);
        (got != *want).then(|| format!("reads {got}, wanted {want}"))
    });
}

/// Two that take in the same are still read alike, and a record that comes
/// back to itself through what it spreads still says so.
#[test]
fn g1_what_is_the_same_is_still_the_same() {
    let cells: &[(&str, &str, &str)] = &[
        ("x: { a: { ...b }, z: a.t }\ny: { a: { ...b }, z: a.t }", "[x.z, y.z]", "[1, 1]"),
        ("x: {{ a: { ...b }, z: a.t }}\ny: {{ a: { ...b }, z: a.t }}", "[x.z, y.z]", "[1, 1]"),
        ("x: { a: { ...x }, z: a.t }", "x.a", "_|_"),
        ("x: {{ a: { ...x }, z: a.t }}", "x.a", "_|_"),
    ];
    each("g1", cells, |_, (src, ask, want)| {
        let ws = Ws::new("g1");
        ws.evolve(&format!("b: {{ t: 1 }}\n{src}\n"));
        ws.commit();
        let got = plain(&ws.oo(&["eval", "--", ask]).0);
        (got != *want).then(|| format!("reads {got}, wanted {want}"))
    });
}

/// Many records read together: the cost of their number.
#[test]
fn g2_the_cost_is_their_number() {
    let time = |n: usize| {
        let ws = Ws::new("g2");
        let mut src = String::new();
        for i in 0..n {
            src += &format!("b{i}: {{ t: {i} }}\nx{i}: {{ a: {{ ...b{i} }}, z: a.t }}\n");
        }
        ws.evolve(&src);
        ws.commit();
        let ask = format!("[{}]", (0..n).map(|i| format!("x{i}.z")).collect::<Vec<_>>().join(", "));
        let want = format!("[{}]", (0..n).map(|i| i.to_string()).collect::<Vec<_>>().join(", "));
        let t = Instant::now();
        let got = plain(&ws.oo(&["eval", "--", &ask]).0);
        assert!(got == want, "{n} records read together: {}", &got[..got.len().min(200)]);
        t.elapsed().as_secs_f64()
    };
    // The best of three: the machine may be busy.
    let best = |n| (0..3).map(|_| time(n)).fold(f64::MAX, f64::min);
    let (small, large) = (best(100), best(400));
    assert!(large < small * 12.0, "100 took {small:.2} s, 400 took {large:.2} s");
}
