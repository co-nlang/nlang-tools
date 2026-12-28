// Q-192 (I-443, I-444, I-445; SPEC_10 2.2.1, 2.3.1, D110, D118): a name written
// in a record reads the node the record lands in, whichever axis the node is
// on, whoever reads it, and however many writes meet there. With `s: 1`
// outside and `s: 20` in the record, three writes into `~w.y` left `e: s`
// reading 1; `r: y` beside a `y` written in two commits read 1 where `_.w.y`
// read 20; and `q: e & @int` was stored as `@int`, the name gone for good
// (v0.191.0). Nothing said so.
//
// The oracle needs no older engine: the same writes with the name replaced by
// its value read the same, and still do after the value is pinned.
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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("lands-{tag}"));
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

#[derive(Debug, Clone, Copy, PartialEq)]
enum How {
    /// One working set, one commit at the end.
    Set,
    /// A commit after every write.
    Apart,
    /// The record and its `s` are committed first.
    Beside,
    /// All but the last write are one commit.
    Last,
}

/// Where the record `y` is: how `s` is written beside it, how `y` is (`#` is
/// what is written, `+` a sibling that reads it), and the path to the record
/// that holds it, read from `_`.
struct Place {
    hold: &'static str,
    write: &'static str,
    /// `r` in that record, read from the root.
    at: &'static str,
}
const PLACES: &[Place] = &[
    Place { hold: "w.s: $", write: "w: { # }", at: "_.w" },
    Place { hold: "w.z.s: $", write: "w.z: { # }", at: "_.w.z" },
    Place { hold: "~w.s: $", write: "~w: { # }", at: "~w" },
    Place { hold: "~w.z.s: $", write: "~w.z: { # }", at: "~w.z" },
    Place { hold: "w: { ~z: { s: $ } }", write: "w: { ~z: { # } }", at: "w ~z" },
    Place { hold: "w: { @Z: { s: $ } }", write: "w: { @Z: { # } }", at: "_.w.@Z" },
    Place { hold: "~w: { ~z: { s: $ } }", write: "~w: { ~z: { # } }", at: "~w ~z" },
    // `y` itself is of the other axis.
    Place { hold: "w.s: $", write: "w: { ~# }", at: "_.w" },
    Place { hold: "w.s: $", write: "w: { @# }", at: "_.w" },
    Place { hold: "w.s: $", write: "w: { %# }", at: "_.w" },
    Place { hold: "~w.s: $", write: "~w: { ~# }", at: "~w" },
];

/// Who reads `y`: a field `r` of the same record, and the path below it.
#[derive(Debug, Clone, Copy)]
struct Reader(&'static str, &'static str);
const READERS: &[Reader] = &[
    Reader("r: #", "r"),
    Reader("r: { a: # }", "r.a"),
    Reader("r: { a: ^.# }", "r.a"),
    Reader("r: x -> #", "r 1"),
    Reader("r: # & _", "r"),
];

