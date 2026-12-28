// Q-191 (I-437, I-440; SPEC_10 §2.2.1, §2.2.2): a write is refused when it
// clashes with what is there, and only then; and the clash is judged in the
// node the write lands in. It used to be judged on the write read alone:
// with `s: 1` outside and `w: { s: 20, y: { e: s } }`, writing
// `w.y: { e: s }` once more read that `s` as 1 and was refused. The same
// reading let some real clashes in, and a set of writes that was taken one by
// one could be a conflict as a whole (v0.190.0).
//
// The oracle needs no older engine: every write is taken or refused as the
// same write with the names replaced by their value, and reads the same.
//
// AMENDED (R-1): r1-r5 also write into a `w` committed before the set
// (`How::Beside`); r8 (lists), r9 (what is there reads `_`, or a name this set
// writes), r10 (three writes no two of which clash) and r11 (spreads) are new. Read alone, the part of `w` the set holds has no `s`:
// the write was not judged, and a clash was taken.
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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("judged-{tag}"));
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

    /// `w.s` becomes `to`.
    fn pin(&self, to: &str) {
        fs::write(self.ws.join("p.n"), format!("w.s: {to}")).unwrap();
        self.oo(&["evolve", "--pin", "--grant", "pin", "p.n"]);
        self.oo(&["commit", "-m", "p", "--grant", "pin"]);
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
    /// `w` is committed first; the writes are one working set beside it.
    Beside,
}

/// What each write of `writes` into `w.y` is answered, and `_.w.y` after.
/// `$` is the name; `value` is what `w.s` is.
fn said(tag: &str, outer: &str, how: How, writes: &[&str], name: &str, value: &str) -> (Vec<Option<String>>, i32, String, Ws) {
    let ws = Ws::new(tag);
    ws.evolve(outer);
    ws.commit();
    let mut out = Vec::new();
    let mut rc = 0;
    let mut all = vec![format!("w: {{ s: {value} }}")];
    all.extend(writes.iter().map(|w| if w.starts_with("w.") || w.starts_with("k:") { w.replace('$', name) } else { format!("w.y: {}", w.replace('$', name)) }));
    for (i, w) in all.iter().enumerate() {
        out.push(ws.evolve(w));
        if how == How::Apart || how == How::Beside && i == 0 {
            ws.commit();
        }
    }
    if how != How::Apart {
        rc = ws.commit();
    }
    let r = ws.read("_.w.y");
    (out, rc, r, ws)
}

const OUTER: &[&str] = &["s: 1", "s: 20", "s: \"t\"", "zz: 1"];
const NAMES: &[&str] = &["s", "^.s", "_.w.s", "s + 0"];

/// Each write is answered as with the number, reads the same, and (when the
/// number version is all taken and nothing in it is a number) follows a pin.
fn as_the_number(probe: &str, names: &[&str], forms: &[&[&str]], follows: bool) {
    let mut cells = Vec::new();
    for form in forms {
        for name in names {
            for outer in OUTER {
                for how in [How::Set, How::Apart, How::Beside] {
                    if how != How::Beside || ["s: 1", "zz: 1"].contains(outer) {
                        cells.push((form.to_vec(), *name, *outer, how));
                    }
                }
            }
        }
    }
    each(probe, &cells, |i, (form, name, outer, how)| {
        let want = said(&format!("{probe}-{i}l"), outer, *how, form, "20", "20");
        let got = said(&format!("{probe}-{i}"), outer, *how, form, name, "20");
        if (&want.0, want.1, &want.2) != (&got.0, got.1, &got.2) {
            return Some(format!("want {:?} rc {} {}\n      got  {:?} rc {} {}", want.0, want.1, want.2, got.0, got.1, got.2));
        }
        if follows {
            got.3.pin("30");
            let (want, got) = (want.2.replace("20", "30"), got.3.read("_.w.y"));
            if want != got {
                return Some(format!("after the pin: want {want}\n      got  {got}"));
            }
        }
        None
    });
}

