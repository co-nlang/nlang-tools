// Q-173 probe: a field met with nothing spends nothing. `x & _` is `x`: no
// subspace is intersected, so no merge is billed (ruling 2026-12-11, Q-173;
// REAL_01 §9.1 bills an orthogonal merge as "一次子空間的交集"; SPEC_08
// §3.1.1 bills a record's field alignment once). A field written on one side
// of a meet only meets `_` on the other.
//
// v0.172.0 (Inbox I-377, I-074): reading one path through a meet billed an
// orthogonal merge (5 MBU) for every field of the union, a field on one side
// only included, and stopped at the default fuel (10000). So a meet of two
// records with about two thousand fields between them read `#blur
// #fuel_exhausted` for whichever fields came last, by size and by order:
// `(r: 1000 fields) & (1000 other fields)` reads `_.o.a999` as the horizon
// and `_.o.a998` as `998`; `r & { a0: 0 }` over 4000 fields reads `_.o.a0`
// as the horizon, `{ a0: 0 } & r` reads it as `0`. The same fields written
// as one literal, or spread, read their values.
//
// r1 — a field on one side only, read by its path through a meet, reads its
//      value however many fields the other side has, in either order, in a
//      file and in place (`oo eval`), nested in a record, as three sides, with
//      fields written `k: _`, and through `|>` into a record literal.
// r2 — the other half: a meet of the same keys still pays for each (3000
//      keys read the horizon); a thousand applications still run out; the
//      depth horizon stands; conflicts are reported where they were; small
//      meets read and store what they did.
// r3 — roots: the r1 files keep the roots they stored.
//
// Not here: whether a path read through a meet of the same keys pays for the
// fields off its path (I-074); the cost of `|>` into a record literal (I-376);
// what a whole record observation of a large meet costs (SPEC_08 §3.1.1 and
// REAL_01 §9.1 bill a merge differently, I-074).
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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("meetnone-{tag}"));
        let root = scratch.path().to_path_buf();
        let ws = root.join("ws");
        fs::create_dir_all(&ws).unwrap();
        Ws { _scratch: scratch, root, ws }
    }

    /// Run `oo` capped at 3 GB, killed after 150 s: (output, rc).
    fn oo(&self, args: &[&str]) -> (String, i32) {
        let out_path = self.root.join("out.txt");
        let out = fs::File::create(&out_path).expect("output file");
        let err = out.try_clone().expect("output file");
        let mut child = Command::new("sh")
            .arg("-c")
            .arg("ulimit -v 3000000; exec \"$0\" \"$@\"")
            .arg(env!("CARGO_BIN_EXE_oo"))
            .args(args)
            .current_dir(&self.ws)
            .env("OO_IDENTITY", self.root.join("identity"))
            .env("OO_NODE_HOME", self.root.join("node-home"))
            .env_remove("OO_Q117_SHADOW")
            .env_remove("OO_Q170_SHADOW")
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err))
            .spawn()
            .expect("oo runs");
        let start = Instant::now();
        loop {
            if child.try_wait().expect("wait").is_some() {
                break;
            }
            if start.elapsed() > Duration::from_secs(150) {
                let _ = child.kill();
                let _ = child.wait();
                return ("DID NOT RETURN".into(), -1);
            }
            std::thread::sleep(Duration::from_millis(5));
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
        short(&squash(&self.oo(&["eval", "--", q]).0))
    }

    /// The file evolved, then committed: `e<rc>/c<rc>[what the commit said]`.
    fn write(&self, src: &str) -> String {
        fs::write(self.ws.join("f.n"), format!("{src}\n")).unwrap();
        let (eo, er) = self.oo(&["evolve", "f.n"]);
        if eo == "PANIC" {
            return "PANIC".into();
        }
        let (co, cr) = self.oo(&["commit", "-m", "c"]);
        if co == "PANIC" {
            return "PANIC".into();
        }
        let said = match co.find("Commit successful") {
            Some(i) => squash(&co[..i]),
            None => "no commit".into(),
        };
        format!("e{er}/c{cr}[{said}]")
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
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A horizon or a bottom reduced to its kind and cause; anything else cut to 60 bytes.
fn short(got: &str) -> String {
    for cause in ["#conflict", "#fuel_exhausted", "#max_depth_exceeded"] {
        if (got.starts_with("_|_") || got.starts_with("#blur")) && got.contains(cause) {
            return format!("{} {cause}", got.split_whitespace().next().unwrap_or(""));
        }
    }
    got.chars().take(60).collect()
}

fn print() -> bool {
    std::env::var_os("Q173_PRINT").is_some()
}

fn check(bad: &mut Vec<String>, label: &str, got: String, want: &str) {
    if got != want {
        bad.push(format!("{label}\n      got:  {got}\n      want: {want}"));
    }
}

fn report(bad: Vec<String>, of: usize) {
    assert!(bad.is_empty(), "{} of {} wrong:\n{}", bad.len(), of, bad.join("\n"));
}

const FUEL: &str = "#blur #fuel_exhausted";

fn fields(n: usize, p: &str, f: impl Fn(usize) -> String) -> String {
    (0..n).map(|i| format!("{p}{i}: {}", f(i))).collect::<Vec<_>>().join(", ")
}

/// `{ p0: 0, …, p{n-1}: n-1 }`
fn rec(n: usize, p: &str) -> String {
    format!("{{ {} }}", fields(n, p, |i| i.to_string()))
}

/// The r1 files: (label, source, [(path, reading)]).
fn r1_files() -> Vec<(&'static str, String, Vec<(String, String)>)> {
    let v = |p: &str, r: &str| (p.to_string(), r.to_string());
    vec![
        ("1000 & 1000 other keys", format!("r: {}\no: r & {}", rec(1000, "k"), rec(1000, "a")),
         vec![v("_.o.a999", "999"), v("_.o.a0", "0"), v("_.o.k999", "999")]),
        ("2000 & 2000 other keys", format!("r: {}\no: r & {}", rec(2000, "k"), rec(2000, "a")),
         vec![v("_.o.a1999", "1999"), v("_.o.k1999", "1999")]),
        ("4000 & one other key", format!("r: {}\no: r & {{ a0: 0 }}", rec(4000, "k")),
         vec![v("_.o.a0", "0"), v("_.o.k3999", "3999")]),
        ("one other key & 4000", format!("r: {}\no: {{ a0: 0 }} & r", rec(4000, "k")),
         vec![v("_.o.a0", "0"), v("_.o.k3999", "3999")]),
        ("two literals, 1000 & 1000", format!("o: {} & {}", rec(1000, "k"), rec(1000, "a")),
         vec![v("_.o.a999", "999")]),
        ("three sides of 700", format!("r: {}\ns: {}\no: r & s & {}", rec(700, "k"), rec(700, "b"), rec(700, "a")),
         vec![v("_.o.a699", "699"), v("_.o.b699", "699"), v("_.o.k699", "699")]),
        ("a meet in a record", format!("r: {}\nq: {{ o: r & {} }}", rec(1000, "k"), rec(1000, "a")),
         vec![v("_.q.o.a999", "999")]),
        ("3000 fields written _", format!("r: {}\no: r & {{ {} }}", rec(3000, "k"), fields(3000, "k", |_| "_".into())),
         vec![v("_.o.k2999", "2999")]),
        ("|> into a record literal of 1000", format!("r: {}\no: r |> {{ {} }}", rec(1000, "k"), fields(1000, "a", |i| format!("$.k{i} + 1"))),
         vec![v("_.o.a999", "1000"), v("_.o.k0", "0")]),
        ("a conflict beside 1000 & 1000", format!("r: {{ {}, c: 1 }}\no: r & {{ {}, c: 2 }}", fields(1000, "k", |i| i.to_string()), fields(1000, "a", |i| i.to_string())),
         vec![v("_.o.a999", "999"), v("_.o.c", "_|_ #conflict")]),
    ]
}

#[test]
fn r1_a_field_met_with_nothing_reads_its_value() {
    let mut bad = Vec::new();
    let mut n = 0;
    for (label, src, reads) in r1_files() {
        n += 1;
        let w = Ws::new("r1");
        let mut got = w.write(&src);
        let mut want = if label.starts_with("a conflict") { "e0/c0[#conflict at o.c]".to_string() } else { "e0/c0[]".to_string() };
        for (q, r) in reads.iter() {
            got.push_str(&format!(" | {q} => {}", w.read(q)));
            want.push_str(&format!(" | {q} => {r}"));
        }
        // The whole of the 1000 & 1000 meet holds no horizon.
        if label == "1000 & 1000 other keys" {
            got.push_str(&format!(" | horizons in _.o: {}", w.oo(&["eval", "--", "_.o"]).0.matches("#blur").count()));
            want.push_str(" | horizons in _.o: 0");
        }
        if print() {
            println!("r1\t{label}\t{got}");
        }
        check(&mut bad, label, got, &want);
    }
    // In place: what Q-120 g1 read as the horizon before this card.
    let e = Ws::new("r1-eval");
    for (label, ex, want) in [
        ("(1000 & 1000 other keys).k999", format!("({} & {}).k999", rec(1000, "k"), rec(1000, "j")), "999"),
        ("((4000 | 5) & { k0: _ }).k3999", format!("(({} | 5) & {{ k0: _ }}).k3999", rec(4000, "k")), "3999 | _"),
        ("({ a0: 0 } & 4000).k3999", format!("({{ a0: 0 }} & {}).k3999", rec(4000, "k")), "3999"),
    ] {
        n += 1;
        let got = e.read(&ex);
        if print() {
            println!("r1\t{label}\t{got}");
        }
        check(&mut bad, label, got, want);
    }
    // Controls: these read their values on v0.172.0 too.
    for (label, src, q, want) in [
        ("control: 3 & 3 other keys, whole", format!("r: {}\no: r & {}", rec(3, "k"), rec(3, "a")), "_.o", "{ a0: 0 a1: 1 a2: 2 k0: 0 k1: 1 k2: 2 }"),
        ("control: 100 & 100 other keys", format!("r: {}\no: r & {}", rec(100, "k"), rec(100, "a")), "_.o.a99", "99"),
        ("control: 1000 & the same 1000 + z", format!("r: {}\no: r & {{ {}, z: 0 }}", rec(1000, "k"), fields(1000, "k", |i| i.to_string())), "_.o.k999", "999"),
    ] {
        n += 1;
        let w = Ws::new("r1c");
        let got = format!("{} | {}", w.write(&src), w.read(q));
        if print() {
            println!("r1\t{label}\t{got}");
        }
        check(&mut bad, label, got, &format!("e0/c0[] | {want}"));
    }
    report(bad, n);
}

/// The other half: (label, source, [(path, reading)], what the commit said, root tail).
fn r2_cells() -> Vec<(&'static str, String, Vec<(&'static str, &'static str)>, &'static str, &'static str)> {
    let same = |n: usize| format!("r: {}\no: r & {{ {}, z: 0 }}", rec(n, "k"), fields(n, "k", |i| i.to_string()));
    let list = |n: usize| format!("o: ([{}] |> (x -> x + 1)).{}", (0..n).map(|i| i.to_string()).collect::<Vec<_>>().join(", "), n - 1);
    let eq = |n: usize| {
        let all = (0..n).map(|i| i.to_string()).collect::<Vec<_>>().join(", ");
        let typed = (0..n - 1).map(|i| i.to_string()).collect::<Vec<_>>().join(", ");
        format!("l: [{all}]\no: l & [{typed}, @int]")
    };
    vec![
        ("3000 & the same 3000 + z still pays per key", same(3000), vec![("_.o.k2999", FUEL)], "e0/c0[]", "13b94e643d4afa4a"), // AMENDED 2026-12-21 for Q-187 (a field's writes have one normal form): was 80e622fc537909d3
        ("a thousand applications over a list", list(1000), vec![("_.o", FUEL)], "e0/c0[]", ""),
        ("ten applications over a list", list(10), vec![("_.o", "10")], "e0/c0[]", "441b26e71a1cb20f"),
        // Two values alike still meet: a merge of equal elements is billed.
        ("3000 equal elements & one type", eq(3000), vec![("_.o.2999", FUEL)], "e0/c0[]", ""),
        ("1000 equal elements & one type", eq(1000), vec![("_.o.999", "999")], "e0/c0[]", ""),
        ("the depth horizon", "/f: (x -> x == 0 ? 0 : /f (x - 1))\nr: /f 5000".to_string(), vec![("_.r", "#blur #max_depth_exceeded")], "e0/c0[]", ""),
        ("a conflict in a meet", "o: { a: 1, b: 2 } & { a: 3 }".to_string(), vec![("_.o.a", "_|_ #conflict"), ("_.o.b", "2")], "e0/c0[#conflict at o.a]", "49ac9555ea710cb0"),
        ("a type meets a value", "o: { a: 1 } & { a: @int, b: _ }".to_string(), vec![("_.o.a", "1"), ("_.o", "{ a: 1 b: _ }")], "e0/c0[]", "defb209b04c4ddae"),
        ("a type refuses a value", "o: { a: \"x\" } & { a: @int }".to_string(), vec![("_.o.a", "_|_ #conflict")], "e0/c0[#conflict at o.a]", "7034cbb0cb4783fb"),
        ("an atom & _", "o: 5 & _\np: _ & 5\nq: _ & _".to_string(), vec![("_.o", "5"), ("_.p", "5"), ("_.q", "_")], "e0/c0[]", "ff22ff3e985b79a2"), // AMENDED 2026-12-21 for Q-187 (a field's writes have one normal form): was 7f1ce6acbe37dce9
        ("a bottom & _", "o: (1 & 2) & _".to_string(), vec![("_.o", "_|_ #conflict")], "e0/c0[#conflict at o]", "6d7f471f1d20c55d"),
        ("a function answering _, met", "f: (x -> _)\no: 5 & f 1\np: { a: 1 } & { a: f 2 }".to_string(), vec![("_.o", "5"), ("_.p.a", "1")], "e0/c0[]", "47e327416519fada"), // AMENDED 2026-12-21 for Q-187 (a field's writes have one normal form): was 1838cce45b739f85
        ("a union & a record", "o: ({ a: 1 } | { a: 2 }) & { b: 3 }".to_string(), vec![("_.o.b", "3"), ("_.o.a", "1 | 2")], "e0/c0[]", "08950365aac4db21"),
        ("a meet of records with _ fields", "o: { a: 1, b: _ } & { a: _, b: 2, c: _ }".to_string(), vec![("_.o", "{ a: 1 b: 2 c: _ }")], "e0/c0[]", "3569fc0b0ff69e6f"),
        ("a nested meet", "o: { s: { a: 1 } } & { s: { b: 2 }, t: 3 }".to_string(), vec![("_.o.s", "{ a: 1 b: 2 }"), ("_.o.t", "3")], "e0/c0[]", "a3008b669019875c"),
        ("a spread beside a meet", "r: { a: 1 }\no: { ...r, b: 2 } & { c: 3 }".to_string(), vec![("_.o", "{ a: 1 b: 2 c: 3 }")], "e0/c0[]", "4b73565db2b82362"),
        ("a reader of a meet's field", "r: { k0: 0, k1: 1 }\no: r & { a0: 5 }\nm: o.a0 + o.k1".to_string(), vec![("_.m", "6")], "e0/c0[]", "e00dcfdf39711f86"),
    ]
}

#[test]
fn r2_the_other_half_is_as_it_was() {
    let mut bad = Vec::new();
    let cells = r2_cells();
    for (i, (label, src, reads, said, root)) in cells.iter().enumerate() {
        let w = Ws::new(&format!("r2-{i}"));
        let mut got = w.write(src);
        let mut want = said.to_string();
        for (q, r) in reads.iter() {
            got.push_str(&format!(" | {q} => {}", w.read(q)));
            want.push_str(&format!(" | {q} => {r}"));
        }
        // A stored horizon carries the fuel it had left, so its root moves
        // with any change in billing; those cells check their readings only.
        if !root.is_empty() {
            got.push_str(&format!(" | root {}", w.root_tail()));
            want.push_str(&format!(" | root {root}"));
        }
        if print() {
            println!("r2\t{label}\t{got}");
        }
        check(&mut bad, label, got, &want);
    }
    report(bad, cells.len());
}

/// Nine of these roots are v0.172.0's: those files store a recipe (`o`
/// reads `r`), and the recipe does not move. `o: { 1000 } & { 1000 others }`
/// reads no name and stores its answer, and v0.172.0 stored `a999` as a fuel
/// horizon (root `…fba78401a27ba2ad`); it now stores 999.
#[test]
fn r3_the_r1_files_keep_their_roots() {
    let mut bad = Vec::new();
    let roots: &[(&str, &str)] = &[
        ("1000 & 1000 other keys", "eeb69b0a753ba5fe"), // AMENDED 2026-12-21 for Q-187 (a field's writes have one normal form): was 58a11269c4b14dde
        ("2000 & 2000 other keys", "c3a442a64dd875ff"), // AMENDED 2026-12-21 for Q-187 (a field's writes have one normal form): was f6675c9985b947fe
        ("4000 & one other key", "0b358fd0c53eec43"),
        ("one other key & 4000", "0b358fd0c53eec43"), // AMENDED 2026-12-21 for Q-187 (a field's writes have one normal form): was 5ce08fe3c37b7f16
        ("two literals, 1000 & 1000", "d5493af81b992ea1"),
        ("three sides of 700", "d2d99f2ffa72207a"), // AMENDED 2026-12-21 for Q-187 (a field's writes have one normal form): was f210fbdfc6983e86
        ("a meet in a record", "95bdfcf55b672b50"), // AMENDED 2026-12-18 for Q-185 (the store form): was 604824e2337841bb // AMENDED 2026-12-21 for Q-187 (a field's writes have one normal form): was 2b873ec013f8cf96
        ("3000 fields written _", "2a6e8311120a44cc"), // AMENDED 2026-12-21 for Q-187 (a field's writes have one normal form): was 974371376c350f36
        ("|> into a record literal of 1000", "b7a2f480c39b9d3f"),
        ("a conflict beside 1000 & 1000", "06f0033f62cdcf25"), // AMENDED 2026-12-21 for Q-187 (a field's writes have one normal form): was b215506b1d1d4825
    ];
    let files = r1_files();
    for (label, want) in roots.iter() {
        let (_, src, _) = files.iter().find(|(l, _, _)| l == label).expect("an r1 file");
        let w = Ws::new("r3");
        let st = w.write(src);
        let got = format!("{} | {}", st.split('[').next().unwrap_or(""), w.root_tail());
        if print() {
            println!("r3\t{label}\t{got}");
        }
        check(&mut bad, label, got, &format!("e0/c0 | {want}"));
    }
    report(bad, roots.len());
}