/// The writes `ys` into `y` at `place`, read by `reader`: refusals, reading.
fn read_at(tag: &str, place: &Place, reader: Reader, how: How, ys: &[&str], name: &str, pinned: Option<&str>) -> (Vec<Option<String>>, String) {
    let ws = Ws::new(tag);
    let mut said = Vec::new();
    let axis = place.write.split('#').next().unwrap().chars().last().filter(|c| "~@%".contains(*c)).map(String::from).unwrap_or_default();
    let y = format!("{axis}y");
    let mut all = vec!["s: 1".to_string(), place.hold.replace('$', if name == "s" || pinned.is_none() { "20" } else { name })];
    for t in ys {
        all.push(place.write.replace('#', &format!("y: {}", t.replace('$', name))));
    }
    let base = 2;
    all.push(place.write.replace("~#", "#").replace("@#", "#").replace("%#", "#").replace('#', &reader.0.replace('#', &y)));
    // What is private is read by a field above it.
    let (path, last) = match place.at.split_once(' ') {
        Some((w, z)) if w.starts_with('~') => {
            all.push(format!("{w}: {{ g: {z}.{} }}", reader.1));
            (format!("{w}.g"), true)
        }
        Some((w, z)) => {
            all.push(format!("{w}.g: {z}.{}", reader.1));
            (format!("_.{w}.g"), false)
        }
        None => (format!("{}.{}", place.at, reader.1), place.at.starts_with('~')),
    };
    let path = if last {
        all.push(format!("g: {path}"));
        "_.g".to_string()
    } else {
        path
    };
    for (i, w) in all.iter().enumerate() {
        said.push(ws.evolve(w));
        if how == How::Apart || how == How::Beside && i + 1 == base || how == How::Last && i + 2 == base + ys.len() {
            ws.commit();
        }
    }
    ws.commit();
    if let Some(p) = pinned.filter(|_| name == "s") {
        said.push(ws.pin(&place.hold.replace('$', p)));
    } else if pinned.is_some() {
        said.push(None);
    }
    (said, shown(&ws.read(&path)))
}

/// A field that reads `_` is or is not printed; two spellings of one reading.
fn shown(s: &str) -> String {
    let mut out = String::new();
    let words: Vec<&str> = s.split(' ').collect();
    let mut i = 0;
    while i < words.len() {
        if words[i].ends_with(':') && words.get(i + 1) == Some(&"_") {
            i += 2;
            continue;
        }
        out.push_str(words[i]);
        out.push(' ');
        i += 1;
    }
    out.trim().to_string()
}

fn as_the_number(probe: &str, places: &[usize], readers: &[Reader], hows: &[How], forms: &[&[&str]], pins: &[Option<&str>]) {
    let mut cells = Vec::new();
    for ys in forms {
        for p in places {
            for r in readers {
                for how in hows {
                    for pin in pins {
                        cells.push((ys.to_vec(), PLACES[*p].write, *p, *r, *how, *pin));
                    }
                }
            }
        }
    }
    each(probe, &cells, |i, (ys, _, p, r, how, pin)| {
        let got = read_at(&format!("{probe}-{i}"), &PLACES[*p], *r, *how, ys, "s", *pin);
        let want = read_at(&format!("{probe}-{i}l"), &PLACES[*p], *r, *how, ys, pin.unwrap_or("20"), *pin);
        (got != want).then(|| format!("want {:?} {}\n      got  {:?} {}", want.0, want.1, got.0, got.1))
    });
}

const THREE: &[&str] = &["{ e: $ & @int, q: e }", "{ q: $ + 0 }", "{ ...{ e: $ }, q: @int }"];
const FORMS: &[&[&str]] = &[
    THREE,
    &["{ e: $, q: e }"],
    &["{ e: $ }", "{ e: $ & @int }"],
    &["{ e: $ }", "{ ...{ z: $ } }"],
    &["{ e: $, q: _ }", "{ m: 1 } | { m: 2 }"],
    &["{ e: $, q: e }", "{ q: @int }", "{ m: 20 } | { m: $ }"],
    &["{ ...{ e: $ }, q: $ & @int }", "{ m: $ } | { k: 1 }"],
    &["{ e: $, d: { k: $ } }", "{ d: { k: @int }, l: [$, 1] }"],
];

/// I-444: the record is private, a type, a meta field, or in one.
#[test]
fn r1_the_node_is_found_on_every_axis() {
    let all: Vec<usize> = (0..PLACES.len()).collect();
    as_the_number("r1", &all, &READERS[..1], &[How::Set, How::Apart], FORMS, &[None]);
    as_the_number("r1b", &all, &READERS[..1], &[How::Beside, How::Last], &[THREE, FORMS[3], FORMS[5]], &[None]);
    as_the_number("r1p", &all, &READERS[..1], &[How::Set, How::Apart], &[THREE, FORMS[2], FORMS[6]], &[Some("30")]);
}