/// The same definition written once more, whole or in part, is taken.
#[test]
fn r1_a_definition_written_again_is_taken() {
    as_the_number(
        "r1",
        NAMES,
        &[
            &["{ e: $ }", "{ e: $ }"],
            &["{ e: $ }", "{ e: s, m: 1 }"],
            &["{ e: $, m: $ }", "{ m: s }"],
            &["{ d: { e: s } }", "{ d: { e: s, q: 1 }, m: $ }"],
            &["{ e: $ }", "w.y.e: s"],
            &["{ l: [s, 1] }", "{ l: [s, 1] }"],
            &["{ e: $ }", "{ e: s } & { m: 1 }"],
            &["{{ e: $, m: _ }}", "{ e: s }"],
            &["{ e: $ }", "{ m: 1 }", "{ e: s }"],
            &["{ %k: $, e: %k }", "{ %k: s }"],
            &["{ @A: $, e: @A }", "{ @A: s }"],
            &["{ ~a: $, e: a }", "{ ~a: s }"],
            &["{ %k: $, e: %k }", "{ %k: @int }"],
            &["{ @A: $, e: @A }", "{ @A: @int }"],
            &["{ ~a: $, e: a }", "{ ~a: @int, m: 1 }"],
        ],
        true,
    );
}

/// A name beside the value it has, either first.
#[test]
fn r2_a_name_beside_its_value_is_taken() {
    as_the_number(
        "r2",
        NAMES,
        &[
            &["{ e: 20 }", "{ e: $ }"],
            &["{ e: $ }", "{ e: 20 }"],
            &["{ e: 20 | 21 }", "{ e: $ }"],
            &["{ e: 20, m: 1 }", "{ e: $, m: 1 }"],
            &["{ e: 20 }", "{ e: (x -> x + 0) ($) }"],
            &["w.y.e: 20", "w.y.e: s"],
        ],
        false,
    );
}

/// A clash is refused, and named, however the name is read and whatever the
/// name is outside; what was there stays.
#[test]
fn r3_a_clash_is_refused_where_it_is() {
    as_the_number(
        "r3",
        NAMES,
        &[
            &["{ e: s }", "{ e: $ + 1 }"],
            &["{ e: $ + 1 }", "{ e: s }"],
            &["{ e: $ }", "{ e: 1 }"],
            &["{ e: 1 }", "{ e: $ }"],
            &["{ e: 1 | 21 }", "{ e: $ }"],
            &["{ e: $, m: 4 }", "{ e: m }"],
            &["{ e: $, q: e }", "{ q: 21 }"],
            &["{{ e: $, m: s }}", "{ q: $ }"],
            &["{{ e: $, m: s }}", "{{ m: $ }}"],
            &["{ e: $, m: s }", "{{ m: $ }}"],
            &["{{ m: $ }}", "{ d: { e: s } }"],
            &["{ d: {{ e: s }} }", "{ d: { q: _.w.s } }"],
            &["{ e: $ }", "{ e: @str }"],
            &["{ d: { e: s } }", "{ d: { e: _.w.s + 1 } }"],
            &["{ e: $ }", "{ m: 1 }", "{ e: s + 1, m: 1 }"],
            &["{ %k: $ }", "{ %k: s + 1 }"],
            &["{ @A: $ }", "{ @A: s + 1 }"],
            &["{ ~a: $, e: a }", "{ ~a: s + 1 }"],
            &["{ e: m & @int }", "{ m: @str & \"t\", q: $ }"],
            &["w.g: { e: s }", "{ ...g }", "{ ...{ e: 21 }, q: $ }"],
        ],
        false,
    );
}

/// A spread of a record written in place, beside another write of its field,
/// in one set: the set is not a conflict as a whole, and takes more.
#[test]
fn r4_a_set_taken_write_by_write_is_taken_as_a_whole() {
    as_the_number(
        "r4",
        &["s", "_.w.s", "s + 0", "(x -> x + 0) (s)"],
        &[
            &["{ ...{ e: $ } }", "{ e: 20 }", "k: 1"],
            &["{ e: 20 }", "{ ...{ e: $ } }", "k: 1"],
            &["{ ...{ e: $ }, m: 1 }", "{ e: 20 | 21 }", "{ q: 2 }"],
            &["{ ...{ e: $ } }", "{ ...{ e: s } }", "k: 1"],
            &["{ ...{ e: $ } }", "{ e: 21 }", "k: 1"],
            &["{ ...{ e: $ } }", "{ ...{ e: s + 1 } }", "k: 1"],
            &["{ e: 20, q: e }", "{ ...{ e: $ }, q: s }", "w.y.m: 21"],
            &["{ e: 21 }", "{ m: 21 } | { m: $ }", "{ e: 20 }"],
            &["{ e: 21, q: 1 }", "{ m: 21 } | { m: $ }", "{ q: e }"],
        ],
        false,
    );
}

