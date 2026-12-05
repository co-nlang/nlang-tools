// Q-157 probe: a list sorts by its values (D136).
// Order: nlang-tools/docs/a_list_sorts_by_its_values_handover.md
// Queue: nlang-spec/meta/WORK_QUEUE.md — Q-157; Inbox I-097, I-096 (the
// /sort half); ruling D136; SPEC_09 §5.1.1 "什麼叫「依值的次序」".
//
// `~%List./sort`, `/sort_by`, `/max_by` and `/min_by` compare what each
// element (`/sort`) or key (the other three) reads as (G6). All numbers:
// by value, exactly (SYNTAX_02 §1, integers and floats together). All
// strings: by Unicode code point. A value that is neither (a tag, a
// boolean, a list), or numbers and strings together: ⊥ `#conflict`. One
// not yet a value (D119, D121: a record without `%val`): `_`. `/sort_by`'s
// callback is a key function, applied once per element; the sort is
// stable. `/max_by` and `/min_by` take the first of equal keys.
//
// v0.156.0: `/sort` orders by the printed text (`[10, 9, 100, 2]` gives
// `[10, 100, 2, 9]`, `[-1, -10, 2]` stays), tags and booleans by name;
// `/sort_by` takes only a pair comparator answering a negative or positive
// integer — a key function, a `<=>` comparator and a poset leave the list
// as it is; `/max_by` and `/min_by` skip a key that is not a number.
//
// r1 — /sort.   r2 — /sort_by.   r3 — /max_by, /min_by.
//
// Not here: how many times the key function is applied (no probe; the
// order says so); an empty list's `/max_by` (prints the builtin unapplied
// on both poles; I-349); a poset as the order (I-348); operands of the
// wrong type elsewhere (I-096); `<` and `>` (I-188).
//
// Every `oo` here runs under a 1 GB address-space cap and a 10 s kill.
//
// The delivery may NOT edit this file. `rustfmt` must not touch it.
#![allow(dead_code)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const KILL_AFTER: Duration = Duration::from_secs(10);

struct Ws {
    _scratch: nlang_interpreter::ScratchDir,
    root: PathBuf,
    ws: PathBuf,
}

impl Ws {
    fn new(tag: &str) -> Self {
        let scratch = nlang_interpreter::ScratchDir::new(&format!("list-order-{tag}"));
        let root = scratch.path().to_path_buf();
        let ws = root.join("ws");
        fs::create_dir_all(&ws).unwrap();
        Ws { _scratch: scratch, root, ws }
    }