/// A sibling, a record inside, `^.y`, a function: each reads the `y` that
/// `_.w.y` reads.
#[test]
fn r2_whoever_reads_it_reads_the_node() {
    as_the_number("r2", &[0, 1, 2, 5], &READERS[1..], &[How::Set, How::Apart], FORMS, &[None]);
    as_the_number("r2p", &[0, 2], &READERS[1..3], &[How::Set, How::Apart], &FORMS[..6], &[Some("30")]);
}

/// I-443, I-445: beside a type and a union the name stays in the definition:
/// it follows what it names after a commit.
#[test]
fn r3_the_name_is_not_lost_from_the_definition() {
    let mut cells = Vec::new();
    for head in ["{ e: $, q: e }", "{ e: @int, q: $ }", "{ ...{ e: $ }, q: e }"] {
        for more in ["{ q: @int }", "{ q: e & @int, z: 1 }", "{ q: _ }"] {
            for union in ["{ m: 20 } | { m: s }", "{ m: 20 } | { m: 7 }", "{ m: 1 }"] {
                for order in [[0, 1, 2], [2, 0, 1], [1, 2, 0]] {
                    for how in &[How::Set, How::Apart, How::Last] {
                        cells.push((head, more, union, order, *how));
                    }
                }
            }
        }
    }
    each("r3", &cells, |i, (head, more, union, order, how)| {
        // `n` is what `$` is; `value` what `w.n` holds.
        let run = |tag: &str, n: &str, value: &str| {
            let ws = Ws::new(tag);
            let mut said = vec![ws.evolve("s: 1\nn: 1"), ws.evolve(&format!("w: {{ s: 20, n: {value} }}"))];
            if *how == How::Apart {
                ws.commit();
            }
            for (j, o) in order.iter().enumerate() {
                said.push(ws.evolve(&format!("w.y: {}", [*head, *more, *union][*o].replace('$', n))));
                if *how == How::Apart || *how == How::Last && j == 1 {
                    ws.commit();
                }
            }
            ws.commit();
            let r = shown(&ws.read("_.w.y"));
            (said, r, ws)
        };
        let got = run(&format!("r3-{i}"), "n", "21");
        let pinned = got.2.pin("w.n: 22");
        let after = shown(&got.2.read("_.w.y"));
        let want = run(&format!("r3-{i}l"), "21", "21");
        let then = run(&format!("r3-{i}m"), "22", "22");
        (got.0 != want.0 || got.1 != want.1 || pinned.is_some() || after != then.1)
            .then(|| format!("want {:?} {}, then {}\n      got  {:?} {}, then {pinned:?} {after}", want.0, want.1, then.1, got.0, got.1))
    });
}

