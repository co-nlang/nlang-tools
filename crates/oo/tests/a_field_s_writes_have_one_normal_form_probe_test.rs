// Q-187 probe: a field's writes have one normal form. Several writes to one
// field (any depth), in any order and any grouping, store one root and read
// the same (SPEC_10 §2.3.1, the Q-105 clause; meta/oo/store_form.md §1: a
// definition is a set of conjuncts in canonical order, records meet field by
// field). v0.186.0 kept a field's conjuncts three ways (records met field by
// field, one `&` of syntax, a meet waiting for the node), whichever writes
// came first; 7 of the 14 smallest shapes Q-186's acceptance measured stored
// a root per order (v0.183.0: none), and one `&` stored another root than the
// same writes apart (I-334).
//
// r1 — two or three writes, r2 — four or five: every order in one file, two
//      orders committed one by one, two evolved then committed once: the
//      reading, the bytes, one root.
// r3 — one `&` against the same writes apart (I-334).
// r4 — the same file written again: the root stays.
// r5 — what the normal form keeps: two applications written alike are two,
//      a reader stays a reader (a pin or a later write that makes it read ⊥
//      is refused), a reader of an effect's answer keeps its mark.
//
// Not here (v0.183.0 alike, left for the inbox): a field reading an outer name
// that is its own key, written apart; two unions met as one `&` against apart.
//
// The delivery may NOT edit this file. `rustfmt` must not touch it.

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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("one-normal-form-{tag}"));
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