/// I-440: a record whose only fields are types, rules or meta fields is met
/// with a union, and with a record, and keeps them.
#[test]
fn r5_a_record_of_other_axes_only_keeps_them() {
    let mut cells = Vec::new();
    for (field, at) in [("@A: $", "@A"), ("%k: $", "%k"), ("%k: $ & @int", "%k"), ("@A: $ & @int", "@A"), ("%k: $, z: 3", "%k"), ("%k: $ & @int, e: %k", "e")] {
        for name in ["s", "_.w.s", "s + 0"] {
            for other in ["{ m: 0 } | { m: 1 }", "{ m: 0 } | { m: s }", "{ m: 1 }"] {
                for first in [true, false] {
                    for how in [How::Set, How::Apart, How::Beside] {
                        cells.push((field, at, name, other, first, how));
                    }
                }
            }
        }
    }
    each("r5", &cells, |i, (field, _, name, other, first, how)| {
        let rec = format!("{{ {field} }}");
        let w: Vec<&str> = if *first { vec![&rec, other] } else { vec![other, &rec] };
        let got = said(&format!("r5-{i}"), "s: 1", *how, &w, name, "20");
        got.3.pin("30");
        let lit: Vec<String> = w.iter().map(|x| x.replace("m: s", "m: 30")).collect();
        let lit: Vec<&str> = lit.iter().map(|x| x.as_str()).collect();
        let want = said(&format!("r5-{i}l"), "s: 1", *how, &lit, "30", "30");
        let after = got.3.read("_.w.y");
        (after != want.2 || got.0 != want.0).then(|| format!("want {:?} {}\n      got  {:?} {after}", want.0, want.2, got.0))
    });
}

/// The rule of such a record is there, and is applied, after the union.
#[test]
fn r6_a_rule_alone_in_its_record_is_kept() {
    let cells: Vec<(bool, How)> = [true, false].into_iter().flat_map(|f| [How::Set, How::Apart].map(|h| (f, h))).collect();
    each("r6", &cells, |i, (first, how)| {
        let (a, b) = ("{ /f: (x -> x + s) }", "{ m: 0 } | { m: 1 }");
        let w = if *first { [a, b] } else { [b, a] };
        let got = said(&format!("r6-{i}"), "s: 1", *how, &w, "s", "20");
        got.3.pin("30");
        let r = got.3.read("_.w.y");
        (r.matches("/f:").count() != 2 || !r.contains("m: 0") || !r.contains("m: 1")).then_some(r)
    });
}

/// A name that is an effect's answer is not known before the commit does the
/// effect; the write is not refused by what the name is outside.
#[test]
fn r7_an_effect_not_done_yet_refuses_nothing() {
    let cells: Vec<(&str, How)> = OUTER.iter().flat_map(|o| [How::Set, How::Apart].map(|h| (*o, h))).collect();
    each("r7", &cells, |i, (outer, how)| {
        let ws = Ws::new(&format!("r7-{i}"));
        ws.evolve(outer);
        ws.commit();
        fs::write(ws.ws.join("t.txt"), "20").unwrap();
        for w in ["w: { s: ~%Env./get \"HOME\" }", "w.y: { e: s }", "w.y: { e: s, m: 1 }"] {
            if let Some(p) = ws.evolve(w) {
                return Some(format!("{w} refused at {p}"));
            }
            if *how == How::Apart {
                ws.commit();
            }
        }
        if *how == How::Set && ws.commit() != 0 {
            return Some("the set is not committed".into());
        }
        let r = ws.read("_.w.y.e");
        (!r.starts_with('"')).then_some(r)
    });
}