    /// Run `oo` capped at 1 GB, killed after 10 s: the output, or what
    /// happened to the run.
    fn oo(&self, args: &[&str]) -> String {
        let mut child = Command::new("sh")
            .arg("-c")
            .arg("ulimit -v 1000000; exec \"$0\" \"$@\"")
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
        let start = Instant::now();
        loop {
            if child.try_wait().expect("wait").is_some() {
                break;
            }
            if start.elapsed() > KILL_AFTER {
                let _ = child.kill();
                let _ = child.wait();
                return "DID NOT RETURN".into();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let o = child.wait_with_output().expect("output");
        let text = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        if text.contains("panicked") {
            return "PANIC".into();
        }
        if text.contains("stack overflow") || text.contains("memory allocation") || (o.status.code() != Some(0) && text.trim().is_empty()) {
            return "CRASHED".into();
        }
        text.trim().to_string()
    }

    /// `oo eval`, the trailing effect note dropped, whitespace collapsed.
    fn eval(&self, e: &str) -> String {
        let s = self.oo(&["eval", e]);
        let s = match s.find(";; %effect") {
            Some(i) => s[..i].trim().to_string(),
            None => s,
        };
        s.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

/// (label, expression, the reading wanted). A label ending "(as v0.156.0)"
/// is a control: v0.156.0 already reads it so.
type Case = (&'static str, &'static str, &'static str);

fn run(tag: &str, cases: &[Case]) {
    let ws = Ws::new(tag);
    let mut bad = Vec::new();
    for (label, e, want) in cases {
        let got = ws.eval(e);
        if got != *want {
            bad.push(format!("  {label}\n    {e}\n    want {want}\n    got  {}", got.chars().take(200).collect::<String>()));
        }
    }
    assert!(bad.is_empty(), "{} of {} wrong:\n{}", bad.len(), cases.len(), bad.join("\n"));
}

// r1: /sort: by the values' order.
const SORT: &[Case] = &[
    (r#"numbers by value"#, r#"~%List./sort ([10, 9, 100, 2])"#, r#"[2, 9, 10, 100]"#),
    (r#"negative numbers"#, r#"~%List./sort ([-1, -10, 2])"#, r#"[-10, -1, 2]"#),
    (r#"integers and floats"#, r#"~%List./sort ([2.5, 10, 1])"#, r#"[1, 2.5, 10]"#),
    (r#"tags have no order"#, r#"~%List./sort ([#b, #a])"#, r#"_|_ ;; %cause: #conflict"#),
    (r#"booleans have no order"#, r#"~%List./sort ([#true, #false])"#, r#"_|_ ;; %cause: #conflict"#),
    (r#"lists have no order"#, r#"~%List./sort ([[2], [1]])"#, r#"_|_ ;; %cause: #conflict"#),
    (r#"a string and a number"#, r#"~%List./sort (["b", 1])"#, r#"_|_ ;; %cause: #conflict"#),
    (r#"a number and a tag"#, r#"~%List./sort ([1, #a])"#, r#"_|_ ;; %cause: #conflict"#),
    (r#"one tag"#, r#"~%List./sort ([#a])"#, r#"_|_ ;; %cause: #conflict"#),
    (r#"an element that is bottom"#, r#"~%List./sort ([1 / 0, 3])"#, r#"_|_ ;; %cause: #numerical_error ;; integer division by zero"#),
    (r#"exactly, past 2^53 (as v0.156.0)"#, r#"~%List./sort ([9007199254740993, 9007199254740992.0, 1])"#, r#"[1, 9007199254740992, 9007199254740993]"#),
    (r#"small numbers (as v0.156.0)"#, r#"~%List./sort ([3, 1, 2])"#, r#"[1, 2, 3]"#),
    (r#"strings by code point (as v0.156.0)"#, r#"~%List./sort (["b", "B", "é", "a"])"#, r#"["B", "a", "b", "é"]"#),
    (r#"empty (as v0.156.0)"#, r#"~%List./sort ([])"#, r#"[]"#),
    (r#"records not yet values (as v0.156.0)"#, r#"~%List./sort ([{ a: 2 }, { a: 1 }])"#, r#"_"#),
];

// r2: /sort_by: a key function, keys in the values' order.
const SORT_BY: &[Case] = &[
    (r#"identity key"#, r#"~%List./sort_by ((x -> x), [3, 1, 2])"#, r#"[1, 2, 3]"#),
    (r#"negated key"#, r#"~%List./sort_by ((x -> 0 - x), [3, 1, 2])"#, r#"[3, 2, 1]"#),
    (r#"a field as the key"#, r#"~%List./sort_by ((x -> x.k), [{ k: 2 }, { k: 1 }])"#, r#"[{ k: 1 }, { k: 2 }]"#),
    (r#"string keys"#, r#"~%List./sort_by ((x -> x.n), [{ n: "b" }, { n: "a" }])"#, r#"[{ n: "a" }, { n: "b" }]"#),
    (r#"number keys by value"#, r#"~%List./sort_by ((x -> x), [10, 9, 100, 2])"#, r#"[2, 9, 10, 100]"#),
    (r#"equal keys keep their order"#, r#"~%List./sort_by ((x -> x.k), [{ k: 1, n: "a" }, { k: 0, n: "b" }, { k: 1, n: "c" }])"#, r#"[{ k: 0 n: "b" }, { k: 1 n: "a" }, { k: 1 n: "c" }]"#),
    (r#"equal keys keep their order, thirty"#, r#"~%List./sort_by ((x -> x.k), [{ k: 0, n: 0 }, { k: 1, n: 1 }, { k: 0, n: 2 }, { k: 1, n: 3 }, { k: 0, n: 4 }, { k: 1, n: 5 }, { k: 0, n: 6 }, { k: 1, n: 7 }, { k: 0, n: 8 }, { k: 1, n: 9 }, { k: 0, n: 10 }, { k: 1, n: 11 }, { k: 0, n: 12 }, { k: 1, n: 13 }, { k: 0, n: 14 }, { k: 1, n: 15 }, { k: 0, n: 16 }, { k: 1, n: 17 }, { k: 0, n: 18 }, { k: 1, n: 19 }, { k: 0, n: 20 }, { k: 1, n: 21 }, { k: 0, n: 22 }, { k: 1, n: 23 }, { k: 0, n: 24 }, { k: 1, n: 25 }, { k: 0, n: 26 }, { k: 1, n: 27 }, { k: 0, n: 28 }, { k: 1, n: 29 }])"#, r#"[{ k: 0 n: 0 }, { k: 0 n: 2 }, { k: 0 n: 4 }, { k: 0 n: 6 }, { k: 0 n: 8 }, { k: 0 n: 10 }, { k: 0 n: 12 }, { k: 0 n: 14 }, { k: 0 n: 16 }, { k: 0 n: 18 }, { k: 0 n: 20 }, { k: 0 n: 22 }, { k: 0 n: 24 }, { k: 0 n: 26 }, { k: 0 n: 28 }, { k: 1 n: 1 }, { k: 1 n: 3 }, { k: 1 n: 5 }, { k: 1 n: 7 }, { k: 1 n: 9 }, { k: 1 n: 11 }, { k: 1 n: 13 }, { k: 1 n: 15 }, { k: 1 n: 17 }, { k: 1 n: 19 }, { k: 1 n: 21 }, { k: 1 n: 23 }, { k: 1 n: 25 }, { k: 1 n: 27 }, { k: 1 n: 29 }]"#),
    (r#"keys a string and a number"#, r#"~%List./sort_by ((x -> x), ["b", 1])"#, r#"_|_ ;; %cause: #conflict"#),
    (r#"tag keys"#, r#"~%List./sort_by ((x -> x), [#b, #a])"#, r#"_|_ ;; %cause: #conflict"#),
    (r#"a key that is bottom"#, r#"~%List./sort_by ((x -> x / 0), [1, 2])"#, r#"_|_ ;; %cause: #numerical_error ;; integer division by zero"#),
    (r#"a poset is not a key function"#, r#"~%List./sort_by (#{ #high < #mid < #low }, [#low, #high, #mid])"#, r#"_|_ ;; %cause: #conflict"#),
    (r#"a pair comparator is not a key function"#, r#"~%List./sort_by ((p -> p.0 - p.1), [3, 1, 2])"#, r#"_"#),
    (r#"empty (as v0.156.0)"#, r#"~%List./sort_by ((x -> x), [])"#, r#"[]"#),
];

// r3: /max_by, /min_by: the same order.
const MAX_MIN: &[Case] = &[
    (r#"max by string keys"#, r#"~%List./max_by ((x -> x), ["a", "c", "b"])"#, r#""c""#),
    (r#"min by string keys"#, r#"~%List./min_by ((x -> x), ["b", "a", "c"])"#, r#""a""#),
    (r#"max, keys a string and a number"#, r#"~%List./max_by ((x -> x), ["b", 1])"#, r#"_|_ ;; %cause: #conflict"#),
    (r#"min, tag keys"#, r#"~%List./min_by ((x -> x), [#b, #a])"#, r#"_|_ ;; %cause: #conflict"#),
    (r#"max, a key that is bottom"#, r#"~%List./max_by ((x -> x / 0), [1, 2])"#, r#"_|_ ;; %cause: #numerical_error ;; integer division by zero"#),
    (r#"max, a number and a tag"#, r#"~%List./max_by ((x -> x), [1, #a, 3])"#, r#"_|_ ;; %cause: #conflict"#),
    (r#"max by number keys (as v0.156.0)"#, r#"~%List./max_by ((x -> x.k), [{ k: 1 }, { k: 3 }, { k: 2 }])"#, r#"{ k: 3 }"#),
    (r#"min by number keys (as v0.156.0)"#, r#"~%List./min_by ((x -> x.k), [{ k: 2 }, { k: 1 }, { k: 3 }])"#, r#"{ k: 1 }"#),
    (r#"max, exactly past 2^53 (as v0.156.0)"#, r#"~%List./max_by ((x -> x), [9007199254740992.0, 9007199254740993])"#, r#"9007199254740993"#),
    (r#"max, ties the first (as v0.156.0)"#, r#"~%List./max_by ((x -> x.k), [{ k: 1, n: "a" }, { k: 1, n: "b" }])"#, r#"{ k: 1 n: "a" }"#),
];

#[test]
fn r1_sort_orders_a_list_by_its_values() {
    run("r1", SORT);
}

#[test]
fn r2_sort_by_takes_a_key_function() {
    run("r2", SORT_BY);
}

#[test]
fn r3_max_by_and_min_by_use_the_same_order() {
    run("r3", MAX_MIN);
}