/// The same writes in one `&`, in one set, and at every commit point read
/// alike, in whatever order: a field that names what a later write brings.
#[test]
fn r4_the_grouping_does_not_show() {
    let sets: &[(&[&str], &str)] = &[
        (&["{ ...{ q: 20 & @int } }", "{ ...{ m: e } }", "{ ...{ e: 20 }, q: e }", "{ m: e }"], "{ e: 20 m: 20 q: 20 }"),
        (&["{ ...{ m: e } }", "{ m: e }", "{ e: 20 }"], "{ e: 20 m: 20 }"),
        (&["{ ...{ m: e } }", "{ m: e + 0 }", "{ e: 20 }", "{ m: @int }"], "{ e: 20 m: 20 }"),
        (&["{ m: s }", "{ ...{ m: s } }", "{ s: 20 }"], "{ m: 20 s: 20 }"),
    ];
    let mut cells = Vec::new();
    for (parts, want) in sets {
        let n = parts.len();
        let mut orders = vec![vec![]];
        for _ in 0..n {
            orders = orders.into_iter().flat_map(|o: Vec<usize>| (0..n).filter(|i| !o.contains(i)).map(|i| { let mut o = o.clone(); o.push(i); o }).collect::<Vec<_>>()).collect();
        }
        for o in orders {
            let ps: Vec<&str> = o.iter().map(|i| parts[*i]).collect();
            // `&` between writes `i` and `i + 1` where the bit is set; a commit
            // after every write or none.
            for joined in 0..(1u32 << (n - 1)) {
                for apart in [false, true] {
                    let mut writes = vec![ps[0].to_string()];
                    for (i, p) in ps[1..].iter().enumerate() {
                        if joined >> i & 1 == 1 {
                            let l = writes.pop().unwrap();
                            writes.push(format!("{l} & {p}"));
                        } else {
                            writes.push(p.to_string());
                        }
                    }
                    cells.push((writes, apart, *want));
                }
            }
        }
    }
    each("r4", &cells, |i, (writes, apart, want)| {
        let ws = Ws::new(&format!("r4-{i}"));
        let mut said = vec![ws.evolve("s: 1")];
        for w in writes {
            said.push(ws.evolve(&format!("w.y: {w}")));
            if *apart {
                ws.commit();
            }
        }
        ws.commit();
        let got = ws.read("_.w.y");
        (said.iter().any(|s| s.is_some()) || got != *want).then(|| format!("want {want}\n      got  {said:?} {got}"))
    });
}

