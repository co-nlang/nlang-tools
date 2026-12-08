// Q-163 probe: a random draw lies in [0, 1). `~%Math./random ()` answers a
// number at least 0 and below 1; two draws are two values; the answer's
// fraction is exact in the address's 64 fraction bits, so two different
// answers do not share an address.
//
// SPEC_09 §5 (`/random`, lines 290 and 349): "[#nondet] 產生 [0, 1) 之間的隨機
// 特徵值" — a random value in [0, 1). REAL_03 §6.1: a float's address holds
// its fraction as an unsigned 64-bit number; §6.7 forbids a lossy identity
// encoding (I-205: a fraction below 2^-64 is lost).
//
// v0.162.0 (Inbox I-336; the same since the genesis commit): the answer is a
// u64 modulo 1000 — an integer 0 to 999. 2000 draws hold about 866 values;
// a probe that needs two draws to differ fails about once in a thousand
// runs (it did in the Q-148 and Q-161 acceptances).
//
// r1 — the range: 6000 draws (30 evaluations of 200) are numbers in [0, 1),
//      each marked #nondet, all different; each quarter of [0, 1) holds
//      between 15% and 35% of them.
// r2 — the address: every draw times 2^64 is a whole number (its fraction
//      fits REAL_03 §6.1's 64 bits).
// r3 — a stored answer: one field is one value (SPEC_10 §2.3.1 "一次觀測裡一個名字是一個值": `a = a` is
//      #true, read twice alike, a list of it twice alike, a sibling `q.a + 0`
//      equal); the printed answer written back is `==` to it and meets it;
//      arithmetic and `/floor` on it read as on the number printed.
// r4 — two draws: two records each with its own draw hold two values; a
//      list of two draws holds two values; `%effect` reads #nondet;
//      float literals and integer arithmetic stay as they were.
//
// Not here: `1.0` printing as `1` and `1 & 1.0` conflicting (I-089); `=`
// counting the effect mark, so a stored answer is not `=` to its printed
// literal (I-069); what n/'s float is (O88, I-205).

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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("random-{tag}"));
        let root = scratch.path().to_path_buf();
        let ws = root.join("ws");
        fs::create_dir_all(&ws).unwrap();
        Ws { _scratch: scratch, root, ws }
    }

    /// Run `oo` capped at 3 GB, killed after 60 s: (output, rc). The output
    /// goes to a file, not a pipe.
    fn oo(&self, args: &[&str]) -> (String, i32) {
        let out_path = self.root.join("out.txt");
        let out = fs::File::create(&out_path).expect("output file");
        let err = out.try_clone().expect("output file");
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg("ulimit -v 3000000; exec \"$0\" \"$@\"")
            .arg(env!("CARGO_BIN_EXE_oo"))
            .args(args)
            .current_dir(&self.ws)
            .env("OO_IDENTITY", self.root.join("identity"))
            .env("OO_NODE_HOME", self.root.join("node-home"))
            .env_remove("OO_Q117_SHADOW")
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err));
        let mut child = cmd.spawn().expect("oo runs");
        let start = Instant::now();
        loop {
            if child.try_wait().expect("wait").is_some() {
                break;
            }
            if start.elapsed() > Duration::from_secs(60) {
                let _ = child.kill();
                let _ = child.wait();
                return ("DID NOT RETURN".into(), -1);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let status = child.wait().expect("wait");
        let text = String::from_utf8_lossy(&fs::read(&out_path).unwrap_or_default()).to_string();
        let rc = status.code().unwrap_or(-1);
        if text.contains("panicked") {
            return ("PANIC".into(), rc);
        }
        if text.contains("stack overflow") || text.contains("memory allocation") || (rc != 0 && text.trim().is_empty()) {
            return ("CRASHED".into(), rc);
        }
        (text, rc)
    }

    fn read(&self, q: &str) -> String {
        squash(&self.oo(&["eval", "--", q]).0)
    }

    /// The source evolved and committed: "e<rc>/c<rc>".
    fn write(&self, name: &str, src: &str) -> String {
        fs::write(self.ws.join(name), format!("{src}\n")).unwrap();
        let (_, er) = self.oo(&["evolve", name]);
        let (_, cr) = self.oo(&["commit", "-m", "c"]);
        format!("e{er}/c{cr}")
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

fn report(bad: Vec<String>, of: usize) {
    assert!(bad.is_empty(), "{} of {} wrong:\n{}", bad.len(), of, bad.join("\n"));
}

const R: &str = "~%Math./random ()";
const MARK: &str = ";; %effect: #nondet";

/// A reading "<number> ;; %effect: #nondet": the number's text, if the mark is
/// there and nothing else is.
fn drawn(item: &str) -> Option<&str> {
    let item = item.trim();
    let (num, mark) = item.split_once(";;")?;
    if format!(";;{mark}").trim() != MARK {
        return None;
    }
    Some(num.trim())
}

/// `n` draws in one evaluation, as the texts printed (None where an item is
/// not a marked number).
fn draws(ws: &Ws, n: usize) -> Vec<Option<String>> {
    let out = ws.read(&format!("[{}]", vec![R; n].join(", ")));
    let inner = out.trim().strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or("");
    inner.split(", ").map(|i| drawn(i).map(|s| s.to_string())).collect()
}

fn many(ws: &Ws) -> Vec<Option<String>> {
    let mut all = Vec::new();
    for _ in 0..30 {
        all.extend(draws(ws, 200));
    }
    all
}

#[test]
fn r1_a_draw_lies_in_zero_to_one() {
    let ws = Ws::new("r1");
    let all = many(&ws);
    let mut bad = Vec::new();
    check(&mut bad, "6000 draws: items read", all.len().to_string(), "6000");
    let marked: Vec<&String> = all.iter().flatten().collect();
    check(&mut bad, "6000 draws: each a number marked #nondet", marked.len().to_string(), all.len().to_string().as_str());
    let nums: Vec<f64> = marked.iter().filter_map(|s| s.parse::<f64>().ok()).collect();
    check(&mut bad, "6000 draws: each parses as a number", nums.len().to_string(), marked.len().to_string().as_str());
    let out: Vec<&&String> = marked.iter().filter(|s| s.parse::<f64>().map(|x| !(0.0..1.0).contains(&x)).unwrap_or(true)).collect();
    check(
        &mut bad,
        "6000 draws: outside [0, 1) (first five)",
        format!("{} {:?}", out.len(), out.iter().take(5).collect::<Vec<_>>()),
        "0 []",
    );
    let mut seen = std::collections::HashSet::new();
    let dup = marked.iter().filter(|s| !seen.insert(s.as_str())).count();
    check(&mut bad, "6000 draws: two alike", dup.to_string(), "0");
    for q in 0..4 {
        let (lo, hi) = (q as f64 / 4.0, (q + 1) as f64 / 4.0);
        let k = nums.iter().filter(|x| **x >= lo && **x < hi).count();
        let share = k * 100 / nums.len().max(1);
        check(
            &mut bad,
            &format!("6000 draws: quarter [{lo}, {hi}) holds 15%-35% (holds {k})"),
            ((15..=35).contains(&share)).to_string(),
            "true",
        );
    }
    report(bad, 8);
}

#[test]
fn r2_a_draw_is_exact_in_its_address() {
    let ws = Ws::new("r2");
    let all = many(&ws);
    let mut bad = Vec::new();
    let nums: Vec<f64> = all.iter().flatten().filter_map(|s| s.parse::<f64>().ok()).collect();
    check(&mut bad, "6000 draws read as numbers", nums.len().to_string(), "6000");
    let two64 = 18_446_744_073_709_551_616.0_f64;
    let lost: Vec<f64> = nums.iter().copied().filter(|x| (x * two64).fract() != 0.0).collect();
    check(
        &mut bad,
        "6000 draws: fraction not whole in 64 bits (first five)",
        format!("{} {:?}", lost.len(), lost.iter().take(5).collect::<Vec<_>>()),
        "0 []",
    );
    // The printed text reads back as the same double (the printed answer is the answer).
    let back = all.iter().flatten().filter(|s| s.parse::<f64>().map(|x| format!("{x}") != **s && format!("{x:?}") != **s).unwrap_or(true)).count();
    check(&mut bad, "6000 draws: printed text is not the double's own text", back.to_string(), "0");
    report(bad, 3);
}

#[test]
fn r3_a_stored_answer_is_one_value_in_zero_to_one() {
    let ws = Ws::new("r3");
    let mut bad = Vec::new();
    check(&mut bad, "q: { a: random, b: [a, a], e: a = a }, k: q.a + 0", ws.write("f.n", &format!("q: {{ a: {R}, b: [a, a], e: a = a }}\nk: q.a + 0")), "e0/c0");
    let a = ws.read("_.q.a");
    let p = drawn(&a).unwrap_or("NOT A MARKED NUMBER").to_string();
    let x = p.parse::<f64>().unwrap_or(-1.0);
    check(&mut bad, &format!("_.q.a ({a}) in [0, 1)"), (0.0..1.0).contains(&x).to_string(), "true");
    check(&mut bad, "_.q.a read again", ws.read("_.q.a"), &a);
    check(&mut bad, "_.q.b", ws.read("_.q.b"), &format!("[{p} {MARK}, {p} {MARK}]"));
    check(&mut bad, "_.q.e", ws.read("_.q.e"), &format!("#true {MARK}"));
    check(&mut bad, "_.k == _.q.a", ws.read("_.k == _.q.a"), &format!("#true {MARK}"));
    check(&mut bad, "_.q.a == <printed>", ws.read(&format!("_.q.a == {p}")), &format!("#true {MARK}"));
    check(&mut bad, "_.q.a & <printed>", ws.read(&format!("_.q.a & {p}")), &format!("{p} {MARK}"));
    let six = (x * 6.0).floor() as i64;
    check(&mut bad, "/floor (_.q.a * 6)", ws.read("~%Math./floor (_.q.a * 6)"), &format!("{six} {MARK}"));
    check(&mut bad, "/floor (_.q.a * 6) in 0..5", (0..6).contains(&six).to_string(), "true");
    check(&mut bad, "_.q.a + 1 == <printed> + 1", ws.read(&format!("_.q.a + 1 == {p} + 1")), &format!("#true {MARK}"));
    report(bad, 11);
}

#[test]
fn r4_two_draws_are_two_values() {
    let ws = Ws::new("r4");
    let mut bad = Vec::new();
    check(&mut bad, "q: { a: random }, r: { a: random }", ws.write("f.n", &format!("q: {{ a: {R} }}\nr: {{ a: {R} }}")), "e0/c0");
    let (qa, ra) = (ws.read("_.q.a"), ws.read("_.r.a"));
    check(&mut bad, &format!("_.q.a ({qa}) != _.r.a ({ra})"), (qa != ra).to_string(), "true");
    check(&mut bad, "_.q.a == _.r.a", ws.read("_.q.a == _.r.a"), &format!("#false {MARK}"));
    for (k, (a, b)) in (0..20).map(|_| {
        let l = draws(&ws, 2);
        (l.first().cloned().flatten(), l.get(1).cloned().flatten())
    }).enumerate() {
        if a.is_none() || a == b {
            check(&mut bad, &format!("[random, random] #{k}"), format!("{a:?} {b:?}"), "two marked numbers, different");
        }
    }
    check(&mut bad, "<<random>>.%effect", ws.read(&format!("<<{R}>>.%effect")), "#nondet");
    check(&mut bad, "0.5 + 0.25", ws.read("0.5 + 0.25"), "0.75");
    check(&mut bad, "0.1 + 0.2", ws.read("0.1 + 0.2"), "0.30000000000000004");
    check(&mut bad, "7 * 6", ws.read("7 * 6"), "42");
    check(&mut bad, "/floor (0.7)", ws.read("~%Math./floor (0.7)"), "0");
    report(bad, 9);
}