/// A list clashes where its element does, and is taken when none does.
#[test]
fn r8_a_list_is_judged_by_its_elements() {
    as_the_number(
        "r8",
        &["s", "_.w.s", "s + 0"],
        &[
            &["{ l: [$] }", "{ l: [2] }"],
            &["{ l: [$] }", "{ l: [s + 1] }"],
            &["{ l: [$] }", "{ l: [1 | 2] }"],
            &["{ l: [$] }", "{ l: [20] }"],
            &["{ l: [20] }", "{ l: [$] }"],
            &["{ l: [2] }", "{ l: [$] }"],
            &["{ l: [1, $] }", "{ l: [1, 2] }"],
            &["{ l: [{ e: $ }] }", "{ l: [{ e: 2 }] }"],
            &["{ e: $, l: [e] }", "{ l: [2] }"],
            &["[$]", "[2]"],
            &["[$]", "[20]"],
        ],
        false,
    );
}

/// What is there reads `_`, or a name that only this set writes: it is
/// written all the same, and clashes.
#[test]
fn r9_what_is_there_is_written_whatever_it_reads() {
    as_the_number(
        "r9",
        NAMES,
        &[
            &["{ e: _, q: e }", "{ q: $, e: 1 }"],
            &["{ e: _, q: e }", "{ q: $, e: 20 }"],
            &["{ e: _, q: e }", "{ q: $ & 2 }"],
            &["{ d: { e: _, q: e } }", "{ d: { q: _.w.s, e: 1 }, m: $ }"],
        ],
        false,
    );
    let mut cells = Vec::new();
    for outer in OUTER {
        for name in ["s", "^.s", "_.w.s"] {
            for (last, clash) in [("w.y.e: 21", true), ("w.y.e: 20", false), ("w.y: { ...{ e: 21 } }", true)] {
                cells.push((*outer, name, last, clash));
            }
        }
    }
    each("r9b", &cells, |i, (outer, name, last, clash)| {
        let ws = Ws::new(&format!("r9b-{i}"));
        for w in [*outer, "w: { k: 1 }", format!("w.y: {{ e: {name} }}").as_str()] {
            ws.evolve(w);
            ws.commit();
        }
        let got = (ws.evolve("w.s: 20"), ws.evolve(last), ws.commit(), ws.read("_.w.y"));
        let want = (None, clash.then(|| "w.y.e".to_string()), 0, "{ e: 20 }".to_string());
        (got != want).then(|| format!("got {got:?}"))
    });
    let mut cells = Vec::new();
    for outer in ["zz: 1", "s: 1"] {
        for name in ["s", "_.w.s", "s + 0"] {
            for last in ["w.y: { l: [21] }", "w.y: { l: [s + 1] }", "w.y: { l: [@str] }"] {
                cells.push((outer, name, last));
            }
        }
    }
    each("r9c", &cells, |i, (outer, name, last)| {
        let ws = Ws::new(&format!("r9c-{i}"));
        for w in [*outer, format!("w: {{ k: 1, y: {{ l: [{name}] }} }}").as_str()] {
            ws.evolve(w);
            ws.commit();
        }
        let got = (ws.evolve("w: { s: 20 }"), ws.evolve(last), ws.commit(), ws.read("_.w.y"));
        let want = (None, Some("w.y.l.0".to_string()), 0, "{ l: [20] }".to_string());
        (got != want).then(|| format!("got {got:?}"))
    });
}

/// The committed, the set and the write each meet the others, and the three
/// do not: there is nothing left, and the write is refused.
#[test]
fn r10_three_that_meet_two_by_two_are_judged_as_three() {
    let mut cells = Vec::new();
    for (at, open, close) in [("a", "", ""), ("w.y.e", "w.y.e: ", ""), ("w.y.e", "w: { y: { e: ", " } }"), ("w.y.l.0", "w: { y: { l: [", "] } }")] {
        for one in ["1 | 9", "s | 9", "9 | (s + 0)"] {
            for (last, clash) in [("9 | 2", true), ("9 | (s + 1)", true), ("9 | 1", false)] {
                cells.push((at, open, close, one, last, clash));
            }
        }
    }
    each("r10", &cells, |i, (at, open, close, one, last, clash)| {
        let ws = Ws::new(&format!("r10-{i}"));
        let put = |v: &str| if open.is_empty() { format!("a: {v}") } else { format!("{open}{v}{close}") };
        for w in ["s: 1", "w: { k: 1 }", &put("1 | 2 | 3")] {
            ws.evolve(w);
            ws.commit();
        }
        let got = (ws.evolve(&put(one)), ws.evolve(&put(last)), ws.commit(), ws.read(&format!("_.{at}")));
        let want = (None, clash.then(|| at.to_string()), 0, "1".to_string());
        (got != want).then(|| format!("got {got:?}"))
    });
}