/// (label, question, reading wanted, a.log bytes, schedules: (name, steps)).
type Case = (&'static str, &'static str, &'static str, u64, Vec<(&'static str, Vec<&'static str>)>);

fn few() -> Vec<Case> {
    vec![
        ("2 lit+path", "_.s.r", "{ b: 2 k: 1 }", 0, vec![
            ("file 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: c }"]),
            ("file 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { k: 1 } }"]),
            ("each 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: { k: 1 } }", "c:s: { r: c }"]),
            ("evolve 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: { k: 1 } }", "c:s: { r: c }"]),
            ("each 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: c }", "c:s: { r: { k: 1 } }"]),
            ("evolve 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: c }", "c:s: { r: { k: 1 } }"]),
        ]),
        ("2 union+path", "_.u.a", "{ b: 2 k: 1 } | { b: 2 k: 2 }", 0, vec![
            ("file 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });u: { a: { k: 1 } | { k: 2 } };u.a: c"]),
            ("file 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });u.a: c;u: { a: { k: 1 } | { k: 2 } }"]),
            ("each 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:u: { a: { k: 1 } | { k: 2 } }", "c:u.a: c"]),
            ("evolve 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:u: { a: { k: 1 } | { k: 2 } }", "c:u.a: c"]),
            ("each 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:u.a: c", "c:u: { a: { k: 1 } | { k: 2 } }"]),
            ("evolve 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:u.a: c", "c:u: { a: { k: 1 } | { k: 2 } }"]),
        ]),
        ("2 union+reader", "_.u.a", "{ k: 1 m: 5 } | { k: 2 m: 5 }", 0, vec![
            ("file 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });u: { a: { k: 1 } | { k: 2 } };u: { a: { m: n } }"]),
            ("file 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });u: { a: { m: n } };u: { a: { k: 1 } | { k: 2 } }"]),
            ("each 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:u: { a: { k: 1 } | { k: 2 } }", "c:u: { a: { m: n } }"]),
            ("evolve 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:u: { a: { k: 1 } | { k: 2 } }", "c:u: { a: { m: n } }"]),
            ("each 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:u: { a: { m: n } }", "c:u: { a: { k: 1 } | { k: 2 } }"]),
            ("evolve 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:u: { a: { m: n } }", "c:u: { a: { k: 1 } | { k: 2 } }"]),
        ]),
        ("3 lit,lit,reader", "_.s.r", "{ j: 2 k: 1 m: 5 }", 0, vec![
            ("file 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: { j: 2 } };s: { r: { m: n } }"]),
            ("file 021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: { m: n } };s: { r: { j: 2 } }"]),
            ("file 102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { j: 2 } };s: { r: { k: 1 } };s: { r: { m: n } }"]),
            ("file 120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { j: 2 } };s: { r: { m: n } };s: { r: { k: 1 } }"]),
            ("file 201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: { k: 1 } };s: { r: { j: 2 } }"]),
            ("file 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: { j: 2 } };s: { r: { k: 1 } }"]),
            ("each 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: { k: 1 } }", "c:s: { r: { j: 2 } }", "c:s: { r: { m: n } }"]),
            ("evolve 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: { k: 1 } }", "e:s: { r: { j: 2 } }", "c:s: { r: { m: n } }"]),
            ("each 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: { m: n } }", "c:s: { r: { j: 2 } }", "c:s: { r: { k: 1 } }"]),
            ("evolve 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: { m: n } }", "e:s: { r: { j: 2 } }", "c:s: { r: { k: 1 } }"]),
        ]),
        ("3 lit,reader,path", "_.s.r", "{ b: 2 k: 1 m: 5 }", 0, vec![
            ("file 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: { m: n } };s: { r: c }"]),
            ("file 021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: c };s: { r: { m: n } }"]),
            ("file 102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: { k: 1 } };s: { r: c }"]),
            ("file 120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: c };s: { r: { k: 1 } }"]),
            ("file 201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { k: 1 } };s: { r: { m: n } }"]),
            ("file 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { m: n } };s: { r: { k: 1 } }"]),
            ("each 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: { k: 1 } }", "c:s: { r: { m: n } }", "c:s: { r: c }"]),
            ("evolve 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: { k: 1 } }", "e:s: { r: { m: n } }", "c:s: { r: c }"]),
            ("each 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: c }", "c:s: { r: { m: n } }", "c:s: { r: { k: 1 } }"]),
            ("evolve 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: c }", "e:s: { r: { m: n } }", "c:s: { r: { k: 1 } }"]),
        ]),
        ("3 lit,app,reader", "_.s.r", "{ k: 1 m: 5 z: 1 }", 0, vec![
            ("file 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: (x -> { z: x }) 1 };s: { r: { m: n } }"]),
            ("file 021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: { m: n } };s: { r: (x -> { z: x }) 1 }"]),
            ("file 102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: x }) 1 };s: { r: { k: 1 } };s: { r: { m: n } }"]),
            ("file 120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: x }) 1 };s: { r: { m: n } };s: { r: { k: 1 } }"]),
            ("file 201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: { k: 1 } };s: { r: (x -> { z: x }) 1 }"]),
            ("file 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: (x -> { z: x }) 1 };s: { r: { k: 1 } }"]),
            ("each 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: { k: 1 } }", "c:s: { r: (x -> { z: x }) 1 }", "c:s: { r: { m: n } }"]),
            ("evolve 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: { k: 1 } }", "e:s: { r: (x -> { z: x }) 1 }", "c:s: { r: { m: n } }"]),
            ("each 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: { m: n } }", "c:s: { r: (x -> { z: x }) 1 }", "c:s: { r: { k: 1 } }"]),
            ("evolve 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: { m: n } }", "e:s: { r: (x -> { z: x }) 1 }", "c:s: { r: { k: 1 } }"]),
        ]),
        ("3 lit,dot,app", "_.s.r", "{ k: 1 m: 5 z: 1 }", 0, vec![
            ("file 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s.r.m: n;s: { r: (x -> { z: x }) 1 }"]),
            ("file 021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: (x -> { z: x }) 1 };s.r.m: n"]),
            ("file 102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s.r.m: n;s: { r: { k: 1 } };s: { r: (x -> { z: x }) 1 }"]),
            ("file 120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s.r.m: n;s: { r: (x -> { z: x }) 1 };s: { r: { k: 1 } }"]),
            ("file 201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: x }) 1 };s: { r: { k: 1 } };s.r.m: n"]),
            ("file 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: x }) 1 };s.r.m: n;s: { r: { k: 1 } }"]),
            ("each 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: { k: 1 } }", "c:s.r.m: n", "c:s: { r: (x -> { z: x }) 1 }"]),
            ("evolve 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: { k: 1 } }", "e:s.r.m: n", "c:s: { r: (x -> { z: x }) 1 }"]),
            ("each 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: (x -> { z: x }) 1 }", "c:s.r.m: n", "c:s: { r: { k: 1 } }"]),
            ("evolve 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: (x -> { z: x }) 1 }", "e:s.r.m: n", "c:s: { r: { k: 1 } }"]),
        ]),
        ("3 lit,dot,path", "_.s.r", "{ b: 2 k: 1 m: 5 }", 0, vec![
            ("file 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s.r.m: n;s: { r: c }"]),
            ("file 021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: c };s.r.m: n"]),
            ("file 102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s.r.m: n;s: { r: { k: 1 } };s: { r: c }"]),
            ("file 120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s.r.m: n;s: { r: c };s: { r: { k: 1 } }"]),
            ("file 201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { k: 1 } };s.r.m: n"]),
            ("file 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s.r.m: n;s: { r: { k: 1 } }"]),
            ("each 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: { k: 1 } }", "c:s.r.m: n", "c:s: { r: c }"]),
            ("evolve 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: { k: 1 } }", "e:s.r.m: n", "c:s: { r: c }"]),
            ("each 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: c }", "c:s.r.m: n", "c:s: { r: { k: 1 } }"]),
            ("evolve 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: c }", "e:s.r.m: n", "c:s: { r: { k: 1 } }"]),
        ]),
        ("3 union,reader,path", "_.u.a", "{ b: 2 k: 1 m: 5 } | { b: 2 k: 2 m: 5 }", 0, vec![
            ("file 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });u: { a: { k: 1 } | { k: 2 } };u: { a: { m: n } };u.a: c"]),
            ("file 021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });u: { a: { k: 1 } | { k: 2 } };u.a: c;u: { a: { m: n } }"]),
            ("file 102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });u: { a: { m: n } };u: { a: { k: 1 } | { k: 2 } };u.a: c"]),
            ("file 120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });u: { a: { m: n } };u.a: c;u: { a: { k: 1 } | { k: 2 } }"]),
            ("file 201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });u.a: c;u: { a: { k: 1 } | { k: 2 } };u: { a: { m: n } }"]),
            ("file 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });u.a: c;u: { a: { m: n } };u: { a: { k: 1 } | { k: 2 } }"]),
            ("each 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:u: { a: { k: 1 } | { k: 2 } }", "c:u: { a: { m: n } }", "c:u.a: c"]),
            ("evolve 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:u: { a: { k: 1 } | { k: 2 } }", "e:u: { a: { m: n } }", "c:u.a: c"]),
            ("each 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:u.a: c", "c:u: { a: { m: n } }", "c:u: { a: { k: 1 } | { k: 2 } }"]),
            ("evolve 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:u.a: c", "e:u: { a: { m: n } }", "c:u: { a: { k: 1 } | { k: 2 } }"]),
        ]),
        ("3 root lit,reader,path", "_.r", "{ b: 2 k: 1 m: 5 }", 0, vec![
            ("file 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: { k: 1 };r: { m: n };r: c"]),
            ("file 021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: { k: 1 };r: c;r: { m: n }"]),
            ("file 102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: { m: n };r: { k: 1 };r: c"]),
            ("file 120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: { m: n };r: c;r: { k: 1 }"]),
            ("file 201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: c;r: { k: 1 };r: { m: n }"]),
            ("file 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: c;r: { m: n };r: { k: 1 }"]),
            ("each 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:r: { k: 1 }", "c:r: { m: n }", "c:r: c"]),
            ("evolve 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:r: { k: 1 }", "e:r: { m: n }", "c:r: c"]),
            ("each 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:r: c", "c:r: { m: n }", "c:r: { k: 1 }"]),
            ("evolve 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:r: c", "e:r: { m: n }", "c:r: { k: 1 }"]),
        ]),
        ("3 root union,reader,path", "_.r", "{ b: 2 k: 1 m: 5 } | { b: 2 k: 2 m: 5 }", 0, vec![
            ("file 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: { k: 1 } | { k: 2 };r: { m: n };r: c"]),
            ("file 021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: { k: 1 } | { k: 2 };r: c;r: { m: n }"]),
            ("file 102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: { m: n };r: { k: 1 } | { k: 2 };r: c"]),
            ("file 120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: { m: n };r: c;r: { k: 1 } | { k: 2 }"]),
            ("file 201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: c;r: { k: 1 } | { k: 2 };r: { m: n }"]),
            ("file 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: c;r: { m: n };r: { k: 1 } | { k: 2 }"]),
            ("each 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:r: { k: 1 } | { k: 2 }", "c:r: { m: n }", "c:r: c"]),
            ("evolve 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:r: { k: 1 } | { k: 2 }", "e:r: { m: n }", "c:r: c"]),
            ("each 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:r: c", "c:r: { m: n }", "c:r: { k: 1 } | { k: 2 }"]),
            ("evolve 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:r: c", "e:r: { m: n }", "c:r: { k: 1 } | { k: 2 }"]),
        ]),
        ("3 lit,callu,path", "_.s.r", "{ b: 2 k: 1 z: 3 }", 0, vec![
            ("file 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: f 3 };s: { r: c }"]),
            ("file 021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: c };s: { r: f 3 }"]),
            ("file 102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: f 3 };s: { r: { k: 1 } };s: { r: c }"]),
            ("file 120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: f 3 };s: { r: c };s: { r: { k: 1 } }"]),
            ("file 201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { k: 1 } };s: { r: f 3 }"]),
            ("file 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: f 3 };s: { r: { k: 1 } }"]),
            ("each 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: { k: 1 } }", "c:s: { r: f 3 }", "c:s: { r: c }"]),
            ("evolve 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: { k: 1 } }", "e:s: { r: f 3 }", "c:s: { r: c }"]),
            ("each 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: c }", "c:s: { r: f 3 }", "c:s: { r: { k: 1 } }"]),
            ("evolve 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: c }", "e:s: { r: f 3 }", "c:s: { r: { k: 1 } }"]),
        ]),
        ("3 hunt5 n1", "_.s.r", "{ b: 2 k: 1 z: {{ %kind: #logic %morphism: #true %rules: {{ y: {{ %closure: {{ 0: {} 1: { x: 1 } 2: {} }} %code: x + y }} }} }} }", 0, vec![
            ("file 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: (x -> { z: (y -> x + y) }) 1 };s: { r: c }"]),
            ("file 021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: c };s: { r: (x -> { z: (y -> x + y) }) 1 }"]),
            ("file 102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: (y -> x + y) }) 1 };s: { r: { k: 1 } };s: { r: c }"]),
            ("file 120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: (y -> x + y) }) 1 };s: { r: c };s: { r: { k: 1 } }"]),
            ("file 201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { k: 1 } };s: { r: (x -> { z: (y -> x + y) }) 1 }"]),
            ("file 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: (x -> { z: (y -> x + y) }) 1 };s: { r: { k: 1 } }"]),
            ("each 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: { k: 1 } }", "c:s: { r: (x -> { z: (y -> x + y) }) 1 }", "c:s: { r: c }"]),
            ("evolve 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: { k: 1 } }", "e:s: { r: (x -> { z: (y -> x + y) }) 1 }", "c:s: { r: c }"]),
            ("each 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: c }", "c:s: { r: (x -> { z: (y -> x + y) }) 1 }", "c:s: { r: { k: 1 } }"]),
            ("evolve 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: c }", "e:s: { r: (x -> { z: (y -> x + y) }) 1 }", "c:s: { r: { k: 1 } }"]),
        ]),
        ("3 deep lit,reader,path", "_.a.b.d", "{ b: 2 k: 1 m: 5 }", 0, vec![
            ("file 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });a: { b: { d: { k: 1 } } };a.b.d.m: n;a: { b: { d: c } }"]),
            ("file 021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });a: { b: { d: { k: 1 } } };a: { b: { d: c } };a.b.d.m: n"]),
            ("file 102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });a.b.d.m: n;a: { b: { d: { k: 1 } } };a: { b: { d: c } }"]),
            ("file 120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });a.b.d.m: n;a: { b: { d: c } };a: { b: { d: { k: 1 } } }"]),
            ("file 201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });a: { b: { d: c } };a: { b: { d: { k: 1 } } };a.b.d.m: n"]),
            ("file 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });a: { b: { d: c } };a.b.d.m: n;a: { b: { d: { k: 1 } } }"]),
            ("each 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:a: { b: { d: { k: 1 } } }", "c:a.b.d.m: n", "c:a: { b: { d: c } }"]),
            ("evolve 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:a: { b: { d: { k: 1 } } }", "e:a.b.d.m: n", "c:a: { b: { d: c } }"]),
            ("each 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:a: { b: { d: c } }", "c:a.b.d.m: n", "c:a: { b: { d: { k: 1 } } }"]),
            ("evolve 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:a: { b: { d: c } }", "e:a.b.d.m: n", "c:a: { b: { d: { k: 1 } } }"]),
        ]),
        ("3 sibling reader", "_.s.r", "{ b: 2 k: 1 m: 7 }", 0, vec![
            ("file 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { n: 7, r: { m: n } };s: { r: c }"]),
            ("file 021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: c };s: { n: 7, r: { m: n } }"]),
            ("file 102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { n: 7, r: { m: n } };s: { r: { k: 1 } };s: { r: c }"]),
            ("file 120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { n: 7, r: { m: n } };s: { r: c };s: { r: { k: 1 } }"]),
            ("file 201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { k: 1 } };s: { n: 7, r: { m: n } }"]),
            ("file 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { n: 7, r: { m: n } };s: { r: { k: 1 } }"]),
            ("each 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: { k: 1 } }", "c:s: { n: 7, r: { m: n } }", "c:s: { r: c }"]),
            ("evolve 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: { k: 1 } }", "e:s: { n: 7, r: { m: n } }", "c:s: { r: c }"]),
            ("each 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: c }", "c:s: { n: 7, r: { m: n } }", "c:s: { r: { k: 1 } }"]),
            ("evolve 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: c }", "e:s: { n: 7, r: { m: n } }", "c:s: { r: { k: 1 } }"]),
        ]),
        ("3 eff,lit,path", "_.s.r", "{ %effect: #io b: 2 k: 1 w: #true ;; %effect: #io } ;; %effect: #io", 1, vec![
            ("file 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { w: ~%Io./append_file (\"a.log\", \"x\") } };s: { r: { k: 1 } };s: { r: c }"]),
            ("file 021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { w: ~%Io./append_file (\"a.log\", \"x\") } };s: { r: c };s: { r: { k: 1 } }"]),
            ("file 102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: { w: ~%Io./append_file (\"a.log\", \"x\") } };s: { r: c }"]),
            ("file 120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: c };s: { r: { w: ~%Io./append_file (\"a.log\", \"x\") } }"]),
            ("file 201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { w: ~%Io./append_file (\"a.log\", \"x\") } };s: { r: { k: 1 } }"]),
            ("file 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { k: 1 } };s: { r: { w: ~%Io./append_file (\"a.log\", \"x\") } }"]),
            ("each 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: { w: ~%Io./append_file (\"a.log\", \"x\") } }", "c:s: { r: { k: 1 } }", "c:s: { r: c }"]),
            ("evolve 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: { w: ~%Io./append_file (\"a.log\", \"x\") } }", "e:s: { r: { k: 1 } }", "c:s: { r: c }"]),
            ("each 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: c }", "c:s: { r: { k: 1 } }", "c:s: { r: { w: ~%Io./append_file (\"a.log\", \"x\") } }"]),
            ("evolve 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: c }", "e:s: { r: { k: 1 } }", "c:s: { r: { w: ~%Io./append_file (\"a.log\", \"x\") } }"]),
        ]),
        ("3 reads names above", "_.r.x", "{ b: 2 q: 7 w: 5 }", 0, vec![
            ("file 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: { t: 7, x: { q: t } };r: { s: 5, x: c };r: { x: { w: s } }"]),
            ("file 021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: { t: 7, x: { q: t } };r: { x: { w: s } };r: { s: 5, x: c }"]),
            ("file 102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: { s: 5, x: c };r: { t: 7, x: { q: t } };r: { x: { w: s } }"]),
            ("file 120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: { s: 5, x: c };r: { x: { w: s } };r: { t: 7, x: { q: t } }"]),
            ("file 201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: { x: { w: s } };r: { t: 7, x: { q: t } };r: { s: 5, x: c }"]),
            ("file 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: { x: { w: s } };r: { s: 5, x: c };r: { t: 7, x: { q: t } }"]),
            ("each 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:r: { t: 7, x: { q: t } }", "c:r: { s: 5, x: c }", "c:r: { x: { w: s } }"]),
            ("evolve 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:r: { t: 7, x: { q: t } }", "e:r: { s: 5, x: c }", "c:r: { x: { w: s } }"]),
            ("each 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:r: { x: { w: s } }", "c:r: { s: 5, x: c }", "c:r: { t: 7, x: { q: t } }"]),
            ("evolve 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:r: { x: { w: s } }", "e:r: { s: 5, x: c }", "c:r: { t: 7, x: { q: t } }"]),
        ]),
        ("3 one key twice", "_.s.r", "{ b: 2 k: 5 }", 0, vec![
            ("file 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: n } };s: { r: { k: @int } };s: { r: c }"]),
            ("file 021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: n } };s: { r: c };s: { r: { k: @int } }"]),
            ("file 102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: @int } };s: { r: { k: n } };s: { r: c }"]),
            ("file 120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: @int } };s: { r: c };s: { r: { k: n } }"]),
            ("file 201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { k: n } };s: { r: { k: @int } }"]),
            ("file 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { k: @int } };s: { r: { k: n } }"]),
            ("each 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: { k: n } }", "c:s: { r: { k: @int } }", "c:s: { r: c }"]),
            ("evolve 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: { k: n } }", "e:s: { r: { k: @int } }", "c:s: { r: c }"]),
            ("each 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: c }", "c:s: { r: { k: @int } }", "c:s: { r: { k: n } }"]),
            ("evolve 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: c }", "e:s: { r: { k: @int } }", "c:s: { r: { k: n } }"]),
        ]),
        ("3 type,reader,lit", "_.h", "{ k: 5 r: 5 }", 0, vec![
            ("file 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });h: { k: @int, r: k };h: { r: @int };h: { k: 5 }"]),
            ("file 021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });h: { k: @int, r: k };h: { k: 5 };h: { r: @int }"]),
            ("file 102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });h: { r: @int };h: { k: @int, r: k };h: { k: 5 }"]),
            ("file 120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });h: { r: @int };h: { k: 5 };h: { k: @int, r: k }"]),
            ("file 201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });h: { k: 5 };h: { k: @int, r: k };h: { r: @int }"]),
            ("file 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });h: { k: 5 };h: { r: @int };h: { k: @int, r: k }"]),
            ("each 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:h: { k: @int, r: k }", "c:h: { r: @int }", "c:h: { k: 5 }"]),
            ("evolve 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:h: { k: @int, r: k }", "e:h: { r: @int }", "c:h: { k: 5 }"]),
            ("each 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:h: { k: 5 }", "c:h: { r: @int }", "c:h: { k: @int, r: k }"]),
            ("evolve 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:h: { k: 5 }", "e:h: { r: @int }", "c:h: { k: @int, r: k }"]),
        ]),
        ("3 r8 types", "_.h", "{ j: 1 k: 5 r: 5 }", 0, vec![
            ("file 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });h: { k: @int, r: k };h: { r: @int, j: 1 };h: { k: 5, r: 5 }"]),
            ("file 021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });h: { k: @int, r: k };h: { k: 5, r: 5 };h: { r: @int, j: 1 }"]),
            ("file 102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });h: { r: @int, j: 1 };h: { k: @int, r: k };h: { k: 5, r: 5 }"]),
            ("file 120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });h: { r: @int, j: 1 };h: { k: 5, r: 5 };h: { k: @int, r: k }"]),
            ("file 201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });h: { k: 5, r: 5 };h: { k: @int, r: k };h: { r: @int, j: 1 }"]),
            ("file 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });h: { k: 5, r: 5 };h: { r: @int, j: 1 };h: { k: @int, r: k }"]),
            ("each 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:h: { k: @int, r: k }", "c:h: { r: @int, j: 1 }", "c:h: { k: 5, r: 5 }"]),
            ("evolve 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:h: { k: @int, r: k }", "e:h: { r: @int, j: 1 }", "c:h: { k: 5, r: 5 }"]),
            ("each 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:h: { k: 5, r: 5 }", "c:h: { r: @int, j: 1 }", "c:h: { k: @int, r: k }"]),
            ("evolve 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:h: { k: 5, r: 5 }", "e:h: { r: @int, j: 1 }", "c:h: { k: @int, r: k }"]),
        ]),
        ("3 nested key twice", "_.h", "{ k: 5 s: { r: 5 } }", 0, vec![
            ("file 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });h: { k: @int, s: { r: k } };h: { s: { r: @int } };h: { k: 5 }"]),
            ("file 021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });h: { k: @int, s: { r: k } };h: { k: 5 };h: { s: { r: @int } }"]),
            ("file 102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });h: { s: { r: @int } };h: { k: @int, s: { r: k } };h: { k: 5 }"]),
            ("file 120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });h: { s: { r: @int } };h: { k: 5 };h: { k: @int, s: { r: k } }"]),
            ("file 201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });h: { k: 5 };h: { k: @int, s: { r: k } };h: { s: { r: @int } }"]),
            ("file 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });h: { k: 5 };h: { s: { r: @int } };h: { k: @int, s: { r: k } }"]),
            ("each 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:h: { k: @int, s: { r: k } }", "c:h: { s: { r: @int } }", "c:h: { k: 5 }"]),
            ("evolve 012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:h: { k: @int, s: { r: k } }", "e:h: { s: { r: @int } }", "c:h: { k: 5 }"]),
            ("each 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:h: { k: 5 }", "c:h: { s: { r: @int } }", "c:h: { k: @int, s: { r: k } }"]),
            ("evolve 210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:h: { k: 5 }", "e:h: { s: { r: @int } }", "c:h: { k: @int, s: { r: k } }"]),
        ]),
        ("2 eff: an app with an effect, path", "_.s.r.w", "#true ;; %effect: #io", 1, vec![
            ("file 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { w: ~%Io./append_file (\"a.log\", x) }) \"x\" };s: { r: c }"]),
            ("file 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: (x -> { w: ~%Io./append_file (\"a.log\", x) }) \"x\" }"]),
            ("each 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: (x -> { w: ~%Io./append_file (\"a.log\", x) }) \"x\" }", "c:s: { r: c }"]),
            ("evolve 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: (x -> { w: ~%Io./append_file (\"a.log\", x) }) \"x\" }", "c:s: { r: c }"]),
            ("each 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: c }", "c:s: { r: (x -> { w: ~%Io./append_file (\"a.log\", x) }) \"x\" }"]),
            ("evolve 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: c }", "c:s: { r: (x -> { w: ~%Io./append_file (\"a.log\", x) }) \"x\" }"]),
        ]),
        ("2 eff: a spread of a g call, path", "_.s.r.w", "#true ;; %effect: #io", 1, vec![
            ("file 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });g: (s -> ~%Io./append_file (\"a.log\", s));s: { r: { ...{ w: g \"x\" } } };s: { r: c }"]),
            ("file 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };g: (s -> ~%Io./append_file (\"a.log\", s));s: { r: { ...{ w: g \"x\" } } }"]),
            ("each 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:g: (s -> ~%Io./append_file (\"a.log\", s));s: { r: { ...{ w: g \"x\" } } }", "c:s: { r: c }"]),
            ("evolve 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:g: (s -> ~%Io./append_file (\"a.log\", s));s: { r: { ...{ w: g \"x\" } } }", "c:s: { r: c }"]),
            ("each 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: c }", "c:g: (s -> ~%Io./append_file (\"a.log\", s));s: { r: { ...{ w: g \"x\" } } }"]),
            ("evolve 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: c }", "c:g: (s -> ~%Io./append_file (\"a.log\", s));s: { r: { ...{ w: g \"x\" } } }"]),
        ]),
        ("2 eff: a g call field, path", "_.s.r.w", "#true ;; %effect: #io", 1, vec![
            ("file 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });g: (s -> ~%Io./append_file (\"a.log\", s));s: { r: { w: g \"x\" } };s: { r: c }"]),
            ("file 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };g: (s -> ~%Io./append_file (\"a.log\", s));s: { r: { w: g \"x\" } }"]),
            ("each 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:g: (s -> ~%Io./append_file (\"a.log\", s));s: { r: { w: g \"x\" } }", "c:s: { r: c }"]),
            ("evolve 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:g: (s -> ~%Io./append_file (\"a.log\", s));s: { r: { w: g \"x\" } }", "c:s: { r: c }"]),
            ("each 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: c }", "c:g: (s -> ~%Io./append_file (\"a.log\", s));s: { r: { w: g \"x\" } }"]),
            ("evolve 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: c }", "c:g: (s -> ~%Io./append_file (\"a.log\", s));s: { r: { w: g \"x\" } }"]),
        ]),
        ("2 eff: a method field, path", "_.s.r.a", "#true ;; %effect: #io", 1, vec![
            ("file 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { a: (f2 \"x\"), f2: (s -> ~%Io./append_file (\"a.log\", s)) } };s: { r: c }"]),
            ("file 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { a: (f2 \"x\"), f2: (s -> ~%Io./append_file (\"a.log\", s)) } }"]),
            ("each 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: { a: (f2 \"x\"), f2: (s -> ~%Io./append_file (\"a.log\", s)) } }", "c:s: { r: c }"]),
            ("evolve 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: { a: (f2 \"x\"), f2: (s -> ~%Io./append_file (\"a.log\", s)) } }", "c:s: { r: c }"]),
            ("each 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: c }", "c:s: { r: { a: (f2 \"x\"), f2: (s -> ~%Io./append_file (\"a.log\", s)) } }"]),
            ("evolve 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: c }", "c:s: { r: { a: (f2 \"x\"), f2: (s -> ~%Io./append_file (\"a.log\", s)) } }"]),
        ]),
        ("2 eff: a lambda in place in a field, path", "_.s.r.w", "#true ;; %effect: #io", 1, vec![
            ("file 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { w: (s -> ~%Io./append_file (\"a.log\", s)) \"x\" } };s: { r: c }"]),
            ("file 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { w: (s -> ~%Io./append_file (\"a.log\", s)) \"x\" } }"]),
            ("each 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: { w: (s -> ~%Io./append_file (\"a.log\", s)) \"x\" } }", "c:s: { r: c }"]),
            ("evolve 01", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: { w: (s -> ~%Io./append_file (\"a.log\", s)) \"x\" } }", "c:s: { r: c }"]),
            ("each 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: c }", "c:s: { r: { w: (s -> ~%Io./append_file (\"a.log\", s)) \"x\" } }"]),
            ("evolve 10", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: c }", "c:s: { r: { w: (s -> ~%Io./append_file (\"a.log\", s)) \"x\" } }"]),
        ]),
    ]
}

