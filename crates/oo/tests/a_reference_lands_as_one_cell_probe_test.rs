// Q-169 probe: a reference lands as one cell. A write of one coordinate costs
// that coordinate, not the working set (Q-117); the cost of judging a write is
// the cells it wrote (D132). A reference is stored as itself and read through
// when it is read (SYNTAX_07 §2 #4).
//
// v0.168.0 (Inbox I-366; the same on v0.162.0): every definition whose value
// is a bare reference (`a: <<_.b>>`, `a: <<b>>`, `a: <<_.r.x>>`) lands by
// meeting the whole working set, relabelling it and hashing it, so evolving
// N of them costs N times the working set. Not a chain: 1000 references to
// one name (a fan), to 1000 names written after them, or to names never
// written, evolve in 3.2-5.6 s, where 1000 constants evolve in 0.45 s; 2000
// in 17-18 s, and 1000 references after 2000 constants in 24 s. The same
// references inside a record, a list or a recipe (`<<_.b>> + 1`) land in
// place already.
//
// r1 — evolve: each file of 1000 references evolves in at most twice the time
//      of 1000 constants, plus 0.35 s, and reads what it read.
// r2 — what a reference reads, refuses and stores is what it did, and every
//      evolve runs under OO_Q117_SHADOW (an in-place landing that differs
//      from the meet panics): a target in the same file, another file, a
//      later commit, never written; a meet and a clash on the reference; an
//      effect, a function, a bottom, a late bottom refused; rings, chains,
//      `<<_.>>`; and targets that land later in the same session, effects
//      among them, read through the reference once.
// r3 — roots: files of 60 references keep their roots.
//
// Not here: a read through `_.` copies the root, so many readers of one
// coordinate through a path or a reference commit superlinearly, and
// references inside records evolve superlinearly through the bottom walk
// (Inbox I-371); the cost past the depth horizon (I-370).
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
        let scratch = nlang_interpreter::ScratchDir::new(&format!("refcell-{tag}"));
        let root = scratch.path().to_path_buf();
        let ws = root.join("ws");
        fs::create_dir_all(&ws).unwrap();
        Ws { _scratch: scratch, root, ws }
    }

    /// Run `oo` capped at 3 GB, killed after 120 s: (output, rc, seconds).
    /// `shadow` sets OO_Q117_SHADOW=1; otherwise it is removed.
    fn oo_with(&self, args: &[&str], shadow: bool) -> (String, i32, f64) {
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
        if shadow {
            cmd.env("OO_Q117_SHADOW", "1");
        }
        let mut child = cmd.spawn().expect("oo runs");
        let start = Instant::now();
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
        let secs = start.elapsed().as_secs_f64();
        let status = child.wait().expect("wait");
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
        self.oo_with(args, false)
    }

    fn read(&self, q: &str) -> String {
        squash(&self.oo(&["eval", "--", q]).0)
    }

    fn write_files(&self, files: &[&str], n: &mut usize) -> Vec<String> {
        let mut args = vec!["evolve".to_string()];
        for src in files.iter() {
            let name = format!("f{n}.n");
            *n += 1;
            fs::write(self.ws.join(&name), format!("{src}\n")).unwrap();
            args.push(name);
        }
        args
    }

    /// Evolve under the shadow: "e<rc>", or "PANIC".
    fn evolve(&self, args: &[String]) -> String {
        let a: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (o, er, _) = self.oo_with(&a, true);
        if o == "PANIC" { "PANIC".into() } else { format!("e{er}") }
    }

    fn commit(&self) -> String {
        let (co, cr, _) = self.oo(&["commit", "-m", "c"]);
        let said = match co.find("Commit successful") {
            Some(i) => squash(&co[..i]),
            None => "no commit".into(),
        };
        format!("c{cr}[{said}]")
    }

    /// Each step: its files evolved together, then a commit.
    fn steps(&self, steps: &[Vec<&str>]) -> String {
        let mut st = Vec::new();
        let mut n = 0;
        for files in steps {
            let args = self.write_files(files, &mut n);
            st.push(format!("{}/{}", self.evolve(&args), self.commit()));
        }
        st.join(" ")
    }

    /// Each evolve: its files together; then one commit.
    fn session(&self, evolves: &[Vec<&str>]) -> String {
        let mut ev = Vec::new();
        let mut n = 0;
        for files in evolves {
            let args = self.write_files(files, &mut n);
            ev.push(self.evolve(&args));
        }
        format!("{} {}", ev.join("/"), self.commit())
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

fn print() -> bool {
    std::env::var_os("Q169_PRINT").is_some()
}

fn check(bad: &mut Vec<String>, label: &str, got: String, want: &str) {
    if got != want {
        bad.push(format!("{label}\n      got:  {got}\n      want: {want}"));
    }
}

fn report(bad: Vec<String>, of: usize) {
    assert!(bad.is_empty(), "{} of {} wrong:\n{}", bad.len(), of, bad.join("\n"));
}

/// Timed cells run one at a time: tests in this file run in parallel, and a
/// file weighed beside another is not weighed alone.
static WEIGH: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A file of `n` definitions: the lines and what is read back.
fn shape(kind: &str, n: usize) -> (String, String) {
    let (lines, q): (Vec<String>, String) = match kind {
        "constants" => ((0..n).map(|i| format!("a{i}: {i}")).collect(), format!("_.a{}", n - 1)),
        "a chain" => ((0..n - 1).map(|i| format!("a{i}: <<_.a{}>>", i + 1)).chain(std::iter::once(format!("a{}: 7", n - 1))).collect(), "_.a0".into()),
        "a chain back" => (std::iter::once("a0: 7".to_string()).chain((1..n).map(|i| format!("a{i}: <<_.a{}>>", i - 1))).collect(), format!("_.a{}", n - 1)),
        "a fan" => (std::iter::once("z: 7".to_string()).chain((0..n - 1).map(|i| format!("a{i}: <<_.z>>"))).collect(), format!("_.a{}", n - 2)),
        "pairs" => ((0..n / 2).map(|i| format!("a{i}: <<_.z{i}>>")).chain((0..n / 2).map(|i| format!("z{i}: {i}"))).collect(), format!("_.a{}", n / 2 - 1)),
        "never written" => ((0..n).map(|i| format!("a{i}: <<_.q{i}>>")).collect(), format!("_.a{}", n - 1)),
        "bare names" => (std::iter::once("z: 7".to_string()).chain((0..n - 1).map(|i| format!("a{i}: <<z>>"))).collect(), format!("_.a{}", n - 2)),
        "into a record" => (std::iter::once("r: { x: 7 }".to_string()).chain((0..n - 1).map(|i| format!("a{i}: <<_.r.x>>"))).collect(), format!("_.a{}", n - 2)),
        _ => unreachable!(),
    };
    (lines.join("\n") + "\n", q)
}

fn want_reading(kind: &str, n: usize) -> String {
    match kind {
        "constants" => (n - 1).to_string(),
        "pairs" => (n / 2 - 1).to_string(),
        "never written" => "_".into(),
        _ => "7".into(),
    }
}

/// Evolve and commit one file: (rc of each, evolve seconds, the reading).
fn weigh(kind: &str, n: usize) -> (String, f64, String) {
    let w = Ws::new(&format!("w-{}", kind.replace(' ', "-")));
    let (src, q) = shape(kind, n);
    fs::write(w.ws.join("f.n"), src).unwrap();
    let (_, er, te) = w.oo(&["evolve", "f.n"]);
    let (_, cr, _) = w.oo(&["commit", "-m", "c"]);
    (format!("e{er}/c{cr}"), te, w.read(&q))
}

const N: usize = 1000;

#[test]
fn r1_a_file_of_references_evolves_in_the_cells_it_wrote() {
    let _alone = WEIGH.lock().unwrap_or_else(|e| e.into_inner());
    let mut bad = Vec::new();
    let (st0, base, r0) = weigh("constants", N);
    check(&mut bad, "1000 constants", format!("{st0} | {r0}"), &format!("e0/c0 | {}", N - 1));
    let kinds = ["a chain", "a chain back", "a fan", "pairs", "never written", "bare names", "into a record"];
    for kind in kinds.iter() {
        let (st, t, r) = weigh(kind, N);
        let ok = t <= 2.0 * base + 0.35;
        if print() {
            println!("r1\t{kind}\t{st} evolve {t:.2}s (constants {base:.2}s) | {r}");
        }
        let got = format!("{st} | {r} | evolve {}", if ok { "within".to_string() } else { format!("{t:.2}s against {base:.2}s") });
        check(&mut bad, &format!("{kind}, {N} references"), got, &format!("e0/c0 | {} | evolve within", want_reading(kind, N)));
    }
    report(bad, kinds.len() + 1);
}

// (label, steps — each the files evolved together, then a commit; what
// evolve/commit said; the readings; the root)
type Cell = (&'static str, Vec<Vec<&'static str>>, &'static str, Vec<(&'static str, &'static str)>, &'static str);

const DRAW: &str = "~%Math./random ()";

#[test]
fn r2_what_a_reference_reads_is_what_it_read() {
    let c: Vec<Cell> = vec![
        ("a target in the same file", vec![vec!["a: <<_.b>>\nb: 7"]], "e0/c0[]", vec![("_.a", "7"), ("_.a + 1", "8")], "f9fd73dbc09c7a2f"),
        ("a bare-name reference", vec![vec!["b: 7\na: <<b>>"]], "e0/c0[]", vec![("_.a", "7")], "96c4e4f092345d42"),
        ("a target in another file", vec![vec!["a: <<_.b>>\nk: a + 1", "b: 7"]], "e0/c0[]", vec![("_.a", "7"), ("_.k", "8")], "1f31f5bbaeb4a7fd"),
        ("a target in a later commit", vec![vec!["a: <<_.b>>\nk: a + 1"], vec!["b: 7"]], "e0/c0[] e0/c0[]", vec![("_.a", "7"), ("_.k", "8")], "1f31f5bbaeb4a7fd"),
        ("a target never written", vec![vec!["a: <<_.q>>\nk: a + 1"]], "e0/c0[]", vec![("_.a", "_"), ("_.k", "_")], "8e33bbc7114b1ddd"),
        ("a path into a record written later", vec![vec!["a: <<_.r.x>>"], vec!["r: { x: 3 }"]], "e0/c0[] e0/c0[]", vec![("_.a", "3")], "94c1880b7237faec"),
        ("a meet on the reference", vec![vec!["b: 5\na: <<_.b>>"], vec!["a: 5"]], "e0/c0[] e0/c0[]", vec![("_.a", "5")], "f652ffea88f4c0e5"),
        ("a clash on the reference", vec![vec!["b: 5\na: <<_.b>>"], vec!["a: 6"]], "e0/c0[] e1/c1[no commit]", vec![("_.a", "5")], "3e95c5d98d00507b"),
        ("two references to one name", vec![vec!["b: 5\na: <<_.b>>", "c: <<_.b>>\nk: a = c"]], "e0/c0[]", vec![("_.k", "#true")], "c6007a4e5e1268a4"),
        ("a function", vec![vec!["g: <<_.f>>\nk: g 1"], vec!["f: (x -> x + 1)"]], "e0/c0[] e0/c0[]", vec![("_.g 1", "2"), ("_.k", "2")], "5488101a6e24ef1f"),
        ("a bottom", vec![vec!["b: 1 & 2\na: <<_.b>>"]], "e0/c0[#conflict at b]", vec![("_.a", "_|_ ;; %cause: #conflict")], "ebbd83af609d35df"),
        ("a late bottom through a reference is refused", vec![vec!["a: <<_.b>>\nk: a & 5"], vec!["b: 8"]], "e0/c0[] e1/c1[no commit]", vec![("_.k", "5"), ("_.b", "_")], "c6d381496a2d253b"), // AMENDED 2026-12-21 for Q-187 (a field's writes have one normal form): was 8aaea0d4fdf3d8f3
        ("a late write that agrees", vec![vec!["a: <<_.b>>\nk: a & 5"], vec!["b: 5"]], "e0/c0[] e0/c0[]", vec![("_.k", "5"), ("_.b", "5")], "0fcbc3a0274aba9d"), // AMENDED 2026-12-21 for Q-187 (a field's writes have one normal form): was 21bfebe1941aefd9
        ("a chain of references", vec![vec!["a0: <<_.a1>>\na1: <<_.a2>>\na2: <<_.a3>>\na3: 9"]], "e0/c0[]", vec![("_.a0", "9")], "21e60e7863535e7b"),
        ("a ring of references", vec![vec!["a: <<_.c>>\nc: <<_.a>>"]], "e0/c0[]", vec![("_.a", "_")], "8630f39a0c13579e"),
        ("the root", vec![vec!["z: 1\nk: <<_.>>"]], "e0/c0[]", vec![("_.k.z", "1")], "62330c1854206903"),
        ("a prefixed name", vec![vec!["/p: 3\na: <<_./p>>"]], "e0/c0[]", vec![("_.a", "3")], "dae118e54b667eac"),
        ("read by a spread", vec![vec!["s: { x: 1 }\nt: <<_.s>>\nr: { ...t, y: 2 }"]], "e0/c0[]", vec![("_.r.x", "1"), ("_.r.y", "2")], "23844cec7347c4e7"), // AMENDED 2026-12-18 for Q-185 (the store form): was 548b5c0f987776bb
    ];
    let mut bad = Vec::new();
    let mut n = 0;
    for (i, (label, steps, want_st, reads, root)) in c.iter().enumerate() {
        n += 1;
        let w = Ws::new(&format!("r2-{i}"));
        let mut got = w.steps(steps);
        let mut want = want_st.to_string();
        for (q, r) in reads.iter() {
            got.push_str(&format!(" | {q} => {}", w.read(q)));
            want.push_str(&format!(" | {q} => {r}"));
        }
        got.push_str(&format!(" | root {}", w.root_tail()));
        want.push_str(&format!(" | root {root}"));
        if print() {
            println!("r2\t{label}\t{got}");
        }
        check(&mut bad, label, got, &want);
    }
    // Targets that land later in one session (more evolves, then one commit),
    // effects among them: the reference reads the one draw.
    let e = |s: &str| s.replace("DRAW", DRAW);
    let s: Vec<(&str, Vec<Vec<String>>, &str, Vec<(&str, &str)>)> = vec![
        ("an effect, in the same file", vec![vec![e("r: DRAW\na: <<_.r>>\nk: a = r")]], "e0 c0[]", vec![("_.k", "#true ;; %effect: #nondet")]),
        ("an effect, a later evolve", vec![vec!["a: <<_.r>>\nk: a + 1".into()], vec![e("r: DRAW")]], "e0/e0 c0[]",
         vec![("_.k = _.r + 1", "#true ;; %effect: #nondet"), ("_.k = _.k", "#true ;; %effect: #nondet"), ("_.a = _.r", "#true ;; %effect: #nondet")]),
        ("an effect, another file", vec![vec!["a: <<_.r>>\nk: a + 1".into(), e("r: DRAW")]], "e0 c0[]", vec![("_.k = _.r + 1", "#true ;; %effect: #nondet")]),
        ("an effect, read by a reader of the reference", vec![vec!["a: <<_.r>>\nb: a\nk: b + 1".into()], vec![e("r: DRAW")]], "e0/e0 c0[]",
         vec![("_.k = _.r + 1", "#true ;; %effect: #nondet"), ("_.b = _.r", "#true ;; %effect: #nondet")]),
        ("an effect in a record, a later evolve", vec![vec!["a: <<_.q.x>>\nk: a + 1".into()], vec![e("q: { x: DRAW }")]], "e0/e0 c0[]", vec![("_.k = _.q.x + 1", "#true ;; %effect: #nondet")]),
        ("an effect by a bare name, a later evolve", vec![vec!["a: <<r>>\nk: a + 1".into()], vec![e("r: DRAW")]], "e0/e0 c0[]", vec![("_.k = _.r + 1", "#true ;; %effect: #nondet")]),
        ("two references, an effect later", vec![vec!["a: <<_.r>>\nc: <<_.r>>\nk: a = c".into()], vec![e("r: DRAW")]], "e0/e0 c0[]", vec![("_.k", "#true ;; %effect: #nondet")]),
        ("the reference, the effect, then a reader", vec![vec!["a: <<_.r>>".into()], vec![e("r: DRAW")], vec!["k: a + 1".into()]], "e0/e0/e0 c0[]", vec![("_.k = _.r + 1", "#true ;; %effect: #nondet")]),
        ("the root, an effect later", vec![vec!["k: <<_.>>\nm: k.r + 1".into()], vec![e("r: DRAW")]], "e0/e0 c0[]", vec![("_.m = _.r + 1", "#true ;; %effect: #nondet")]),
        ("the root, a field later", vec![vec!["k: <<_.>>".into()], vec!["z: 3".into()]], "e0/e0 c0[]", vec![("_.k.z", "3"), ("_.z", "3")]),
        ("a constant, a later evolve", vec![vec!["a: <<_.r>>\nk: a + 1".into()], vec!["r: 5".into()]], "e0/e0 c0[]", vec![("_.k", "6"), ("_.a", "5")]),
    ];
    for (i, (label, evolves, want_st, reads)) in s.iter().enumerate() {
        n += 1;
        let w = Ws::new(&format!("r2s-{i}"));
        let ev: Vec<Vec<&str>> = evolves.iter().map(|f| f.iter().map(|x| x.as_str()).collect()).collect();
        let mut got = w.session(&ev);
        let mut want = want_st.to_string();
        for (q, r) in reads.iter() {
            got.push_str(&format!(" | {q} => {}", w.read(q)));
            want.push_str(&format!(" | {q} => {r}"));
        }
        if print() {
            println!("r2\t{label}\t{got}");
        }
        check(&mut bad, label, got, &want);
    }
    report(bad, n);
}

#[test]
fn r3_files_of_references_keep_their_roots() {
    let mut bad = Vec::new();
    let roots: &[(&str, &str)] = &[
        ("constants", "386d2aa88a9c3a9d"),
        ("a chain", "afd9ed7c8e51e2ef"),
        ("a chain back", "5043c5766731111a"),
        ("a fan", "7ea3dd8acf4dfe32"),
        ("pairs", "4969ffcb76bdc23f"),
        ("never written", "bba6b13de0d96f1a"),
        ("bare names", "ad284bea2b598dd3"),
        ("into a record", "c18bef3374ee535d"),
    ];
    for (kind, want) in roots.iter() {
        let w = Ws::new(&format!("r3-{}", kind.replace(' ', "-")));
        let (src, q) = shape(kind, 60);
        let src = src.trim_end().to_string();
        let st = w.steps(&[vec![src.as_str()]]);
        let got = format!("{st} | {} | {}", w.read(&q), w.root_tail());
        if print() {
            println!("r3\t{kind}\t{got}");
        }
        check(&mut bad, &format!("{kind}, 60"), got, &format!("e0/c0[] | {} | {want}", want_reading(kind, 60)));
    }
    report(bad, roots.len());
}