/// Spreads of one set beside a committed field that reads the same: nothing
/// clashes, before the commit and after, whatever the name is outside.
#[test]
fn r11_spreads_of_a_set_meet_what_is_committed() {
    let mut cells = Vec::new();
    for outer in OUTER {
        for first in ["{ e: s }", "{ e: _.w.s }", "{ e: _.w.s, q: e }", "{ e: @int }"] {
            for one in ["{ ...{ e: 20 | 21 } }", "{ e: 20 | 21 }", "{ ...{ e: 20 | 21 }, m: s }"] {
                for two in ["{ ...{ e: s } }", "{ ...{ e: _.w.s } }", "{ ...{ e: (x -> x + 0) (s) } }"] {
                    cells.push((*outer, first, one, two));
                }
            }
        }
    }
    each("r11", &cells, |i, (outer, first, one, two)| {
        let ws = Ws::new(&format!("r11-{i}"));
        for w in [*outer, "w: { s: 20 }", format!("w.y: {first}").as_str()] {
            ws.evolve(w);
            ws.commit();
        }
        let got = (ws.evolve(&format!("w.y: {one}")), ws.evolve(&format!("w.y: {two}")), ws.commit(), ws.read("_.w.y.e"));
        (got != (None, None, 0, "20".to_string())).then(|| format!("got {got:?}"))
    });
}

/// A record written once keeps its root.
#[test]
fn g1_a_record_written_once_keeps_its_root() {
    let cells = [
        ("{ e: s }", "a58afa492033"),
        ("{ e: s, q: e }", "dbdc738ace27"),
        ("{ d: { e: _.w.s } }", "ec7028743ebf"),
        ("{ ...{ e: s }, k: 1 }", "b7eae05f50b4"),
        ("{ l: [s, 1] }", "eab581a2d4e7"),
        ("{ m: 1 } | { m: s }", "83d932664d03"),
        ("{{ e: ^.s, q: _ }}", "dcf0120930c9"),
        ("{ ~a: s, e: a }", "09d37594adfb"),
        ("{ @A: s }", "fef64dbdfecb"),
        ("{ %k: s & @int, e: %k }", "dc648df5da72"),
        ("{ /f: (x -> x + s) }", "f6e4e7daa623"),
        ("{ e: s } & { m: 1 }", "60ec80871837"),
    ];
    each("g1", &cells, |i, (w, root)| {
        let ws = Ws::new(&format!("g1-{i}"));
        for x in ["s: 1", &format!("w: {{ s: 2, y: {w} }}")] {
            ws.evolve(x);
            ws.commit();
        }
        let r = ws.root();
        (!r.ends_with(root)).then_some(r)
    });
}

/// Many writes into one record cost what they did: 200 lines, in 20 s of
/// processor time (about 2 s when this was written), however busy the
/// machine is.
#[test]
fn g2_many_writes_into_one_record() {
    for body in ["s", "7"] {
        let ws = Ws::new("g2");
        ws.evolve("s: 1");
        ws.commit();
        ws.evolve("w: { s: 2 }");
        ws.commit();
        let lines: String = (0..200).map(|i| format!("w.k{i}: {body}\n")).collect();
        fs::write(ws.ws.join("f.n"), lines).unwrap();
        let st = Command::new("sh")
            .arg("-c")
            .arg("ulimit -v 3000000; ulimit -t 20; exec \"$0\" evolve f.n")
            .arg(env!("CARGO_BIN_EXE_oo"))
            .current_dir(&ws.ws)
            .env("OO_IDENTITY", ws.root.join("identity"))
            .env("OO_NODE_HOME", ws.root.join("node-home"))
            .stdin(Stdio::null())
            .status()
            .expect("oo runs");
        assert!(st.success(), "{body}: 200 writes, 20 s of processor time: {st}");
        assert_eq!(ws.commit(), 0);
        assert_eq!(ws.read("_.w.k199"), if body == "s" { "2" } else { "7" });
    }
}