fn many() -> Vec<Case> {
    vec![
        ("4 lit,lit,lit,lit", "_.s.r", "{ j: 2 k: 1 q: 3 z: 1 }", 0, vec![
            ("file 0123", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: { j: 2 } };s.r.q: 3;s: { r: (x -> { z: x }) 1 }"]),
            ("file 0132", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: { j: 2 } };s: { r: (x -> { z: x }) 1 };s.r.q: 3"]),
            ("file 0213", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s.r.q: 3;s: { r: { j: 2 } };s: { r: (x -> { z: x }) 1 }"]),
            ("file 0231", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s.r.q: 3;s: { r: (x -> { z: x }) 1 };s: { r: { j: 2 } }"]),
            ("file 0312", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: (x -> { z: x }) 1 };s: { r: { j: 2 } };s.r.q: 3"]),
            ("file 0321", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: (x -> { z: x }) 1 };s.r.q: 3;s: { r: { j: 2 } }"]),
            ("file 1023", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { j: 2 } };s: { r: { k: 1 } };s.r.q: 3;s: { r: (x -> { z: x }) 1 }"]),
            ("file 1032", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { j: 2 } };s: { r: { k: 1 } };s: { r: (x -> { z: x }) 1 };s.r.q: 3"]),
            ("file 1203", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { j: 2 } };s.r.q: 3;s: { r: { k: 1 } };s: { r: (x -> { z: x }) 1 }"]),
            ("file 1230", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { j: 2 } };s.r.q: 3;s: { r: (x -> { z: x }) 1 };s: { r: { k: 1 } }"]),
            ("file 1302", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { j: 2 } };s: { r: (x -> { z: x }) 1 };s: { r: { k: 1 } };s.r.q: 3"]),
            ("file 1320", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { j: 2 } };s: { r: (x -> { z: x }) 1 };s.r.q: 3;s: { r: { k: 1 } }"]),
            ("file 2013", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s.r.q: 3;s: { r: { k: 1 } };s: { r: { j: 2 } };s: { r: (x -> { z: x }) 1 }"]),
            ("file 2031", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s.r.q: 3;s: { r: { k: 1 } };s: { r: (x -> { z: x }) 1 };s: { r: { j: 2 } }"]),
            ("file 2103", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s.r.q: 3;s: { r: { j: 2 } };s: { r: { k: 1 } };s: { r: (x -> { z: x }) 1 }"]),
            ("file 2130", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s.r.q: 3;s: { r: { j: 2 } };s: { r: (x -> { z: x }) 1 };s: { r: { k: 1 } }"]),
            ("file 2301", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s.r.q: 3;s: { r: (x -> { z: x }) 1 };s: { r: { k: 1 } };s: { r: { j: 2 } }"]),
            ("file 2310", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s.r.q: 3;s: { r: (x -> { z: x }) 1 };s: { r: { j: 2 } };s: { r: { k: 1 } }"]),
            ("file 3012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: x }) 1 };s: { r: { k: 1 } };s: { r: { j: 2 } };s.r.q: 3"]),
            ("file 3021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: x }) 1 };s: { r: { k: 1 } };s.r.q: 3;s: { r: { j: 2 } }"]),
            ("file 3102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: x }) 1 };s: { r: { j: 2 } };s: { r: { k: 1 } };s.r.q: 3"]),
            ("file 3120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: x }) 1 };s: { r: { j: 2 } };s.r.q: 3;s: { r: { k: 1 } }"]),
            ("file 3201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: x }) 1 };s.r.q: 3;s: { r: { k: 1 } };s: { r: { j: 2 } }"]),
            ("file 3210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: x }) 1 };s.r.q: 3;s: { r: { j: 2 } };s: { r: { k: 1 } }"]),
            ("each 0123", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: { k: 1 } }", "c:s: { r: { j: 2 } }", "c:s.r.q: 3", "c:s: { r: (x -> { z: x }) 1 }"]),
            ("evolve 0123", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: { k: 1 } }", "e:s: { r: { j: 2 } }", "e:s.r.q: 3", "c:s: { r: (x -> { z: x }) 1 }"]),
            ("each 3210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: (x -> { z: x }) 1 }", "c:s.r.q: 3", "c:s: { r: { j: 2 } }", "c:s: { r: { k: 1 } }"]),
            ("evolve 3210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: (x -> { z: x }) 1 }", "e:s.r.q: 3", "e:s: { r: { j: 2 } }", "c:s: { r: { k: 1 } }"]),
        ]),
        ("4 lit,reader,lit,path", "_.s.r", "{ b: 2 j: 2 k: 1 m: 5 }", 0, vec![
            ("file 0123", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: { m: n } };s: { r: { j: 2 } };s: { r: c }"]),
            ("file 0132", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: { m: n } };s: { r: c };s: { r: { j: 2 } }"]),
            ("file 0213", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: { j: 2 } };s: { r: { m: n } };s: { r: c }"]),
            ("file 0231", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: { j: 2 } };s: { r: c };s: { r: { m: n } }"]),
            ("file 0312", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: c };s: { r: { m: n } };s: { r: { j: 2 } }"]),
            ("file 0321", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: c };s: { r: { j: 2 } };s: { r: { m: n } }"]),
            ("file 1023", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: { k: 1 } };s: { r: { j: 2 } };s: { r: c }"]),
            ("file 1032", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: { k: 1 } };s: { r: c };s: { r: { j: 2 } }"]),
            ("file 1203", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: { j: 2 } };s: { r: { k: 1 } };s: { r: c }"]),
            ("file 1230", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: { j: 2 } };s: { r: c };s: { r: { k: 1 } }"]),
            ("file 1302", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: c };s: { r: { k: 1 } };s: { r: { j: 2 } }"]),
            ("file 1320", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: c };s: { r: { j: 2 } };s: { r: { k: 1 } }"]),
            ("file 2013", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { j: 2 } };s: { r: { k: 1 } };s: { r: { m: n } };s: { r: c }"]),
            ("file 2031", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { j: 2 } };s: { r: { k: 1 } };s: { r: c };s: { r: { m: n } }"]),
            ("file 2103", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { j: 2 } };s: { r: { m: n } };s: { r: { k: 1 } };s: { r: c }"]),
            ("file 2130", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { j: 2 } };s: { r: { m: n } };s: { r: c };s: { r: { k: 1 } }"]),
            ("file 2301", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { j: 2 } };s: { r: c };s: { r: { k: 1 } };s: { r: { m: n } }"]),
            ("file 2310", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { j: 2 } };s: { r: c };s: { r: { m: n } };s: { r: { k: 1 } }"]),
            ("file 3012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { k: 1 } };s: { r: { m: n } };s: { r: { j: 2 } }"]),
            ("file 3021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { k: 1 } };s: { r: { j: 2 } };s: { r: { m: n } }"]),
            ("file 3102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { m: n } };s: { r: { k: 1 } };s: { r: { j: 2 } }"]),
            ("file 3120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { m: n } };s: { r: { j: 2 } };s: { r: { k: 1 } }"]),
            ("file 3201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { j: 2 } };s: { r: { k: 1 } };s: { r: { m: n } }"]),
            ("file 3210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { j: 2 } };s: { r: { m: n } };s: { r: { k: 1 } }"]),
            ("each 0123", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: { k: 1 } }", "c:s: { r: { m: n } }", "c:s: { r: { j: 2 } }", "c:s: { r: c }"]),
            ("evolve 0123", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: { k: 1 } }", "e:s: { r: { m: n } }", "e:s: { r: { j: 2 } }", "c:s: { r: c }"]),
            ("each 3210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: c }", "c:s: { r: { j: 2 } }", "c:s: { r: { m: n } }", "c:s: { r: { k: 1 } }"]),
            ("evolve 3210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: c }", "e:s: { r: { j: 2 } }", "e:s: { r: { m: n } }", "c:s: { r: { k: 1 } }"]),
        ]),
        ("4 w4", "_.s.r", "{ b: 2 k: 1 m: 5 z: {{ %kind: #logic %morphism: #true %rules: {{ y: {{ %closure: {{ 0: {} 1: { x: 1 } 2: {} }} %code: x + y }} }} }} }", 0, vec![
            ("file 0123", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: (x -> { z: (y -> x + y) }) 1 };s: { r: c };s.r.m: n"]),
            ("file 0132", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: (x -> { z: (y -> x + y) }) 1 };s.r.m: n;s: { r: c }"]),
            ("file 0213", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: c };s: { r: (x -> { z: (y -> x + y) }) 1 };s.r.m: n"]),
            ("file 0231", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: c };s.r.m: n;s: { r: (x -> { z: (y -> x + y) }) 1 }"]),
            ("file 0312", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s.r.m: n;s: { r: (x -> { z: (y -> x + y) }) 1 };s: { r: c }"]),
            ("file 0321", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s.r.m: n;s: { r: c };s: { r: (x -> { z: (y -> x + y) }) 1 }"]),
            ("file 1023", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: (y -> x + y) }) 1 };s: { r: { k: 1 } };s: { r: c };s.r.m: n"]),
            ("file 1032", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: (y -> x + y) }) 1 };s: { r: { k: 1 } };s.r.m: n;s: { r: c }"]),
            ("file 1203", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: (y -> x + y) }) 1 };s: { r: c };s: { r: { k: 1 } };s.r.m: n"]),
            ("file 1230", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: (y -> x + y) }) 1 };s: { r: c };s.r.m: n;s: { r: { k: 1 } }"]),
            ("file 1302", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: (y -> x + y) }) 1 };s.r.m: n;s: { r: { k: 1 } };s: { r: c }"]),
            ("file 1320", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: (y -> x + y) }) 1 };s.r.m: n;s: { r: c };s: { r: { k: 1 } }"]),
            ("file 2013", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { k: 1 } };s: { r: (x -> { z: (y -> x + y) }) 1 };s.r.m: n"]),
            ("file 2031", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { k: 1 } };s.r.m: n;s: { r: (x -> { z: (y -> x + y) }) 1 }"]),
            ("file 2103", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: (x -> { z: (y -> x + y) }) 1 };s: { r: { k: 1 } };s.r.m: n"]),
            ("file 2130", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: (x -> { z: (y -> x + y) }) 1 };s.r.m: n;s: { r: { k: 1 } }"]),
            ("file 2301", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s.r.m: n;s: { r: { k: 1 } };s: { r: (x -> { z: (y -> x + y) }) 1 }"]),
            ("file 2310", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s.r.m: n;s: { r: (x -> { z: (y -> x + y) }) 1 };s: { r: { k: 1 } }"]),
            ("file 3012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s.r.m: n;s: { r: { k: 1 } };s: { r: (x -> { z: (y -> x + y) }) 1 };s: { r: c }"]),
            ("file 3021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s.r.m: n;s: { r: { k: 1 } };s: { r: c };s: { r: (x -> { z: (y -> x + y) }) 1 }"]),
            ("file 3102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s.r.m: n;s: { r: (x -> { z: (y -> x + y) }) 1 };s: { r: { k: 1 } };s: { r: c }"]),
            ("file 3120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s.r.m: n;s: { r: (x -> { z: (y -> x + y) }) 1 };s: { r: c };s: { r: { k: 1 } }"]),
            ("file 3201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s.r.m: n;s: { r: c };s: { r: { k: 1 } };s: { r: (x -> { z: (y -> x + y) }) 1 }"]),
            ("file 3210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s.r.m: n;s: { r: c };s: { r: (x -> { z: (y -> x + y) }) 1 };s: { r: { k: 1 } }"]),
            ("each 0123", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: { k: 1 } }", "c:s: { r: (x -> { z: (y -> x + y) }) 1 }", "c:s: { r: c }", "c:s.r.m: n"]),
            ("evolve 0123", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: { k: 1 } }", "e:s: { r: (x -> { z: (y -> x + y) }) 1 }", "e:s: { r: c }", "c:s.r.m: n"]),
            ("each 3210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s.r.m: n", "c:s: { r: c }", "c:s: { r: (x -> { z: (y -> x + y) }) 1 }", "c:s: { r: { k: 1 } }"]),
            ("evolve 3210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s.r.m: n", "e:s: { r: c }", "e:s: { r: (x -> { z: (y -> x + y) }) 1 }", "c:s: { r: { k: 1 } }"]),
        ]),
        ("4 one key twice among four", "_.s.r", "{ b: 2 j: 1 k: 5 }", 0, vec![
            ("file 0123", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: n } };s: { r: { k: 5 } };s: { r: { j: 1 } };s: { r: c }"]),
            ("file 0132", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: n } };s: { r: { k: 5 } };s: { r: c };s: { r: { j: 1 } }"]),
            ("file 0213", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: n } };s: { r: { j: 1 } };s: { r: { k: 5 } };s: { r: c }"]),
            ("file 0231", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: n } };s: { r: { j: 1 } };s: { r: c };s: { r: { k: 5 } }"]),
            ("file 0312", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: n } };s: { r: c };s: { r: { k: 5 } };s: { r: { j: 1 } }"]),
            ("file 0321", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: n } };s: { r: c };s: { r: { j: 1 } };s: { r: { k: 5 } }"]),
            ("file 1023", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 5 } };s: { r: { k: n } };s: { r: { j: 1 } };s: { r: c }"]),
            ("file 1032", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 5 } };s: { r: { k: n } };s: { r: c };s: { r: { j: 1 } }"]),
            ("file 1203", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 5 } };s: { r: { j: 1 } };s: { r: { k: n } };s: { r: c }"]),
            ("file 1230", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 5 } };s: { r: { j: 1 } };s: { r: c };s: { r: { k: n } }"]),
            ("file 1302", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 5 } };s: { r: c };s: { r: { k: n } };s: { r: { j: 1 } }"]),
            ("file 1320", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 5 } };s: { r: c };s: { r: { j: 1 } };s: { r: { k: n } }"]),
            ("file 2013", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { j: 1 } };s: { r: { k: n } };s: { r: { k: 5 } };s: { r: c }"]),
            ("file 2031", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { j: 1 } };s: { r: { k: n } };s: { r: c };s: { r: { k: 5 } }"]),
            ("file 2103", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { j: 1 } };s: { r: { k: 5 } };s: { r: { k: n } };s: { r: c }"]),
            ("file 2130", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { j: 1 } };s: { r: { k: 5 } };s: { r: c };s: { r: { k: n } }"]),
            ("file 2301", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { j: 1 } };s: { r: c };s: { r: { k: n } };s: { r: { k: 5 } }"]),
            ("file 2310", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { j: 1 } };s: { r: c };s: { r: { k: 5 } };s: { r: { k: n } }"]),
            ("file 3012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { k: n } };s: { r: { k: 5 } };s: { r: { j: 1 } }"]),
            ("file 3021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { k: n } };s: { r: { j: 1 } };s: { r: { k: 5 } }"]),
            ("file 3102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { k: 5 } };s: { r: { k: n } };s: { r: { j: 1 } }"]),
            ("file 3120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { k: 5 } };s: { r: { j: 1 } };s: { r: { k: n } }"]),
            ("file 3201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { j: 1 } };s: { r: { k: n } };s: { r: { k: 5 } }"]),
            ("file 3210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { j: 1 } };s: { r: { k: 5 } };s: { r: { k: n } }"]),
            ("each 0123", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: { k: n } }", "c:s: { r: { k: 5 } }", "c:s: { r: { j: 1 } }", "c:s: { r: c }"]),
            ("evolve 0123", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: { k: n } }", "e:s: { r: { k: 5 } }", "e:s: { r: { j: 1 } }", "c:s: { r: c }"]),
            ("each 3210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: c }", "c:s: { r: { j: 1 } }", "c:s: { r: { k: 5 } }", "c:s: { r: { k: n } }"]),
            ("evolve 3210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: c }", "e:s: { r: { j: 1 } }", "e:s: { r: { k: 5 } }", "c:s: { r: { k: n } }"]),
        ]),
        ("4 a sibling written apart", "_.s.r", "{ b: 2 k: 1 m: 7 }", 0, vec![
            ("file 0123", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { n: 7 };s: { r: { m: n } };s: { r: { k: 1 } };s: { r: c }"]),
            ("file 0132", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { n: 7 };s: { r: { m: n } };s: { r: c };s: { r: { k: 1 } }"]),
            ("file 0213", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { n: 7 };s: { r: { k: 1 } };s: { r: { m: n } };s: { r: c }"]),
            ("file 0231", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { n: 7 };s: { r: { k: 1 } };s: { r: c };s: { r: { m: n } }"]),
            ("file 0312", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { n: 7 };s: { r: c };s: { r: { m: n } };s: { r: { k: 1 } }"]),
            ("file 0321", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { n: 7 };s: { r: c };s: { r: { k: 1 } };s: { r: { m: n } }"]),
            ("file 1023", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { n: 7 };s: { r: { k: 1 } };s: { r: c }"]),
            ("file 1032", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { n: 7 };s: { r: c };s: { r: { k: 1 } }"]),
            ("file 1203", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: { k: 1 } };s: { n: 7 };s: { r: c }"]),
            ("file 1230", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: { k: 1 } };s: { r: c };s: { n: 7 }"]),
            ("file 1302", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: c };s: { n: 7 };s: { r: { k: 1 } }"]),
            ("file 1320", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: c };s: { r: { k: 1 } };s: { n: 7 }"]),
            ("file 2013", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { n: 7 };s: { r: { m: n } };s: { r: c }"]),
            ("file 2031", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { n: 7 };s: { r: c };s: { r: { m: n } }"]),
            ("file 2103", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: { m: n } };s: { n: 7 };s: { r: c }"]),
            ("file 2130", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: { m: n } };s: { r: c };s: { n: 7 }"]),
            ("file 2301", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: c };s: { n: 7 };s: { r: { m: n } }"]),
            ("file 2310", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: c };s: { r: { m: n } };s: { n: 7 }"]),
            ("file 3012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { n: 7 };s: { r: { m: n } };s: { r: { k: 1 } }"]),
            ("file 3021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { n: 7 };s: { r: { k: 1 } };s: { r: { m: n } }"]),
            ("file 3102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { m: n } };s: { n: 7 };s: { r: { k: 1 } }"]),
            ("file 3120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { m: n } };s: { r: { k: 1 } };s: { n: 7 }"]),
            ("file 3201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { k: 1 } };s: { n: 7 };s: { r: { m: n } }"]),
            ("file 3210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { k: 1 } };s: { r: { m: n } };s: { n: 7 }"]),
            ("each 0123", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { n: 7 }", "c:s: { r: { m: n } }", "c:s: { r: { k: 1 } }", "c:s: { r: c }"]),
            ("evolve 0123", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { n: 7 }", "e:s: { r: { m: n } }", "e:s: { r: { k: 1 } }", "c:s: { r: c }"]),
            ("each 3210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: c }", "c:s: { r: { k: 1 } }", "c:s: { r: { m: n } }", "c:s: { n: 7 }"]),
            ("evolve 3210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: c }", "e:s: { r: { k: 1 } }", "e:s: { r: { m: n } }", "c:s: { n: 7 }"]),
        ]),
        ("4 kept syntax reads a parent sibling", "_.s.r", "{ k: 1 m: 7 z: 1 }", 0, vec![
            ("file 0123", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { n: 7 };s: { r: { k: 1 } };s: { r: (x -> { z: x }) 1 };s: { r: { m: n } }"]),
            ("file 0132", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { n: 7 };s: { r: { k: 1 } };s: { r: { m: n } };s: { r: (x -> { z: x }) 1 }"]),
            ("file 0213", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { n: 7 };s: { r: (x -> { z: x }) 1 };s: { r: { k: 1 } };s: { r: { m: n } }"]),
            ("file 0231", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { n: 7 };s: { r: (x -> { z: x }) 1 };s: { r: { m: n } };s: { r: { k: 1 } }"]),
            ("file 0312", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { n: 7 };s: { r: { m: n } };s: { r: { k: 1 } };s: { r: (x -> { z: x }) 1 }"]),
            ("file 0321", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { n: 7 };s: { r: { m: n } };s: { r: (x -> { z: x }) 1 };s: { r: { k: 1 } }"]),
            ("file 1023", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { n: 7 };s: { r: (x -> { z: x }) 1 };s: { r: { m: n } }"]),
            ("file 1032", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { n: 7 };s: { r: { m: n } };s: { r: (x -> { z: x }) 1 }"]),
            ("file 1203", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: (x -> { z: x }) 1 };s: { n: 7 };s: { r: { m: n } }"]),
            ("file 1230", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: (x -> { z: x }) 1 };s: { r: { m: n } };s: { n: 7 }"]),
            ("file 1302", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: { m: n } };s: { n: 7 };s: { r: (x -> { z: x }) 1 }"]),
            ("file 1320", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: { m: n } };s: { r: (x -> { z: x }) 1 };s: { n: 7 }"]),
            ("file 2013", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: x }) 1 };s: { n: 7 };s: { r: { k: 1 } };s: { r: { m: n } }"]),
            ("file 2031", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: x }) 1 };s: { n: 7 };s: { r: { m: n } };s: { r: { k: 1 } }"]),
            ("file 2103", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: x }) 1 };s: { r: { k: 1 } };s: { n: 7 };s: { r: { m: n } }"]),
            ("file 2130", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: x }) 1 };s: { r: { k: 1 } };s: { r: { m: n } };s: { n: 7 }"]),
            ("file 2301", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: x }) 1 };s: { r: { m: n } };s: { n: 7 };s: { r: { k: 1 } }"]),
            ("file 2310", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: x }) 1 };s: { r: { m: n } };s: { r: { k: 1 } };s: { n: 7 }"]),
            ("file 3012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { n: 7 };s: { r: { k: 1 } };s: { r: (x -> { z: x }) 1 }"]),
            ("file 3021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { n: 7 };s: { r: (x -> { z: x }) 1 };s: { r: { k: 1 } }"]),
            ("file 3102", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: { k: 1 } };s: { n: 7 };s: { r: (x -> { z: x }) 1 }"]),
            ("file 3120", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: { k: 1 } };s: { r: (x -> { z: x }) 1 };s: { n: 7 }"]),
            ("file 3201", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: (x -> { z: x }) 1 };s: { n: 7 };s: { r: { k: 1 } }"]),
            ("file 3210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: (x -> { z: x }) 1 };s: { r: { k: 1 } };s: { n: 7 }"]),
            ("each 0123", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { n: 7 }", "c:s: { r: { k: 1 } }", "c:s: { r: (x -> { z: x }) 1 }", "c:s: { r: { m: n } }"]),
            ("evolve 0123", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { n: 7 }", "e:s: { r: { k: 1 } }", "e:s: { r: (x -> { z: x }) 1 }", "c:s: { r: { m: n } }"]),
            ("each 3210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: { m: n } }", "c:s: { r: (x -> { z: x }) 1 }", "c:s: { r: { k: 1 } }", "c:s: { n: 7 }"]),
            ("evolve 3210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: { m: n } }", "e:s: { r: (x -> { z: x }) 1 }", "e:s: { r: { k: 1 } }", "c:s: { n: 7 }"]),
        ]),
        ("5 mixed", "_.s.r", "{ b: 2 k: 1 m: 5 q: 3 z: 1 }", 0, vec![
            ("file 01234", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: { m: n } };s: { r: c };s: { r: (x -> { z: x }) 1 };s.r.q: 3"]),
            ("file 01432", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: { m: n } };s.r.q: 3;s: { r: (x -> { z: x }) 1 };s: { r: c }"]),
            ("file 02413", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: c };s.r.q: 3;s: { r: { m: n } };s: { r: (x -> { z: x }) 1 }"]),
            ("file 03241", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s: { r: (x -> { z: x }) 1 };s: { r: c };s.r.q: 3;s: { r: { m: n } }"]),
            ("file 04213", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { k: 1 } };s.r.q: 3;s: { r: c };s: { r: { m: n } };s: { r: (x -> { z: x }) 1 }"]),
            ("file 10243", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: { k: 1 } };s: { r: c };s.r.q: 3;s: { r: (x -> { z: x }) 1 }"]),
            ("file 12034", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: c };s: { r: { k: 1 } };s: { r: (x -> { z: x }) 1 };s.r.q: 3"]),
            ("file 12430", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: c };s.r.q: 3;s: { r: (x -> { z: x }) 1 };s: { r: { k: 1 } }"]),
            ("file 13402", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s: { r: (x -> { z: x }) 1 };s.r.q: 3;s: { r: { k: 1 } };s: { r: c }"]),
            ("file 14230", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: { m: n } };s.r.q: 3;s: { r: c };s: { r: (x -> { z: x }) 1 };s: { r: { k: 1 } }"]),
            ("file 20314", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { k: 1 } };s: { r: (x -> { z: x }) 1 };s: { r: { m: n } };s.r.q: 3"]),
            ("file 21043", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: { m: n } };s: { r: { k: 1 } };s.r.q: 3;s: { r: (x -> { z: x }) 1 }"]),
            ("file 23014", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: (x -> { z: x }) 1 };s: { r: { k: 1 } };s: { r: { m: n } };s.r.q: 3"]),
            ("file 23410", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s: { r: (x -> { z: x }) 1 };s.r.q: 3;s: { r: { m: n } };s: { r: { k: 1 } }"]),
            ("file 24301", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: c };s.r.q: 3;s: { r: (x -> { z: x }) 1 };s: { r: { k: 1 } };s: { r: { m: n } }"]),
            ("file 30241", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: x }) 1 };s: { r: { k: 1 } };s: { r: c };s.r.q: 3;s: { r: { m: n } }"]),
            ("file 31204", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: x }) 1 };s: { r: { m: n } };s: { r: c };s: { r: { k: 1 } };s.r.q: 3"]),
            ("file 32041", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: x }) 1 };s: { r: c };s: { r: { k: 1 } };s.r.q: 3;s: { r: { m: n } }"]),
            ("file 34012", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: x }) 1 };s.r.q: 3;s: { r: { k: 1 } };s: { r: { m: n } };s: { r: c }"]),
            ("file 34210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s: { r: (x -> { z: x }) 1 };s.r.q: 3;s: { r: c };s: { r: { m: n } };s: { r: { k: 1 } }"]),
            ("file 40312", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s.r.q: 3;s: { r: { k: 1 } };s: { r: (x -> { z: x }) 1 };s: { r: { m: n } };s: { r: c }"]),
            ("file 41230", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s.r.q: 3;s: { r: { m: n } };s: { r: c };s: { r: (x -> { z: x }) 1 };s: { r: { k: 1 } }"]),
            ("file 42103", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s.r.q: 3;s: { r: c };s: { r: { m: n } };s: { r: { k: 1 } };s: { r: (x -> { z: x }) 1 }"]),
            ("file 43021", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });s.r.q: 3;s: { r: (x -> { z: x }) 1 };s: { r: { k: 1 } };s: { r: c };s: { r: { m: n } }"]),
            ("each 01234", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s: { r: { k: 1 } }", "c:s: { r: { m: n } }", "c:s: { r: c }", "c:s: { r: (x -> { z: x }) 1 }", "c:s.r.q: 3"]),
            ("evolve 01234", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s: { r: { k: 1 } }", "e:s: { r: { m: n } }", "e:s: { r: c }", "e:s: { r: (x -> { z: x }) 1 }", "c:s.r.q: 3"]),
            ("each 43210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "c:s.r.q: 3", "c:s: { r: (x -> { z: x }) 1 }", "c:s: { r: c }", "c:s: { r: { m: n } }", "c:s: { r: { k: 1 } }"]),
            ("evolve 43210", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x })", "e:s.r.q: 3", "e:s: { r: (x -> { z: x }) 1 }", "e:s: { r: c }", "e:s: { r: { m: n } }", "c:s: { r: { k: 1 } }"]),
        ]),
    ]
}