/// The record holds a field that does an effect: its other names still read
/// the node, and the record may hold itself, on every axis.
#[test]
fn r5_beside_an_effect() {
    let e = "~%Env./get \"NLM\"";
    let three = [format!("{{ e: $ & @int, q: e, k: {e} }}"), "{ q: $ + 0 }".into(), "{ ...{ e: $ }, q: @int }".into()];
    let three: Vec<&str> = three.iter().map(|s| s.as_str()).collect();
    let union = [format!("{{ e: $, k: {e}, q: $ }}"), "{ m: k } | { m: 1 }".into()];
    let union: Vec<&str> = union.iter().map(|s| s.as_str()).collect();
    as_the_number("r5", &[0, 1, 2, 3, 4, 5, 6], &READERS[..1], &[How::Set, How::Apart, How::Beside, How::Last], &[&three, &union], &[None]);
    let mut wrong = Vec::new();
    for (write, path) in [
        ("w: { e: E, me: w }", "_.w.me.me.e"),
        ("~w: { e: E, me: ~w }\ng: ~w.me.me.e", "_.g"),
        ("~w: { z: { e: E, me: z } }\ng: ~w.z.me.me.e", "_.g"),
        ("w: { ~z: { e: E, me: ~z }, g: ~z.me.me.e }", "_.w.g"),
        ("w: { @Z: { e: E, me: @Z } }", "_.w.@Z.me.me.e"),
    ] {
        let ws = Ws::new("r5-self");
        let said = ws.evolve(&write.replace('E', e));
        ws.commit();
        let got = ws.read(path);
        if said.is_some() || got != "\"env\"" {
            wrong.push(format!("{write}: {said:?} {got}"));
        }
    }
    // The function that does the effect is a neighbour: it is done, once,
    // whatever the record is met with.
    for (more, all) in [("w: { y: c }", 1), ("w: { y: { b: 2 } }", 1), ("w: { y: { b: 2 } & { ...{ z: 1 } } }", 1)] {
        for how in [How::Set, How::Apart] {
            let ws = Ws::new("r5-does");
            ws.evolve("c: { b: 2 }");
            ws.evolve("w: { y: { a: (f \"x\"), f: (s -> ~%Io./append_file (\"a.log\", s)) } }");
            if how == How::Apart {
                ws.commit();
            }
            let said = ws.evolve(more);
            ws.commit();
            let got = ws.read("_.w.y.a").split(";;").next().unwrap_or("").trim().to_string();
            let done = fs::read(ws.ws.join("a.log")).map(|b| b.len()).unwrap_or(0);
            if said.is_some() || got != "#true" || done != all {
                wrong.push(format!("{more} {how:?}: {said:?} {got}, done {done} times"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A choice drops the branch that clashes, however deep the clash is and
/// whatever name it is read by.
#[test]
fn g3_a_branch_that_clashes_below_is_dropped() {
    let mut cells = Vec::new();
    for depth in 1..=3usize {
        for head in ["p", "p + 0", "p & @int", "(x -> x) p"] {
            for form in 0..4usize {
                cells.push((depth, head, form));
            }
        }
    }
    each("g3", &cells, |i, (depth, head, form)| {
        let nest = |b: String| (0..*depth).fold(b, |b, i| format!("{{ n{i}: {b} }}"));
        let expr = |p: &str| {
            let own = nest(format!("{{ q: {} }}", head.replace('p', p)));
            let any = nest("{ q: @int }".into());
            let one = |v: u32, k: u32| format!("{{ t: {}, k: {k} }}", nest(format!("{{ q: {v} }}")));
            let choice = format!("({} | {})", one(6, 2), one(5, 1));
            match form {
                0 => format!("({{ p: 5, t: {own} }} & {choice}).k"),
                1 => format!("({choice} & {{ p: 5, t: {own} }}).k"),
                2 => format!("({{ p: 5, t: {own} }} & {{ t: {any} }} & {choice}).k"),
                _ => format!("({{ p: 5 }} & {{ t: {own} }} & {choice}).k"),
            }
        };
        let ws = Ws::new(&format!("g3-{i}"));
        let (got, want) = (ws.read(&expr("p")), ws.read(&expr("5")));
        (got != "1" || want != "1").then(|| format!("want 1, literal {want}, got {got}"))
    });
}

/// One content has one root, whichever axis it is on: written as one literal,
/// in two writes, either first, by paths, in one commit or two. (v0.191.0: two
/// on `~w`, `@W`, `%w`, one on `w`.)
#[test]
fn r6_one_content_has_one_root_on_every_axis() {
    let mut cells = Vec::new();
    for w in ["w", "~w", "@W", "%w"] {
        for y in ["{ e: s, q: e }", "{ e: s & @int }", "{ ...{ e: s }, q: _ }", "{ d: { k: s } }", "{ f: x -> s }", "{ l: [s] }"] {
            cells.push((w, y));
        }
    }
    each("r6", &cells, |i, (w, y)| {
        let mut routes = vec![
            vec![format!("{w}: {{ s: 20, y: {y} }}")],
            vec![format!("{w}: {{ s: 20 }}"), format!("{w}: {{ y: {y} }}")],
            vec![format!("{w}: {{ y: {y} }}"), format!("{w}: {{ s: 20 }}")],
        ];
        if !w.starts_with('%') {
            routes.push(vec![format!("{w}.s: 20"), format!("{w}.y: {y}")]);
        }
        let mut roots = Vec::new();
        for (j, route) in routes.iter().enumerate() {
            for apart in [false, true] {
                let ws = Ws::new(&format!("r6-{i}-{j}"));
                let mut said = vec![ws.evolve("s: 1")];
                for r in route {
                    said.push(ws.evolve(r));
                    if apart {
                        ws.commit();
                    }
                }
                ws.commit();
                roots.push(format!("{said:?} {}", ws.root()).replace("None, ", ""));
            }
        }
        let mut one = roots.clone();
        one.sort();
        one.dedup();
        (one.len() != 1).then(|| format!("{roots:#?}"))
    });
}

/// The same writes committed at once and one by one have one root: each is
/// kept as it was written, whatever it was met with on the way.
#[test]
fn r7_the_commits_do_not_show_in_the_root() {
    let mut cells = Vec::new();
    for w in ["w", "~w"] {
        for ys in [
            vec!["{ q: @int }", "{ e: 21, q: e }", "{ m: 20 } | { m: s }"],
            vec!["{ e: 21, q: e + 0 }", "{ m: s } | { m: 7 }", "{ q: @int }"],
            vec!["{ q: @int }", "{ ...{ e: 21 }, q: e }", "{ m: 20 } | { m: s }"],
            vec!["{ q: @int }", "{ e: 21, q: s }", "{ m: s } | { m: 7 }"],
            vec!["{ e: 21, q: s & @int }", "{ m: s } | { m: 7 }"],
            vec!["{ e: 21, q: s + 0 }", "{ m: 20 } | { m: s }", "{ q: @int }"],
            vec!["{ q: @int }", "{ e: 21, q: e + 0 }"],
            vec!["{ e: 21, q: e & @int }", "{ m: 20 } | { m: s }"],
        ] {
            cells.push((w, ys));
        }
    }
    each("r7", &cells, |i, (w, ys)| {
        let run = |apart: bool| {
            let ws = Ws::new(&format!("r7-{i}-{apart}"));
            let mut said = Vec::new();
            for x in ["s: 1".to_string(), format!("{w}.s: 20")].into_iter().chain(ys.iter().map(|y| format!("{w}.y: {y}"))) {
                said.push(ws.evolve(&x));
                if apart {
                    ws.commit();
                }
            }
            ws.commit();
            (said, ws.root())
        };
        let (one, many) = (run(false), run(true));
        (one != many).then(|| format!("at once {:?} {}\n      apart   {:?} {}", one.0, one.1, many.0, many.1))
    });
}

/// A record written once keeps its root (that of v0.191.0). A private
/// one whose fields read no name does too.
#[test]
fn g1_a_record_written_once_keeps_its_root() {
    let mut wrong = Vec::new();
    for (src, root) in ONCE {
        let ws = Ws::new("g1");
        assert_eq!(ws.evolve(src), None, "{src}");
        ws.commit();
        let got = ws.root();
        if !got.ends_with(root) || root.is_empty() {
            wrong.push(format!("({src:?}, {:?}),", &got[got.len().saturating_sub(12)..]));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

const ONCE: &[(&str, &str)] = &[
    ("s: 1\nw: { s: 20, y: { e: s, q: e } }", "e969c9bb60ce"),
    ("s: 1\nw: { s: 20, y: { e: s & @int } }", "8b11833cf5ff"),
    ("w: { y: { ...{ e: s }, q: @int }, s: 20 }", "59306abc933d"),
    ("w: { s: 20, y: { m: 20 } | { m: s }, r: y }", "da05cfb38f91"),
    ("w: { s: 20, y: { e: s }, r: x -> y }", "e660ff2e68cd"),
    ("w: { y: { e: @int, q: e & @int } }", "1b953ec95d36"),
    ("w: { a: { b: { e: ^.^.s } }, s: 2 }", "ea9e7b65138c"),
    ("w: { y: { l: [e, @int], e: 1 } }", "5c11b637f6f4"),
    ("w: { s: 20, ~y: 5, @Y: @int, %k: 1 }", "281b4437ef87"),
    ("~w: { s: 20, y: { e: 1 } }\ng: ~w.y", "ac46207b7463"),
];

/// Reading a `y` that waits, through a sibling, costs what reading it does.
#[test]
fn g2_many_readers_of_one_waiting_record() {
    let ws = Ws::new("g2");
    let readers: Vec<String> = (0..400).map(|i| format!("r{i}: y")).collect();
    let src = format!("s: 1\nw: {{ s: 20, y: {{ e: s, q: e }} }}\nw.y: {{ q: s + 0 }}\nw.y: {{ ...{{ e: s }}, q: @int }}\nw: {{ {} }}\n", readers.join(", "));
    let start = Instant::now();
    assert_eq!(ws.evolve(&src), None);
    assert_eq!(ws.commit(), 0);
    let got = ws.read("_.w.r399");
    assert_eq!(got, "{ e: 20 q: 20 }");
    assert!(start.elapsed() < Duration::from_secs(20), "{:?}", start.elapsed());
}