fn one_amp() -> Vec<Case> {
    vec![
        ("& lit,reader", "_.q", "{ b: 1 m: 1 }", 0, vec![
            ("prog0", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });q: { b: 1 } & { m: b }"]),
            ("prog1", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });q: { b: 1 };q: { m: b }"]),
            ("prog2", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });q: { b: 1 }", "c:q: { m: b }"]),
        ]),
        ("& path,lit", "_.r", "{ b: 2 k: 1 }", 0, vec![
            ("prog0", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: c & { k: 1 }"]),
            ("prog1", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: c;r: { k: 1 }"]),
            ("prog2", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: { k: 1 }", "c:r: c"]),
        ]),
        ("& three", "_.r", "{ b: 2 k: 1 m: 5 }", 0, vec![
            ("prog0", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: c & { k: 1 } & { m: n }"]),
            ("prog1", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: { m: n } & c & { k: 1 }"]),
            ("prog2", vec!["c:n: 5;c: { b: 2 };f: (x -> { z: x });r: c;r: { k: 1 };r: { m: n }"]),
        ]),
    ]
}

fn again() -> Vec<Case> {
    vec![
        ("again app,path", "_.r.z 2", "3", 0, vec![
            ("prog0", vec!["c:n: 5;c: { b: 2 };r: c;r: (x -> { z: (y -> x + y) }) 1"]),
            ("prog1", vec!["c:n: 5;c: { b: 2 };r: c;r: (x -> { z: (y -> x + y) }) 1", "c:n: 5;c: { b: 2 };r: c;r: (x -> { z: (y -> x + y) }) 1"]),
            ("prog2", vec!["c:n: 5;c: { b: 2 };r: c;r: (x -> { z: (y -> x + y) }) 1", "e:n: 5;c: { b: 2 };r: c;r: (x -> { z: (y -> x + y) }) 1", "c:n: 5;c: { b: 2 };r: c;r: (x -> { z: (y -> x + y) }) 1"]),
        ]),
        ("again lit,reader,path", "_.s.r", "{ b: 2 k: 1 m: 5 }", 0, vec![
            ("prog0", vec!["c:n: 5;c: { b: 2 };s: { r: { k: 1 } };s: { r: { m: n } };s: { r: c }"]),
            ("prog1", vec!["c:n: 5;c: { b: 2 };s: { r: { k: 1 } };s: { r: { m: n } };s: { r: c }", "c:n: 5;c: { b: 2 };s: { r: { k: 1 } };s: { r: { m: n } };s: { r: c }"]),
        ]),
        ("again app with a key of the path", "_.r.b", "2", 0, vec![
            ("prog0", vec!["c:n: 5;c: { b: 2 };r: c;r: (x -> { z: (y -> x + y), b: 2 }) 1"]),
            ("prog1", vec!["c:n: 5;c: { b: 2 };r: c;r: (x -> { z: (y -> x + y), b: 2 }) 1", "c:n: 5;c: { b: 2 };r: c;r: (x -> { z: (y -> x + y), b: 2 }) 1"]),
        ]),
        ("again a spread of an application", "_.r.z 2", "3", 0, vec![
            ("prog0", vec!["c:n: 5;c: { b: 2 };r: c;r: { a: 1, ...((x -> { z: (y -> x + y) }) 1) }"]),
            ("prog1", vec!["c:n: 5;c: { b: 2 };r: c;r: { a: 1, ...((x -> { z: (y -> x + y) }) 1) }", "c:n: 5;c: { b: 2 };r: c;r: { a: 1, ...((x -> { z: (y -> x + y) }) 1) }"]),
            ("prog2", vec!["c:n: 5;c: { b: 2 };r: c;r: { a: 1, ...((x -> { z: (y -> x + y) }) 1) }", "e:n: 5;c: { b: 2 };r: c;r: { a: 1, ...((x -> { z: (y -> x + y) }) 1) }", "c:n: 5;c: { b: 2 };r: c;r: { a: 1, ...((x -> { z: (y -> x + y) }) 1) }"]),
        ]),
    ]
}

/// Each schedule of each shape: every step rc 0, the reading wanted, the
/// bytes wanted, and one root for all the schedules of the shape.
fn run_cases(tag: &str, cases: Vec<Case>, again: bool) {
    let mut bad = Vec::new();
    let mut n = 0;
    for (i, (label, q, want, bytes, scheds)) in cases.into_iter().enumerate() {
        let mut root0: Option<(String, String)> = None;
        for (j, (sname, steps)) in scheds.iter().enumerate() {
            let w = Ws::new(&format!("{tag}-{i}-{j}"));
            let rcs = w.steps(steps);
            // Written again, a commit with nothing new answers rc 1 (`already in
            // HEAD`, `Nothing to commit`): the first step rc 0, no new commit after.
            let fine = if again {
                rcs.split(' ').next().is_some_and(all_ok)
                    && rcs.split(' ').skip(1).all(|s| s.chars().filter(|c| c.is_ascii_digit()).all(|c| c == '0' || c == '1'))
                    && (j == 0 || rcs.split(' ').skip(1).all(|s| !s.ends_with("c0")))
            } else {
                all_ok(&rcs)
            };
            check(&mut bad, &format!("{label}: {sname}: steps"), if fine { "ok".into() } else { rcs }, "ok");
            check(&mut bad, &format!("{label}: {sname}: {q}"), w.read(q), want);
            check(&mut bad, &format!("{label}: {sname}: bytes"), w.bytes().to_string(), &bytes.to_string());
            let root = w.root_tail();
            match &root0 {
                None => root0 = Some((sname.to_string(), root)),
                Some((s0, r0)) => check(&mut bad, &format!("{label}: {sname}: root (as {s0})"), root, r0),
            }
            n += 4;
        }
    }
    report(bad, n);
}

// r1: two or three writes to one field, every order in one file, two orders
// committed one by one, two orders evolved then committed once.
#[test]
fn r1_two_or_three_writes_to_a_field_one_root() {
    run_cases("r1", few(), false);
}

// r2: four or five writes (five: every fifth order of 120).
#[test]
fn r2_four_or_five_writes_to_a_field_one_root() {
    run_cases("r2", many(), false);
}

// r3: writes met as one `&` expression and the same writes apart (I-334).
#[test]
fn r3_one_amp_and_the_writes_apart_one_root() {
    run_cases("r3", one_amp(), false);
}

// r4: the same file written again stores what it stored (the normal form of
// the stored form is itself), and makes no new commit.
#[test]
fn r4_written_again_the_root_stays() {
    run_cases("r4", again(), true);
}

const G: &str = "g: (s -> ~%Io./append_file (\"a.log\", s))";

// r5: what the normal form must not take away (each was broken by a step of
// the reference on the way): two applications written alike are two (Q-126
// clause 3), a reader stays a reader (a later write or a pin that makes it
// read ⊥ is refused, D132), a reader of an effect's answer keeps its mark.
#[test]
fn r5_what_the_normal_form_keeps() {
    let mut bad = Vec::new();
    let w = Ws::new("r5-amp-spread");
    let rcs = w.steps(&[&format!("c:{G};q: {{ ...{{ a: g \"x\" }} }} & {{ ...{{ a: g \"x\" }} }}")]);
    check(&mut bad, "one & of two spreads alike: steps", rcs, "e0c0");
    check(&mut bad, "one & of two spreads alike: bytes", w.bytes().to_string(), "2");
    let w = Ws::new("r5-sibling-spread");
    let rcs = w.steps(&[&format!("c:{G};q: {{ ...{{ a: g \"x\" }}, m: a }};q: {{ ...{{ a: g \"x\" }}, m: a }}")]);
    check(&mut bad, "a spread a sibling reads, twice: steps", rcs, "e0c0");
    check(&mut bad, "a spread a sibling reads, twice: bytes", w.bytes().to_string(), "2");
    check(&mut bad, "a spread a sibling reads, twice: _.q.m", w.read("_.q.m"), "#true ;; %effect: #io");
    let w = Ws::new("r5-method");
    let me = "q: { a: (f \"x\"), f: (s -> ~%Io./append_file (\"a.log\", s)) }";
    let rcs = w.steps(&[&format!("c:{me};{me}")]);
    check(&mut bad, "a method of its own record, twice: steps", rcs, "e0c0");
    check(&mut bad, "a method of its own record, twice: bytes", w.bytes().to_string(), "2");
    let w = Ws::new("r5-pin");
    let rcs = w.steps(&["c:h: { k: 5, r: k & 5 }", "p:h.k: 7", "P"]);
    check(&mut bad, "a pin that makes a reader read ⊥: steps", rcs, "e0c0 p1 P1");
    check(&mut bad, "a pin that makes a reader read ⊥: _.h", w.read("_.h"), "{ k: 5 r: 5 }");
    let w = Ws::new("r5-late");
    let rcs = w.steps(&["c:h: { k: @int, r: k }", "c:h: { r: 6 }", "c:h: { k: 5 }"]);
    check(&mut bad, "a later write that makes a reader read ⊥: steps", rcs, "e0c0 e0c0 e1c1");
    check(&mut bad, "a later write that makes a reader read ⊥: _.h.r", w.read("_.h.r"), "6");
    report(bad, 13);
}
