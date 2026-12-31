pub mod universe;
use indexmap::IndexMap;
use nlang_parser::ast::{AddressAlgo, AtomKind, Expr, ExprKind, Path, PathAnchor};
use nlang_parser::tier::{classify_tier, Tier};
use num_bigint::BigInt;
use num_traits::ToPrimitive;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, RwLock,
};
pub use universe::Universe;
pub mod authority;
pub mod bn_serial;
pub mod builtins;
pub mod complement;
pub mod discovery_config;
pub mod dispatch;
pub mod eval;
pub mod gc;
pub mod genesis;
pub mod injections;
pub mod ladd;
pub mod lattice_sketch;
pub mod observation;
pub mod oml;
pub mod operator_io;
pub mod oodp;
pub mod peers;
pub mod routing;
pub mod savepoint;
pub mod scratch;
pub mod storage;
pub mod store_codec;
pub mod type_constraint;
pub mod unify;
pub mod value;
use crate::builtins::create_default_builtins;
pub use crate::dispatch::{MorphismDispatchResult, MorphismDispatchResult as DispatchResult};
pub use crate::observation::{handle_resource_exhausted, ObservationState};
pub use crate::scratch::ScratchDir;
pub use crate::operator_io::operator_io_reason;
pub use crate::storage::{value_address_matches, ObjectStore, StoreReadError};
use crate::type_constraint::{
    get_type_constraint_name, is_type_constraint_combo, is_type_value_combo,
    is_user_field_type_combo, TypeConstraint,
};
pub use crate::value::{
    normalize_union, primary_bottom_from_culled, AuthorityInfo, BlurCause, BlurDetail, BottomCause,
    BottomDetail, CaidVersion, ComboVal, Commit, CommitKind, CommitMeta, ContentHash, EffectTag,
    Holonomy, HorizonParams, HorizonRecord, Identity, MasaRef, ObservationStrategy, Privilege,
    RefineInfo, Value,
};
use anyhow::Result;
use sha2::Digest;

/// REAL_01 §9.1's standardized Metered Billing Unit schedule. These are
/// semantic operations, deliberately separate from implementation visits: two
/// engines may use different data structures yet must put a #blur horizon at
/// the same semantic point.
///
/// The interpreter has no language-level FFI or spectral-calibration dispatch
/// yet, so those prescribed rows are retained here for the future binding but
/// intentionally have no current call site.
#[allow(dead_code)]
pub(crate) mod mbu {
    pub const SUBSPACE_EXPANSION: u64 = 1;
    pub const OPERATOR_APPLICATION: u64 = 10;
    pub const SPECTRAL_CALIBRATION: u64 = 25;
    pub const ORTHOGONAL_MERGE: u64 = 5;
    pub const LIFTING_BASE: u64 = 5;
    pub const FFI_BASE: u64 = 50;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceExhausted {
    FuelExhausted,
    Timeout,
    /// Implementation recursion ceiling — incapacity, not policy
    /// (`max_unification_depth`). Always becomes ⊥ `#stack_overflow`, never
    /// `#blur` (W4‴ / a_limit_you_cannot_choose).
    StackOverflow,
    /// Unification / observation depth budget exhausted (TAG_REGISTRY §2.7.2).
    /// Distinct from FuelExhausted — different operator knob.
    DepthExceeded,
}

/// Implementation-owned recursion ceiling (W4‴).
///
/// Measured 2026-08-09 on the 64 MiB CLI thread (`main.rs`): policy depth
/// 488 still exits cleanly; 499+ dumps core (`stack overflow, aborting`).
/// Frame size ≈ 64 MiB / ~490 ≈ 134 KB/layer. This constant is a **safety
/// margin under the measured ~488** so no operator-chosen
/// `max_unification_depth` can outrun the native stack. Not a policy knob.
pub const HARD_RECURSION_LIMIT: u32 = 400;

thread_local! {
    /// Q-120 / D113: set while the universe forces a value for its own
    /// bookkeeping (projecting a commit, deciding how a definition is
    /// stored). Each cell of the structure walked gets its own budget; a
    /// definition being worked out is charged on one meter as usual.
    pub(crate) static CELL_BUDGET: std::cell::Cell<bool> = std::cell::Cell::new(false);
    /// Q-091 / D110: set when an evaluation reads the universe. Evolve
    /// clears it around one definition and reads it after.
    pub(crate) static READ_WORLD: std::cell::Cell<bool> = std::cell::Cell::new(false);
    /// Q-092: set while the universe's own writes meet (evolve, members,
    /// commit, observation): 1 at the two roots, 2 at their coordinates,
    /// 0 below a coordinate. A coordinate that reads the universe keeps the
    /// meet of its writes' syntax, read where it is read.
    pub(crate) static DEFER_RECIPES: std::cell::Cell<u8> = std::cell::Cell::new(0);
    /// Q-187: while a root is projected, each record of it and each record met
    /// into one, by node id: the path it is written at.
    pub(crate) static MET_HOMES: std::cell::RefCell<std::collections::HashMap<u64, Vec<String>>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
    /// D113: set while the universe's own writes meet. Their meets are
    /// bookkeeping and spend no fuel; a definition forced on the way is an
    /// observation and is metered (`force_recursive` clears this).
    pub(crate) static UNMETERED_MERGE: std::cell::Cell<bool> = std::cell::Cell::new(false);
    /// Q-120 / D113: set while the universe meets values for its own
    /// bookkeeping outside its writes (is a member already at HEAD, does a
    /// write clash). Only the fuel: the meet keeps the rules of the meet it
    /// is (`UNMETERED_MERGE` also marks the universe's writes for D118).
    /// `force_recursive` clears it: a definition forced on the way is metered.
    pub(crate) static FREE_MEET: std::cell::Cell<bool> = std::cell::Cell::new(false);
    /// Q-126: the nodes whose view a function's closure is being read on.
    pub(crate) static READING_NODES: std::cell::RefCell<std::collections::HashSet<u64>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
    /// Q-126: how many times a builtin with an active effect has run here.
    /// A definition whose evaluation moved it observed an effect.
    pub(crate) static EFFECTS_RUN: std::cell::Cell<u64> = std::cell::Cell::new(0);
    /// Q-126: how many times a `$` has been read here. A force that moved
    /// it gave an answer that belongs to the input it was read under.
    pub(crate) static DOLLAR_READ: std::cell::Cell<u64> = std::cell::Cell::new(0);
    /// Q-126: the next force is a chosen branch doing its body: an
    /// application, not a field of the node the table was written in.
    pub(crate) static APPLIED: std::cell::Cell<bool> = std::cell::Cell::new(false);
    /// Q-154: the written record whose field, as written, is being forced.
    static FIELD_OF: std::cell::RefCell<Option<(std::sync::Arc<ComboVal>, Expr)>> = const { std::cell::RefCell::new(None) };
    /// Q-126: the last application's number. Each binding of `$` (a pipe, a
    /// call, a thunk carrying its input) is one application.
    pub(crate) static APPLICATIONS: std::cell::Cell<u64> = std::cell::Cell::new(0);
    /// Q-126: above 0 while the universe forces a value for its own
    /// bookkeeping (is it ⊥, did it read the universe, did a call make it).
    /// An effect is not done there: the builtin answers `_`.
    pub(crate) static NO_EFFECTS: std::cell::Cell<u32> = std::cell::Cell::new(0);
    /// Q-156: a root's spread is being expanded (evolve lands its keys).
    pub(crate) static ROOT_SPREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Q-148: the working set's members are being folded.
    pub(crate) static FOLDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Q-148: the universe is judging whether to take a write (meet_clash).
    pub(crate) static JUDGING_WRITE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Q-148: evolve is landing a write on the working set (the right side
    /// of the meet is the new write; the working set does not hold it).
    pub(crate) static LANDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Q-126 / D129: set by `oo evolve` — the working set stays lazy.
    pub(crate) static DEFER_LAZY: std::cell::Cell<bool> = std::cell::Cell::new(false);
    /// Q-126 / D129: above 0 while a definition is tried without effects to
    /// learn whether it reads a lazy field that does one.
    pub(crate) static LAZY_PROBE: std::cell::Cell<u32> = std::cell::Cell::new(0);
    /// Q-126 / D129: the try forced a field of a written node that does an effect.
    pub(crate) static LAZY_HIT: std::cell::Cell<bool> = std::cell::Cell::new(false);
    /// Q-126: effects left undone by bookkeeping (answered `_`).
    pub(crate) static EFFECTS_SKIPPED: std::cell::Cell<u64> = std::cell::Cell::new(0);
    /// Q-151: while a whole write is met, the universe it is read in.
    pub(crate) static WRITE_SEAT: std::cell::RefCell<Option<WriteSeat>> = const { std::cell::RefCell::new(None) };
    /// Q-131: the top-level names of the write being tried.
    pub(crate) static WRITE_NAMES: std::cell::RefCell<Option<HashSet<String>>> = const { std::cell::RefCell::new(None) };
    /// Q-131: of those, effects left undone while another recipe of the
    /// write was forced (counted at the outermost such read).
    pub(crate) static OTHER_SKIPPED: std::cell::Cell<u64> = std::cell::Cell::new(0);
    static OTHER_DEPTH: std::cell::Cell<u32> = std::cell::Cell::new(0);
    /// Q-131: the records the commit is projecting (node, coordinate), and
    /// the coordinate it is at.
    static PROJECTING: std::cell::RefCell<Vec<(u64, Vec<String>)>> = const { std::cell::RefCell::new(Vec::new()) };
    static PROJ_PATH: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Q-190 R-5: the fields of other axes (`~a`, `@A`, `/f`) on the way down,
    /// each with the length of `PROJ_PATH` where it is.
    static PROJ_AXES: std::cell::RefCell<Vec<(usize, String)>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Q-192: the field of another axis being projected (the outermost one)
    /// holds no code that reads a name of the universe.
    static NAMES_NOTHING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Q-185: the record whose fields the commit projection is projecting.
    static PROJ_NODE: std::cell::RefCell<Option<std::sync::Arc<ComboVal>>> = const { std::cell::RefCell::new(None) };
    /// P2a (store form): the node a path frame stands for, per universe read.
    /// Q-186 (I-407): how many unions the commit projection is inside. A record
    /// in a union is not the node its path names, so its frames are not path frames.
    static IN_UNION: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// Q-186 (I-409): a frame's pending spreads expanded, per frame, universe and
    /// evaluation modes, for one observation (Q-126 clause 2: a written field is one
    /// value): cleared with the Q-126 memo. The frame is held so its address is not
    /// reused while it is a key.
    #[allow(clippy::type_complexity)]
    static SCOPE_VIEWS: std::cell::RefCell<std::collections::HashMap<(usize, usize, usize, u16), (std::sync::Arc<ComboVal>, std::sync::Arc<ComboVal>, std::sync::Arc<ComboVal>, Option<std::sync::Arc<ComboVal>>)>> = std::cell::RefCell::new(std::collections::HashMap::new());
    static NODE_AT: std::cell::RefCell<std::collections::HashMap<(String, usize, usize), (std::sync::Arc<ComboVal>, std::sync::Arc<ComboVal>, Option<std::sync::Arc<ComboVal>>)>> = std::cell::RefCell::new(std::collections::HashMap::new());
    /// Q-131: while a commit projects its root, each record's coordinate in
    /// it, and the records on the path being forced.
    static HOMES: std::cell::RefCell<HashMap<u64, Vec<String>>> = std::cell::RefCell::new(HashMap::new());
    /// Q-138: while a commit projects a root, a coordinate read is one value.
    static PROJECTING_ROOT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Q-138: the nodes met while one field is asked whether it does an effect.
    static MET_IN_FIELD: std::cell::RefCell<Option<HashSet<u64>>> = std::cell::RefCell::new(None);
    /// Q-139: a pin is being judged already held (bookkeeping).
    pub(crate) static JUDGING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Q-139: the effects one field did while it was asked (builtin, argument,
    /// answer); `true` once it is worked out again and they are read back.
    static EFFECT_LOG: std::cell::RefCell<Option<(bool, Vec<(String, crate::value::ContentHash, Value)>)>> = std::cell::RefCell::new(None);
    static FORCING: std::cell::RefCell<Vec<u64>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Q-135: the thunks a bookkeeping walk is inside (keyed as L2-17 keys a
    /// thunk under force), outermost first.
    static WALKING: std::cell::RefCell<Vec<ContentHash>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Q-135: the walk has just entered this thunk (its key is on `WALKING`).
    static WALK_ENTERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Q-135 R-1 (D132): a cell is forced to its top; the fields of the
    /// record it comes to stay as written, each a cell of its own.
    static ONE_LEVEL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Q-127: the answer the next evolved field takes as is (observed against
    /// the whole write).
    pub(crate) static PRESET_ANSWER: std::cell::RefCell<Option<Value>> = const { std::cell::RefCell::new(None) };
    /// Q-134: what the working set is, for the coordinate cache: bumped
    /// where it changes other than by a new coordinate landing.
    pub(crate) static WORLD: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Q-134: the deepest `ctx.depth` an evaluation has reached so far.
    pub(crate) static DEEPEST: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// Q-134: cycle re-entries met so far.
    pub(crate) static CYCLES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Q-136: while the bottom walk runs, the pure thunks it has forced.
    pub(crate) static WALK_KEPT: std::cell::RefCell<Option<HashMap<(ContentHash, u16, bool, u64), WalkKept>>> = const { std::cell::RefCell::new(None) };
    /// Q-134: coordinates of the working set forced in this observation.
    static COORDS: std::cell::RefCell<HashMap<CoordKey, CoordKept>> = std::cell::RefCell::new(HashMap::new());
    /// Q-168: cells forced once in this observation; the second force keeps
    /// the value (a cell read once costs no copy of it).
    static CELL_SEEN: std::cell::RefCell<HashSet<CoordKey>> = std::cell::RefCell::new(HashSet::new());
    /// Q-168: the next force is of a cell the coordinate cache keeps under
    /// its name; it is not kept a second time under the cell.
    static NAME_KEPT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Q-168: a whole-value look (`made_in_a_call`, `answer_syntax`) is on,
    /// with a cell cache of its own.
    static LOOKING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Q-134: names the working set did not hold, read by each value being kept.
    static OPEN_READS: std::cell::RefCell<Vec<HashSet<String>>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Q-127: while a try records them, the working-set names it read.
    pub(crate) static WORK_READS: std::cell::RefCell<Option<HashSet<String>>> = const { std::cell::RefCell::new(None) };
    /// Q-127: coordinates the scratch write left as recipes (they reached an effect).
    pub(crate) static EFFECT_RECIPES: std::cell::RefCell<HashSet<String>> = std::cell::RefCell::new(HashSet::new());
    /// Q-127: during the real pass, the next field is a recipe (as the scratch found).
    pub(crate) static PRESET_RECIPE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Q-127: the real pass after a scratch write: no field is tried again.
    pub(crate) static KNOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Q-127 step 19: while a definition is evolved, the labels of the
    /// universe's values it read (the working set, the write, HEAD, the
    /// standard names).
    pub(crate) static SEEN_LABEL: std::cell::Cell<Option<EffectTag>> = const { std::cell::Cell::new(None) };
    /// Q-127 step 19: the effects-off depth the definition is evolved at; a
    /// look taken deeper (bookkeeping) is not its reading.
    pub(crate) static SEEN_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// Q-190 R-4: the closed literal evaluated next keeps its fields as
    /// written: it is a side of a meet, and reads the met node (D118).
    pub(crate) static HOLD_COCOON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Q-127 step 16: the nodes of the cocoons now solidifying their own fields.
    /// D144: what a field comes to is asked, not worked out: the closed
    /// records made on the way keep their fields as written.
    pub(crate) static ASKING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static ASKED: std::cell::RefCell<Asked> = std::cell::RefCell::new(Asked::default());
    /// The observation asked for keeps its coordinates (Q-134).
    static ASK_KEEPS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The asking under way met a horizon.
    pub(crate) static ASK_HORIZON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(crate) static SOLIDIFYING: std::cell::RefCell<Vec<u64>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Q-127 step 19: a universe value the evolving definition read carried
/// these labels (held, and once forced); a deeper look does not count.
pub(crate) fn note_seen(held: EffectTag, out: EffectTag) {
    let own = NO_EFFECTS.with(|d| d.get()) == SEEN_DEPTH.with(|d| d.get());
    SEEN_LABEL.with(|c| {
        if let (true, Some(t)) = (own, c.get()) {
            c.set(Some(t.union(held).union(out)));
        }
    });
}

/// Q-127: the coordinates the last scratch pass left as recipes (and forget them).
pub fn take_effect_recipes() -> HashSet<String> {
    EFFECT_RECIPES.with(|r| std::mem::take(&mut *r.borrow_mut()))
}

/// Q-127: the real pass — `known` while it runs; `recipe` for the next field.
pub fn real_pass(known: bool, recipe: bool) {
    KNOWN.with(|c| c.set(known));
    PRESET_RECIPE.with(|c| c.set(recipe));
}

/// Q-127: effects left undone so far (the scratch write).
pub fn effects_skipped() -> u64 {
    EFFECTS_SKIPPED.with(|c| c.get())
}

/// Q-127: an order of items in which each comes after the items whose names it
/// read (`reads[i]` the names item `i` read, `names[j]` item `j`'s name); a
/// cycle, and what is left, in the given order. Kahn's algorithm.
pub fn dependency_order(reads: &[HashSet<String>], names: &[Option<String>]) -> Vec<usize> {
    let n = names.len();
    let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
    for (j, nm) in names.iter().enumerate() {
        if let Some(nm) = nm {
            by_name.entry(nm.as_str()).or_default().push(j);
        }
    }
    let mut indeg = vec![0usize; n];
    let mut after: Vec<Vec<usize>> = vec![Vec::new(); n];
    for i in 0..n {
        let mut seen = HashSet::new();
        for r in &reads[i] {
            for &j in by_name.get(r.as_str()).map(|v| v.as_slice()).unwrap_or(&[]) {
                if j != i && seen.insert(j) {
                    indeg[i] += 1;
                    after[j].push(i);
                }
            }
        }
    }
    let mut done = vec![false; n];
    let mut order = Vec::with_capacity(n);
    let mut ready: std::collections::BTreeSet<usize> = (0..n).filter(|&i| indeg[i] == 0).collect();
    let mut next_cycle = 0usize;
    while order.len() < n {
        let i = match ready.iter().next().copied() {
            Some(i) => {
                ready.remove(&i);
                i
            }
            None => {
                // A cycle: the first left, in the given order.
                while done[next_cycle] {
                    next_cycle += 1;
                }
                next_cycle
            }
        };
        if done[i] {
            continue;
        }
        done[i] = true;
        order.push(i);
        for &k in &after[i] {
            if !done[k] {
                indeg[k] = indeg[k].saturating_sub(1);
                if indeg[k] == 0 {
                    ready.insert(k);
                }
            }
        }
    }
    order
}

/// Q-127: while this lives, lookups are not recorded as the evolving field's
/// reads (the universe is stamping other coordinates' labels again).
pub(crate) struct ReadsPaused(Option<HashSet<String>>);
impl ReadsPaused {
    pub(crate) fn new() -> Self {
        ReadsPaused(WORK_READS.with(|r| r.borrow_mut().take()))
    }
}
impl Drop for ReadsPaused {
    fn drop(&mut self) {
        let held = self.0.take();
        WORK_READS.with(|r| *r.borrow_mut() = held);
    }
}

/// D144: what was asked of a cell (`asking`) in one universe: a record asks
/// what its fields come to, and each closed record on the way asks again.
#[derive(Default)]
struct Asked {
    root: std::sync::Weak<ComboVal>,
    staged: Option<std::sync::Weak<ComboVal>>,
    lookahead: Option<std::sync::Weak<ComboVal>>,
    world: u64,
    /// With the names read that the working set did not hold and, of one that
    /// met a horizon, the depth and the fuel it was asked at.
    answers: HashMap<(ContentHash, u16, bool, u64), (bool, HashSet<String>, Option<(u32, u64)>)>,
}

impl Asked {
    fn is_of(&self, ctx: &EvalContext) -> bool {
        // A `Weak` keeps the place: another universe is never there.
        let same = |kept: &Option<std::sync::Weak<ComboVal>>, now: &Option<Arc<ComboVal>>| match (kept, now) {
            (None, None) => true,
            (Some(k), Some(n)) => std::ptr::eq(k.as_ptr(), Arc::as_ptr(n)),
            _ => false,
        };
        std::ptr::eq(self.root.as_ptr(), Arc::as_ptr(&ctx.root))
            // Where coordinates are kept, the working set grows by landings
            // (that drops what read them); anything else is a new world.
            && (same(&self.staged, &ctx.staged) || (ASK_KEEPS.with(|c| c.get()) && self.staged.is_some() && ctx.staged.is_some()))
            && same(&self.lookahead, &ctx.lookahead)
            && self.world == WORLD.with(|c| c.get())
    }
}

/// The answer `f` gives of the cell `v`, asked once in a universe. One that
/// met a cycle, an effect or an input is not kept.
pub(crate) fn asked_once(v: &Value, ctx: &mut EvalContext, f: impl FnOnce(&mut EvalContext) -> bool) -> bool {
    // An input the cell carries is in its identity; one of its reader's, read,
    // is not kept.
    let carried = matches!(v, Value::Thunk { context: Some(_), .. });
    let key = cell_id(v, ctx.lexical_frame.as_ref()).map(|h| (h, memo_modes(), ctx.root_is_short, ctx.max_unification_depth as u64));
    if let Some(k) = &key {
        let kept = ASKED.with(|a| {
            let mut a = a.borrow_mut();
            if !a.is_of(ctx) {
                *a = Asked {
                    root: Arc::downgrade(&ctx.root),
                    staged: ctx.staged.as_ref().map(Arc::downgrade),
                    lookahead: ctx.lookahead.as_ref().map(Arc::downgrade),
                    world: WORLD.with(|c| c.get()),
                    answers: HashMap::new(),
                };
            }
            a.answers.get(k).cloned()
        });
        // As deep and with as little fuel, a horizon is met again.
        if let Some((r, open, horizon)) = kept.filter(|(_, _, h)| h.is_none_or(|(d, fuel)| ctx.depth >= d && ctx.fuel <= fuel)) {
            if horizon.is_some() {
                ASK_HORIZON.with(|c| c.set(true));
            }
            OPEN_READS.with(|s| {
                if let Some(top) = s.borrow_mut().last_mut() {
                    top.extend(open);
                }
            });
            return r;
        }
    }
    let outer = ASK_HORIZON.with(|c| c.replace(false));
    let marks = || (CYCLES.with(|c| c.get()), EFFECTS_SKIPPED.with(|c| c.get()), if carried { 0 } else { DOLLAR_READ.with(|c| c.get()) });
    let before = marks();
    let at = (ctx.depth, ctx.fuel);
    OPEN_READS.with(|s| s.borrow_mut().push(HashSet::new()));
    let r = f(ctx);
    let open = OPEN_READS.with(|s| {
        let mut s = s.borrow_mut();
        let open = s.pop().unwrap_or_default();
        if let Some(top) = s.last_mut() {
            top.extend(open.iter().cloned());
        }
        open
    });
    let horizon = ASK_HORIZON.with(|c| c.get());
    ASK_HORIZON.with(|c| c.set(outer || horizon));
    if let Some(k) = key.filter(|_| marks() == before) {
        ASKED.with(|a| {
            let mut a = a.borrow_mut();
            if a.is_of(ctx) {
                a.answers.insert(k, (r, open, horizon.then_some(at)));
            }
        });
    }
    r
}

/// D144: run `f` to ask what a value comes to: no effect is done, and nothing
/// it reads or keeps is the observation's.
pub(crate) fn asking<T>(keeps: bool, f: impl FnOnce() -> T) -> T {
    let outer_keeps = ASK_KEEPS.with(|c| c.replace(keeps));
    let _paused = ReadsPaused::new();
    let outer = ASKING.with(|a| a.replace(true));
    let skipped = EFFECTS_SKIPPED.with(|c| c.get());
    let other = OTHER_SKIPPED.with(|c| c.get());
    let deepest = DEEPEST.with(|d| d.get());
    let world = READ_WORLD.with(|c| c.get());
    let lazy = LAZY_HIT.with(|c| c.get());
    let dollars = DOLLAR_READ.with(|c| c.get());
    let cycles = CYCLES.with(|c| c.get());
    let recipes = EFFECT_RECIPES.with(|r| r.borrow().clone());
    OPEN_READS.with(|s| s.borrow_mut().push(HashSet::new()));
    let r = bookkeeping(f);
    OPEN_READS.with(|s| s.borrow_mut().pop());
    EFFECT_RECIPES.with(|r| *r.borrow_mut() = recipes);
    CYCLES.with(|c| c.set(cycles));
    DOLLAR_READ.with(|c| c.set(dollars));
    LAZY_HIT.with(|c| c.set(lazy));
    READ_WORLD.with(|c| c.set(world));
    DEEPEST.with(|d| d.set(deepest));
    OTHER_SKIPPED.with(|c| c.set(other));
    EFFECTS_SKIPPED.with(|c| c.set(skipped));
    ASKING.with(|a| a.set(outer));
    ASK_KEEPS.with(|c| c.set(outer_keeps));
    r
}

/// Q-127: the names a definition's text reads (a guess at an order; what a
/// pass really read decides).
pub fn names_in_text(e: &nlang_parser::ast::Expr) -> HashSet<String> {
    crate::eval::names_read(e, &Default::default())
        .into_iter()
        .map(|n| n.trim_start_matches(['/', '~', '@', '%']).to_string())
        .collect()
}

/// Q-127: record the names evaluations look up (`true`), or stop and take them.
pub fn record_reads(on: bool) -> HashSet<String> {
    WORK_READS.with(|r| {
        let mut r = r.borrow_mut();
        let taken = r.take().unwrap_or_default();
        if on {
            *r = Some(HashSet::new());
        }
        taken
    })
}

/// Q-136: a thunk the bottom walk forced, kept for the rest of the walk.
#[derive(Clone)]
pub(crate) struct WalkKept {
    value: Value,
    mbu_cost: u64,
    depth_span: u32,
    /// Q-168: effects its working-out skipped, replayed on a hit.
    skipped: u64,
}

/// Q-136: run `f` with the walk's store of forced thunks; it ends with `f`.
/// Q-168: a whole-value look keeps each cell once, in a cache of its own:
/// what it reads is read in its own context, not the observation's.
pub(crate) fn with_own_cells<T>(f: impl FnOnce() -> T) -> T {
    let outer = COORDS.with(|m| std::mem::take(&mut *m.borrow_mut()));
    let outer_seen = CELL_SEEN.with(|m| std::mem::take(&mut *m.borrow_mut()));
    let outer_on = LOOKING.with(|c| c.replace(true));
    let out = f();
    LOOKING.with(|c| c.set(outer_on));
    COORDS.with(|m| *m.borrow_mut() = outer);
    CELL_SEEN.with(|m| *m.borrow_mut() = outer_seen);
    out
}

pub(crate) fn with_walk_kept<T>(f: impl FnOnce() -> T) -> T {
    let outer = WALK_KEPT.with(|k| k.replace(Some(HashMap::new())));
    let out = f();
    WALK_KEPT.with(|k| *k.borrow_mut() = outer);
    out
}

/// Q-134: the working set changed other than by a new coordinate landing.
pub fn bump_world() {
    WORLD.with(|c| c.set(c.get().wrapping_add(1)));
    COORDS.with(|m| m.borrow_mut().clear());
        CELL_SEEN.with(|m| m.borrow_mut().clear());
}

/// Q-134: a coordinate the working set did not hold landed: what read its
/// name (and found something else there, or nothing) is stale.
pub fn landed_new(name: &str) {
    let names = spellings(name);
    COORDS.with(|m| m.borrow_mut().retain(|_, kept| !names.iter().any(|n| kept.open.contains(n))));
    ASKED.with(|a| a.borrow_mut().answers.retain(|_, (_, open, _)| !names.iter().any(|n| open.contains(n))));
}

/// Q-134: a name under each prefix spelling the resolver tries.
fn spellings(name: &str) -> Vec<String> {
    let bare = name.trim_start_matches(['/', '@', '~', '%']);
    let mut v: Vec<String> = ["", "/", "@", "~", "~%"].iter().map(|p| format!("{p}{bare}")).collect();
    v.push(name.to_string());
    v
}

/// Q-134: a value being kept read `name`, which the working set did not hold.
fn note_open_read(name: &str) {
    OPEN_READS.with(|s| {
        if let Some(top) = s.borrow_mut().last_mut() {
            top.extend(spellings(name));
        }
    });
}

/// Q-134: the evaluation modes a force reads, for the cache key.
fn memo_modes() -> u16 {
    let b = |x: bool, i: u16| if x { 1u16 << i } else { 0 };
    b(CELL_BUDGET.with(|c| c.get()), 0)
        | b(DEFER_RECIPES.with(|c| c.get()) != 0, 1)
        | b(UNMETERED_MERGE.with(|c| c.get()), 2)
        | b(FREE_MEET.with(|c| c.get()), 3)
        | b(NO_EFFECTS.with(|c| c.get()) != 0, 4)
        | b(DEFER_LAZY.with(|c| c.get()), 5)
        | b(LAZY_PROBE.with(|c| c.get()) != 0, 6)
        | b(PRESET_RECIPE.with(|c| c.get()), 7)
        | b(KNOWN.with(|c| c.get()), 8)
        | b(WRITE_NAMES.with(|c| c.borrow().is_some()), 9)
        | b(ASKING.with(|c| c.get()), 10)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CoordKey {
    name: String,
    world: u64,
    lookahead: usize,
    modes: u16,
    strategy: ObservationStrategy,
    fuel_budget: u64,
}

#[derive(Clone)]
struct CoordKept {
    value: Value,
    mbu_cost: u64,
    /// Names it read that the working set did not hold.
    open: HashSet<String>,
    /// Working-set names it read (Q-127 orders the fields by them).
    reads: HashSet<String>,
    depth_span: u32,
    /// What computing it noted, replayed on a hit.
    skipped: u64,
    other_skipped: u64,
    recipes: HashSet<String>,
    lazy: bool,
    /// Q-168: working it out read the universe (`READ_WORLD`); a bare
    /// coordinate read always does.
    world_read: bool,
}

/// Q-127: the next evolved field takes `v` as its answer.
pub fn preset_answer(v: Option<Value>) {
    PRESET_ANSWER.with(|c| *c.borrow_mut() = v);
}

/// Q-127: run `f` with no effect done (the scratch write).
pub fn without_effects<T>(f: impl FnOnce() -> T) -> T {
    bookkeeping(f)
}

/// Q-127: views read while effects answered `_` are not views of this write.
pub fn forget_views() {
    VIEWS_READ.with(|m| m.borrow_mut().clear());
}

/// Q-126 / D129: `oo evolve` leaves a definition that reads a lazy field
/// doing an effect as its recipe; the commit observes both at once.
pub fn defer_lazy_reads(on: bool) {
    DEFER_LAZY.with(|c| c.set(on));
}

/// Q-126: one entry per written node a field of which did an effect when
/// forced: the node's frame (kept alive, so its address is not reused);
/// what each such field gave, by its definition as written (keyed by where
/// it was written) and by its syntax alone; and, per syntax, whether one
/// field of the node is written so. One process is one observation (one
/// `eval`, one evolve, one commit); a field is forced once in it, however
/// many readers it has.
struct Observed {
    frame: std::sync::Arc<ComboVal>,
    written: HashMap<(usize, usize), Vec<(std::sync::Arc<Expr>, Kept)>>,
    syntax: HashMap<String, Kept>,
    one: HashMap<String, bool>,
}
/// Q-126: what a field gave. `did`: forcing it did an effect (reading it is
/// an observation). Otherwise it gave a record, kept so that the name is
/// one record, and read only against the universe it was read in (`root`,
/// held so its address is not reused).
/// Q-126: a `$` was read.
pub(crate) fn note_dollar_read() {
    DOLLAR_READ.with(|c| c.set(c.get() + 1));
}

/// Q-127: how many applications there have been.
pub(crate) fn applications() -> u64 {
    APPLICATIONS.with(|c| c.get())
}

/// Q-126: a new application; its number.
pub(crate) fn next_application() -> u64 {
    APPLICATIONS.with(|c| {
        c.set(c.get() + 1);
        c.get()
    })
}

#[derive(Clone)]
struct Kept {
    v: Value,
    did: bool,
    root: Arc<ComboVal>,
    /// The application it was read in, when it is that application's: it
    /// read `$`, or it is a structure made under one (its fields carry it).
    of: Option<u64>,
}

/// Q-126: a node's view as a function's closure read it in this universe:
/// every name forced as the node's field (`Read`, what a deferred body
/// holds), and that walked to the end (`Walked`, what an arrow's closure
/// prints and stores).
#[derive(Clone)]
enum ViewRead {
    Read(std::sync::Arc<ComboVal>),
    Walked(Value),
}
struct ViewKept {
    names: Vec<String>,
    root: Arc<ComboVal>,
    strategy: ObservationStrategy,
    fuel_budget: u64,
    ran: u64,
    /// The fuel reading it spent: reading it again spends the same, so
    /// where an observation runs out does not depend on what was read before.
    spent: u64,
    read: ViewRead,
}
thread_local! {
    static VIEWS_READ: std::cell::RefCell<HashMap<(u64, bool), ViewKept>> = std::cell::RefCell::new(HashMap::new());
}
/// The names a view holds, axis by axis: two captures of one node that hold
/// different names are different views.
fn view_names(f: &ComboVal) -> Vec<String> {
    let mut out = Vec::new();
    for axis in [&f.data, &f.local, &f.rules, &f.types, &f.meta, &f.system] {
        out.extend(axis.keys().cloned());
        out.push(String::new());
    }
    out
}
fn view_read(node: u64, walked: bool, names: &[String], ctx: &mut EvalContext) -> Option<ViewRead> {
    let (read, ran, spent) = VIEWS_READ.with(|m| {
        let m = m.borrow();
        let k = m.get(&(node, walked))?;
        (k.names == names
            && Arc::ptr_eq(&k.root, &ctx.root)
            && k.strategy == ctx.strategy
            && k.fuel_budget == ctx.fuel_budget)
            .then(|| (k.read.clone(), k.ran, k.spent))
    })?;
    // Not enough left to read it: read it, and run out where reading does.
    if ctx.fuel < spent {
        return None;
    }
    ctx.fuel -= spent;
    // Reading what an effect gave observes it, as forcing the names did.
    EFFECTS_RUN.with(|c| c.set(c.get() + ran));
    Some(read)
}
fn view_keep(node: u64, walked: bool, names: Vec<String>, ctx: &EvalContext, ran: u64, spent: u64, read: ViewRead) {
    VIEWS_READ.with(|m| {
        let mut m = m.borrow_mut();
        if m.len() >= 4096 {
            m.clear();
        }
        m.insert(
            (node, walked),
            ViewKept { names, root: ctx.root.clone(), strategy: ctx.strategy, fuel_budget: ctx.fuel_budget, ran, spent, read },
        );
    });
}

/// Q-131: `force` a name's value; while a write is tried, a recipe of that
/// write read by name counts the effects it leaves undone as that recipe's
/// (`OTHER_SKIPPED`, at the outermost such read), not the reader's.
fn other_recipe(n: &str, val: &Value, force: impl FnOnce() -> Value) -> Value {
    let other = OTHER_DEPTH.with(|c| c.get()) == 0
        && LAZY_PROBE.with(|c| c.get()) > 0
        && matches!(val, Value::Thunk { .. })
        && WRITE_NAMES.with(|w| w.borrow().as_ref().is_some_and(|s| s.contains(n)));
    if !other {
        return force();
    }
    let skipped = EFFECTS_SKIPPED.with(|c| c.get());
    OTHER_DEPTH.with(|c| c.set(1));
    let out = force();
    OTHER_DEPTH.with(|c| c.set(0));
    let d = EFFECTS_SKIPPED.with(|c| c.get()) - skipped;
    OTHER_SKIPPED.with(|c| c.set(c.get() + d));
    out
}

/// Q-170: a record a path step reads in place — what `navigate_segments`
/// does to it before looking the field up is nothing: no pending spread to
/// expand, not a pure wrapper or a structural view to peel, no `%effect`
/// to read as a declaration.
fn record_in_place(c: &ComboVal) -> bool {
    c.pending_spreads.is_empty()
        && !c.is_pure_wrapper()
        && !crate::value::is_structural_view(c)
        && c.get_field("%effect").is_none()
}

/// Q-170: what forcing a record that needs no work leaves behind (the flags
/// `force_once_unmarked` and `force_once_metered` take).
fn forced_a_record() {
    APPLIED.with(|c| c.set(false));
    NAME_KEPT.with(|c| c.set(false));
}

/// `OO_Q170_SHADOW`: 1 reads a path in place, then as before; 2 as before,
/// then in place; else 0.
fn q170_shadow() -> u8 {
    static ON: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *ON.get_or_init(|| match std::env::var("OO_Q170_SHADOW").as_deref() {
        Ok("1") => 1,
        Ok("2") => 2,
        _ => 0,
    })
}

/// Q-170 shadow: a path read in place reads what it read before. A read
/// that did an effect is not read twice alike (two draws).
fn q170_check(new: &Value, old: &Value, segments: &[String]) {
    if new.effect().has_active() || old.effect().has_active() {
        return;
    }
    // Q-131: a record a commit projection forces again is its quote, so the
    // second of two reads in one projection reads the quote, either way round.
    let quote = |v: &Value| {
        matches!(v, Value::Thunk { expr, closure, .. }
            if closure.is_empty()
                && expr.span == nlang_parser::ast::Span::unknown()
                && matches!(&expr.kind, ExprKind::Path(p) if p.anchor == PathAnchor::Root))
    };
    if quote(new) || quote(old) {
        return;
    }
    // Both reads are charged on one meter: at the horizon the first spends
    // what the second would, so a horizon met is not read twice alike.
    if new.contains_blur() || old.contains_blur() {
        return;
    }
    if new != old || new.effect() != old.effect() {
        let s = |v: &Value| format!("{:?}", v).chars().take(300).collect::<String>();
        panic!("Q-170 shadow: {:?} read in place {} but before {}", segments, s(new), s(old));
    }
}

/// Q-190 R-5: the path of the field being projected, the fields of other axes
/// on the way with it: how many frames it is written under.
fn written_at() -> Vec<String> {
    let mut at = PROJ_PATH.with(|p| p.borrow().clone());
    PROJ_AXES.with(|a| {
        for (i, (n, k)) in a.borrow().iter().enumerate() {
            at.insert(n + i, k.clone());
        }
    });
    at
}

/// Q-126: the memo is cleared (commit, load, refine); records kept as one
/// value go with it (they would not be read again — the root moved — but
/// they hold it). What an effect gave stays.
fn forget_kept_records() {
    VIEWS_READ.with(|m| m.borrow_mut().clear());
    SCOPE_VIEWS.with(|m| m.borrow_mut().clear());
    OBSERVED.with(|m| {
        let mut m = m.borrow_mut();
        for o in m.values_mut() {
            for vs in o.written.values_mut() {
                vs.retain(|(_, k)| k.did);
            }
            o.syntax.retain(|_, k| k.did);
        }
        m.retain(|_, o| !o.syntax.is_empty());
    });
}
/// Q-151: the universe a write is read in — its root and its working set.
#[derive(Clone)]
pub(crate) struct WriteSeat {
    pub(crate) root: Arc<ComboVal>,
    pub(crate) staged: Option<Arc<ComboVal>>,
}

/// Q-151: `f` with the seat of the write it meets; the seat is held only
/// while `f` runs.
pub(crate) fn in_write<R>(seat: WriteSeat, f: impl FnOnce() -> R) -> R {
    let outer = WRITE_SEAT.with(|w| w.borrow_mut().replace(seat));
    let r = f();
    WRITE_SEAT.with(|w| *w.borrow_mut() = outer);
    r
}

thread_local! {
    /// D144: where a spread that waits tells its fields, a write being judged.
    pub(crate) static SPREAD_SEAT: std::cell::RefCell<Option<WriteSeat>> = const { std::cell::RefCell::new(None) };
    static OBSERVED: std::cell::RefCell<HashMap<(bool, u64), Observed>> = std::cell::RefCell::new(HashMap::new());
}

/// P2e (store form): a record literal with a spread of a universe name (`...c`).
fn literal_spreads_a_name(expr: &Expr) -> bool {
    let ExprKind::Combo { fields, .. } = &expr.kind else { return false };
    fields.iter().any(|f| {
        matches!(&f.key, nlang_parser::ast::FieldKey::Quoted(n) if n == "...")
            && match &f.value.kind {
                ExprKind::Path(_) => true,
                ExprKind::Spread(inner) => matches!(inner.kind, ExprKind::Path(_)),
                _ => false,
            }
    })
}

/// Q-145: does `frame` hold `expr`, as written, as a field that carries an input?
fn field_carries_an_input(frame: &ComboVal, expr: &Expr) -> bool {
    [&frame.data, &frame.rules, &frame.types, &frame.meta, &frame.system, &frame.local]
        .iter()
        .any(|a| a.values().any(|v| matches!(v, Value::Thunk { expr: e, context: Some(_), .. } if **e == *expr)))
}

/// Q-154: a field whose frame is no written node: it carries a call's
/// input on the frame that call made (built in a write's universe and
/// read back, Q-151), or it is a pending meet (its frame is the meet's).
/// Forced alone, what it did would be kept on no frame.
fn kept_on_no_node(v: &Value) -> bool {
    match v {
        Value::Thunk { context: Some(_), closure, .. } => {
            closure.last().is_some_and(|f| !crate::value::is_meet_frame(f) && !frame_node(f).0)
        }
        Value::Thunk { closure, .. } => closure.last().is_some_and(|f| crate::value::is_meet_frame(f)),
        _ => false,
    }
}

/// Q-154: a written record holding such a field: the node it is kept on.
fn holder_of(c: &ComboVal) -> Option<std::sync::Arc<ComboVal>> {
    (c.node_id != 0 && c.data.values().any(kept_on_no_node)).then(|| std::sync::Arc::new(c.clone()))
}

/// Q-154: `f` forcing `v`, a field of `holder` as written.
fn as_field_of<R>(holder: &Option<std::sync::Arc<ComboVal>>, v: &Value, f: impl FnOnce() -> R) -> R {
    let set = match (holder, v) {
        (Some(h), Value::Thunk { expr, .. }) if kept_on_no_node(v) => Some((h.clone(), (**expr).clone())),
        _ => None,
    };
    if set.is_none() {
        return f();
    }
    let outer = FIELD_OF.with(|w| w.replace(set));
    let r = f();
    FIELD_OF.with(|w| *w.borrow_mut() = outer);
    r
}

/// Q-126: which written node a frame is a view of (D118 `node_id`); a frame
/// that carries none (read back from the store) is known by itself.
fn frame_node(f: &std::sync::Arc<ComboVal>) -> (bool, u64) {
    if f.node_id != 0 {
        return (true, f.node_id);
    }
    let ptr = std::sync::Arc::as_ptr(f) as usize;
    match crate::value::FRAME_ORIGIN.with(|m| m.borrow().get(&ptr).map(|(_, n)| *n)) {
        Some(n) => (true, n),
        None => (false, ptr as u64),
    }
}

/// Q-126: is this thunk exactly one field of `frame`? First by its syntax
/// as written (two fields written alike in one source differ in where); a
/// frame read back from the store may have no places, so then by syntax
/// alone. Two fields that match alike are two coordinates: not shared.
/// `Some(true)`: matched as written; `Some(false)`: by syntax alone;
/// `None`: not one field.
fn one_field_of(frame: &ComboVal, expr: &Expr, bare: &Expr) -> Option<bool> {
    let (mut exact, mut loose) = (0, 0);
    for axis in [&frame.data, &frame.rules, &frame.types, &frame.meta, &frame.system, &frame.local] {
        for v in axis.values() {
            if let Value::Thunk { expr: e, .. } = v {
                if **e == *expr {
                    exact += 1;
                }
                if e.without_spans() == *bare {
                    loose += 1;
                }
            }
        }
    }
    if exact == 1 {
        Some(true)
    } else if exact == 0 && loose == 1 {
        Some(false)
    } else {
        None
    }
}

/// Q-126: is this value a record, or does it hold one without being one (a
/// union's member)? A list is a record.
fn holds_a_record(v: &Value) -> bool {
    match v {
        Value::Combo(_) => true,
        Value::Union(members) => members.iter().any(holds_a_record),
        _ => false,
    }
}

/// Q-141: does this value hold something not yet read (a thunk, a
/// reference)? A record with nothing lazy in it is the same value however
/// often it is read.
fn holds_a_thunk(v: &Value) -> bool {
    match v {
        Value::Thunk { .. } | Value::Ref(_) => true,
        Value::Combo(c) => [&c.data, &c.rules, &c.types, &c.meta, &c.system, &c.local]
            .iter()
            .any(|a| a.values().any(holds_a_thunk)),
        Value::Union(members) => members.iter().any(holds_a_thunk),
        Value::Range { start, end, step } => {
            holds_a_thunk(start) || holds_a_thunk(end) || step.as_ref().is_some_and(|s| holds_a_thunk(s))
        }
        _ => false,
    }
}

/// Q-126 R-7: could reading this structure read the `$` of whoever reads
/// it? A thunk it holds that writes `$`, or a name such a thunk reads (found
/// on the frames it closes over) that could, transitively. One that cannot
/// is the same value under every input.
fn reads_its_readers_input(v: &Value) -> bool {
    fn field<'a>(f: &'a ComboVal, name: &str) -> Option<&'a Value> {
        [&f.data, &f.local, &f.rules, &f.types, &f.meta, &f.system]
            .into_iter()
            .find_map(|axis| axis.get(name))
    }
    // Each value with the frame it was found on: a field's thunk reads its
    // siblings there, not through what it closes over.
    let mut seen: HashSet<(usize, String)> = HashSet::new();
    // R-8: however far (every name is followed once; a record or union is
    // walked once per place it is found).
    let mut todo: Vec<(&Value, Option<&ComboVal>)> = vec![(v, None)];
    while let Some((v, on)) = todo.pop() {
        match v {
            Value::Combo(c) => {
                for axis in [&c.data, &c.local, &c.rules, &c.types, &c.meta, &c.system] {
                    todo.extend(axis.values().map(|x| (x, Some(c))));
                }
            }
            Value::Union(members) => todo.extend(members.iter().map(|x| (x, on))),
            Value::Thunk { expr, closure, .. } => {
                if nlang_parser::tier::has_free_dollar(expr) {
                    return true;
                }
                for name in crate::eval::free_bare_names(expr, &HashSet::new()) {
                    let found = on
                        .into_iter()
                        .chain(closure.iter().rev().map(|f| f.as_ref()))
                        .find(|f| field(f, &name).is_some());
                    if let Some(f) = found {
                        if seen.insert((f as *const ComboVal as usize, name.clone())) {
                            if let Some(x) = field(f, &name) {
                                todo.push((x, Some(f)));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    false
}

/// Q-126: effects run so far on this thread.
pub(crate) fn effects_run() -> u64 {
    EFFECTS_RUN.with(|c| c.get())
}

/// Q-126: run `f` as bookkeeping — no effect is done inside it.
pub(crate) fn bookkeeping<T>(f: impl FnOnce() -> T) -> T {
    NO_EFFECTS.with(|c| c.set(c.get() + 1));
    let r = f();
    NO_EFFECTS.with(|c| c.set(c.get() - 1));
    r
}

#[derive(Debug, Clone)]
pub struct EvalContext {
    // F2 (Stage 3-fix): Arc so EvalContext::clone (sub_context on every thunk
    // force) bumps a refcount instead of deep-copying the universe — the
    // O(depth x N_fields x |root|) amplifier in self-referential observation.
    // Reads deref transparently; the engine never mutates root mid-eval.
    pub root: Arc<ComboVal>,
    /// Engine-supplied standard table.  It is deliberately a lookup layer,
    /// not fields hydrated into `root`: user coordinates therefore win.
    pub standard_root: Arc<ComboVal>,
    /// Set only by [`EvalContext::with_standard_root`]. Default `new()` leaves
    /// this false so "no table installed" is not the same fact as "this table
    /// does not project that name" (O68 Q3.B / Q-035 S2).
    pub standard_root_installed: bool,
    /// `%builtin` names projected by `standard_root`. Cached at install so
    /// dispatch does not walk the table on every apply.
    pub projected_builtins: HashSet<String>,
    /// Stage 4: lazily computed CAID of `root`, shared through sub_context
    /// clones. Sound because the engine never mutates root mid-observation
    /// (tests that mutate via Arc::make_mut do so before any force).
    pub root_caid_cache: Option<ContentHash>,
    /// Lexical scope frames, Arc-shared (D1 nesting). See Thunk.closure.
    pub scopes: Vec<std::sync::Arc<ComboVal>>,
    pub staged: Option<Arc<ComboVal>>,
    pub computing: HashSet<String>,
    pub call_history: HashMap<String, Vec<ContentHash>>,
    /// L2-17: thunk content-hashes currently being forced in this observation.
    /// Re-entering the same thunk → ⊥ #divergent (must fire before stack/fuel),
    /// unless `lexical_forcing` is non-empty (sibling bare-name soft re-entry
    /// → Top; SPEC_04 §2.1 completion — mutual/self sibling pins stay `_`).
    /// Survives `sub_context` clones (unlike the legacy `computing` clear).
    pub in_flight: HashSet<ContentHash>,
    /// Bare names currently being forced out of a scope-frame field (lexical
    /// chain). Soft re-entry uses cycle_reentry (static → caused Top /
    /// transform → #divergent).
    pub lexical_forcing: HashSet<String>,
    /// D118: the frame a bare name was found on. The next thunk forced
    /// resolves its own names there (after its closure), not in the frames
    /// of whoever forced it.
    pub lexical_frame: Option<std::sync::Arc<ComboVal>>,
    /// SPEC_12 §1.1: true if any hop on the current force chain is a
    /// non-pure-reference expression (arithmetic, apply, …). Pure-ref
    /// re-entry → caused Top; tainted re-entry → ⊥ #divergent.
    pub chain_transform_taint: bool,
    /// D110: transform hops taken on this force chain so far, and the count
    /// when each loop member (coordinate, lexical name, in-flight thunk)
    /// entered it. A loop has a transform in it only if a hop came after
    /// the re-entered member entered: an observer's own transform,
    /// `(c.a2).%cause`, is outside the loop `a2 -> b2 -> a2`.
    pub taint_hops: u32,
    pub entry_hops: std::collections::HashMap<String, u32>,
    /// Coordinates / bare names on the current force stack (cycle members).
    pub cycle_chain: Vec<String>,
    pub in_math_op: bool,
    /// forward_spread acceptance repair: evolve-phase marker — pending
    /// spread sources that resolve Top during evolve are re-queued (the
    /// binding may simply not exist YET); only observation-time force
    /// consumes Top as a true no-op (never-defined / open hole).
    pub in_evolve: bool,
    /// Q-125: evolve is evaluating a definition that observes an effect; its
    /// answer is stored, so `_.n` reads the universe the write lands in.
    pub observing: bool,
    /// Fixed-point fence (union_absorption): while true, union normalize
    /// stays pure dedupe — absorption's internal meets must not re-enter
    /// the absorbing normalizer (single-layer; compare raw branches).
    pub union_absorb_fence: bool,
    pub context_value: Option<std::sync::Arc<Value>>,
    /// Q-126: which application bound `context_value` (0: none did).
    pub application: u64,
    pub fuel: u64,
    /// Initial fuel budget (config ceiling). Identity for blur CHS; `fuel` is remaining.
    pub fuel_budget: u64,
    pub timeout_deadline: Option<u64>,
    pub depth: u32,
    /// Stage 5 (§5a): dependency collector for Route B per-coordinate
    /// invalidation. When Some, coordinate reads are recorded here. None
    /// means dependency tracking is disabled (no memo miss in progress or
    /// staged context). Nested thunk forces install a fresh collector and
    /// merge deps back into the outer one.
    pub dep_collector: Option<HashSet<String>>,
    /// Q-127: the whole write, read after the working set and before the
    /// root, except the coordinates being written (`lookahead_skip`).
    pub lookahead: Option<std::sync::Arc<crate::value::ComboVal>>,
    pub lookahead_skip: Vec<String>,
    /// Stage 5 acceptance fix: memo participation is restricted to
    /// observation contexts. Engine-internal contexts (eval_context: unify
    /// merges, formatting) run against the pristine system root with no
    /// collector — letting them insert produces deps-less "permanent"
    /// entries computed against the wrong root.
    pub memo_enabled: bool,
    /// Q-188 R-2: `root` may lack names the universe will have (a write being
    /// taken in, or stored): a spread source that reads an absent one waits.
    /// Not the same fact as `memo_enabled == false`: a union's probe and the
    /// walk that looks for ⊥ keep no memo and have the whole root.
    pub root_is_short: bool,
    pub horizon_salt: ContentHash,
    pub strategy: ObservationStrategy,
    pub max_branches: usize,
    pub max_unification_depth: usize,
    pub max_pattern_nodes: usize,
    pub max_lifting_depth: usize,
    pub refine_map_active: bool,
    /// G6: a builtin read an element or operand not yet a value
    /// (`builtins::value_of`); its `Top` is `_`, not a partial application.
    pub builtin_not_yet: bool,
    /// Q-112: the branch each union a builtin read took on this run —
    /// (taken, of how many), in reading order — and how many are read so far.
    pub builtin_choices: Vec<(usize, usize)>,
    pub builtin_cursor: usize,
    /// G3: a horizon a builtin read as a value; the call answers it.
    pub builtin_horizon: Option<Value>,
    /// Q-112: while a builtin runs once per combination of branches, the
    /// morphisms it applies (argument, answer, in application order), how
    /// many this run has applied, and whether one is being applied now.
    pub builtin_replay: bool,
    pub builtin_applied: Vec<(Value, Value)>,
    pub builtin_apply_cursor: usize,
    pub builtin_in_apply: bool,
    pub had_nondistrib_event: bool,
    pub disc_routing_visited: std::collections::HashSet<String>,
    pub disc_routing_hops: u32,
    /// SPEC_08 §6 capability lattice (selective_discharge). Cloned via
    /// sub_context — no special inheritance.
    pub privilege: crate::value::Privilege,
    /// Commit solidification stores quotes as quotes. Unfolding `<<_.>>`
    /// into the combo that contains it writes a self-nested JSON object
    /// this engine cannot read back (`#object_undecodable`). Observation
    /// still dereferences; only the durable projection keeps the Ref.
    pub preserve_refs: bool,
    /// O74 ①: while a builtin is running, every `apply_morphism` unions the
    /// application's effect into the current frame — whether or not the
    /// builtin keeps the returned value. Nested builtins push their own frame.
    apply_effect_frames: Vec<EffectTag>,
}

impl EvalContext {
    /// Q-117: a context over a root already shared — no copy of it.
    pub fn new_shared(root: Arc<ComboVal>) -> Self {
        let mut ctx = Self::new(ComboVal::default());
        ctx.root = root;
        ctx
    }

    pub fn new(root: ComboVal) -> Self {
        let mut hasher = sha2::Sha256::new();
        hasher.update(b"default");
        let salt = ContentHash::v1(hasher.finalize().to_vec());
        Self {
            root: Arc::new(root),
            standard_root: Arc::new(ComboVal::default()),
            standard_root_installed: false,
            projected_builtins: HashSet::new(),
            root_caid_cache: None,
            scopes: Vec::new(),
            staged: None,
            computing: HashSet::new(),
            call_history: HashMap::new(),
            in_flight: HashSet::new(),
            lexical_forcing: HashSet::new(),
            lexical_frame: None,
            chain_transform_taint: false,
            taint_hops: 0,
            entry_hops: std::collections::HashMap::new(),
            cycle_chain: Vec::new(),
            in_math_op: false,
            in_evolve: false,
            observing: false,
            union_absorb_fence: false,
            context_value: None,
            application: 0,
            fuel: 10000,
            fuel_budget: 10000,
            timeout_deadline: None,
            depth: 0,
            dep_collector: None,
            lookahead: None,
            lookahead_skip: Vec::new(),
            memo_enabled: true,
            root_is_short: false,
            // Fixed salt for disc tie-break only — NOT blur identity (O42).
            horizon_salt: salt,
            strategy: ObservationStrategy::Blur,
            max_branches: 64,
            max_unification_depth: 256,
            max_pattern_nodes: 1024,
            max_lifting_depth: 32,
            refine_map_active: false,
            builtin_not_yet: false,
            builtin_choices: Vec::new(),
            builtin_cursor: 0,
            builtin_horizon: None,
            builtin_replay: false,
            builtin_applied: Vec::new(),
            builtin_apply_cursor: 0,
            builtin_in_apply: false,
            had_nondistrib_event: false,
            disc_routing_visited: std::collections::HashSet::new(),
            disc_routing_hops: 0,
            privilege: crate::value::Privilege::NONE,
            preserve_refs: false,
            apply_effect_frames: Vec::new(),
        }
    }

    pub fn with_standard_root(mut self, standard_root: ComboVal) -> Self {
        // An empty layer is how formats 1/2 are loaded (self-contained:
        // the library lives on this universe's own `~%` / `rules` axes).
        // Collecting from that empty combo would project nothing and
        // refuse the library itself. Do not walk `data` — that is user
        // fields, not the table (Q-035 repair 1).
        self.projected_builtins = if standard_root.is_blank() {
            self.root.collect_projected_builtins_from_library_axes()
        } else {
            standard_root.collect_projected_builtins()
        };
        self.standard_root = Arc::new(standard_root);
        self.standard_root_installed = true;
        self
    }
    /// Root CAID for memo keys — computed once per root version, then cached
    /// (the cache rides along sub_context clones). Avoids the per-force
    /// deep-clone + full re-hash of the universe.
    pub fn root_caid(&mut self) -> ContentHash {
        if let Some(ref h) = self.root_caid_cache {
            return h.clone();
        }
        let h = Value::Combo((*self.root).clone()).content_hash();
        self.root_caid_cache = Some(h.clone());
        h
    }

    pub fn with_fuel(mut self, fuel: u64) -> Self {
        self.fuel = fuel;
        self.fuel_budget = fuel;
        self
    }

    /// Snapshot of horizon budgets for blur minting (O42 CHS).
    pub fn horizon_params(&self) -> crate::value::HorizonParams {
        crate::value::HorizonParams {
            fuel: self.fuel_budget,
            fuel_remaining: self.fuel,
            strategy: self.strategy,
            max_branches: self.max_branches as u64,
            max_unification_depth: self.max_unification_depth as u64,
            max_lifting_depth: self.max_lifting_depth as u64,
            max_pattern_nodes: self.max_pattern_nodes as u64,
        }
    }
    pub fn with_strategy(mut self, strategy: ObservationStrategy) -> Self {
        self.strategy = strategy;
        self
    }

    /// Apply `~%Config` horizon knobs (SPEC_08 §3.1 / SPEC_09 §6 closed family).
    ///
    /// * `include_fuel_strategy` — observe / `eval_context` apply fuel & strategy.
    ///   Evolve skips them: fuel already governs force-at-observe, and applying
    ///   it on evolve mints `#blur` under evolve's per-call random salt (moves
    ///   fuel-side CAIDs).
    /// * `apply_timeout` — only when the user staged a finite `timeout` override.
    ///   Genesis carries `timeout: #_` (unbound); a finite override alone may
    ///   arm a wall-clock deadline for the observation.
    pub fn apply_horizon_config(
        &mut self,
        cfg: &crate::value::ComboVal,
        include_fuel_strategy: bool,
        apply_timeout: bool,
    ) {
        use num_traits::ToPrimitive;
        if include_fuel_strategy {
            if let Some(Value::Atom(AtomKind::Int(n), _, _)) = cfg.get_field("fuel").cloned() {
                if let Some(f) = n.to_u64() {
                    self.fuel = f;
                    self.fuel_budget = f;
                }
            }
            if let Some(Value::Atom(AtomKind::Tag(s), _, _)) = cfg.get_field("strategy").cloned() {
                self.strategy = match s.trim_start_matches('#') {
                    "strict" => ObservationStrategy::Strict,
                    "approximate" => ObservationStrategy::Approximate,
                    _ => ObservationStrategy::Blur,
                };
            }
        }
        if let Some(v) = cfg.get_field("max_branches").cloned() {
            match v {
                // O41: `#_` = TagEnd (order supremum).
                Value::Atom(AtomKind::TagEnd, _, _) => {
                    self.max_branches = usize::MAX;
                }
                Value::Atom(AtomKind::Int(n), _, _) => {
                    if let Some(n) = n.to_u64() {
                        self.max_branches = n as usize;
                    }
                }
                _ => {}
            }
        }
        if let Some(Value::Atom(AtomKind::Int(n), _, _)) =
            cfg.get_field("max_unification_depth").cloned()
        {
            if let Some(v) = n.to_u64() {
                self.max_unification_depth = v as usize;
            }
        }
        if let Some(Value::Atom(AtomKind::Int(n), _, _)) =
            cfg.get_field("max_lifting_depth").cloned()
        {
            if let Some(v) = n.to_u64() {
                self.max_lifting_depth = v as usize;
            }
        }
        if let Some(v) = cfg.get_field("max_pattern_nodes").cloned() {
            match v {
                Value::Atom(AtomKind::TagEnd, _, _) => {
                    self.max_pattern_nodes = usize::MAX;
                }
                Value::Atom(AtomKind::Int(n), _, _) => {
                    if let Some(n) = n.to_u64() {
                        self.max_pattern_nodes = n as usize;
                    }
                }
                _ => {}
            }
        }
        if apply_timeout {
            match cfg.get_field("timeout").cloned() {
                // O41: `#_` (TagEnd) = no deadline.
                Some(Value::Atom(AtomKind::TagEnd, _, _)) => {
                    self.timeout_deadline = None;
                }
                Some(Value::Atom(AtomKind::Int(n), _, _)) => {
                    if let Some(timeout_ms) = n.to_u64() {
                        let now_ms = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_millis() as u64;
                        self.timeout_deadline = Some(now_ms + timeout_ms);
                    }
                }
                _ => {}
            }
        }
    }

    pub fn check_resources(&mut self, cost: u64) -> Result<(), ResourceExhausted> {
        // G3 R3 / TAG_REGISTRY §2.7.2: depth gate is observation-budget
        // exhaustion, not a cycle and not fuel. Report DepthExceeded so
        // Blur %cause / Strict ⊥ share #max_depth_exceeded (L2-21/22;
        // #divergent reserved for L2-17 in_flight / coordinate self-ref;
        // #fuel_exhausted reserved for actual fuel).
        if self.depth > self.max_unification_depth as u32 {
            return Err(ResourceExhausted::DepthExceeded);
        }
        // W4‴: implementation ceiling — incapacity, not policy. Always below
        // the native-stack cliff (~490 frames / 64 MiB). Operator-chosen
        // max_unification_depth must not be able to dump core.
        if self.depth > HARD_RECURSION_LIMIT {
            return Err(ResourceExhausted::StackOverflow);
        }
        if let Some(deadline) = self.timeout_deadline {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            if now > deadline {
                return Err(ResourceExhausted::Timeout);
            }
        }
        // Structural policy limits have priority when multiple horizons are
        // crossed at the same evaluation point.  In particular, a depth-
        //bounded program must not be reported as fuel exhaustion merely
        // because the semantic meter was also depleted on the way there.
        if self.fuel < cost {
            return Err(ResourceExhausted::FuelExhausted);
        }
        self.fuel -= cost;
        Ok(())
    }
}

/// The semantic subspace-expansion bill for proving a combo already solid.
/// `None` means that a thunk/ref/pending spread needs the ordinary forcing
/// path. The fast path still walks dynamic value structure, so letting it
/// return for free would make a deep, already-solid cocoon evade the meter.
///
/// Count semantic containers and their projected members, not recursive-frame
/// visits: a depth-n cocoon bills O(n), even if this implementation revisits
/// frames while settling it.
fn solid_combo_expansion_cost(c: &ComboVal) -> Option<u64> {
    if !c.pending_spreads.is_empty() {
        return None;
    }
    let mut cost = mbu::SUBSPACE_EXPANSION;
    // Q-137: looked at in place. Each value pushed used to be a copy of its
    // whole subtree, so asking about a record N deep cost N² — and the walk
    // for bottoms asks about every record it passes.
    fn fields(c: &ComboVal) -> impl Iterator<Item = &Value> + '_ {
        c.data.values().chain(c.rules.values()).chain(c.types.values()).chain(c.meta.values()).chain(c.system.values()).chain(c.local.values())
    }
    let mut pending: Vec<&Value> = fields(c).collect();
    while let Some(value) = pending.pop() {
        cost = cost.saturating_add(mbu::SUBSPACE_EXPANSION);
        match value {
            Value::Thunk { .. } | Value::Ref(_) => return None,
            Value::Combo(inner) => {
                if !inner.pending_spreads.is_empty() {
                    return None;
                }
                pending.extend(fields(inner));
            }
            Value::Union(branches) => pending.extend(branches.iter()),
            Value::Range { start, end, step } => {
                pending.push(start);
                pending.push(end);
                if let Some(step) = step {
                    pending.push(step);
                }
            }
            Value::Complement { within, without } => {
                pending.push(within);
                pending.push(without);
            }
            _ => {}
        }
    }
    Some(cost)
}

/// Q-137: a record that holds nothing to work out; forcing it gives it back.
pub(crate) fn solid_record(c: &ComboVal) -> bool {
    solid_combo_expansion_cost(c).is_some()
}

/// D1/M1: digest of sealed frame **content** for force-memo / in_flight keys.
///
/// Each `Arc<ComboVal>` contributes its memoized `cycle_frame_digest` (Merkle
/// over nested Arc frames). Equal content ⇒ equal key across allocations
/// (SPEC_01 §2.4.1: not a memory address). Cost is once per unique Arc.
fn frames_content_digest(closure: &[std::sync::Arc<ComboVal>]) -> ContentHash {
    let mut h = sha2::Sha256::new();
    h.update(b"frames_content:v1:");
    for cv in closure {
        h.update(&cv.cycle_frame_digest().digest);
    }
    ContentHash::v1(h.finalize().to_vec())
}

thread_local! {
    // Q-171: the digest of an expression's text, per shared expression. The
    // Weak keeps the allocation, so an address is not reused while its entry
    // stands; one whose expression is gone is worked out again.
    static EXPR_TEXT: std::cell::RefCell<HashMap<usize, (std::sync::Weak<Expr>, [u8; 32])>> = std::cell::RefCell::new(HashMap::new());
}

/// Q-171: sha256 of `expr.to_nlang(0)`, worked out once per shared
/// expression: a thunk read again does not print its syntax again.
pub(crate) fn expr_text_digest(expr: &std::sync::Arc<Expr>) -> [u8; 32] {
    let at = std::sync::Arc::as_ptr(expr) as usize;
    let known = EXPR_TEXT.with(|m| {
        m.borrow().get(&at).and_then(|(w, d)| {
            w.upgrade().filter(|e| std::sync::Arc::ptr_eq(e, expr)).map(|_| *d)
        })
    });
    if let Some(d) = known {
        return d;
    }
    let d: [u8; 32] = sha2::Sha256::digest(expr.to_nlang(0).as_bytes()).into();
    EXPR_TEXT.with(|m| {
        let mut m = m.borrow_mut();
        if m.len() >= 1 << 18 {
            m.clear();
        }
        m.insert(at, (std::sync::Arc::downgrade(expr), d));
    });
    d
}

/// Cycle / memo identity for a thunk under force. Frame component is content
/// (M1), not `Arc::as_ptr` — pointer keys missed re-entry of equal frames in
/// separate allocations (SPEC_01 §2.4.1).
pub(crate) fn thunk_cycle_id(
    expr: &std::sync::Arc<Expr>,
    closure: &[std::sync::Arc<ComboVal>],
    context: &Option<std::sync::Arc<Value>>,
    effect: EffectTag,
) -> ContentHash {
    let mut h = sha2::Sha256::new();
    h.update(b"thunk_cycle:v2:");
    h.update(&expr_text_digest(expr));
    h.update(&frames_content_digest(closure).digest);
    match context {
        None => h.update(b"|#open"),
        Some(v) => {
            h.update(b"|ctx:");
            h.update(&v.content_hash().digest);
        }
    }
    h.update(&[effect.to_serial_byte()]);
    ContentHash::v1(h.finalize().to_vec())
}

/// Bare path coordinate for L2-17 path-shaped thunks (`s.v` → `"s.v"`).
fn path_coord_of(expr: &Expr) -> Option<String> {
    match &expr.kind {
        ExprKind::Path(p) if p.anchor == PathAnchor::Bare && !p.segments.is_empty() => Some(
            p.segments
                .iter()
                .map(|s| s.trim().to_string())
                .collect::<Vec<_>>()
                .join("."),
        ),
        _ => None,
    }
}

/// SPEC_12 §1.1: pure-reference hop = path only (any anchor, segments only).
/// Everything else (arith, apply, pipe, literal construction, …) taints —
/// except lattice join/meet/diff, which are structural superposition of
/// branches, not a transform of either coordinate (taint_scope field-join
/// face: forcing `p.v | 9` must not reclassify pure-cycle `p.v` as
/// `#divergent`; caused_top ruling C needs the diagnostic branch to stand).
fn expr_is_pure_ref(expr: &Expr) -> bool {
    matches!(&expr.kind, ExprKind::Path(_))
}

/// Lattice structural ops: do not set `chain_transform_taint` when forced.
fn expr_is_lattice_structural(expr: &Expr) -> bool {
    matches!(
        &expr.kind,
        ExprKind::Join(_, _) | ExprKind::Meet(_, _) | ExprKind::Diff(_, _)
    )
}

/// Q-120: `entry_hops` is read only for a key that is being forced (in
/// `computing`, `lexical_forcing`, or `#id` in `in_flight`), and entering
/// writes it first; a key no set holds any more can drop its entry. Kept,
/// every entry ever entered rode each `sub_context` clone: forcing every
/// field of a record of N fields cloned N entries N times.
pub(crate) fn drop_idle_hops(ctx: &mut EvalContext, key: &str) {
    if !ctx.computing.contains(key) && !ctx.lexical_forcing.contains(key) {
        ctx.entry_hops.remove(key);
    }
}

/// Re-entry on a force chain: pure static cycle → caused Top; any transform
/// hop → ⊥ #divergent. `reentered` is the coordinate whose re-entry fired —
/// it belongs to the loop even when the chain missed it (acceptance repair:
/// mutual cycle minted members ["a"] only, misreading 互指 as 自指 — the
/// ruling makes loop SHAPE readable from the member list).
fn cycle_reentry(ctx: &EvalContext, reentered: Option<&str>, key: &str) -> Value {
    CYCLES.with(|c| c.set(c.get() + 1));
    let transformed = ctx.chain_transform_taint
        && ctx.entry_hops.get(key).map_or(true, |h| ctx.taint_hops > *h);
    if transformed {
        BottomCause::Divergent.into()
    } else {
        let mut members = ctx.cycle_chain.clone();
        if let Some(name) = reentered {
            members.push(name.to_string());
        }
        crate::value::static_cycle_top(members)
    }
}

/// SPEC_08 §4.1: `.%effect` answer — pure tag atom (tag body without `#`).
/// SPEC_08 §4.1: `.%effect` answer — pure tag atom(s). Multi-tag sets become
/// a normalize_union of tag atoms (display order = alphabetical via §2.4.1).
fn effect_tag_atom(e: EffectTag) -> Value {
    if e.is_pure() {
        return Value::Atom(AtomKind::Tag("pure".to_string()), EffectTag::Pure, None);
    }
    let mut atoms = Vec::new();
    // Alphabetical: io, nondet, state (, cached) — same as Display.
    if e.contains(EffectTag::IO) {
        atoms.push(Value::Atom(
            AtomKind::Tag("io".to_string()),
            EffectTag::Pure,
            None,
        ));
    }
    if e.contains(EffectTag::NonDet) {
        atoms.push(Value::Atom(
            AtomKind::Tag("nondet".to_string()),
            EffectTag::Pure,
            None,
        ));
    }
    if e.contains(EffectTag::State) {
        atoms.push(Value::Atom(
            AtomKind::Tag("state".to_string()),
            EffectTag::Pure,
            None,
        ));
    }
    if e.contains(EffectTag::Cached) {
        atoms.push(Value::Atom(
            AtomKind::Tag("cached".to_string()),
            EffectTag::Pure,
            None,
        ));
    }
    match atoms.len() {
        0 => Value::Atom(AtomKind::Tag("pure".to_string()), EffectTag::Pure, None),
        1 => atoms.into_iter().next().unwrap(),
        _ => crate::value::normalize_union(atoms),
    }
}

pub type BuiltinFn = dyn Fn(Value, &Ouroboros, &mut EvalContext) -> Value + Send + Sync;

#[derive(Clone)]
pub enum Peer {
    Local(Arc<ObjectStore>),
    Remote(String), // TCP address
}

/// Hard cap on **automatic** remote fetch sources (automatic_admission arc).
/// Derived from the measured ~5 s silent-source budget (3 × ≈15 s), not from
/// discovery's 8 or Kademlia's K=20. Manual `connect` remotes and local stores
/// do not consume these slots.
pub const AUTOMATIC_REMOTE_CAP: usize = 3;

/// One process-local automatic remote source, tied to an exact signed
/// advertisement. Not durable; reconstructed from eligible peer-directory
/// records on engine init.
#[derive(Debug, Clone)]
pub struct AutomaticRemote {
    /// `host:port` for [`Peer::Remote`] / `remote_fetch` (no `tcp://` prefix).
    pub addr: String,
    /// Exact signed advertisement identity that justified admission.
    pub ad_source: String,
}

/// How this receiver learned a verified signed advertisement.
///
/// Receiver-local observation only — not trust, correctness, ranking, or
/// address safety. Bound to the exact signed advertisement identity
/// (`ad_source`), not merely to `node_id` or `%hops`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObservationProvenance {
    /// Accepted a valid `#advertise` on a connection whose peer host was observed here.
    Direct,
    /// Learned the signed advertisement through a `#discover` response (relay assertions).
    Relayed,
    /// Absent, legacy, or cleared (e.g. copied workspace / owner mismatch).
    Unknown,
}

impl ObservationProvenance {
    /// Durable spelling (`direct` / `relayed` / `unknown`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Relayed => "relayed",
            Self::Unknown => "unknown",
        }
    }

    /// Parse a durable spelling; unknown tokens and absence map to [`Unknown`].
    pub fn parse(s: &str) -> Self {
        match s {
            "direct" => Self::Direct,
            "relayed" => Self::Relayed,
            _ => Self::Unknown,
        }
    }

    /// Merge rank: higher rank wins for the same exact advertisement.
    /// Direct > Relayed > Unknown. Equal rank allows same-class last-wins.
    fn rank(self) -> u8 {
        match self {
            Self::Direct => 2,
            Self::Relayed => 1,
            Self::Unknown => 0,
        }
    }
}

/// An accepted OODP `#advertise` record (wire advertise / discover index).
/// Written on verify; searched by `#discover`. Still **not** a fetch source
/// (discover_index §5 — consent arc later).
#[derive(Debug, Clone)]
pub struct PeerAdvert {
    pub node_id: String,
    pub public_key_hex: String,
    pub services: Vec<String>,
    /// Observed host + claimed listen port (`host:port`).
    pub addr: String,
    /// Host observed on the connection that carried `#advertise` (unsigned).
    pub observed_host: String,
    pub listen_port: u16,
    pub capacity: i64,
    /// Signed lattice/relay bound (`0..=15`). Never modified after accept.
    pub ttl: i64,
    /// Signed origin timestamp (unix seconds).
    pub ts: i64,
    /// Hops at which this record arrived (`0` for a direct `#advertise`).
    pub hops: i64,
    /// Verbatim n/ source of `%ad` as received (signature included). Relay emits
    /// this byte-for-byte — not a re-serialisation (discover_index §3.3).
    pub ad_source: String,
    pub received_at: std::time::SystemTime,
    pub received_at_unparseable: bool,
    /// Derived affiliation operator public key (64 hex), if a claim verified.
    /// **Never persisted** — rebuilt from `ad_source` (affiliation_claim / #3c-a).
    pub verified_operator_key: Option<String>,
    /// Receiver-local how-this-ad-was-learned (not on the wire / not signed).
    pub provenance: ObservationProvenance,
    /// Receiver-local monotonic admission order (seat_order / REAL_02 §4.2.6.3).
    /// Durable optional key; `0` means absent/legacy. Totals arrival order when
    /// `received_at` only has one-second resolution.
    pub admission_seq: u64,
    pub admission_seq_unparseable: bool,
}

/// Force-memo key (Stage 5): (expr CAID, frame CAID, context CAID | #open).
/// root_caid removed — invalidation is now per-coordinate (Route B, deps).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ForceMemoKey {
    pub expr_caid: ContentHash,
    pub frame_caid: ContentHash,
    pub context_caid: Option<ContentHash>,
    /// Horizon strategy + fuel ceiling must partition the memo: evolve fills
    /// entries under default Blur/10k fuel; observe may re-force the same
    /// expr under `#strict` / low fuel. Without these, a hit returns a
    /// `#blur` under a strategy that should have minted ⊥ (D1 regression
    /// via denser force activity during evolve).
    pub strategy: ObservationStrategy,
    pub fuel_budget: u64,
}

/// Force-memo entry (Stage 5): cached value + coordinate dependencies.
#[derive(Debug, Clone)]
pub struct MemoEntry {
    pub value: Value,
    /// Semantic MBU consumed to produce `value`.  A cache is an implementation
    /// optimisation, not a second billing schedule: a hit must debit the same
    /// semantic work as a miss so cache warmth cannot move a blur horizon.
    pub mbu_cost: u64,
    /// Coordinates (top-level root field names) read during evaluation.
    /// Empty set = C₀ (path-free, $-free — permanent tier).
    pub deps: HashSet<String>,
    /// Q-126 R-8: computing `value` read a `$` (directly or through a hit
    /// that did). A hit notes a `$` read only then: an entry that read none
    /// is the same under every input.
    pub read_dollar: bool,
}

/// REAL_03 §6.6 integrity incident (peer-fetch / store read). Minimal log —
/// not a general diagnostics framework. Printed by the CLI after evaluation.
#[derive(Debug, Clone)]
pub enum IntegrityKind {
    Mismatch,
    Undecodable,
}

#[derive(Debug, Clone)]
pub struct IntegrityIncident {
    pub requested: String,
    /// Peer name, `tcp://…`, `local`, `shadow-scan`, etc.
    pub source: String,
    pub kind: IntegrityKind,
}

/// Standard-library roots this engine can resolve by content digest.
///
/// This is deliberately a table, rather than a current-root comparison: a
/// later engine adds a historical root as data and leaves root decoding alone.
#[derive(Debug, Clone, Default)]
pub struct StandardRootSet {
    by_digest: IndexMap<String, ComboVal>,
}

impl StandardRootSet {
    pub fn from_roots(roots: impl IntoIterator<Item = ComboVal>) -> Self {
        let roots: Vec<ComboVal> = roots.into_iter().collect();
        let mut by_digest = IndexMap::new();
        for root in &roots {
            let digest = hex::encode(Value::Combo(root.clone()).content_hash().digest);
            by_digest.insert(digest, root.clone());
        }
        // Q-083 / D106. The same shape under the frozen v0.84.0 encoding,
        // so an epoch-1 store can still name its standard root.
        crate::bn_serial::with_legacy_identity(|| {
            for root in &roots {
                let digest = hex::encode(Value::Combo(root.clone()).content_hash().digest);
                by_digest.insert(digest, root.clone());
            }
        });
        Self { by_digest }
    }

    pub fn get(&self, digest: &str) -> Option<&ComboVal> {
        self.by_digest.get(digest)
    }

    pub fn contains(&self, digest: &str) -> bool {
        self.by_digest.contains_key(digest)
    }

    pub fn digests(&self) -> impl Iterator<Item = &str> {
        self.by_digest.keys().map(String::as_str)
    }
}

pub struct Ouroboros {
    pub store: ObjectStore,
    /// All standard-library roots this binary ships, indexed by their CAID
    /// digest. Historical compatibility is data in this table.
    pub standard_roots: StandardRootSet,
    pub base_dir: Option<PathBuf>,
    /// This engine can keep a value. False when bound to a workspace that
    /// has no universe (D82 ③): `~%Engine./save` answers `#no_universe`.
    pub holds_universe: bool,
    /// Owns the temp tree for [`Self::new_in_memory`]. Drop removes its `.oo/`.
    _ephemeral_root: Option<tempfile::TempDir>,
    pub unify_memo: RwLock<HashMap<(ContentHash, ContentHash), (Value, (u64, u64))>>,
    pub force_memo: RwLock<HashMap<ForceMemoKey, MemoEntry>>,
    /// Reverse index: coord → memo keys that read this coord.
    pub force_memo_rev: RwLock<HashMap<String, HashSet<ForceMemoKey>>>,
    /// Monotonic count of successfully served force-memo entries. This is
    /// diagnostic state only: it never participates in fuel or CAID.
    force_memo_hit_count: AtomicU64,
    pub builtin_registry: HashMap<String, Arc<BuiltinFn>>,
    pub peers: RwLock<HashMap<String, Peer>>,
    /// Automatic remote fetch sources (admission class). Keyed by `node_id`,
    /// insertion-ordered (incumbent-first). Cap: [`AUTOMATIC_REMOTE_CAP`].
    /// Separate from manual [`Self::peers`]; does not persist.
    pub automatic_remotes: RwLock<IndexMap<String, AutomaticRemote>>,
    /// Wire peer directory (accepted `#advertise` records). Keyed by `node_id`.
    /// Shared with the Kademlia index (routing) — one store, two views.
    pub peer_adverts: RwLock<HashMap<String, PeerAdvert>>,
    /// Kademlia bucket index over `peer_adverts` (kademlia_table arc).
    pub routing: RwLock<crate::routing::RoutingIndex>,
    /// Durable peer-directory file state (line count for 2× compaction).
    pub peer_dir_state: RwLock<crate::peers::PeerDirectoryState>,
    /// Load report from `.oo/peers/directory` at init (serve prints once).
    pub peers_load_report: Option<crate::peers::LoadReport>,
    /// Lazy operator identity. `None` until a signature is needed (or
    /// `oo identity`). In-memory engines pre-fill an ephemeral key and never
    /// touch the operator path.
    identity_cell: RwLock<Option<crate::value::Identity>>,
    /// Lazy **node** identity (keypair for OODP `%from` / `%source`). Independent
    /// of the operator key (who authorises vs which machine answered). Minted
    /// only on first network use / `oo node id` — never on plain run/evolve/commit.
    node_identity_cell: RwLock<Option<crate::value::Identity>>,
    /// When true, `identity()` loads/mints at `OO_IDENTITY` or `~/.oo/identity`.
    /// When false (`new_in_memory`), only the ephemeral key is used.
    identity_persist: bool,
    pub refine_map: RwLock<HashMap<String, Vec<String>>>,
    pub gbb_registry: RwLock<HashMap<String, crate::ladd::GBB>>,
    pub architect_registry: RwLock<std::collections::HashSet<String>>,
    /// Affiliation trust roots from `.oo/discovery.n` (discovery_trust).
    /// Consumed by automatic admission as consent roots only.
    pub affiliation_roots: std::collections::BTreeSet<String>,
    /// SPEC_08 §6 capability lattice. Default NONE; set only via trusted
    /// channel (`set_privilege` / CLI `--privileged`/`--grant`). Never from
    /// in-program n/ code.
    pub privilege: crate::value::Privilege,
    /// Accumulated integrity incidents (條款四). Library is silent; CLI prints.
    pub integrity_log: RwLock<Vec<IntegrityIncident>>,
    /// Union of the effect tags `runPure` has actually DISCHARGED in this
    /// process. Read by `Universe::evolve` into `effect_pending` (SPEC_08
    /// §6.2). Not authorization — only "these tags were overridden".
    ///
    /// ACCEPTOR REPAIR: was an `AtomicBool`. A bool cannot answer the question
    /// commit has to ask — *is the capability now being re-presented the one
    /// this act required?* Measured on the delivered build, a discharge of
    /// `io` was authorised at commit by `--grant effect_override:nondet`.
    pub privileged_discharge_tags: std::sync::atomic::AtomicU8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Gt,
    Lte,
    Gte,
}

impl Ouroboros {
    /// Stage 5 (§5b): invalidate all memo entries that depend on any of the
    /// given coordinates. `"*"` entries are cleared on every call.
    pub fn invalidate_coords(&self, coords: &[String]) {
        if let Ok(mut rev) = self.force_memo_rev.write() {
            if let Ok(mut memo) = self.force_memo.write() {
                for coord in coords {
                    if let Some(keys) = rev.remove(coord) {
                        for k in keys {
                            memo.remove(&k);
                        }
                    }
                }
                if let Some(wildcard_keys) = rev.remove("*") {
                    for k in wildcard_keys {
                        memo.remove(&k);
                    }
                }
            }
        }
    }

    /// Stage 5 (§5b): full clear for coarse events (commit/load/refine).
    pub fn clear_force_memo(&self) {
        forget_kept_records();
        COORDS.with(|m| m.borrow_mut().clear());
        CELL_SEEN.with(|m| m.borrow_mut().clear());
        if let Ok(mut memo) = self.force_memo.write() {
            memo.clear();
        }
        if let Ok(mut rev) = self.force_memo_rev.write() {
            rev.clear();
        }
    }

    /// Number of force-memo entries that have been successfully served by
    /// this engine instance. The counter is intentionally not reset by
    /// invalidation: callers compare before/after snapshots to verify a hit
    /// without making cache warmth observable through the fuel horizon.
    pub fn force_memo_hit_count(&self) -> u64 {
        self.force_memo_hit_count.load(Ordering::Relaxed)
    }

    /// Q-091 / D110: this read asked the universe (a staged or committed
    /// coordinate, or a miss there), not a lexical frame or the standard
    /// root. `_.` marks where it anchors; a live reference is only reached
    /// through a name.
    fn mark_world_read(&self, ctx: &EvalContext, name: &str) {
        // The engine minted every `~%` name; a legacy root that holds its
        // library still holds the engine's names, not the universe's.
        if name.starts_with("~%") {
            return;
        }
        let has = |c: &ComboVal| {
            ["", "/", "@", "~", "~%"].iter().any(|p| {
                let alt = if !p.is_empty() && name.starts_with(p) {
                    name.trim_start_matches(p).to_string()
                } else {
                    format!("{}{}", p, name)
                };
                c.get_field(&alt).is_some() || c.get_local_field(&alt).is_some()
            })
        };
        let in_user = ctx.staged.as_ref().map_or(false, |s| has(s)) || has(&ctx.root);
        // A builtin type name is the engine's; a user type `@T` that is not
        // there yet is a miss in the universe, as any other name is.
        let builtin_type = TypeConstraint::is_type_constraint_path(name)
            && TypeConstraint::is_builtin_type_name(name.trim_start_matches('@'));
        let standard = has(&ctx.standard_root) || builtin_type;
        if in_user || !standard {
            READ_WORLD.with(|c| c.set(true));
        }
    }

    /// Stage 5 (§5a): record a coordinate dependency in the active collector.
    fn record_dep(&self, ctx: &mut EvalContext, coord: &str) {
        if let Some(ref mut deps) = ctx.dep_collector {
            deps.insert(coord.to_string());
        }
    }

    pub fn new_in_memory() -> Self {
        let ephemeral = crate::scratch::ephemeral_store_root().expect("ephemeral store root");
        let store = ObjectStore::init(ephemeral.path()).unwrap();
        let builtins = create_default_builtins();
        // Ephemeral identity only — never read/write the operator path.
        let identity = crate::value::Identity::new_random();
        // No self-appointment into architect_registry (universe_determinism).
        let mut engine = Self {
            store,
            standard_roots: StandardRootSet::default(),
            base_dir: None,
            holds_universe: true,
            _ephemeral_root: Some(ephemeral),
            unify_memo: RwLock::new(HashMap::new()),
            force_memo: RwLock::new(HashMap::new()),
            force_memo_rev: RwLock::new(HashMap::new()),
            force_memo_hit_count: AtomicU64::new(0),
            builtin_registry: builtins,
            peers: RwLock::new(HashMap::new()),
            automatic_remotes: RwLock::new(IndexMap::new()),
            peer_adverts: RwLock::new(HashMap::new()),
            routing: RwLock::new(crate::routing::RoutingIndex::new([0u8; 20])),
            peer_dir_state: RwLock::new(crate::peers::PeerDirectoryState::default()),
            peers_load_report: None,
            identity_cell: RwLock::new(Some(identity)),
            node_identity_cell: RwLock::new(None),
            identity_persist: false,
            refine_map: RwLock::new(HashMap::new()),
            gbb_registry: RwLock::new(HashMap::new()),
            architect_registry: RwLock::new(std::collections::HashSet::new()),
            affiliation_roots: std::collections::BTreeSet::new(),
            privilege: crate::value::Privilege::NONE,
            integrity_log: RwLock::new(Vec::new()),
            privileged_discharge_tags: std::sync::atomic::AtomicU8::new(0),
        };
        engine.standard_roots = engine.shipped_standard_roots();
        engine
    }

    pub fn init(base_dir: &std::path::Path) -> Result<Self> {
        Self::bind(base_dir, true)
    }

    /// Node settings from `base_dir`, values in an ephemeral store. Does not
    /// create a universe in the workspace (D82). `save` answers `#no_universe`.
    pub fn without_universe(base_dir: &std::path::Path) -> Result<Self> {
        Self::bind(base_dir, false)
    }

    fn bind(base_dir: &std::path::Path, hold: bool) -> Result<Self> {
        let (store, ephemeral) = if hold {
            (ObjectStore::init(base_dir)?, None)
        } else {
            let ephemeral = crate::scratch::ephemeral_store_root()?;
            let store = ObjectStore::init(ephemeral.path())?;
            (store, Some(ephemeral))
        };
        crate::store_codec::set_share_frames(store.shares_frames());
        let builtins = create_default_builtins();
        // Lazy identity: do not mint on init (P5 — ordinary work must not
        // create ~/.oo/identity). Loaded on first signature / `oo identity`.
        // Assertion layer: load provisioned whitelist from .oo/architects.json.
        // Unreadable/malformed is a named boundary error (D63), never an
        // empty set: empty is bootstrap-exempt (Q-045 R-1).
        let architects = store.load_architects(base_dir)?;
        // discovery_trust: load affiliation roots loudly (not fail-soft).
        let discovery = crate::discovery_config::DiscoveryConfig::load(base_dir)?;
        // Durable peer directory (advert_persistence): load signed records;
        // restore observations only when the file's owner matches this node.
        // Do not mint a node key here (node_identity P5).
        // Q-054: one read, not two. A file that exists is waited out (Q-051).
        // Still unreadable after that wait is a refusal, not "no key".
        let loaded_node = match crate::value::Identity::node_key_path(base_dir) {
            Ok(path) => crate::value::Identity::load_if_present(&path)?,
            Err(_) => None,
        };
        let this_node_id = loaded_node
            .as_ref()
            .map(|id| id.node_id_caid().to_string());
        let (peer_adverts, routing, peer_dir_state, load_report) =
            crate::peers::load(base_dir, this_node_id.as_deref());
        let node_identity_cell = RwLock::new(loaded_node);
        let oo = Self {
            store,
            standard_roots: StandardRootSet::default(),
            base_dir: Some(base_dir.to_path_buf()),
            holds_universe: hold,
            _ephemeral_root: ephemeral,
            unify_memo: RwLock::new(HashMap::new()),
            force_memo: RwLock::new(HashMap::new()),
            force_memo_rev: RwLock::new(HashMap::new()),
            force_memo_hit_count: AtomicU64::new(0),
            builtin_registry: builtins,
            peers: RwLock::new(HashMap::new()),
            automatic_remotes: RwLock::new(IndexMap::new()),
            peer_adverts: RwLock::new(peer_adverts),
            routing: RwLock::new(routing),
            peer_dir_state: RwLock::new(peer_dir_state),
            peers_load_report: if load_report.log_line.is_some() {
                Some(load_report)
            } else {
                None
            },
            identity_cell: RwLock::new(None),
            node_identity_cell,
            identity_persist: true,
            refine_map: RwLock::new(HashMap::new()),
            gbb_registry: RwLock::new(HashMap::new()),
            architect_registry: RwLock::new(architects),
            affiliation_roots: discovery.affiliation_roots,
            privilege: crate::value::Privilege::NONE,
            integrity_log: RwLock::new(Vec::new()),
            privileged_discharge_tags: std::sync::atomic::AtomicU8::new(0),
        };
        // ACCEPTANCE REPAIR (advert_persistence): the loader takes stored
        // records on trust because it runs before the engine exists. Now that
        // it does, check the signatures — a signed record that nobody checks
        // is an assertion wearing a signature.
        let mut oo = oo;
        oo.standard_roots = oo.shipped_standard_roots();
        let unverifiable = crate::peers::verify_loaded(&oo);
        if let Some(ref mut r) = oo.peers_load_report {
            r.records = r.records.saturating_sub(unverifiable);
            r.unverifiable = unverifiable;
            r.log_line = Some(format!(
                "OODP Peers: loaded {} records, skipped {} damaged, {} unverifiable",
                r.records, r.skipped, unverifiable
            ));
        }
        // Reconstruct automatic remote sources from eligible durable records
        // (no dial — first contact remains the fetch scan).
        oo.reconstruct_automatic_remotes();
        Ok(oo)
    }

    /// Note that a privileged discharge actually occurred, and which active
    /// tags it overrode. Callers must pass `active_part()`; a Pure argument is
    /// ignored, because `runPure` over an already-pure value overrides nothing
    /// and marking it would assert an intervention that never happened.
    pub fn note_privileged_discharge(&self, tags: crate::value::EffectTag) {
        let bits = tags.active_part().to_bits();
        if bits == 0 {
            return;
        }
        self.privileged_discharge_tags
            .fetch_or(bits, std::sync::atomic::Ordering::SeqCst);
    }

    /// Consume the accumulated discharge tags (`Pure` if none since last take).
    pub fn take_privileged_discharge(&self) -> crate::value::EffectTag {
        crate::value::EffectTag::from_bits(
            self.privileged_discharge_tags
                .swap(0, std::sync::atomic::Ordering::SeqCst),
        )
    }

    /// Operator identity for signing. Lazy-loads/mints at the operator path
    /// when `identity_persist`; otherwise returns the ephemeral in-memory key.
    ///
    /// **Only consumer of the private key in the engine after identity_persistence
    /// is `oo refine --sign` (via `authority::sign_refine`).** Language surface
    /// must not obtain it.
    pub fn identity(&self) -> Result<crate::value::Identity> {
        {
            let guard = self
                .identity_cell
                .read()
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            if let Some(ref id) = *guard {
                return Ok(id.clone());
            }
        }
        if !self.identity_persist {
            // Should have been pre-filled; fall back to ephemeral.
            let id = crate::value::Identity::new_random();
            if let Ok(mut w) = self.identity_cell.write() {
                *w = Some(id.clone());
            }
            return Ok(id);
        }
        let path = crate::value::Identity::resolve_path()?;
        let id = crate::value::Identity::load_or_mint(&path)?;
        if let Ok(mut w) = self.identity_cell.write() {
            *w = Some(id.clone());
        }
        Ok(id)
    }

    /// Node keypair for this workspace. Lazy: first network use / `oo node id`.
    ///
    /// Independent of [`Self::identity`] (operator key). Path:
    /// `{OO_NODE_HOME|~/.oo}/nodes/<digest of workspace absolute path>`.
    pub fn node_identity(&self) -> Result<crate::value::Identity> {
        {
            let guard = self
                .node_identity_cell
                .read()
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            if let Some(ref id) = *guard {
                return Ok(id.clone());
            }
        }
        let id = if !self.identity_persist || self.base_dir.is_none() {
            // In-memory / non-persisting engines: ephemeral node key, never on disk.
            crate::value::Identity::new_random()
        } else {
            let ws = self.base_dir.as_ref().unwrap();
            let path = crate::value::Identity::node_key_path(ws)?;
            crate::value::Identity::load_or_mint(&path)?
        };
        if let Ok(mut w) = self.node_identity_cell.write() {
            *w = Some(id.clone());
        }
        Ok(id)
    }

    /// Wire / DHT node id: CAID of the node public key (REAL_02 §4.1).
    pub fn node_id(&self) -> Result<ContentHash> {
        Ok(self.node_identity()?.node_id_caid())
    }

    /// Node id if already loaded or present on disk — **never mints**.
    /// Used by seat rebuild / verify paths that must not create identity.
    pub fn node_id_if_present(&self) -> Option<String> {
        if let Ok(cell) = self.node_identity_cell.read() {
            if let Some(ref id) = *cell {
                return Some(id.node_id_caid().to_string());
            }
        }
        if !self.identity_persist {
            return None;
        }
        let base = self.base_dir.as_ref()?;
        let path = crate::value::Identity::node_key_path(base).ok()?;
        // Same wait as init. A permanent failure stays "unreadable", which
        // this Option cannot name — init already refused that case.
        // Cache a late success so the next call does not wait again.
        match crate::value::Identity::load_if_present(&path).ok().flatten() {
            Some(id) => {
                let node_id = id.node_id_caid().to_string();
                if let Ok(mut cell) = self.node_identity_cell.write() {
                    if cell.is_none() {
                        *cell = Some(id);
                    }
                }
                Some(node_id)
            }
            None => None,
        }
    }

    /// Record an accepted OODP advertisement and update the Kademlia index.
    /// Appends to `.oo/peers/directory` when this engine has a workspace.
    /// Returns log lines (routing insert / full-drop + peers append/compact).
    ///
    /// For the **same** exact signed advertisement (`ad_source`), provenance
    /// merge precedence is Direct > Relayed > Unknown. A lower-ranked arrival
    /// does not replace the live record and is not durable-appended. A
    /// **different** signed advertisement for the same `node_id` replaces
    /// under the existing last-wins policy and keeps its own provenance.
    pub fn record_peer_advert(&self, mut advert: PeerAdvert) -> Result<Vec<String>> {
        let node_id = advert.node_id.clone();
        let pk_hex = advert.public_key_hex.clone();

        // Exact-ad provenance merge before insert / durable append.
        let accept = if let Ok(dir) = self.peer_adverts.read() {
            match dir.get(&node_id) {
                Some(existing) if existing.ad_source == advert.ad_source => {
                    advert.provenance.rank() >= existing.provenance.rank()
                }
                _ => true,
            }
        } else {
            true
        };
        if !accept {
            return Ok(Vec::new());
        }

        // Total arrival order for seat rebuild (additive durable field).
        if advert.admission_seq == 0 {
            if let Ok(mut st) = self.peer_dir_state.write() {
                advert.admission_seq = st.alloc_admission_seq();
            }
        }

        let replaced = match self.peer_adverts.write() {
            Ok(mut dir) => dir.insert(node_id.clone(), advert.clone()),
            Err(_) => {
                return Err(anyhow::anyhow!(
                    "cannot record peer: the peer directory lock was poisoned"
                ));
            }
        };
        let mut logs = Vec::new();
        if let Some(ref base) = self.base_dir {
            let self_caid = match self.node_id() {
                Ok(id) => id,
                Err(e) => {
                    self.restore_recorded_peer(replaced, node_id);
                    return Err(e);
                }
            };
            let sid = crate::routing::routing_id_from_caid(&self_caid);
            if let Ok(mut rt) = self.routing.write() {
                if rt.self_id_hex.is_empty() || rt.self_id_hex == hex::encode([0u8; 20]) {
                    *rt = crate::routing::RoutingIndex::new(sid);
                }
                if let Some(rid) = crate::routing::routing_id_from_pubkey_hex(&pk_hex) {
                    logs = rt.insert(&node_id, rid);
                }
            }
            // Clone under the read lock, then drop it before taking the
            // directory-state write lock or appending. Holding the read
            // guard across either of those waits forever on this thread.
            let live = match self.peer_adverts.read() {
                Ok(dir) => dir.clone(),
                Err(_) => {
                    self.restore_recorded_peer(replaced, node_id);
                    return Err(anyhow::anyhow!(
                        "cannot record peer: the peer directory lock was poisoned"
                    ));
                }
            };
            let appended = match self.peer_dir_state.write() {
                Ok(mut st) => crate::peers::append(
                    base,
                    &self_caid.to_string(),
                    &advert,
                    &live,
                    &mut st,
                ),
                Err(_) => Err(anyhow::anyhow!(
                    "cannot record peer: the peer directory lock was poisoned"
                )),
            };
            match appended {
                Ok(peer_logs) => logs.extend(peer_logs),
                Err(e) => {
                    self.restore_recorded_peer(replaced, node_id);
                    return Err(e);
                }
            }
        }
        // Admission is process-local and never dials (lazy until fetch).
        self.consider_automatic_admission(&advert);
        Ok(logs)
    }

    fn restore_recorded_peer(&self, replaced: Option<PeerAdvert>, node_id: String) {
        if let Ok(mut dir) = self.peer_adverts.write() {
            match replaced {
                Some(old) => {
                    dir.insert(node_id, old);
                }
                None => {
                    dir.remove(&node_id);
                }
            }
        }
    }

    /// Whether this exact advertisement is eligible for automatic remote
    /// admission under the current roots and clock. Does not dial.
    pub fn eligible_for_automatic_admission(&self, advert: &PeerAdvert) -> bool {
        if advert.provenance != ObservationProvenance::Direct {
            return false;
        }
        if advert.observed_host.is_empty() || advert.listen_port == 0 {
            return false;
        }
        // Signature / identity / literal / TTL / freshness ladder.
        if crate::oodp::verify_stored_ad(self, &advert.ad_source).is_err() {
            return false;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let Some(op) = crate::oodp::verified_operator_of_ad_source(
            self,
            &advert.ad_source,
            &advert.node_id,
            now,
        ) else {
            return false;
        };
        self.affiliation_roots.contains(&op)
    }

    fn automatic_source_addr(advert: &PeerAdvert) -> String {
        if !advert.addr.is_empty() {
            advert.addr.clone()
        } else {
            format!("{}:{}", advert.observed_host, advert.listen_port)
        }
    }

    /// Insert, refresh, or drop the automatic source for `advert`'s `node_id`.
    /// Cap is automatic-only; overflow never evicts incumbents. No network I/O.
    pub fn consider_automatic_admission(&self, advert: &PeerAdvert) {
        let node_id = advert.node_id.clone();
        if !self.eligible_for_automatic_admission(advert) {
            if let Ok(mut auto) = self.automatic_remotes.write() {
                auto.shift_remove(&node_id);
            }
            return;
        }
        let entry = AutomaticRemote {
            addr: Self::automatic_source_addr(advert),
            ad_source: advert.ad_source.clone(),
        };
        let Ok(mut auto) = self.automatic_remotes.write() else {
            return;
        };
        if auto.contains_key(&node_id) {
            // Same node, still eligible: refresh address / exact-ad identity.
            auto.insert(node_id, entry);
            return;
        }
        if auto.len() >= AUTOMATIC_REMOTE_CAP {
            // Incumbent-first: free slots only; no eviction by capacity/freshness.
            return;
        }
        auto.insert(node_id, entry);
    }

    /// Rebuild automatic remotes from the live peer directory after load.
    /// Incumbent order is total arrival order (`admission_seq` / §4.2.6.3),
    /// not raw `node_id`. Does not dial.
    pub fn reconstruct_automatic_remotes(&self) {
        if let Ok(mut auto) = self.automatic_remotes.write() {
            auto.clear();
        }
        let mut sorted: Vec<PeerAdvert> = if let Ok(dir) = self.peer_adverts.read() {
            dir.values().cloned().collect()
        } else {
            return;
        };
        // Never mint: ordinary eval/run must not create node identity.
        let self_id = self.node_id_if_present();
        sorted.sort_by(|a, b| crate::peers::cmp_admission_order(a, b, self_id.as_deref()));
        for adv in &sorted {
            self.consider_automatic_admission(adv);
        }
    }

    /// Drop automatic sources that no longer match an eligible exact ad.
    /// Called before unnamed fetch scans. Does not backfill free slots.
    pub fn revalidate_automatic_remotes(&self) {
        let snapshot: Vec<(String, AutomaticRemote)> =
            if let Ok(auto) = self.automatic_remotes.read() {
                auto.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
            } else {
                return;
            };
        for (node_id, auto) in snapshot {
            let still = if let Ok(dir) = self.peer_adverts.read() {
                match dir.get(&node_id) {
                    Some(adv)
                        if adv.ad_source == auto.ad_source
                            && self.eligible_for_automatic_admission(adv) =>
                    {
                        true
                    }
                    _ => false,
                }
            } else {
                false
            };
            if !still {
                if let Ok(mut map) = self.automatic_remotes.write() {
                    map.shift_remove(&node_id);
                }
            }
        }
    }

    /// Record a REAL_03 §6.6 integrity incident (never silently drop a verdict).
    pub fn record_integrity(&self, requested: &ContentHash, source: &str, kind: IntegrityKind) {
        if let Ok(mut log) = self.integrity_log.write() {
            log.push(IntegrityIncident {
                requested: requested.to_string(),
                source: source.to_string(),
                kind,
            });
        }
    }

    /// Drain incidents for CLI display (stderr). Clears the log.
    pub fn take_integrity_incidents(&self) -> Vec<IntegrityIncident> {
        self.integrity_log
            .write()
            .map(|mut log| std::mem::take(&mut *log))
            .unwrap_or_default()
    }

    /// Trusted-channel only. No in-program n/ path may call this.
    pub fn set_privilege(&mut self, privilege: crate::value::Privilege) {
        self.privilege = privilege;
    }

    /// Back-compat shim: `true` → full grant, `false` → NONE.
    pub fn set_privileged(&mut self, privileged: bool) {
        self.privilege = if privileged {
            crate::value::Privilege::all()
        } else {
            crate::value::Privilege::NONE
        };
    }

    /// Union a grant into the horizon capability (CLI `--grant` accumulation).
    pub fn grant_privilege(&mut self, grant: crate::value::Privilege) {
        self.privilege = self.privilege.union(grant);
    }

    fn is_list(&self, v: &Value, ctx: &mut EvalContext) -> bool {
        let fv = self.force(v.clone(), ctx);
        match fv.collapse() {
            Value::Combo(cv) => cv
                .get_field("%kind")
                .map(|k| {
                    let ks = self.force(k.clone(), ctx).to_string_plain();
                    ks.trim_start_matches('#') == "list"
                })
                .unwrap_or(false),
            _ => false,
        }
    }

    /// Ruling B: `/ %differential.1/.2/.3` are not plain identifiers.
    /// Rename in-place on a clone of the v0.22 root so the historical
    /// spelling stays loadable.
    fn rename_engine_differential_keys(root: &mut ComboVal) {
        let Some(Value::Combo(eng)) = root.system.get_mut("Engine") else {
            return;
        };
        for i in 1u8..=3 {
            let old = format!("%differential.{i}");
            if let Some(v) = eng.rules.shift_remove(&old) {
                eng.rules.insert(format!("differential_{i}"), v);
            }
        }
    }

    /// O64 / O65 / O66 on a clone of the quoted-names root. The v0.22
    /// builder and the quoted-names spelling stay loadable as history.
    fn apply_shelf_rulings(root: &mut ComboVal) {
        // O64: the module for type `str` is `~%Str`.
        if let Some(v) = root.system.shift_remove("String") {
            root.system.insert("Str".to_string(), v);
        }
        // O65: `/add` is not a top-level rule; it lives in `~%Math`.
        root.rules.shift_remove("add");
        // O66: do not synthesise an empty `~%Official` shell.
        root.system.shift_remove("Official");
    }

    /// The v0.22 standard-library root. Keep this builder after a future
    /// library change so that `shipped_standard_roots` can retain it as data.
    fn v0_22_standard_root() -> ComboVal {
        let mut fields = IndexMap::new();
        let add_morph = Value::Combo(ComboVal::new(
            IndexMap::from_iter(vec![
                (
                    "%morphism".to_string(),
                    Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                ),
                (
                    "%builtin".to_string(),
                    Value::Atom(AtomKind::Str("math.add".to_string()), EffectTag::Pure, None),
                ),
            ]),
            true,
            IndexMap::new(),
            EffectTag::Pure,
            vec![],
        ));
        fields.insert("/add".to_string(), add_morph.clone());

        let mut math_builtins = IndexMap::new();
        math_builtins.insert("/add".to_string(), add_morph);
        let math_morphisms = vec![
            ("/sub", "math.sub"),
            ("/mul", "math.mul"),
            ("/div", "math.div"),
            ("/rem", "math.rem"),
            ("/abs", "math.abs"),
            ("/bits", "math.bits"),
            ("/pow", "math.pow"),
            ("/sqrt", "math.sqrt"),
            ("/bitAnd", "math.bitAnd"),
            ("/bitOr", "math.bitOr"),
            ("/bitXor", "math.bitXor"),
            ("/bitNot", "math.bitNot"),
            ("/shl", "math.shl"),
            ("/shr", "math.shr"),
            ("/exp", "math.exp"),
            ("/ln", "math.ln"),
            ("/sin", "math.sin"),
            ("/cos", "math.cos"),
            ("/eml", "math.eml"),
            // Phase 19 (previously missing from module)
            ("/min", "math.min"),
            ("/max", "math.max"),
            ("/floor", "math.floor"),
            ("/ceil", "math.ceil"),
            ("/round", "math.round"),
            ("/clamp", "math.clamp"),
            // Phase 27
            ("/gcd", "math.gcd"),
            ("/lcm", "math.lcm"),
            ("/sign", "math.sign"),
            ("/log2", "math.log2"),
            ("/log10", "math.log10"),
            // Phase 35
            ("/factorial", "math.factorial"),
            ("/choose", "math.choose"),
            ("/is_prime", "math.is_prime"),
            ("/pow_mod", "math.pow_mod"),
            // Phase 45
            ("/atan2", "math.atan2"),
            ("/hypot", "math.hypot"),
            ("/sinh", "math.sinh"),
            ("/cosh", "math.cosh"),
            ("/tanh", "math.tanh"),
            ("/trunc", "math.trunc"),
            ("/fract", "math.fract"),
            ("/to_float", "math.to_float"),
            // Order wave W1 (SPEC_09 §3): numeric order predicates.
            ("/lt", "math.lt"),
            ("/lte", "math.lte"),
            ("/gt", "math.gt"),
            ("/gte", "math.gte"),
        ];
        for (n, b) in math_morphisms {
            math_builtins.insert(
                n.to_string(),
                Value::Combo(ComboVal::new(
                    IndexMap::from_iter(vec![
                        (
                            "%morphism".to_string(),
                            Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                        ),
                        (
                            "%builtin".to_string(),
                            Value::Atom(AtomKind::Str(b.to_string()), EffectTag::Pure, None),
                        ),
                    ]),
                    true,
                    IndexMap::new(),
                    EffectTag::Pure,
                    vec![],
                )),
            );
        }
        math_builtins.insert(
            "/random".to_string(),
            Value::Combo(ComboVal::new(
                IndexMap::from_iter(vec![
                    (
                        "%morphism".to_string(),
                        Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                    ),
                    (
                        "%builtin".to_string(),
                        Value::Atom(
                            AtomKind::Str("math.random".to_string()),
                            EffectTag::Pure,
                            None,
                        ),
                    ),
                ]),
                true,
                IndexMap::new(),
                EffectTag::NonDet,
                vec![],
            )),
        );
        math_builtins.insert(
            "one".to_string(),
            Value::Atom(AtomKind::Int(1.into()), EffectTag::Pure, None),
        );
        fields.insert(
            "~%Math".to_string(),
            Value::Combo(ComboVal::new(
                math_builtins,
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );

        let mut cond_fields = IndexMap::new();
        let cond_morphisms = vec![
            ("/if", "cond.if"),
            ("/cond", "cond.cond"),
            ("/match", "cond.match"),
        ];
        for (n, b) in cond_morphisms {
            cond_fields.insert(
                n.to_string(),
                Value::Combo(ComboVal::new(
                    IndexMap::from_iter(vec![
                        (
                            "%morphism".to_string(),
                            Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                        ),
                        (
                            "%builtin".to_string(),
                            Value::Atom(AtomKind::Str(b.to_string()), EffectTag::Pure, None),
                        ),
                    ]),
                    true,
                    IndexMap::new(),
                    EffectTag::Pure,
                    vec![],
                )),
            );
        }
        fields.insert(
            "~%Cond".to_string(),
            Value::Combo(ComboVal::new(
                cond_fields,
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );

        let mut list_fields = IndexMap::new();
        let list_morphisms = vec![
            ("/map", "list.map"),
            ("/filter", "list.filter"),
            ("/fold", "list.fold"),
            ("/len", "list.len"),
            ("/concat", "list.concat"),
            ("/at", "list.at"),
            ("/sort", "list.sort"),
            ("/reverse", "list.reverse"),
            ("/slice", "list.slice"),
            ("/zip", "list.zip"),
            // Phase 17
            ("/flat_map", "list.flat_map"),
            // Phase 18
            ("/any", "list.any"),
            ("/all", "list.all"),
            ("/find", "list.find"),
            ("/head", "list.head"),
            ("/tail", "list.tail"),
            ("/take", "list.take"),
            ("/drop", "list.drop"),
            // Phase 19
            ("/count", "list.count"),
            ("/zip_with", "list.zip_with"),
            // Phase 22
            ("/partition", "list.partition"),
            ("/flatten", "list.flatten"),
            ("/sum", "list.sum"),
            ("/min_by", "list.min_by"),
            ("/max_by", "list.max_by"),
            // Phase 25
            ("/unique", "list.unique"),
            ("/range", "list.range"),
            ("/reduce", "list.reduce"),
            // Phase 28
            ("/group_by", "list.group_by"),
            ("/chunk", "list.chunk"),
            ("/window", "list.window"),
            // Phase 35
            ("/enumerate", "list.enumerate"),
            ("/sort_by", "list.sort_by"),
            ("/dedup", "list.dedup"),
            ("/intersperse", "list.intersperse"),
            // Phase 45
            ("/scan", "list.scan"),
            ("/take_while", "list.take_while"),
            ("/drop_while", "list.drop_while"),
            ("/product", "list.product"),
            ("/transpose", "list.transpose"),
        ];
        for (n, b) in list_morphisms {
            list_fields.insert(
                n.to_string(),
                Value::Combo(ComboVal::new(
                    IndexMap::from_iter(vec![
                        (
                            "%morphism".to_string(),
                            Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                        ),
                        (
                            "%builtin".to_string(),
                            Value::Atom(AtomKind::Str(b.to_string()), EffectTag::Pure, None),
                        ),
                    ]),
                    true,
                    IndexMap::new(),
                    EffectTag::Pure,
                    vec![],
                )),
            );
        }
        fields.insert(
            "~%List".to_string(),
            Value::Combo(ComboVal::new(
                list_fields,
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );

        let mut string_fields = IndexMap::new();
        let string_morphisms = vec![
            ("/concat", "str.concat"),
            ("/split", "str.split"),
            ("/join", "str.join"),
            ("/trim", "str.trim"),
            ("/len", "str.len"),
            ("/replace", "str.replace"),
            ("/to_lower", "str.to_lower"),
            ("/to_upper", "str.to_upper"),
            ("/starts_with", "str.starts_with"),
            ("/ends_with", "str.ends_with"),
            ("/contains", "str.contains"),
            // Phase 19
            ("/parse_int", "str.parse_int"),
            ("/from_int", "str.from_int"),
            ("/repeat", "str.repeat"),
            // Phase 21
            ("/format", "str.format"),
            // Phase 25
            ("/char_at", "str.char_at"),
            ("/chars", "str.chars"),
            // Phase 27
            ("/index_of", "str.index_of"),
            ("/pad_left", "str.pad_left"),
            ("/pad_right", "str.pad_right"),
            ("/trim_start", "str.trim_start"),
            ("/trim_end", "str.trim_end"),
            // Phase 32
            ("/reverse", "str.reverse"),
            ("/count", "str.count"),
            ("/slice", "str.slice"),
            ("/is_empty", "str.is_empty"),
            ("/parse_float", "str.parse_float"),
            ("/lines", "str.lines"),
            // Phase 45
            ("/encode_uri", "str.encode_uri"),
            ("/decode_uri", "str.decode_uri"),
            ("/levenshtein", "str.levenshtein"),
            ("/word_count", "str.word_count"),
            ("/title_case", "str.title_case"),
        ];
        for (n, b) in string_morphisms {
            string_fields.insert(
                n.to_string(),
                Value::Combo(ComboVal::new(
                    IndexMap::from_iter(vec![
                        (
                            "%morphism".to_string(),
                            Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                        ),
                        (
                            "%builtin".to_string(),
                            Value::Atom(AtomKind::Str(b.to_string()), EffectTag::Pure, None),
                        ),
                    ]),
                    true,
                    IndexMap::new(),
                    EffectTag::Pure,
                    vec![],
                )),
            );
        }
        fields.insert(
            "~%String".to_string(),
            Value::Combo(ComboVal::new(
                string_fields,
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );

        let mut time_fields = IndexMap::new();
        time_fields.insert(
            "/now".to_string(),
            Value::Combo(ComboVal::new(
                IndexMap::from_iter(vec![
                    (
                        "%morphism".to_string(),
                        Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                    ),
                    (
                        "%builtin".to_string(),
                        Value::Atom(AtomKind::Str("time.now".to_string()), EffectTag::Pure, None),
                    ),
                ]),
                true,
                IndexMap::new(),
                EffectTag::IO,
                vec![],
            )),
        );
        let time_morphisms = vec![
            ("/format", "time.format"),
            ("/diff", "time.diff"),
            ("/add_ms", "time.add_ms"),
            // Phase 45
            ("/parse", "time.parse"),
            ("/to_iso8601", "time.to_iso8601"),
            ("/add_days", "time.add_days"),
            ("/add_hours", "time.add_hours"),
            ("/weekday", "time.weekday"),
        ];
        for (n, b) in time_morphisms {
            time_fields.insert(
                n.to_string(),
                Value::Combo(ComboVal::new(
                    IndexMap::from_iter(vec![
                        (
                            "%morphism".to_string(),
                            Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                        ),
                        (
                            "%builtin".to_string(),
                            Value::Atom(AtomKind::Str(b.to_string()), EffectTag::Pure, None),
                        ),
                    ]),
                    true,
                    IndexMap::new(),
                    EffectTag::Pure,
                    vec![],
                )),
            );
        }
        fields.insert(
            "~%Time".to_string(),
            Value::Combo(ComboVal::new(
                time_fields,
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );

        let mut bytes_fields = IndexMap::new();
        let bytes_morphisms = vec![
            ("/from_str", "bytes.from_str"),
            ("/to_str", "bytes.to_str"),
            ("/len", "bytes.len"),
            ("/at", "bytes.at"),
            ("/concat", "bytes.concat"),
            ("/slice", "bytes.slice"),
            ("/to_hex", "bytes.to_hex"),
            ("/from_hex", "bytes.from_hex"),
            // Phase 32
            ("/sha256", "bytes.sha256"),
            ("/base64_encode", "bytes.base64_encode"),
            ("/base64_decode", "bytes.base64_decode"),
            ("/hmac_sha256", "bytes.hmac_sha256"),
        ];
        for (n, b) in bytes_morphisms {
            bytes_fields.insert(
                n.to_string(),
                Value::Combo(ComboVal::new(
                    IndexMap::from_iter(vec![
                        (
                            "%morphism".to_string(),
                            Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                        ),
                        (
                            "%builtin".to_string(),
                            Value::Atom(AtomKind::Str(b.to_string()), EffectTag::Pure, None),
                        ),
                    ]),
                    true,
                    IndexMap::new(),
                    EffectTag::Pure,
                    vec![],
                )),
            );
        }
        fields.insert(
            "~%Bytes".to_string(),
            Value::Combo(ComboVal::new(
                bytes_fields,
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );

        let mut regex_fields = IndexMap::new();
        let regex_morphisms = vec![
            ("/match", "regex.match"),
            ("/find", "regex.find"),
            ("/replace", "regex.replace"),
            ("/split", "regex.split"),
        ];
        for (n, b) in regex_morphisms {
            regex_fields.insert(
                n.to_string(),
                Value::Combo(ComboVal::new(
                    IndexMap::from_iter(vec![
                        (
                            "%morphism".to_string(),
                            Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                        ),
                        (
                            "%builtin".to_string(),
                            Value::Atom(AtomKind::Str(b.to_string()), EffectTag::Pure, None),
                        ),
                    ]),
                    true,
                    IndexMap::new(),
                    EffectTag::Pure,
                    vec![],
                )),
            );
        }
        fields.insert(
            "~%Regex".to_string(),
            Value::Combo(ComboVal::new(
                regex_fields,
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );

        let mut json_fields = IndexMap::new();
        let json_morphisms = vec![
            ("/parse", "json.parse"),
            ("/stringify", "json.stringify"),
            ("/get", "json.get"),
            ("/keys", "json.keys"),
        ];
        for (n, b) in json_morphisms {
            json_fields.insert(
                n.to_string(),
                Value::Combo(ComboVal::new(
                    IndexMap::from_iter(vec![
                        (
                            "%morphism".to_string(),
                            Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                        ),
                        (
                            "%builtin".to_string(),
                            Value::Atom(AtomKind::Str(b.to_string()), EffectTag::Pure, None),
                        ),
                    ]),
                    true,
                    IndexMap::new(),
                    EffectTag::Pure,
                    vec![],
                )),
            );
        }
        fields.insert(
            "~%Json".to_string(),
            Value::Combo(ComboVal::new(
                json_fields,
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );

        let mut io_fields = IndexMap::new();
        let io_morphisms = vec![
            ("/read_file", "io.read_file"),
            ("/write_file", "io.write_file"),
            ("/exists", "io.exists"),
            ("/append_file", "io.append_file"),
        ];
        for (n, b) in io_morphisms {
            io_fields.insert(
                n.to_string(),
                Value::Combo(ComboVal::new(
                    IndexMap::from_iter(vec![
                        (
                            "%morphism".to_string(),
                            Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                        ),
                        (
                            "%builtin".to_string(),
                            Value::Atom(AtomKind::Str(b.to_string()), EffectTag::Pure, None),
                        ),
                    ]),
                    true,
                    IndexMap::new(),
                    EffectTag::IO,
                    vec![],
                )),
            );
        }
        fields.insert(
            "~%Io".to_string(),
            Value::Combo(ComboVal::new(
                io_fields,
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );

        let mut env_fields = IndexMap::new();
        let env_morphisms = vec![
            ("/get", "env.get"),
            ("/args", "env.args"),
            ("/cwd", "env.cwd"),
        ];
        for (n, b) in env_morphisms {
            env_fields.insert(
                n.to_string(),
                Value::Combo(ComboVal::new(
                    IndexMap::from_iter(vec![
                        (
                            "%morphism".to_string(),
                            Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                        ),
                        (
                            "%builtin".to_string(),
                            Value::Atom(AtomKind::Str(b.to_string()), EffectTag::Pure, None),
                        ),
                    ]),
                    true,
                    IndexMap::new(),
                    EffectTag::IO,
                    vec![],
                )),
            );
        }
        fields.insert(
            "~%Env".to_string(),
            Value::Combo(ComboVal::new(
                env_fields,
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );

        let mut process_fields = IndexMap::new();
        let process_morphisms = vec![("/exit", "process.exit"), ("/pid", "process.pid")];
        for (n, b) in process_morphisms {
            process_fields.insert(
                n.to_string(),
                Value::Combo(ComboVal::new(
                    IndexMap::from_iter(vec![
                        (
                            "%morphism".to_string(),
                            Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                        ),
                        (
                            "%builtin".to_string(),
                            Value::Atom(AtomKind::Str(b.to_string()), EffectTag::Pure, None),
                        ),
                    ]),
                    true,
                    IndexMap::new(),
                    EffectTag::IO,
                    vec![],
                )),
            );
        }
        fields.insert(
            "~%Process".to_string(),
            Value::Combo(ComboVal::new(
                process_fields,
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );

        let mut path_fields = IndexMap::new();
        let path_morphisms = vec![
            ("/join", "path.join"),
            ("/dirname", "path.dirname"),
            ("/basename", "path.basename"),
            ("/extension", "path.extension"),
            ("/is_absolute", "path.is_absolute"),
        ];
        for (n, b) in path_morphisms {
            path_fields.insert(
                n.to_string(),
                Value::Combo(ComboVal::new(
                    IndexMap::from_iter(vec![
                        (
                            "%morphism".to_string(),
                            Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                        ),
                        (
                            "%builtin".to_string(),
                            Value::Atom(AtomKind::Str(b.to_string()), EffectTag::Pure, None),
                        ),
                    ]),
                    true,
                    IndexMap::new(),
                    EffectTag::Pure,
                    vec![],
                )),
            );
        }
        fields.insert(
            "~%Path".to_string(),
            Value::Combo(ComboVal::new(
                path_fields,
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );

        // ~%Query module
        let mut query_fields = IndexMap::new();
        let qmorph = |name: &str, id: &str, eff: EffectTag| -> Value {
            let mut f = IndexMap::new();
            f.insert(
                "%morphism".to_string(),
                Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
            );
            f.insert(
                "%builtin".to_string(),
                Value::Atom(AtomKind::Str(id.to_string()), EffectTag::Pure, None),
            );
            f.insert(
                "%kind".to_string(),
                Value::Atom(AtomKind::Tag("logic".to_string()), EffectTag::Pure, None),
            );
            Value::Combo(ComboVal::new(f, true, IndexMap::new(), eff, vec![]))
        };
        query_fields.insert(
            "/select".to_string(),
            qmorph("/select", "query.select", EffectTag::Pure),
        );
        query_fields.insert(
            "/where".to_string(),
            qmorph("/where", "query.where", EffectTag::IO),
        );
        query_fields.insert(
            "/pluck".to_string(),
            qmorph("/pluck", "query.pluck", EffectTag::Pure),
        );
        query_fields.insert(
            "/deep_merge".to_string(),
            qmorph("/deep_merge", "query.deep_merge", EffectTag::Pure),
        );
        let query_module = Value::Combo(ComboVal::new(
            query_fields,
            true,
            IndexMap::new(),
            EffectTag::Pure,
            vec![],
        ));
        fields.insert("~%Query".to_string(), query_module);

        // ~%Diff module
        let mut diff_fields = IndexMap::new();
        let dmorph = |name: &str, id: &str, eff: EffectTag| -> Value {
            let mut f = IndexMap::new();
            f.insert(
                "%morphism".to_string(),
                Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
            );
            f.insert(
                "%builtin".to_string(),
                Value::Atom(AtomKind::Str(id.to_string()), EffectTag::Pure, None),
            );
            f.insert(
                "%kind".to_string(),
                Value::Atom(AtomKind::Tag("logic".to_string()), EffectTag::Pure, None),
            );
            Value::Combo(ComboVal::new(f, true, IndexMap::new(), eff, vec![]))
        };
        diff_fields.insert(
            "/diff".to_string(),
            dmorph("/diff", "diff.diff", EffectTag::Pure),
        );
        diff_fields.insert(
            "/patch".to_string(),
            dmorph("/patch", "diff.patch", EffectTag::Pure),
        );
        diff_fields.insert(
            "/is_compatible".to_string(),
            dmorph("/is_compatible", "diff.is_compatible", EffectTag::Pure),
        );
        let diff_module = Value::Combo(ComboVal::new(
            diff_fields,
            true,
            IndexMap::new(),
            EffectTag::Pure,
            vec![],
        ));
        fields.insert("~%Diff".to_string(), diff_module);

        // ~%Set module
        let mut set_fields = IndexMap::new();
        let smorph = |name: &str, id: &str, eff: EffectTag| -> Value {
            let mut f = IndexMap::new();
            f.insert(
                "%morphism".to_string(),
                Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
            );
            f.insert(
                "%builtin".to_string(),
                Value::Atom(AtomKind::Str(id.to_string()), EffectTag::Pure, None),
            );
            f.insert(
                "%kind".to_string(),
                Value::Atom(AtomKind::Tag("logic".to_string()), EffectTag::Pure, None),
            );
            Value::Combo(ComboVal::new(f, true, IndexMap::new(), eff, vec![]))
        };
        set_fields.insert(
            "/from_list".to_string(),
            smorph("/from_list", "set.from_list", EffectTag::Pure),
        );
        set_fields.insert(
            "/union".to_string(),
            smorph("/union", "set.union", EffectTag::Pure),
        );
        set_fields.insert(
            "/intersection".to_string(),
            smorph("/intersection", "set.intersection", EffectTag::Pure),
        );
        set_fields.insert(
            "/difference".to_string(),
            smorph("/difference", "set.difference", EffectTag::Pure),
        );
        set_fields.insert(
            "/is_subset".to_string(),
            smorph("/is_subset", "set.is_subset", EffectTag::Pure),
        );
        set_fields.insert(
            "/is_superset".to_string(),
            smorph("/is_superset", "set.is_superset", EffectTag::Pure),
        );
        set_fields.insert(
            "/is_disjoint".to_string(),
            smorph("/is_disjoint", "set.is_disjoint", EffectTag::Pure),
        );
        set_fields.insert(
            "/contains".to_string(),
            smorph("/contains", "set.contains", EffectTag::Pure),
        );
        let set_module = Value::Combo(ComboVal::new(
            set_fields,
            true,
            IndexMap::new(),
            EffectTag::Pure,
            vec![],
        ));
        fields.insert("~%Set".to_string(), set_module);

        // ~%Stat module
        let mut stat_fields = IndexMap::new();
        stat_fields.insert(
            "/mean".to_string(),
            smorph("/mean", "stat.mean", EffectTag::Pure),
        );
        stat_fields.insert(
            "/variance".to_string(),
            smorph("/variance", "stat.variance", EffectTag::Pure),
        );
        stat_fields.insert(
            "/std_dev".to_string(),
            smorph("/std_dev", "stat.std_dev", EffectTag::Pure),
        );
        stat_fields.insert(
            "/median".to_string(),
            smorph("/median", "stat.median", EffectTag::Pure),
        );
        stat_fields.insert(
            "/percentile".to_string(),
            smorph("/percentile", "stat.percentile", EffectTag::Pure),
        );
        stat_fields.insert(
            "/histogram".to_string(),
            smorph("/histogram", "stat.histogram", EffectTag::Pure),
        );
        let stat_module = Value::Combo(ComboVal::new(
            stat_fields,
            true,
            IndexMap::new(),
            EffectTag::Pure,
            vec![],
        ));
        fields.insert("~%Stat".to_string(), stat_module);

        // ~%Csv module
        let mut csv_fields = IndexMap::new();
        csv_fields.insert(
            "/parse".to_string(),
            smorph("/parse", "csv.parse", EffectTag::Pure),
        );
        csv_fields.insert(
            "/parse_with_headers".to_string(),
            smorph(
                "/parse_with_headers",
                "csv.parse_with_headers",
                EffectTag::Pure,
            ),
        );
        csv_fields.insert(
            "/stringify".to_string(),
            smorph("/stringify", "csv.stringify", EffectTag::Pure),
        );
        csv_fields.insert(
            "/read_csv".to_string(),
            smorph("/read_csv", "csv.read_csv", EffectTag::IO),
        );
        let csv_module = Value::Combo(ComboVal::new(
            csv_fields,
            true,
            IndexMap::new(),
            EffectTag::Pure,
            vec![],
        ));
        fields.insert("~%Csv".to_string(), csv_module);

        // ~%Url module
        let mut url_fields = IndexMap::new();
        url_fields.insert(
            "/parse".to_string(),
            smorph("/parse", "url.parse", EffectTag::Pure),
        );
        url_fields.insert(
            "/encode".to_string(),
            smorph("/encode", "url.encode", EffectTag::Pure),
        );
        url_fields.insert(
            "/decode".to_string(),
            smorph("/decode", "url.decode", EffectTag::Pure),
        );
        url_fields.insert(
            "/join".to_string(),
            smorph("/join", "url.join", EffectTag::Pure),
        );
        url_fields.insert(
            "/query_params".to_string(),
            smorph("/query_params", "url.query_params", EffectTag::Pure),
        );
        let url_module = Value::Combo(ComboVal::new(
            url_fields,
            true,
            IndexMap::new(),
            EffectTag::Pure,
            vec![],
        ));
        fields.insert("~%Url".to_string(), url_module);

        // ~%Toml module
        let mut toml_fields = IndexMap::new();
        toml_fields.insert(
            "/parse".to_string(),
            smorph("/parse", "toml.parse", EffectTag::Pure),
        );
        toml_fields.insert(
            "/stringify".to_string(),
            smorph("/stringify", "toml.stringify", EffectTag::Pure),
        );
        let toml_module = Value::Combo(ComboVal::new(
            toml_fields,
            true,
            IndexMap::new(),
            EffectTag::Pure,
            vec![],
        ));
        fields.insert("~%Toml".to_string(), toml_module);

        let mut disc_fields = IndexMap::new();
        let disc_morphisms = vec![
            ("/connect", "disc.connect"),
            ("/fetch", "disc.fetch"),
            ("/identify", "disc.identify"),
            ("/identify_and_store", "engine.save"),
            ("/advertise", "disc.advertise"),
            ("/find", "disc.find"),
        ];
        for (n, b) in disc_morphisms {
            disc_fields.insert(
                n.to_string(),
                Value::Combo(ComboVal::new(
                    IndexMap::from_iter(vec![
                        (
                            "%morphism".to_string(),
                            Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                        ),
                        (
                            "%builtin".to_string(),
                            Value::Atom(AtomKind::Str(b.to_string()), EffectTag::Pure, None),
                        ),
                    ]),
                    true,
                    IndexMap::new(),
                    EffectTag::IO,
                    vec![],
                )),
            );
        }
        fields.insert(
            "~%Discovery".to_string(),
            Value::Combo(ComboVal::new(
                disc_fields,
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );

        // ~%Effect./runPure — SPEC_08 §4.3 / §6 privileged discharge.
        let mut effect_fields = IndexMap::new();
        effect_fields.insert(
            "/runPure".to_string(),
            Value::Combo(ComboVal::new(
                IndexMap::from_iter(vec![
                    (
                        "%morphism".to_string(),
                        Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                    ),
                    (
                        "%builtin".to_string(),
                        Value::Atom(
                            AtomKind::Str("effect.run_pure".to_string()),
                            EffectTag::Pure,
                            None,
                        ),
                    ),
                ]),
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );
        fields.insert(
            "~%Effect".to_string(),
            Value::Combo(ComboVal::new(
                effect_fields,
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );

        let mut refl_fields = IndexMap::new();
        let refl_morphisms = vec![
            ("/keys", "refl.keys"),
            ("/has", "refl.has"),
            ("/is_cocoon", "refl.is_cocoon"),
            ("/type_of", "refl.type_of"),
            ("/is_blur", "refl.is_blur"),
            ("/is_bottom", "refl.is_bottom"),
            ("/is_some", "refl.is_some"),
            ("/is_none", "refl.is_none"),
            ("/is_ok", "refl.is_ok"),
            ("/is_err", "refl.is_err"),
            ("/to_str", "refl.to_str"),
            ("/bottom_cause", "refl.bottom_cause"),
            ("/get", "refl.get"),
            ("/set", "refl.set"),
            ("/delete", "refl.delete"),
            ("/values", "refl.values"),
            ("/entries", "refl.entries"),
        ];
        for (n, b) in refl_morphisms {
            refl_fields.insert(
                n.to_string(),
                Value::Combo(ComboVal::new(
                    IndexMap::from_iter(vec![
                        (
                            "%morphism".to_string(),
                            Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                        ),
                        (
                            "%builtin".to_string(),
                            Value::Atom(AtomKind::Str(b.to_string()), EffectTag::Pure, None),
                        ),
                    ]),
                    true,
                    IndexMap::new(),
                    EffectTag::Pure,
                    vec![],
                )),
            );
        }
        fields.insert(
            "~%Reflection".to_string(),
            Value::Combo(ComboVal::new(
                refl_fields,
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );

        let mut complex_fields = IndexMap::new();
        let complex_morphisms = vec![
            ("/conj", "complex.conj"),
            ("/phase", "complex.phase"),
            ("/real", "complex.real"),
            ("/imag", "complex.imag"),
        ];
        for (n, b) in complex_morphisms {
            complex_fields.insert(
                n.to_string(),
                Value::Combo(ComboVal::new(
                    IndexMap::from_iter(vec![
                        (
                            "%morphism".to_string(),
                            Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                        ),
                        (
                            "%builtin".to_string(),
                            Value::Atom(AtomKind::Str(b.to_string()), EffectTag::Pure, None),
                        ),
                    ]),
                    true,
                    IndexMap::new(),
                    EffectTag::Pure,
                    vec![],
                )),
            );
        }
        fields.insert(
            "~%Complex".to_string(),
            Value::Combo(ComboVal::new(
                complex_fields,
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );

        // @option: @Some { %val: _ } | #none  (SPEC_09 §2.7)
        let mut option_fields = IndexMap::new();
        option_fields.insert(
            "%kind".to_string(),
            Value::Atom(AtomKind::Tag("type".to_string()), EffectTag::Pure, None),
        );
        option_fields.insert(
            "%name".to_string(),
            Value::Atom(AtomKind::Str("option".to_string()), EffectTag::Pure, None),
        );
        option_fields.insert(
            "%some".to_string(),
            Value::Combo(ComboVal::new(
                IndexMap::from_iter(vec![("%val".to_string(), Value::Top)]),
                false,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );
        option_fields.insert(
            "%none".to_string(),
            Value::Atom(AtomKind::Tag("none".to_string()), EffectTag::Pure, None),
        );
        option_fields.insert(
            "%fmap".to_string(),
            Value::Combo(ComboVal::new(
                IndexMap::from_iter(vec![
                    (
                        "%morphism".to_string(),
                        Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                    ),
                    (
                        "%builtin".to_string(),
                        Value::Atom(
                            AtomKind::Str("option.map".to_string()),
                            EffectTag::Pure,
                            None,
                        ),
                    ),
                ]),
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );
        let opt_morphisms = vec![
            ("/and_then", "option.and_then"),
            ("/or", "option.or"),
            ("/unwrap_or", "option.unwrap_or"),
            ("/filter", "option.filter"),
            ("/expect", "option.expect"),
            ("/zip", "option.zip"),
            ("/flatten", "option.flatten"),
        ];
        for (n, b) in opt_morphisms {
            option_fields.insert(
                n.to_string(),
                Value::Combo(ComboVal::new(
                    IndexMap::from_iter(vec![
                        (
                            "%morphism".to_string(),
                            Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                        ),
                        (
                            "%builtin".to_string(),
                            Value::Atom(AtomKind::Str(b.to_string()), EffectTag::Pure, None),
                        ),
                    ]),
                    true,
                    IndexMap::new(),
                    EffectTag::Pure,
                    vec![],
                )),
            );
        }
        fields.insert(
            "@option".to_string(),
            Value::Combo(ComboVal::new(
                option_fields,
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );

        // @result: @Ok { %val: _ } | @Err { %cause: _ }  (SPEC_09 §2.8)
        let mut result_fields = IndexMap::new();
        result_fields.insert(
            "%kind".to_string(),
            Value::Atom(AtomKind::Tag("type".to_string()), EffectTag::Pure, None),
        );
        result_fields.insert(
            "%name".to_string(),
            Value::Atom(AtomKind::Str("result".to_string()), EffectTag::Pure, None),
        );
        result_fields.insert(
            "%ok".to_string(),
            Value::Combo(ComboVal::new(
                IndexMap::from_iter(vec![("%val".to_string(), Value::Top)]),
                false,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );
        result_fields.insert(
            "%err".to_string(),
            Value::Combo(ComboVal::new(
                IndexMap::from_iter(vec![("%cause".to_string(), Value::Top)]),
                false,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );
        result_fields.insert(
            "%fmap".to_string(),
            Value::Combo(ComboVal::new(
                IndexMap::from_iter(vec![
                    (
                        "%morphism".to_string(),
                        Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                    ),
                    (
                        "%builtin".to_string(),
                        Value::Atom(
                            AtomKind::Str("result.map".to_string()),
                            EffectTag::Pure,
                            None,
                        ),
                    ),
                ]),
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );
        result_fields.insert(
            "%map_err".to_string(),
            Value::Combo(ComboVal::new(
                IndexMap::from_iter(vec![
                    (
                        "%morphism".to_string(),
                        Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                    ),
                    (
                        "%builtin".to_string(),
                        Value::Atom(
                            AtomKind::Str("result.map_err".to_string()),
                            EffectTag::Pure,
                            None,
                        ),
                    ),
                ]),
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );
        let res_morphisms = vec![
            ("/and_then", "result.and_then"),
            ("/unwrap", "result.unwrap"),
            ("/expect", "result.expect"),
            ("/and", "result.and"),
            ("/or", "result.or"),
            ("/flatten", "result.flatten"),
        ];
        for (n, b) in res_morphisms {
            result_fields.insert(
                n.to_string(),
                Value::Combo(ComboVal::new(
                    IndexMap::from_iter(vec![
                        (
                            "%morphism".to_string(),
                            Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                        ),
                        (
                            "%builtin".to_string(),
                            Value::Atom(AtomKind::Str(b.to_string()), EffectTag::Pure, None),
                        ),
                    ]),
                    true,
                    IndexMap::new(),
                    EffectTag::Pure,
                    vec![],
                )),
            );
        }
        fields.insert(
            "@result".to_string(),
            Value::Combo(ComboVal::new(
                result_fields,
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );

        // @list: Combo with %kind: #list  (SPEC_09 §2.x)
        let mut list_type_fields = IndexMap::new();
        list_type_fields.insert(
            "%kind".to_string(),
            Value::Atom(AtomKind::Tag("type".to_string()), EffectTag::Pure, None),
        );
        list_type_fields.insert(
            "%name".to_string(),
            Value::Atom(AtomKind::Str("list".to_string()), EffectTag::Pure, None),
        );
        list_type_fields.insert(
            "%fmap".to_string(),
            Value::Combo(ComboVal::new(
                IndexMap::from_iter(vec![
                    (
                        "%morphism".to_string(),
                        Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                    ),
                    (
                        "%builtin".to_string(),
                        Value::Atom(AtomKind::Str("list.map".to_string()), EffectTag::Pure, None),
                    ),
                ]),
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );
        fields.insert(
            "@list".to_string(),
            Value::Combo(ComboVal::new(
                list_type_fields,
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );

        // ~%Engine: observe, save, /%differential.{1,2,3}
        // (historical spelling; current root renames these — see
        // rename_engine_differential_keys)
        fn engine_morph(name: &str, builtin: &str, effect: EffectTag) -> Value {
            Value::Combo(ComboVal::new(
                IndexMap::from_iter(vec![
                    (
                        "%morphism".to_string(),
                        Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
                    ),
                    (
                        "%builtin".to_string(),
                        Value::Atom(AtomKind::Str(builtin.to_string()), EffectTag::Pure, None),
                    ),
                ]),
                true,
                IndexMap::new(),
                effect,
                vec![],
            ))
        }
        let mut engine_fields = IndexMap::new();
        engine_fields.insert(
            "/observe".to_string(),
            engine_morph("/observe", "engine.observe", EffectTag::IO),
        );
        engine_fields.insert(
            "/save".to_string(),
            engine_morph("/save", "engine.save", EffectTag::IO),
        );
        for i in 1u8..=3 {
            engine_fields.insert(
                format!("/%differential.{}", i),
                engine_morph(
                    &format!("/%differential.{}", i),
                    "engine.differential",
                    EffectTag::Pure,
                ),
            );
        }
        engine_fields.insert(
            "/project_down".to_string(),
            engine_morph("/project_down", "engine.project_down", EffectTag::State),
        );
        engine_fields.insert(
            "/project_up".to_string(),
            engine_morph("/project_up", "engine.project_up", EffectTag::State),
        );
        engine_fields.insert(
            "/set_strategy".to_string(),
            engine_morph("/set_strategy", "engine.set_strategy", EffectTag::State),
        );
        engine_fields.insert(
            "/check_oml".to_string(),
            engine_morph("/check_oml", "engine.check_oml", EffectTag::Pure),
        );
        engine_fields.insert(
            "/equivalence_map".to_string(),
            engine_morph(
                "/equivalence_map",
                "engine.equivalence_map",
                EffectTag::State,
            ),
        );
        engine_fields.insert(
            "/resolve".to_string(),
            engine_morph("/resolve", "engine.resolve", EffectTag::State),
        );
        let mut state_inner = IndexMap::new();
        state_inner.insert(
            "differential".to_string(),
            Value::Atom(
                AtomKind::Tag("d1_converging".to_string()),
                EffectTag::Pure,
                None,
            ),
        );
        // G-config: ~%Engine.state.strategy was a dead display (always #blur,
        // never tracked ctx overrides). Normative strategy home = ~%Config;
        // runtime override = /set_strategy. Removed the lying field.
        engine_fields.insert(
            "state".to_string(),
            Value::Combo(ComboVal::new(
                state_inner,
                false,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );
        fields.insert(
            "~%Engine".to_string(),
            Value::Combo(ComboVal::new(
                engine_fields,
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );

        // ~%Official: empty closed combo (honest cold-start). No architects
        // field (universe_determinism), no /sign_refine (identity_persistence —
        // language must not own the private key; only `oo refine --sign` signs).
        // /add_architect already retired (store_boundary). Observing
        // ~%Official.architects → #missing_key.
        fields.insert(
            "~%Official".to_string(),
            Value::Combo(ComboVal::new(
                IndexMap::new(),
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );

        // ~%Config: genesis defaults (SPEC_08 §3.1 / SPEC_09 §6).
        // Bare field names on the data axis — path-observable as ~%Config.fuel.
        // No %-meta fallback (category error: % is node metadata, not config).
        let mut config_fields = IndexMap::new();
        config_fields.insert(
            "fuel".to_string(),
            Value::Atom(AtomKind::Int(10000i64.into()), EffectTag::Pure, None),
        );
        config_fields.insert(
            "max_branches".to_string(),
            Value::Atom(AtomKind::Int(64i64.into()), EffectTag::Pure, None),
        );
        config_fields.insert(
            "max_unification_depth".to_string(),
            Value::Atom(AtomKind::Int(256i64.into()), EffectTag::Pure, None),
        );
        config_fields.insert(
            "max_lifting_depth".to_string(),
            Value::Atom(AtomKind::Int(32i64.into()), EffectTag::Pure, None),
        );
        config_fields.insert(
            "max_pattern_nodes".to_string(),
            Value::Atom(AtomKind::Int(1024i64.into()), EffectTag::Pure, None),
        );
        // O41: genesis timeout is `#_` (TagEnd / order supremum — unbound).
        // Wall-clock only when the operator stages a finite non-negative Int.
        config_fields.insert(
            "timeout".to_string(),
            Value::Atom(AtomKind::TagEnd, EffectTag::Pure, None),
        );
        config_fields.insert(
            "strategy".to_string(),
            Value::Atom(AtomKind::Tag("blur".to_string()), EffectTag::Pure, None),
        );
        fields.insert(
            "~%Config".to_string(),
            Value::Combo(ComboVal::new(
                config_fields,
                true,
                IndexMap::new(),
                EffectTag::Pure,
                vec![],
            )),
        );

        ComboVal::new(fields, false, IndexMap::new(), EffectTag::Pure, vec![])
    }

    /// The standard root used for new universes written by this engine.
    pub fn root_with_system(&self) -> ComboVal {
        Self::as_shipped(Self::current_standard_root())
    }

    /// Quoted-names era library: v0.22 plus the three arity-overload keys
    /// renamed to plain identifiers (ruling B). Historical row `229be911…`.
    fn quoted_names_standard_root() -> ComboVal {
        let mut root = Self::v0_22_standard_root();
        Self::rename_engine_differential_keys(&mut root);
        root
    }

    /// Current library: quoted-names root plus O64/O65/O66.
    fn current_standard_root() -> ComboVal {
        let mut root = Self::quoted_names_standard_root();
        Self::apply_shelf_rulings(&mut root);
        root
    }

    /// Projection a given engine actually wrote: `for_cas_storage` sits
    /// between the builder and the bytes on disk (v0.26.0+). Historical
    /// rows must be this form, not the builder return value.
    fn as_shipped(root: ComboVal) -> ComboVal {
        match Value::Combo(root).for_cas_storage() {
            Value::Combo(root) => root,
            _ => unreachable!(),
        }
    }

    /// The table of roots this binary ships. Each row is a form some
    /// released `root_with_system()` actually returned.
    fn shipped_standard_roots(&self) -> StandardRootSet {
        StandardRootSet::from_roots([
            // This engine (shelf rulings, then CAS projection).
            self.root_with_system(),
            // Quoted-names arc: ruling B rename, then CAS projection
            // (`229be911…`).
            Self::as_shipped(Self::quoted_names_standard_root()),
            // v0.26.0 ..= v0.26.1: `for_cas_storage(v0_22_standard_root())`.
            Self::as_shipped(Self::v0_22_standard_root()),
            // Before v0.26.0, `root_with_system()` returned the builder
            // without `for_cas_storage` (Q-032 C3: `65f52e2d…`).
            Self::v0_22_standard_root(),
        ])
    }

    pub fn supports_standard_root(&self, digest: &str) -> bool {
        self.standard_roots.contains(digest)
    }

    /// Q-151: a context in the universe of the write being met, if one is.
    pub(crate) fn write_context(&self) -> Option<EvalContext> {
        let seat = WRITE_SEAT.with(|w| w.borrow().clone())?;
        let mut c = self.eval_context();
        c.root = seat.root;
        c.staged = seat.staged;
        c.in_evolve = true;
        Some(c)
    }

    /// Where a spread that waits tells its fields.
    pub(crate) fn spread_context(&self) -> EvalContext {
        let seat = SPREAD_SEAT.with(|w| w.borrow().clone());
        match (self.write_context(), seat) {
            (None, Some(seat)) => in_write(seat, || self.write_context()).unwrap_or_else(|| self.eval_context()),
            (c, _) => c.unwrap_or_else(|| self.eval_context()),
        }
    }

    pub fn eval_context(&self) -> EvalContext {
        let sys_root = self.root_with_system();
        let mut ctx = EvalContext::new(ComboVal::default()).with_standard_root(sys_root.clone());
        ctx.memo_enabled = false; // engine-internal: wrong root for memo (see field doc)
        ctx.root_is_short = true;
        ctx.privilege = self.privilege;
        // Initial horizon from ~%Config (bare names). Runtime override of
        // strategy is /set_strategy (mutates live ctx, not the genesis node).
        if let Some(Value::Combo(ref cfg)) = sys_root.get_field("~%Config").cloned() {
            // Engine-internal: apply the closed table including timeout.
            ctx.apply_horizon_config(cfg, true, true);
        }
        ctx
    }

    pub fn apply_morphism(&self, f: Value, arg: Value, ctx: &mut EvalContext) -> Value {
        // Q-112: a builtin run again for another combination of branches
        // does not apply its morphisms again. Its k-th application, on the
        // argument the last run gave it, answers what it answered then: a
        // predicate is applied once per element, its effect done once.
        if ctx.builtin_replay && !ctx.builtin_in_apply {
            let i = ctx.builtin_apply_cursor;
            ctx.builtin_apply_cursor += 1;
            if let Some((a, r)) = ctx.builtin_applied.get(i) {
                if *a == arg {
                    let r = r.clone();
                    if let Some(acc) = ctx.apply_effect_frames.last_mut() {
                        *acc = acc.union(r.effect());
                    }
                    return r;
                }
            }
            ctx.builtin_applied.truncate(i);
            ctx.builtin_in_apply = true;
            // Forced while still applying: what the answer's work applies
            // (an arrow, a builtin in a predicate's body) is its own, not the
            // builtin's next application.
            let r = self.apply_morphism_once(f, arg.clone(), ctx);
            let r = self.force(r, ctx);
            ctx.builtin_in_apply = false;
            ctx.builtin_applied.push((arg, r.clone()));
            return r;
        }
        self.apply_morphism_once(f, arg, ctx)
    }

    fn apply_morphism_once(&self, f: Value, arg: Value, ctx: &mut EvalContext) -> Value {
        // O74 ①: every application unions the obstruction of what it
        // actually observed into its result, whether or not the returned
        // value kept that observation (`.r` after reading the clock;
        // a predicate boolean thrown away by `/filter`). Nested applies
        // push their own frame; inner observations still join the outer
        // because the inner result is noted on the parent frame.
        ctx.apply_effect_frames.push(EffectTag::Pure);
        let res = self.apply_morphism_dispatch(f, arg, ctx);
        let observed = ctx
            .apply_effect_frames
            .pop()
            .unwrap_or(EffectTag::Pure);
        if let Some(acc) = ctx.apply_effect_frames.last_mut() {
            *acc = acc.union(res.effect()).union(observed);
        }
        res.with_effect(observed)
    }

    /// Q-112: a value context reads one value. A union read there
    /// distributes — each branch read alone, the answers joined, ⊥ pruned
    /// (SPEC_08 §3.2.2 #7, SPEC_07 §4); a horizon passes through (G3).
    pub(crate) fn per_branch(
        &self,
        v: Value,
        ctx: &mut EvalContext,
        k: &mut dyn FnMut(&Self, Value, &mut EvalContext) -> Value,
    ) -> Value {
        match self.read_value_context(v, ctx) {
            Value::Union(bs) => {
                let mut out = Vec::new();
                for b in bs {
                    if let Err(h) = crate::builtins::bill_output(ctx, 0) {
                        return h;
                    }
                    out.push(self.per_branch(b, ctx, k));
                }
                self.union_of_results(out, ctx)
            }
            v @ Value::Blur(_) => v,
            v => k(self, v, ctx),
        }
    }

    /// Branchwise results of one application: ⊥ branches prune; all ⊥ keeps
    /// the primary cause, as it arrived (REAL_04 §4).
    pub(crate) fn union_of_results(&self, results: Vec<Value>, ctx: &mut EvalContext) -> Value {
        let mut out = Vec::new();
        let mut culled = Vec::new();
        for res in results {
            match res {
                Value::Bottom(d) => culled.push(*d),
                Value::Atom(nlang_parser::ast::AtomKind::Bottom, _, _) => {
                    culled.push(crate::value::BottomDetail {
                        cause: BottomCause::Conflict,
                        ..Default::default()
                    })
                }
                other => out.push(other),
            }
        }
        if out.is_empty() {
            return crate::value::primary_bottom_from_culled(culled);
        }
        self.normalize_union_absorbing(out, ctx)
    }

    /// Builtin `builtin_id` on its pack; `None` if this engine has no such
    /// builtin. G6: a builtin's operand is read in a value context unless the
    /// builtin carries it (`builtins::carries`) — a hybrid gives its
    /// `%val`; one not yet a value answers `_` (D119; `~%Math./add (_, 1)`
    /// as `_ + 1`), and so does a record without `%val` that is an
    /// operand of a pack (D121). A record that is the argument itself
    /// is named parameters (SPEC_08 §3.5).
    /// Q-112: an operand read as a union distributes — the call once per
    /// branch — and a horizon read there is the answer (G3). What the
    /// builtin reads itself (an element, a predicate's answer) as a union
    /// is a choice point (`builtins::value_of`): the builtin runs once per
    /// combination of the branches it read, and the answers are joined.
    fn run_builtin(
        &self,
        builtin_id: &str,
        c: &ComboVal,
        f: &Value,
        mut unified_arg: Value,
        is_arg_pack: bool,
        ctx: &mut EvalContext,
    ) -> Option<Value> {
        if let Value::Combo(ref ac) = unified_arg {
            let mut read = ac.clone();
            let mut open = false;
            for (k, v) in ac.data.iter().filter(|(k, _)| k.parse::<usize>().is_ok()) {
                if crate::builtins::carries(builtin_id, k) {
                    continue;
                }
                let v = self.read_value_context(v.clone(), ctx);
                if matches!(v, Value::Union(_) | Value::Blur(_)) {
                    let (key, mut pack) = (k.clone(), ac.clone());
                    return Some(self.per_branch(v, ctx, &mut |oo, b, ctx| {
                        pack.data.insert(key.clone(), b);
                        oo.run_builtin(builtin_id, c, f, Value::Combo(pack.clone()), is_arg_pack, ctx)
                            .unwrap_or_else(|| BottomCause::UnprovidedBuiltin.into())
                    }));
                }
                let named = !is_arg_pack
                    && matches!(&v, Value::Combo(rc) if rc.get_field("%val").is_none()
                        && crate::value::carries_a_value(rc));
                if named {
                    continue;
                }
                open |= v.is_top() || crate::eval::not_yet_a_value(&v);
                read.data.insert(k.clone(), v);
            }
            if open {
                return Some(Value::Top);
            }
            unified_arg = Value::Combo(read);
        }
        let func = self.builtin_registry.get(builtin_id)?;
        // Q-126: an effect is done by an observation, never by bookkeeping.
        let active = c.effect.union(f.effect()).has_active();
        if active && NO_EFFECTS.with(|c| c.get()) > 0 {
            EFFECTS_SKIPPED.with(|c| c.set(c.get() + 1));
            return Some(Value::Top);
        }
        // O76 / O78 ②: declared keys live in the registry.
        // Missing required keys reuse the existing Top → cocoon
        // path; the builtin is not invoked on an undeclared shape.
        let keys_ready = crate::builtins::contract_for(builtin_id)
            .map(|c| c.satisfied(&unified_arg))
            .unwrap_or(true);
        // I-400: an effect whose input still holds `_` did nothing; what it
        // counted as run is taken back below.
        let runs_before = crate::effects_run();
        let outer_not_yet = std::mem::replace(&mut ctx.builtin_not_yet, false);
        let outer_choices = std::mem::take(&mut ctx.builtin_choices);
        let outer_cursor = std::mem::replace(&mut ctx.builtin_cursor, 0);
        let outer_horizon = ctx.builtin_horizon.take();
        let outer_replay = std::mem::replace(&mut ctx.builtin_replay, true);
        let outer_applied = std::mem::take(&mut ctx.builtin_applied);
        let outer_apply_cursor = std::mem::replace(&mut ctx.builtin_apply_cursor, 0);
        let outer_in_apply = std::mem::replace(&mut ctx.builtin_in_apply, false);
        let mut runs = Vec::new();
        let answer = loop {
            ctx.builtin_not_yet = false;
            ctx.builtin_cursor = 0;
            ctx.builtin_apply_cursor = 0;
            let res = if keys_ready {
                if active {
                    EFFECTS_RUN.with(|c| c.set(c.get() + 1));
                }
                // Q-139: the same effect, asked and then worked out, is done once.
                let logged = active && EFFECT_LOG.with(|l| l.borrow().is_some());
                let at = logged.then(|| (builtin_id.to_string(), unified_arg.content_hash()));
                let read_back = at.as_ref().and_then(|(id, h)| {
                    EFFECT_LOG.with(|l| {
                        let mut l = l.borrow_mut();
                        let l = l.as_mut()?;
                        if !l.0 {
                            return None;
                        }
                        let i = l.1.iter().position(|(i2, h2, _)| i2 == id && h2 == h)?;
                        Some(l.1.remove(i).2)
                    })
                });
                match read_back {
                    Some(v) => v,
                    None => {
                        let v = func(unified_arg.clone(), self, ctx);
                        if let Some((id, h)) = at {
                            EFFECT_LOG.with(|l| {
                                if let Some(l) = l.borrow_mut().as_mut() {
                                    if !l.0 {
                                        l.1.push((id, h, v.clone()));
                                    }
                                }
                            });
                        }
                        v
                    }
                }
            } else {
                Value::Top
            };
            if let Some(h) = ctx.builtin_horizon.take() {
                break Some(h);
            }
            let not_yet = ctx.builtin_not_yet;
            if ctx.builtin_choices.is_empty() {
                break Some(if not_yet && res.is_top() {
                    Value::Top
                } else if let Value::Top = res {
                    self.builtin_partial(c, f, &unified_arg)
                } else {
                    res
                });
            }
            runs.push(res);
            // The next combination: the last choice point read moves on. The
            // points after it were popped, so the next run reads this prefix again.
            let ch = &mut ctx.builtin_choices;
            while let Some(last) = ch.last_mut() {
                last.0 += 1;
                if last.0 < last.1 {
                    break;
                }
                ch.pop();
            }
            if ch.is_empty() {
                break None;
            }
            if let Err(h) = crate::builtins::bill_output(ctx, 0) {
                break Some(h);
            }
        };
        ctx.builtin_not_yet = outer_not_yet;
        ctx.builtin_choices = outer_choices;
        ctx.builtin_cursor = outer_cursor;
        ctx.builtin_horizon = outer_horizon;
        ctx.builtin_replay = outer_replay;
        ctx.builtin_applied = outer_applied;
        ctx.builtin_apply_cursor = outer_apply_cursor;
        ctx.builtin_in_apply = outer_in_apply;
        let answer = answer.unwrap_or_else(|| self.union_of_results(runs, ctx));
        if active && keys_ready && self.effect_input_open(&answer, ctx) {
            EFFECTS_RUN.with(|c| c.set(runs_before));
        }
        Some(answer)
    }

    /// I-400: an effect whose input still holds `_` is not done and is not an
    /// answer. `v` is the cocoon an effectful builtin answers when it has all
    /// its keys but one of them reads `_` (or is not yet a value): nothing was
    /// done, and a later write may complete the input.
    fn effect_input_open(&self, v: &Value, ctx: &mut EvalContext) -> bool {
        let Value::Combo(c) = v else {
            return false;
        };
        let Some(Value::Atom(AtomKind::Str(id), _, _)) = c.get_field("%builtin") else {
            return false;
        };
        if !c.effect.has_active() {
            return false;
        }
        let Some(contract) = crate::builtins::contract_for(id) else {
            return false;
        };
        if contract.required.is_empty() || !contract.required.iter().all(|k| c.get_field(k).is_some()) {
            return false;
        }
        contract.required.iter().any(|k| match c.get_field(k) {
            Some(v) => {
                let v = bookkeeping(|| self.read_value_context(v.clone(), ctx));
                v.is_top() || crate::eval::not_yet_a_value(&v)
            }
            None => false,
        })
    }

    /// A builtin not yet given the keys it needs is a partial application:
    /// a cocoon holding what it was given.
    fn builtin_partial(&self, c: &ComboVal, f: &Value, unified_arg: &Value) -> Value {
        let mut partial_fields = c.fields().clone();
        if let Value::Combo(ref ac) = unified_arg {
            for (k, v) in &ac.fields() {
                // Calling-convention marker must not become
                // part of a user-visible partial morphism.
                if k == "%arg" {
                    continue;
                }
                partial_fields.insert(k.clone(), v.clone());
            }
        }
        partial_fields.insert(
            "%morphism".to_string(),
            Value::Atom(AtomKind::Tag("true".to_string()), EffectTag::Pure, None),
        );
        partial_fields.insert(
            "%kind".to_string(),
            Value::Atom(AtomKind::Tag("logic".to_string()), EffectTag::Pure, None),
        );
        Value::Combo(ComboVal::new(partial_fields, true, IndexMap::new(), f.effect(), vec![]))
    }

    fn apply_morphism_dispatch(&self, f: Value, arg: Value, ctx: &mut EvalContext) -> Value {
        let f = self.force(f, ctx);
        if let Value::Bottom(_) = f {
            return f;
        }
        if f.is_top() {
            return Value::Top;
        }
        // G3 R1: Blur is not a callable / not a dispatchable arg — absorb
        // (pass through) rather than falling into the non-combo Conflict arm.
        if let Value::Blur(_) = &f {
            return f;
        }
        let arg = self.force(arg, ctx);
        if let Value::Bottom(_) = arg {
            return arg;
        }
        if let Value::Blur(_) = &arg {
            return arg;
        }
        // bind additivity (SPEC_07 §4, ENGINE_SYNC #18): a superposed argument
        // evolves branchwise — f(A|B) = f(A) | f(B); ⊥ branches prune (| identity)
        if let Value::Union(branches) = arg {
            let results = branches
                .into_iter()
                .map(|b| self.apply_morphism(f.clone(), b, ctx))
                .collect::<Vec<_>>();
            return self.union_of_results(results, ctx);
        }
        // D104: a union of morphisms is a union of combos. Applying it
        // distributes — (A|B) x = A x | B x. Specificity is compared
        // inside one member only.
        if let Value::Union(members) = f {
            let results = members
                .into_iter()
                .map(|m| self.apply_morphism(m, arg.clone(), ctx))
                .collect::<Vec<_>>();
            return self.union_of_results(results, ctx);
        }
        if !f.is_morphism() {
            if arg.is_morphism() {
                return self.apply_morphism(arg, f, ctx);
            }
        }
        match f {
            Value::Combo(ref c) => {
                if let Some(inner) = c.get_field("%val") {
                    return self.apply_morphism(inner.clone(), arg, ctx);
                }

                let is_arg_pack = match &arg {
                    Value::Combo(ac) => {
                        ac.contains_key("%arg")
                            || (ac.contains_key("0") && !ac.contains_key("%kind"))
                    }
                    _ => false,
                };
                // Positional (numeric) keys from the morphism, then from the
                // argument. Named non-`%` fields of the argument are also
                // lifted to top-level so builtins that read SPEC_08 §3.5
                // named parameters (check_oml a/b, set_strategy strategy, …)
                // can see them. Conflict rule: argument wins (same as
                // arg-pack positional overwrite).
                let mut nf = IndexMap::new();
                for (k, v) in c.fields() {
                    if k.parse::<usize>().is_ok() {
                        nf.insert(k.clone(), v.clone());
                    }
                }
                if is_arg_pack {
                    if let Value::Combo(ref ac) = arg {
                        for (k, v) in &ac.fields() {
                            if k.parse::<usize>().is_ok() {
                                nf.insert(k.clone(), v.clone());
                            }
                        }
                    }
                } else {
                    let mut max_idx = -1i32;
                    for k in nf.keys() {
                        if let Ok(idx) = k.parse::<i32>() {
                            if idx > max_idx {
                                max_idx = idx;
                            }
                        }
                    }
                    nf.insert((max_idx + 1).to_string(), arg.clone());
                    // caid_of_the_argument: mark wraps only. Pack-shaped args
                    // (tuples, {{0:…}}) take the branch above and carry no marker.
                    nf.insert(
                        "%arg".to_string(),
                        Value::Atom(
                            nlang_parser::ast::AtomKind::Tag("true".to_string()),
                            crate::value::EffectTag::Pure,
                            None,
                        ),
                    );
                }
                // Named public fields from the argument (not %, not digit keys).
                // Force each so builtins that pattern-match Atom/Tag without an
                // internal force (e.g. set_strategy) see solid values. Positional
                // keys keep Stage-2 Thunk laziness.
                // Q-136: only a builtin reads this copy; a function with rules
                // dispatches on `arg` itself. Inside the bottom walk (no effect
                // is done there) the copy is not made: forcing its fields
                // walked every record the argument reaches (two ways back:
                // 2^L). Outside it, forcing them is observable (an effect in
                // an inline record's field) and stays as it was.
                // Q-156: nor while a root's spread is expanded: evolve forced
                // the copy's effects with nothing kept, and the fields the
                // spread lands were done again by the commit.
                let rules_dispatch = matches!(c.get_field("%rules"), Some(Value::Combo(_)))
                    && (WALK_KEPT.with(|k| k.borrow().is_some()) || ROOT_SPREAD.with(|r| r.get()));
                if let (Value::Combo(ref ac), false) = (&arg, rules_dispatch) {
                    // Q-192 R-1: a field is read in the record it is taken from.
                    let node = std::sync::Arc::new(ac.clone());
                    for (k, v) in &ac.fields() {
                        if k.starts_with('%') {
                            continue;
                        }
                        if k.parse::<usize>().is_ok() {
                            continue;
                        }
                        let forced = self.force(crate::value::rebind_shared(&node, v.clone()), ctx);
                        nf.insert(k.clone(), forced);
                    }
                }
                let mut unified_arg = Value::Combo(ComboVal::new(
                    nf,
                    true,
                    IndexMap::new(),
                    arg.effect(),
                    vec![],
                ));

                if let Some(Value::Combo(rules_source)) = c.get_field("%rules") {
                    let rules_for_dispatch = if dispatch::rules_have_pattern(rules_source) {
                        self.rules_with_parent_data(rules_source, c, &arg, ctx)
                    } else {
                        rules_source.clone()
                    };
                    let dispatch_result = self.dispatch_morphism(&rules_for_dispatch, &arg, ctx);
                    return dispatch_result.to_value(f.effect());
                }

                // Old-engine table: `%morphism`, no `%rules` / `%builtin`, and
                // at least one non-meta non-numeric key. Numeric keys alone
                // are curry slots (partial apply of builtins). Do not guess
                // a pattern back from the printed name (D99).
                if c.get_field("%morphism").is_some()
                    && c.get_field("%rules").is_none()
                    && c.get_field("%builtin").is_none()
                {
                    let has_pattern_fields = c
                        .all_fields_iter()
                        .any(|(k, _)| !k.starts_with('%') && k.parse::<usize>().is_err());
                    if has_pattern_fields {
                        return BottomCause::PatternNotKept.into();
                    }
                }

                if let Some(Value::Atom(AtomKind::Str(builtin_id), _, _)) = c.get_field("%builtin")
                {
                    // O68 Q3.B: the credential is this universe's standard
                    // root, not the string on the value. Consult the table
                    // before the process registry.
                    if !ctx.standard_root_installed {
                        return Value::Bottom(Box::new(crate::value::BottomDetail {
                            cause: BottomCause::NoStandardRoot,
                            path: None,
                            message: Some(format!(
                                "eval context has no standard root; cannot dispatch {builtin_id}"
                            )),
                            expected: None,
                            found: None,
                            involved: vec![],
                            ..Default::default()
                        }));
                    }
                    if !ctx.projected_builtins.contains(builtin_id) {
                        return Value::Bottom(Box::new(crate::value::BottomDetail {
                            cause: BottomCause::UnprojectedBuiltin,
                            path: None,
                            message: Some(format!("standard root does not project {builtin_id}")),
                            expected: None,
                            found: None,
                            involved: vec![],
                            ..Default::default()
                        }));
                    }
                    if let Some(res) = self.run_builtin(builtin_id, c, &f, unified_arg, is_arg_pack, ctx) {
                        return res;
                    }
                    return Value::Bottom(Box::new(crate::value::BottomDetail {
                        cause: BottomCause::UnprovidedBuiltin,
                        path: None,
                        message: Some(format!(
                            "standard root projects {builtin_id} but this engine cannot provide it"
                        )),
                        expected: None,
                        found: None,
                        involved: vec![],
                        ..Default::default()
                    }));
                }

                // Lookup is only for an atom. A combo's printed form is
                // `"{...}"` and is not a key (D97); a hybrid's key is its `%val` (G6).
                let read = self.read_value_context(arg.clone(), ctx);
                let lookup_key = match &read {
                    Value::Atom(_, _, _) => Some(read.to_string_plain()),
                    _ => None,
                };
                if let Some(ks) = lookup_key {
                    if let Some(v) = c.get_field(&ks) {
                        return v.clone();
                    }
                }
                if let Some(v) = c.get_field("_") {
                    return v.clone();
                }
                BottomCause::NoMatchingBranch.into()
            }
            _ => BottomCause::Conflict.into(),
        }
    }

    /// O74: an Apply thunk's predicted tag is the callee's declaration, not
    /// this application's obstruction — do not stamp it. Other thunks still
    /// carry prediction (a lens tail after observing the clock is #io).
    fn stamp_thunk_prediction(res: Value, expr: &Expr, effect: EffectTag) -> Value {
        if matches!(expr.kind, ExprKind::Apply(_, _)) {
            return res;
        }
        match res {
            Value::Atom(kind, old_e, r) => Value::Atom(kind, old_e.union(effect), r),
            Value::Combo(mut cv) => {
                cv.effect = cv.effect.union(effect);
                Value::Combo(cv)
            }
            Value::Bottom(_) | Value::Blur(_) | Value::Top | Value::TopCaused { .. } => res,
            other if !other.effect().contains_all(effect) => {
                let e = effect.union(other.effect());
                Value::Combo(ComboVal::new(
                    IndexMap::from_iter(vec![("%val".to_string(), other)]),
                    true,
                    IndexMap::new(),
                    e,
                    vec![],
                ))
            }
            other => other.with_effect(effect),
        }
    }

    /// Evaluate an expression and force the result recursively — the
    /// **observation** view. This mirrors `universe.observe`'s solidification
    /// of the return value (GUIDE_03 §11.5): eval returns thunks for
    /// unevaluated fields, force_recursive solidifies them.
    ///
    /// Call this from test harnesses, REPL, and any site that consumes the
    /// *value* of an expression (rather than its structure). `oo.eval` is the
    /// pre-observation API; `oo.eval_observed` is the observation API. The
    /// distinction is now part of the engine's public surface.
    pub fn eval_observed(&self, expr: &Expr, ctx: &mut EvalContext) -> Value {
        let v = self.eval(expr, ctx);
        self.force_recursive(v, ctx)
    }

    /// Q-192 R-1: `force` for a builtin: it takes the fields of a record one
    /// by one, and each is read in the record it is taken from.
    pub(crate) fn force_to_take(&self, val: Value, ctx: &mut EvalContext) -> Value {
        crate::value::with_fields_read_on_it(self.force(val, ctx))
    }

    pub fn force(&self, val: Value, ctx: &mut EvalContext) -> Value {
        // SYNTAX_07 §2 #4: a recipe whose value is a live reference — a field
        // holding `<<t>>`, an arrow returning one, a branch picking one —
        // forces to the reference itself. Whoever forces it wants what it
        // refers to (an operand, a navigation step), as `r + 1` reads a
        // top-level `r: <<t>>`. A coordinate's own value stays the reference
        // (`force_coord`); commit projection keeps the quote.
        // Q-164: so does whoever forces a reference itself.
        if !ctx.preserve_refs && matches!(val, Value::Ref(_)) {
            return self.chase_refs(val, ctx);
        }
        let from_thunk = matches!(val, Value::Thunk { .. });
        let out = self.force_once(val, ctx);
        if from_thunk && !ctx.preserve_refs {
            return self.chase_refs(out, ctx);
        }
        out
    }

    /// Q-164: follow a reference to what its path holds, and on, until what
    /// is read is not a reference: a chain of references reads as the chain
    /// of names it spells (SYNTAX_07 §4 #7). A reference met a second time —
    /// the same path in the same frames — is a ring of pure references, a
    /// caused Top `#static_cycle` as a ring of names is (SPEC_12 §1.1). No
    /// hop bound: each read through a reference is charged (`force_once`),
    /// so a chain past the budget ends at the horizon and says so.
    fn chase_refs(&self, mut cur: Value, ctx: &mut EvalContext) -> Value {
        let mut seen: Vec<crate::value::RefPath> = Vec::new();
        while let Value::Ref(p) = &cur {
            let again = seen.iter().any(|q| {
                q.path == p.path
                    && q.frames.len() == p.frames.len()
                    && q.frames.iter().zip(&p.frames).all(|(a, b)| std::sync::Arc::ptr_eq(a, b))
            });
            if again {
                let members = seen.iter().map(|q| q.path.to_string()).collect();
                return crate::value::static_cycle_top(members);
            }
            seen.push(p.clone());
            cur = self.force_once(cur, ctx);
            if matches!(cur, Value::Thunk { .. }) {
                cur = self.force_once(cur, ctx);
            }
        }
        cur
    }

    /// One step of `force`: a recipe whose value is a live reference yields
    /// the reference, unread.
    /// Q-126: force a chosen branch's body. What it reads by name is the
    /// node's field; the body itself is done once per application.
    pub(crate) fn force_applied(&self, val: Value, ctx: &mut EvalContext) -> Value {
        APPLIED.with(|c| c.set(true));
        self.force(val, ctx)
    }

    pub(crate) fn force_once(&self, val: Value, ctx: &mut EvalContext) -> Value {
        // Q-155: a recipe a name read, forced, is that name's record.
        let recipe = match &val {
            Value::Thunk { expr, closure, .. } if crate::value::recipes_read_as() => {
                crate::value::recipe_key(expr, closure).map(|k| (k, closure.last().cloned()))
            }
            _ => None,
        };
        let out = self.force_once_unmarked(val, ctx);
        match recipe {
            Some((k, last)) => crate::value::read_as_recipe(out, Some(k), last.as_ref()),
            None => out,
        }
    }

    fn force_once_unmarked(&self, val: Value, ctx: &mut EvalContext) -> Value {
        if APPLIED.with(|c| c.replace(false)) {
            return self.force_once_metered(val, ctx);
        }
        // Q-190 R-2: what is kept below is kept by how it is written. Every
        // meet waiting for its node is written alike (`~l & ~r`): one nested
        // in another, or another field's, answered for it, and what the other
        // did not hold was gone. Its sides are kept, each as it is written.
        if matches!(&val, Value::Thunk { closure, .. } if closure.first().is_some_and(|f| crate::value::is_meet_frame(f))) {
            return self.force_once_metered(val, ctx);
        }
        // Q-126: a field of a written node is one coordinate. Once forcing it
        // did an effect, every later read in this observation reads that.
        let mut on_root = false;
        let (frames, key) = match &val {
            // A field of a record made in a call carries the call's input
            // and is a field like any other (a branch body given its input
            // closes over a rule's frame, which has no node: see below). An
            // open term bound through `|>` is a field of the record that
            // application read: a record read under an input is its own.
            Value::Thunk { expr, closure, context, .. } =>
            {
                let mut fs: Vec<std::sync::Arc<ComboVal>> = Vec::new();
                if let Some(f) = &ctx.lexical_frame {
                    fs.push(f.clone());
                }
                // The frame it was written in. A thunk carrying a call's
                // input is shared only on the record that call made.
                if let Some(f) = closure
                    .last()
                    .filter(|f| !crate::value::is_meet_frame(f))
                    .filter(|f| context.is_none() || frame_node(f).0)
                {
                    fs.push(f.clone());
                }
                // Q-154: a field that would be kept on no frame, forced as a
                // field of a written record, is that record's field: a reader
                // that finds it there by name reads what it did.
                if kept_on_no_node(&val) {
                    if let Some(h) = FIELD_OF.with(|w| w.borrow().as_ref().filter(|(_, e)| *e == **expr).map(|(h, _)| h.clone())) {
                        fs.push(h);
                    }
                }
                // Q-140: a field of a root read back from the store closes
                // over no frame: the root projected is the node it was
                // written on.
                if fs.is_empty() && closure.is_empty() && context.is_none() && PROJECTING_ROOT.with(|c| c.get()) {
                    fs.push(ctx.root.clone());
                    on_root = true;
                }
                (fs, Some(expr))
            }
            _ => (Vec::new(), None),
        };
        // Q-126: an answer that read `$` is the answer for that input. A
        // thunk carrying its input is one field of the node it was made on;
        // one that does not reads the `$` of whoever reads it.
        let carried = matches!(&val, Value::Thunk { context: Some(_), .. });
        let here = ctx.application;
        let bound = ctx.context_value.is_some();
        let root_now = ctx.root.clone();
        let reads = move |k: &Kept| {
            (k.did || Arc::ptr_eq(&k.root, &root_now))
                && match k.of {
                    None => true,
                    Some(a) => !carried && a == here,
                }
        };
        if let Some(expr) = &key {
            let hit = OBSERVED.with(|m| {
                let mut m = m.borrow_mut();
                if m.is_empty() {
                    return None;
                }
                let mut text: Option<(Expr, String)> = None;
                frames.iter().find_map(|f| {
                    let o = m.get_mut(&frame_node(f))?;
                    // As written; else by syntax, when one field of the node
                    // is written so (its places differ between two read-backs
                    // of the same node).
                    if let Some(v) = o.written.get(&(expr.span.start, expr.span.end)).and_then(|vs| vs.iter().find(|(e, _)| std::sync::Arc::ptr_eq(e, *expr) || **e == ***expr)) {
                        return Some(v.1.clone());
                    }
                    let (bare, t) = text.get_or_insert_with(|| {
                        let b = expr.without_spans();
                        let t = b.to_nlang(0);
                        (b, t)
                    });
                    let v = o.syntax.get(t.as_str())?.clone();
                    let frame = o.frame.clone();
                    let one = *o.one.entry(t.clone()).or_insert_with(|| one_field_of(&frame, bare, bare).is_some());
                    one.then_some(v)
                })
            });
            // A record kept as one value is read in the universe it was read
            // in; an answer for an input, in the application that gave it.
            let hit = hit.filter(|k| reads(k));
            if let Some(k) = hit {
                // Reading what an effect gave observes it: whoever reads it
                // keeps an answer, as the field did. A record kept because
                // it is one value is not an effect.
                if k.did {
                    EFFECTS_RUN.with(|c| c.set(c.get() + 1));
                }
                ctx.lexical_frame = None;
                return k.v;
            }
        }
        let key = key.map(|e| e.clone());
        let before = effects_run();
        // D129: while a definition is tried, a thunk of a written node that
        // would do an effect is a lazy coordinate it reads.
        // Step 16: not a cocoon's own frame while it solidifies its fields.
        let probing = LAZY_PROBE.with(|c| c.get()) > 0
            && key.is_some()
            && frames.iter().any(|f| {
                let (written, n) = frame_node(f);
                written && !SOLIDIFYING.with(|s| s.borrow().contains(&n))
            });
        let skipped = EFFECTS_SKIPPED.with(|c| c.get());
        let root = ctx.root.clone();
        let dollars = DOLLAR_READ.with(|c| c.get());
        let res = self.force_once_metered(val, ctx);
        if probing && EFFECTS_SKIPPED.with(|c| c.get()) != skipped {
            LAZY_HIT.with(|c| c.set(true));
        }
        if let Some(expr) = key {
            // A field that gave a record is one record, whatever its own
            // fields will do when read: reading the name again reads it.
            let did = effects_run() != before;
            // (So is a union that holds a record: it holds that record.)
            // Q-139: judging a pin is bookkeeping; a record that skipped no
            // effect there is the one an observation gives, kept as one.
            let whole = NO_EFFECTS.with(|c| c.get()) == 0
                || (JUDGING.with(|c| c.get()) && EFFECTS_SKIPPED.with(|c| c.get()) == skipped);
            // Q-141: a commit keeps a record read back on the root only when
            // it holds something not yet read: one with nothing lazy in it
            // reads the same again, and a commit would hold every one of
            // them at once, each in full.
            if (did || (holds_a_record(&res) && (!on_root || holds_a_thunk(&res)))) && whole && !ASKING.with(|a| a.get()) {
                // Kept on the node it was written in and on the frame a name
                // was found on (Q-145, SPEC_10 §2.3.1 Q-126 clause 2): a field
                // a spread brings in is written in its source and read in its
                // holder; it is one written field, read either way. An answer
                // for an input stays on the frame it was read on. A thunk
                // carrying its input is kept on the frame it was written in
                // only when that frame's field carries an input too: the frame
                // that application made. A template's field is given its input
                // when read, and its frame is every application's.
                // Under an input, a structure is that application's
                // (what it holds carries the input unread).
                let plain = matches!(res, Value::Atom(..) | Value::Top | Value::TopCaused { .. } | Value::Bottom(_) | Value::Blur(_));
                // R-7: a structure that cannot read its reader's
                // `$` is one value whoever reads it.
                let of = (!carried && (DOLLAR_READ.with(|c| c.get()) != dollars || (bound && !plain && reads_its_readers_input(&res)))).then_some(here);
                let mut seen: Vec<(bool, u64)> = Vec::new();
                for (i, f) in frames.iter().enumerate() {
                    if seen.contains(&frame_node(f)) || (i > 0 && (of.is_some() || (carried && !field_carries_an_input(f, &expr)))) {
                        continue;
                    }
                    seen.push(frame_node(f));
                    let t = expr.without_spans().to_nlang(0);
                    OBSERVED.with(|m| {
                        let mut m = m.borrow_mut();
                        let o = m.entry(frame_node(f)).or_insert_with(|| Observed {
                            frame: f.clone(),
                            written: HashMap::new(),
                            syntax: HashMap::new(),
                            one: HashMap::new(),
                        });
                        let k = Kept { v: res.clone(), did, root: root.clone(), of };
                        // One answer per application is kept: the last.
                        let at = o.written.entry((expr.span.start, expr.span.end)).or_default();
                        // (So the first one written alike is the one to read.)
                        match at.iter_mut().find(|(e, old)| old.of.is_some() && (std::sync::Arc::ptr_eq(e, &expr) || **e == *expr)) {
                            Some(old) => old.1 = k.clone(),
                            None => at.push((expr.clone(), k.clone())),
                        }
                        match o.syntax.get(&t) {
                            Some(old) if old.of.is_none() => {}
                            _ => {
                                o.syntax.insert(t, k);
                            }
                        }
                    });
                }
            }
        }
        res
    }

    fn force_once_metered(&self, val: Value, ctx: &mut EvalContext) -> Value {
        // D117: a conflict a meet makes in a field carries no message — the
        // message would depend on the order (a pending meet, D118, too).
        let pending_meet = matches!(&val, Value::Thunk { closure, .. }
            if closure.first().map(|f| crate::value::is_meet_frame(f)).unwrap_or(false));
        // D113 (Q-121): a definition forced inside a meet the universe makes
        // for free is charged as usual. Free, the clash check worked out a
        // definition no reader could and refused a write the reader saw as a
        // horizon (`h: { a: (3000 & 3000).k2999 }`, then `h: { a: 7 }`).
        let free = FREE_MEET.with(|c| c.replace(false));
        // Q-136: inside the bottom walk a pure thunk is one value: forced
        // once, then served with its fuel and depth span.
        // Q-168: a thunk forced in a record's frame (a sibling read) is the
        // cell of that frame: keyed with it, not skipped.
        // One whose working-out skipped an effect is kept too: looking for
        // bottoms does no effect (Q-126 1), and the count is replayed on a hit.
        let walk_key = match &val {
            Value::Thunk { context: None, effect, .. }
                if effect.is_pure()
                    && ctx.context_value.is_none()
                    && WALK_KEPT.with(|k| k.borrow().is_some()) =>
            {
                cell_id(&val, ctx.lexical_frame.as_ref()).map(|k| (k, memo_modes(), ONE_LEVEL.with(|c| c.get()), ctx.fuel_budget))
            }
            _ => None,
        };
        if let Some(k) = &walk_key {
            let kept = WALK_KEPT.with(|m| m.borrow().as_ref().and_then(|m| m.get(k).cloned()))
                .filter(|e| ctx.depth.saturating_add(e.depth_span) <= ctx.max_unification_depth as u32);
            if let Some(e) = kept {
                if ctx.check_resources(e.mbu_cost).is_ok() {
                    DEEPEST.with(|d| d.set(d.get().max(ctx.depth.saturating_add(e.depth_span))));
                    EFFECTS_SKIPPED.with(|c| c.set(c.get() + e.skipped));
                    FREE_MEET.with(|c| c.set(free));
                    return e.value;
                }
            }
        }
        let before = walk_key.as_ref().map(|_| {
            (effects_run(), EFFECTS_SKIPPED.with(|c| c.get()), DOLLAR_READ.with(|c| c.get()), CYCLES.with(|c| c.get()), ctx.fuel, DEEPEST.with(|d| d.replace(ctx.depth)))
        });
        // Q-168: in an observation that keeps coordinates (Q-134 evolve, Q-138
        // commit), a cell read by a path or as a sibling is the same value as
        // one read by its bare name: worked out once, then served with what
        // working it out noted.
        let cell_key = match &val {
            Value::Thunk { context: None, .. }
                if walk_key.is_none()
                    && ctx.context_value.is_none()
                    && ctx.dep_collector.is_none()
                    && ((ctx.staged.is_some() && ctx.memo_enabled)
                        || PROJECTING_ROOT.with(|c| c.get())
                        || LOOKING.with(|c| c.get()))
                    && PRESET_ANSWER.with(|c| c.borrow().is_none()) =>
            {
                cell_id(&val, ctx.lexical_frame.as_ref()).map(|h| CoordKey {
                    // The place it is written and the records it sits in: two
                    // written alike are two cells (D109), and a record one of them
                    // builds holds its own. A path or a sibling reaching it reaches
                    // the same place.
                    name: format!("#cell:{}:{}", hex::encode(&placed(h, &val, ctx.lexical_frame.as_ref()).digest), ONE_LEVEL.with(|c| c.get()) as u8),
                    world: WORLD.with(|c| c.get()),
                    lookahead: ctx.lookahead.as_ref().map_or(0, |a| std::sync::Arc::as_ptr(a) as usize),
                    modes: memo_modes(),
                    strategy: ctx.strategy,
                    fuel_budget: ctx.fuel_budget,
                })
            }
            _ => None,
        };
        // Q-168: the first sight of a cell only notes it; one its name keeps
        // is not kept again.
        let by_name = NAME_KEPT.with(|c| c.replace(false));
        let cell_key = cell_key.filter(|k| !by_name && !CELL_SEEN.with(|m| m.borrow_mut().insert(k.clone())));
        if let Some(k) = &cell_key {
            let kept = COORDS.with(|m| m.borrow().get(k).cloned())
                .filter(|e| ctx.depth.saturating_add(e.depth_span) <= ctx.max_unification_depth as u32);
            if let Some(e) = kept {
                if ctx.check_resources(e.mbu_cost).is_ok() {
                    DEEPEST.with(|d| d.set(d.get().max(ctx.depth.saturating_add(e.depth_span))));
                    OPEN_READS.with(|s| {
                        if let Some(top) = s.borrow_mut().last_mut() {
                            top.extend(e.open.iter().cloned());
                        }
                    });
                    WORK_READS.with(|r| {
                        if let Some(r) = r.borrow_mut().as_mut() {
                            r.extend(e.reads.iter().cloned());
                        }
                    });
                    if e.world_read {
                        READ_WORLD.with(|c| c.set(true));
                    }
                    EFFECTS_SKIPPED.with(|c| c.set(c.get() + e.skipped));
                    OTHER_SKIPPED.with(|c| c.set(c.get() + e.other_skipped));
                    if !e.recipes.is_empty() {
                        EFFECT_RECIPES.with(|r| r.borrow_mut().extend(e.recipes.iter().cloned()));
                    }
                    if e.lazy {
                        LAZY_HIT.with(|c| c.set(true));
                    }
                    FREE_MEET.with(|c| c.set(free));
                    return match e.value {
                        Value::Bottom(d) if pending_meet => Value::Bottom(Box::new(crate::unify::order_free(*d))),
                        other => other,
                    };
                }
            }
        }
        let cell_before = cell_key.as_ref().map(|_| {
            OPEN_READS.with(|s| s.borrow_mut().push(HashSet::new()));
            (
                effects_run(),
                EFFECTS_SKIPPED.with(|c| c.get()),
                OTHER_SKIPPED.with(|c| c.get()),
                DOLLAR_READ.with(|c| c.get()),
                LAZY_HIT.with(|c| c.replace(false)),
                EFFECT_RECIPES.with(|r| r.borrow().clone()),
                ctx.fuel,
                DEEPEST.with(|d| d.replace(ctx.depth)),
                CYCLES.with(|c| c.get()),
                WORK_READS.with(|r| r.borrow_mut().as_mut().map(std::mem::take)),
                READ_WORLD.with(|c| c.replace(false)),
            )
        });
        let out = self.force_once_inner(val, ctx);
        if let (Some(k), Some((run, skipped, other, dollars, lazy, recipes, fuel, deepest, cycles, outer_reads, outer_world))) = (cell_key, cell_before) {
            let open = OPEN_READS.with(|s| {
                let mut s = s.borrow_mut();
                let mine = s.pop().unwrap_or_default();
                if let Some(up) = s.last_mut() {
                    up.extend(mine.iter().cloned());
                }
                mine
            });
            let reads = WORK_READS.with(|r| {
                let mut r = r.borrow_mut();
                match (r.as_mut(), outer_reads) {
                    (Some(cur), Some(mut outer)) => {
                        let mine = std::mem::take(cur);
                        outer.extend(mine.iter().cloned());
                        *cur = outer;
                        mine
                    }
                    _ => HashSet::new(),
                }
            });
            let world_read = READ_WORLD.with(|c| c.get());
            READ_WORLD.with(|c| c.set(outer_world || world_read));
            let span_top = DEEPEST.with(|d| d.get());
            DEEPEST.with(|d| d.set(span_top.max(deepest)));
            let hit_lazy = LAZY_HIT.with(|c| c.get());
            LAZY_HIT.with(|c| c.set(lazy || hit_lazy));
            let new_recipes: HashSet<String> =
                EFFECT_RECIPES.with(|r| r.borrow().difference(&recipes).cloned().collect());
            // As the coordinate cache: an effect done is not kept; one skipped
            // is replayed on a hit.
            let clean = effects_run() == run
                && DOLLAR_READ.with(|c| c.get()) == dollars
                && CYCLES.with(|c| c.get()) == cycles
                && span_top < ctx.max_unification_depth as u32
                && !out.contains_blur()
                && !matches!(&out, Value::Thunk { .. } | Value::Ref(_))
                && WORLD.with(|c| c.get()) == k.world;
            if clean {
                let kept = CoordKept {
                    value: out.clone(),
                    mbu_cost: fuel.saturating_sub(ctx.fuel),
                    open,
                    reads,
                    depth_span: span_top.saturating_sub(ctx.depth),
                    skipped: EFFECTS_SKIPPED.with(|c| c.get()) - skipped,
                    other_skipped: OTHER_SKIPPED.with(|c| c.get()) - other,
                    recipes: new_recipes,
                    lazy: hit_lazy,
                    world_read,
                };
                COORDS.with(|m| m.borrow_mut().insert(k, kept));
            }
        }
        if let (Some(k), Some((run, skipped, dollars, cycles, fuel, deepest))) = (walk_key, before) {
            let span_top = DEEPEST.with(|d| d.get());
            DEEPEST.with(|d| d.set(span_top.max(deepest)));
            let clean = effects_run() == run
                && DOLLAR_READ.with(|c| c.get()) == dollars
                && CYCLES.with(|c| c.get()) == cycles
                && span_top < ctx.max_unification_depth as u32
                && !out.contains_blur()
                && !matches!(&out, Value::Thunk { .. } | Value::Ref(_));
            if clean {
                let kept = WalkKept {
                    value: out.clone(),
                    mbu_cost: fuel.saturating_sub(ctx.fuel),
                    depth_span: span_top.saturating_sub(ctx.depth),
                    skipped: EFFECTS_SKIPPED.with(|c| c.get()) - skipped,
                };
                WALK_KEPT.with(|m| if let Some(m) = m.borrow_mut().as_mut() { m.insert(k, kept); });
            }
        }
        FREE_MEET.with(|c| c.set(free));
        match out {
            Value::Bottom(d) if pending_meet => Value::Bottom(Box::new(crate::unify::order_free(*d))),
            other => other,
        }
    }

    fn force_once_inner(&self, val: Value, ctx: &mut EvalContext) -> Value {
        match val {
            Value::Thunk {
                expr,
                mut closure,
                context,
                effect,
            } => {
                // D118: a thunk found on a frame resolves in that frame.
                if let Some(f) = ctx.lexical_frame.take() {
                    crate::value::found_on(&mut closure, &f);
                }
                let fuel_before = ctx.fuel;
                // Q-126: an answer that did an effect is that observation's,
                // not a cache entry another coordinate may read.
                let effects_before = effects_run();
                let skipped_before = EFFECTS_SKIPPED.with(|c| c.get());
                let dollars_before = DOLLAR_READ.with(|c| c.get());
                // Stage 4 (§4b): force-level memo with tier strategy.
                // Stage 5 (§5-pre): staged gate — evolve-time forces read
                // staged, which the key does not include.
                let carries_input = context.is_some();
                let effective_context: Option<std::sync::Arc<Value>> = context
                    .clone()
                    .or(ctx.context_value.clone());
                let tier: Option<Tier> = classify_tier(&expr).0.into();
                let should_memo = matches!(tier, Some(Tier::C) | Some(Tier::M));
                let staged_ok = ctx.staged.is_none() && ctx.memo_enabled;
                let memo_key = if should_memo && staged_ok {
                    let expr_caid = ContentHash::v1(expr_text_digest(&expr).to_vec());
                    // Frame identity for memo: content digests of Arc frames
                    // (see thunk_cycle_id / frames_content_digest).
                    let frame_caid = frames_content_digest(&closure);
                    let context_caid = effective_context.as_ref().map(|v| v.content_hash());
                    Some(ForceMemoKey {
                        expr_caid,
                        frame_caid,
                        context_caid,
                        strategy: ctx.strategy,
                        fuel_budget: ctx.fuel_budget,
                    })
                } else {
                    None
                };

                if let Some(ref k) = memo_key {
                    let hit = self
                        .force_memo
                        .read()
                        .ok()
                        .and_then(|memo| memo.get(k).cloned());
                    if let Some(entry) = hit {
                        if let Err(e) = ctx.check_resources(entry.mbu_cost) {
                            let partial =
                                if crate::observation::needs_partial_body(&e, ctx.strategy) {
                                    Some(Value::Code(Box::new(
                                        expr.as_ref().clone().without_spans(),
                                    )))
                                } else {
                                    None
                                };
                            return handle_resource_exhausted(
                                e,
                                ctx.strategy,
                                &*ctx,
                                partial,
                                effect,
                            );
                        }
                        // §10 repair: memo reuse is observable for testing,
                        // but its semantic MBU bill remains identical to a
                        // miss, so cache warmth cannot affect #blur CAIDs.
                        self.force_memo_hit_count
                            .fetch_add(1, Ordering::Relaxed);
                        // Q-126: the entry was computed under this input;
                        // R-8: it read it only if computing it read a `$`.
                        if effective_context.is_some() && entry.read_dollar {
                            note_dollar_read();
                        }
                        // Stage 5 acceptance fix: a HIT must float the
                        // entry's deps into the active outer collector —
                        // an outer entry built over this hit embeds this
                        // value, so it inherits these invalidation edges
                        // (probe p1_hit_path_must_float_transitive_deps).
                        if let Some(ref mut c) = ctx.dep_collector {
                            c.extend(entry.deps.iter().cloned());
                        }
                        let mut res = entry.value.clone();
                        res = Self::stamp_thunk_prediction(res, &expr, effect);
                        return res;
                    }
                }

                // L2-17 / forward-ref: same-thunk re-entry → ⊥ #divergent
                // (before stack/fuel). Cycle key uses content digests of
                // sealed frames (M1), memoized per Arc — not Arc::as_ptr
                // (SPEC_01 §2.4.1) and not full inline content_hash of the
                // frame tree (2^depth, the cost D1 eliminates).
                //
                // Path-shaped thunks (`out: mid`): do NOT mark the *target*
                // path (`mid`) into `computing` — that collides with
                // force_coord of the binding that *lives* at mid (false
                // #divergent on bare reference chains). Cycle detection for
                // path self-loops keys on the *holder* coordinate already
                // placed in `computing` by force_coord (see below), or on
                // in_flight when solidifying a re-fetched Thunk.
                let thunk_id = thunk_cycle_id(&expr, &closure, &context, effect);
                if ctx.in_flight.contains(&thunk_id) {
                    // SPEC_12 §1.1: pure-ref cycle → caused Top; transform → ⊥.
                    // The re-entered thunk's own expr coordinate is a loop
                    // member (repair: chain alone missed the mutual partner).
                    let rc = path_coord_of(&expr);
                    return cycle_reentry(ctx, rc.as_deref(), &format!("#{thunk_id:?}"));
                }
                // Holder re-entry: force_coord("s.v") put "s.v" in computing;
                // a path-shaped thunk whose expr is that same path is the
                // self-loop case. A *reference* thunk at `out` with expr `mid`
                // only sees "out" in computing, not "mid" — no false hit.
                let path_coord = path_coord_of(&expr);
                if let Some(ref pc) = path_coord {
                    if ctx.computing.contains(pc) {
                        return cycle_reentry(ctx, Some(pc), pc);
                    }
                }

                // A thunk force opens one deferred subspace even when its
                // expression is an atom. This is semantic observation work,
                // not AST traversal; include it in the stored memo bill.
                if let Err(e) = ctx.check_resources(mbu::SUBSPACE_EXPANSION) {
                    let partial = if crate::observation::needs_partial_body(&e, ctx.strategy) {
                        Some(Value::Code(Box::new(expr.as_ref().clone().without_spans())))
                    } else {
                        None
                    };
                    return handle_resource_exhausted(e, ctx.strategy, &*ctx, partial, effect);
                }

                // Stage 5 (§5a): nested dep_collector propagation.
                // Install fresh collector in call_ctx; after eval, merge
                // inner deps into outer collector (inner result embeds
                // inner deps — they must float up).
                let had_inner_collector = ctx.dep_collector.is_some();
                let inner_collector = if should_memo && staged_ok {
                    Some(HashSet::new())
                } else {
                    None
                };

                let mut call_ctx = self.sub_context(ctx);
                // SPEC_04 §2.1 completion: when forcing a field found on the
                // scope chain (`lexical_forcing` non-empty), keep ambient
                // frames so chained siblings recurse at any depth. Definition
                // frames from the thunk still push innermost (rev-search).
                // Outside lexical force, preserve historical replace semantics
                // (capture isolation; cycle_test / L2-17 ambient-free).
                // D118: a name resolves where it is written, never in the
                // frames of whoever forced it.
                call_ctx.scopes = closure;
                // SPEC_12 §1.1: non-pure-ref hop taints the whole force chain.
                // Lattice join/meet/diff are structural (see
                // `expr_is_lattice_structural`) — not transform hops.
                if !expr_is_pure_ref(&expr) && !expr_is_lattice_structural(&expr) {
                    call_ctx.chain_transform_taint = true;
                    call_ctx.taint_hops += 1;
                }
                call_ctx.context_value = effective_context;
                if carries_input {
                    call_ctx.application = next_application();
                }
                call_ctx.dep_collector = inner_collector;
                // in_flight rides sub_context clone for nested observation.
                call_ctx.in_flight.insert(thunk_id.clone());
                call_ctx.entry_hops.insert(format!("#{thunk_id:?}"), ctx.taint_hops);
                // SPEC_10 §3.1 (b): entering the body is the reduction.
                // A memo hit returned above and does not count. Fuel spent
                // on the way in does not count either.
                crate::observation::note_thunk_reduced();
                let res = self.eval(&expr, &mut call_ctx);
                // Solidify residual Thunks under the same in_flight set:
                // - Path-shaped: re-fetched Thunk of the same expr hits
                //   content-hash re-entry (path self-loop). Do not mark path
                //   targets into computing (forward-ref fix).
                // - Lens / bare field (e.g. `$.k`): navigate leaves the field
                //   Thunk unforced (GUIDE_03 §11.4); one more force peels to
                //   the value so lattice unify of sealed siblings (`k:1` from
                //   different holders) meets on the atom, not frame-tagged
                //   Thunk identity.
                let mut res = res;
                let mut peel = 0u32;
                while matches!(res, Value::Thunk { .. }) && peel < 32 {
                    // One step at a time: a peeled recipe that yields a live
                    // reference stays the reference here (`force` reads it).
                    res = self.force_once(res, &mut call_ctx);
                    peel += 1;
                }
                // A field stores its combo as a thunk. The combo arm below
                // lands spreads before anyone reads the shape; this arm must
                // do the same before the value is memoized or returned.
                if let Value::Combo(c) = res {
                    res = if c.pending_spreads.is_empty() {
                        Value::Combo(c)
                    } else {
                        self.expand_combo_pending(c, &mut call_ctx)
                    };
                }
                call_ctx.in_flight.remove(&thunk_id);
                call_ctx.entry_hops.remove(&format!("#{thunk_id:?}"));
                ctx.fuel = call_ctx.fuel;
                ctx.in_flight = call_ctx.in_flight;
                ctx.computing = call_ctx.computing;
                // D110: when each member entered goes back with the member.
                ctx.entry_hops = call_ctx.entry_hops;
                ctx.lexical_forcing = call_ctx.lexical_forcing;
                // Taint scoping (SPEC_12 §1.1 Q2/Q4; taint_scope arc):
                // chain_transform_taint is *chain-local*. Downward inheritance
                // via sub_context clone is correct (a real transform hop
                // taints its own force chain; re-entry inside that chain
                // still sees the flag). Upward write-back was the bug —
                // "once transform, always transform" globalized taint to the
                // whole observation ctx, so forcing an unrelated non-pure
                // sibling (even literal `9`) permanently poisoned later
                // static-cycle re-entries → false #divergent → silent cull.
                // Do NOT write chain_transform_taint back.
                // cycle_chain: healthy paths push/pop balanced; write-back
                // is identity on balanced exit. Keep (minimal diff); members
                // list for %members still filled at re-entry sites.
                ctx.cycle_chain = call_ctx.cycle_chain;
                let inner_deps = call_ctx.dep_collector.take();
                let mbu_cost = fuel_before.saturating_sub(ctx.fuel);

                // Apply: the result already carries what this application
                // observed (O74 ①). Stamping predict_effect would re-apply
                // the callee's declared tag — the Query./where IO floor.
                // Other thunks (lens tails, field literals) still take the
                // predicted tag: `{ t: now, r: 1 }.r` observed the clock.
                let res = Self::stamp_thunk_prediction(res, &expr, effect);

                let deps = inner_deps.unwrap_or_default();

                // Merge inner deps into outer collector.
                if let Some(ref mut outer) = ctx.dep_collector {
                    for d in &deps {
                        outer.insert(d.clone());
                    }
                }

                // Stage 5 (§5b): insert into force_memo with deps + reverse index.
                // L2-17: #divergent may be memoized (handover); other Bottoms stay out.
                if let Some(ref k) = memo_key {
                    let memoizable = match &res {
                        Value::Bottom(d) if matches!(d.cause, BottomCause::Divergent) => true,
                        Value::Bottom(_) => false,
                        // Memoize only when NonDet is absent (nondet must not
                        // be cached across observations).
                        _ => !res.contains_blur() && !res.effect().contains(EffectTag::NonDet),
                    } && effects_run() == effects_before
                        // Q-127: an answer with an effect left undone is not one.
                        && EFFECTS_SKIPPED.with(|c| c.get()) == skipped_before
                        // Q-126: a record is where its fields will be
                        // observed; two applications written alike make two.
                        // A union that holds a record holds that record:
                        // written alike twice, two of them.
                        && !holds_a_record(&res);
                    if memoizable {
                        if let Ok(mut memo) = self.force_memo.write() {
                            const FORCE_MEMO_CAP: usize = 100_000;
                            if memo.len() >= FORCE_MEMO_CAP {
                                memo.clear();
                                if let Ok(mut rev) = self.force_memo_rev.write() {
                                    rev.clear();
                                }
                            }
                            if let Ok(mut rev) = self.force_memo_rev.write() {
                                for dep in &deps {
                                    rev.entry(dep.clone()).or_default().insert(k.clone());
                                }
                            }
                            memo.insert(
                                k.clone(),
                                MemoEntry {
                                    value: res.clone(),
                                    mbu_cost,
                                    deps,
                                    read_dollar: DOLLAR_READ.with(|c| c.get()) != dollars_before,
                                },
                            );
                        }
                    }
                }
                res
            }
            Value::Blur(_) => val,
            Value::Ref(_) if ctx.preserve_refs => val,
            Value::Ref(path) => {
                // Stage 3 (§3a): dereference — resolve path against ctx.root
                // at observation time. fuel charged here (force = observation
                // primitive, GUIDE_03 §11.4).
                // Stage 5 (§5a): deref is a universal root read — any evolve
                // invalidates (conservative over-approximation, correct for
                // self-referential chains).
                self.record_dep(ctx, "*");
                let cost = mbu::SUBSPACE_EXPANSION;
                if let Err(e) = ctx.check_resources(cost) {
                    return handle_resource_exhausted(
                        e,
                        ctx.strategy,
                        &*ctx,
                        None,
                        EffectTag::Pure,
                    );
                }
                // SPEC_07 §4.2.1 P3 判例: a stored open term is its definition;
                // reading it through a reference evaluates it here, as `_.`
                // does — under this frame's `$`, or none.
                // D118 / Q-104: the names resolve in the frames the
                // reference was written in, not the observer's.
                // A reference is a live read: what holds one is a reading of
                // the universe as it is (D110), wherever its names resolve.
                crate::READ_WORLD.with(|c| c.set(true));
                let read = if path.frames.is_empty() {
                    self.resolve_path_internal(&path, ctx)
                } else {
                    let observer = std::mem::replace(&mut ctx.scopes, path.frames.clone());
                    let read = self.resolve_path_internal(&path, ctx);
                    ctx.scopes = observer;
                    read
                };
                let open = matches!(&read, Value::Thunk { expr, context: None, .. }
                    if nlang_parser::tier::has_free_dollar(expr));
                if open {
                    self.force(read, ctx)
                } else {
                    read
                }
            }
            // forward_spread: private force_coord skips the computing gate and
            // only calls force — expand pending spreads here too so bits/pipe
            // on `~d: {...~c, z:3}` see merged fields.
            Value::Combo(c) if !c.pending_spreads.is_empty() => self.expand_combo_pending(c, ctx),
            _ => val,
        }
    }

    pub fn force_recursive(&self, val: Value, ctx: &mut EvalContext) -> Value {
        let merging = UNMETERED_MERGE.with(|c| c.replace(false));
        let free = FREE_MEET.with(|c| c.replace(false));
        let out = if CELL_BUDGET.with(|c| c.get()) {
            let outer = std::mem::replace(&mut ctx.fuel, ctx.fuel_budget);
            let out = self.force_recursive_metered(val, ctx);
            ctx.fuel = outer;
            out
        } else {
            self.force_recursive_metered(val, ctx)
        };
        FREE_MEET.with(|c| c.set(free));
        UNMETERED_MERGE.with(|c| c.set(merging));
        out
    }

    /// Q-120 / D113 (`SPEC_10` §2.3.1): the universe forcing a value for its
    /// own bookkeeping. What one cell comes to must not depend on how many
    /// other cells the same walk holds: each cell gets its own budget, and
    /// a definition worked out on the way is charged as usual. Under one
    /// meter, a record of four thousand fields stored 667 of them as
    /// `#blur #fuel_exhausted`, a ⊥ past the budget was not reported, and a
    /// record a call built stopped keeping its recipe.
    pub(crate) fn force_each_cell(&self, val: Value, ctx: &mut EvalContext) -> Value {
        let outer = CELL_BUDGET.with(|c| c.replace(true));
        let out = self.force_recursive(val, ctx);
        CELL_BUDGET.with(|c| c.set(outer));
        out
    }

    /// Q-120: working a definition out is one observation, on one meter,
    /// even inside a bookkeeping walk.
    fn as_one_definition<T>(f: impl FnOnce() -> T) -> T {
        let outer = CELL_BUDGET.with(|c| c.replace(false));
        let one = ONE_LEVEL.with(|c| c.replace(false));
        let out = f();
        ONE_LEVEL.with(|c| c.set(one));
        CELL_BUDGET.with(|c| c.set(outer));
        out
    }

    /// Q-135 R-1 (D132): one cell worked out on its own budget (Q-120), to
    /// its top. A record it comes to keeps its fields as written: the walk
    /// that asked reads each of them as a cell of its own.
    pub(crate) fn force_cell(&self, val: Value, ctx: &mut EvalContext) -> Value {
        let one = ONE_LEVEL.with(|c| c.replace(true));
        let out = self.force_each_cell(val, ctx);
        ONE_LEVEL.with(|c| c.set(one));
        out
    }

    /// Q-126: a function's closure holds views of the nodes it was written
    /// in. A name the view holds is that node's field: observing the
    /// function (printing it, storing it) reads the field, as the body does.
    ///
    /// A node whose view is already being read is not read again inside
    /// itself: functions that read each other close over one another, and
    /// the walk would not end. There the view is left empty, which is what
    /// a closure two functions deep has always held.
    ///
    /// A node is read once: N functions written in one node close over the
    /// same N names, and each reading them again made N functions cost N³.
    fn read_closure_on_its_nodes(
        &self,
        closure: Value,
        rebind: &dyn Fn(Value) -> Value,
        ctx: &mut EvalContext,
    ) -> Value {
        let mut frames = match rebind(closure) {
            Value::Combo(frames) => frames,
            other => return self.force_recursive(other, ctx),
        };
        let closed = frames.closed;
        for (_, frame) in frames.data.iter_mut() {
            let forced = match std::mem::replace(frame, Value::Top) {
                Value::Combo(mut f) if f.node_id != 0 => {
                    let node = f.node_id;
                    if READING_NODES.with(|r| r.borrow().contains(&node)) {
                        for axis in [&mut f.data, &mut f.local, &mut f.rules, &mut f.types, &mut f.meta, &mut f.system] {
                            axis.clear();
                        }
                        Value::Combo(f)
                    } else {
                        // What is read inside another node's view is cut
                        // where that node comes round again; only a view
                        // read on its own is the same for every reader.
                        let alone = READING_NODES.with(|r| r.borrow().is_empty());
                        let names = view_names(&f);
                        let kept = if alone { view_read(node, true, &names, ctx) } else { None };
                        match kept {
                            Some(ViewRead::Walked(v)) => v,
                            _ => {
                                let before = effects_run();
                                let fuel = ctx.fuel;
                                READING_NODES.with(|r| r.borrow_mut().insert(node));
                                self.force_view_on_its_node(&mut f, ctx);
                                let out = self.force_recursive(Value::Combo(f), ctx);
                                READING_NODES.with(|r| r.borrow_mut().remove(&node));
                                if alone && !out.contains_blur() {
                                    view_keep(node, true, names, ctx, effects_run() - before, fuel.saturating_sub(ctx.fuel), ViewRead::Walked(out.clone()));
                                }
                                out
                            }
                        }
                    }
                }
                other => self.force_recursive(other, ctx),
            };
            if !closed {
                frames.effect = frames.effect.union(forced.effect());
            }
            *frame = forced;
        }
        Value::Combo(frames)
    }

    /// Q-126: each name a view holds, read as the field of its node.
    fn force_view_on_its_node(&self, f: &mut ComboVal, ctx: &mut EvalContext) {
        let view = std::sync::Arc::new(f.clone());
        for axis in [&mut f.data, &mut f.local, &mut f.rules, &mut f.types, &mut f.meta, &mut f.system] {
            for (_, v) in axis.iter_mut() {
                if matches!(v, Value::Thunk { .. }) {
                    ctx.lexical_frame = Some(std::sync::Arc::clone(&view));
                    *v = self.force(std::mem::replace(v, Value::Top), ctx);
                    ctx.lexical_frame = None;
                }
            }
        }
    }

    /// Q-126: a deferred branch body is code that closes over views of the
    /// nodes it was written in, as an arrow does.
    fn read_body_on_its_nodes(&self, body: Value, ctx: &mut EvalContext) -> Value {
        let Value::Thunk { expr, mut closure, context, effect } = body else {
            return body;
        };
        for frame in closure.iter_mut() {
            if frame.node_id == 0 {
                continue;
            }
            let node = frame.node_id;
            let names = view_names(frame);
            if let Some(ViewRead::Read(v)) = view_read(node, false, &names, ctx) {
                *frame = v;
                continue;
            }
            let before = effects_run();
            let fuel = ctx.fuel;
            let f = std::sync::Arc::make_mut(frame);
            self.force_view_on_its_node(f, ctx);
            if !Value::Combo(f.clone()).contains_blur() {
                view_keep(node, false, names, ctx, effects_run() - before, fuel.saturating_sub(ctx.fuel), ViewRead::Read(std::sync::Arc::clone(frame)));
            }
        }
        Value::Thunk { expr, closure, context, effect }
    }

    fn force_recursive_metered(&self, val: Value, ctx: &mut EvalContext) -> Value {
        // Already-solid combos (cocoon eval forced fields after seal): avoid
        // recursively re-forcing them, but still bill the semantic subspaces
        // inspected to establish that fact.
        if let Value::Combo(ref c) = val {
            if let Some(cost) = solid_combo_expansion_cost(c) {
                // Q-120: a solid record holds nothing to work out; in a
                // bookkeeping walk, looking at it spends no fuel (one charge
                // of its whole size would outrun any one cell's budget).
                let cost = if CELL_BUDGET.with(|c| c.get()) { 0 } else { cost };
                if let Err(e) = ctx.check_resources(cost) {
                    let partial = if crate::observation::needs_partial_body(&e, ctx.strategy) {
                        Some(val.clone())
                    } else {
                        None
                    };
                    return handle_resource_exhausted(
                        e,
                        ctx.strategy,
                        &*ctx,
                        partial,
                        EffectTag::Pure,
                    );
                }
                return val;
            }
        }
        // Thunk peel without stacking force_recursive depth: force alone runs
        // eval (cocoon post-seal solidify charges depth once). Nested
        // force_recursive(Thunk) used to add a second/third unit per level.
        // Q-135 (`SPEC_10` §2.3.1, Q-120): the universe's walk spends a
        // budget on each cell it passes — each cell as written. A record
        // that holds a way back to itself (`a: { e: x, x: a }`) is reached
        // again through the same thunk; what it holds is being walked by the
        // visit already on the path, not 2^depth new cells.
        let entered = WALK_ENTERED.with(|c| c.replace(false));
        let walk_at = if !entered && CELL_BUDGET.with(|c| c.get()) { walk_key(&val) } else { None };
        if let Some(at) = &walk_at {
            if walking(at) {
                return val;
            }
        }
        if let Some(at) = walk_at {
            return walking_in(at, || {
                WALK_ENTERED.with(|c| c.set(true));
                self.force_recursive_metered(val, ctx)
            });
        }
        if matches!(val, Value::Thunk { .. }) {
            let mut v = val;
            let mut peel = 0u32;
            while matches!(v, Value::Thunk { .. }) && peel < 64 {
                if let Err(e) = ctx.check_resources(mbu::SUBSPACE_EXPANSION) {
                    let partial = if crate::observation::needs_partial_body(&e, ctx.strategy) {
                        Some(v.clone())
                    } else {
                        None
                    };
                    return handle_resource_exhausted(
                        e,
                        ctx.strategy,
                        &*ctx,
                        partial,
                        EffectTag::Pure,
                    );
                }
                v = Self::as_one_definition(|| self.force(v, ctx));
                peel += 1;
            }
            return self.force_recursive(v, ctx);
        }
        // Stage 3 (§3c): solidification must participate in depth accounting —
        // a self-referential Ref chain (v: <<_.>>) recurses through here, not
        // through eval, so without this guard the Rust stack dies before the
        // fuel horizon ever engages. Depth exhaustion is the same semantic
        // truncation as fuel: the horizon, not an error.
        ctx.depth += 1;
        if let Err(e) = ctx.check_resources(mbu::SUBSPACE_EXPANSION) {
            ctx.depth -= 1;
            // O42 R-3: node_content of the force site for Blur only.
            let partial = if crate::observation::needs_partial_body(&e, ctx.strategy) {
                Some(val.clone())
            } else {
                None
            };
            return handle_resource_exhausted(e, ctx.strategy, &*ctx, partial, EffectTag::Pure);
        }
        // A quote of the combo that contains it must stay a quote in the
        // durable projection (`preserve_refs`). Unfolding it writes a
        // self-nested object that serde cannot read back.
        if matches!(&val, Value::Ref(_)) && ctx.preserve_refs {
            return val;
        }
        // SYNTAX_07 §2 #4: dereferencing a live reference binds the reference
        // to what the coordinate holds now. It binds no `$`: only an evolution
        // does (SPEC_07 §4.2 P1, P3).
        let val = Self::as_one_definition(|| self.force(val, ctx));
        // Q-131: forcing a field the commit stores as its answer, a record
        // the commit is projecting comes round again: what is stored there is
        // the recipe of that coordinate, as the pure record holds it (lazy,
        // SPEC_12 §3.2) — not the record unrolled until the depth runs out.
        if let Value::Combo(c) = &val {
            if c.node_id != 0 {
                let projecting = PROJECTING.with(|p| p.borrow().iter().find(|(n, _)| *n == c.node_id).map(|(_, at)| at.clone()));
                let again = projecting.is_some()
                    || FORCING.with(|f| f.borrow().contains(&c.node_id))
                    || MET_IN_FIELD.with(|m| m.borrow().as_ref().is_some_and(|s| s.contains(&c.node_id)));
                let home = HOMES.with(|h| h.borrow().get(&c.node_id).cloned());
                let at = if again { home.or(projecting) } else { None };
                if let Some(segments) = at.filter(|s| !s.is_empty()) {
                    ctx.depth -= 1;
                    return Value::Thunk {
                        expr: std::sync::Arc::new(nlang_parser::ast::Expr {
                            kind: ExprKind::Path(nlang_parser::ast::Path {
                                anchor: nlang_parser::ast::PathAnchor::Root,
                                segments,
                                span: nlang_parser::ast::Span::unknown(),
                            }),
                            span: nlang_parser::ast::Span::unknown(),
                        }),
                        closure: Vec::new(),
                        context: None,
                        effect: c.effect,
                    };
                }
            }
        }
        let forcing = match &val {
            Value::Combo(c) if c.node_id != 0 && HOMES.with(|h| !h.borrow().is_empty()) => {
                FORCING.with(|f| f.borrow_mut().push(c.node_id));
                MET_IN_FIELD.with(|m| {
                    if let Some(s) = m.borrow_mut().as_mut() {
                        s.insert(c.node_id);
                    }
                });
                true
            }
            _ => false,
        };
        let res = match val {
            // Residual thunk after force (path field leave): peel without
            // double-counting depth (Thunk arm above).
            Value::Thunk { .. } => self.force_recursive(val, ctx),
            Value::Combo(c) => {
                // May have become solid under force (thunk → cocoon eval).
                if let Some(cost) = solid_combo_expansion_cost(&c) {
                    let cost = if CELL_BUDGET.with(|c| c.get()) { 0 } else { cost };
                    match ctx.check_resources(cost) {
                        Ok(()) => Value::Combo(c),
                        Err(e) => {
                            let partial =
                                if crate::observation::needs_partial_body(&e, ctx.strategy) {
                                    Some(Value::Combo(c))
                                } else {
                                    None
                                };
                            handle_resource_exhausted(
                                e,
                                ctx.strategy,
                                &*ctx,
                                partial,
                                EffectTag::Pure,
                            )
                        }
                    }
                } else {
                    // forward_spread: expand deferred sources before solidifying fields.
                    let expanded = Self::as_one_definition(|| self.expand_combo_pending(c, ctx));
                    match expanded {
                        Value::Combo(mut c) => {
                            let mut new_c = ComboVal::default();
                            new_c.closed = c.closed;
                            // O74 ②: an open combo's obstruction is the join
                            // of what its fields actually observed, not the
                            // construction-time prediction (a callee's
                            // declared tag). Closed keeps the shield.
                            new_c.effect = if c.closed {
                                c.effect
                            } else {
                                EffectTag::Pure
                            };
                            new_c.relations = std::mem::take(&mut c.relations);
                            // forward_spread acceptance repair: re-queued pending
                            // sources (evolve-phase Top) must survive the rebuild.
                            new_c.pending_spreads = std::mem::take(&mut c.pending_spreads);
                            new_c.spread_rows = std::mem::take(&mut c.spread_rows);
                            let closed = c.closed;
                            // D109: a branch body that needs the input (`$`)
                            // or has an effect is code until dispatch chooses
                            // the branch. Observing the table does not run it.
                            let is_rule = crate::dispatch::is_rule_cocoon(&c);
                            let has_code = is_rule || c.get_field("%code").is_some();
                            // Q-135 R-1: one level — the fields stay as written.
                            let one = ONE_LEVEL.with(|c| c.get());
                            // D118: a met node's fields resolve in it.
                            let met = if c.merged_from.is_empty() { None } else { Some(c.clone()) };
                            let views = std::cell::RefCell::new(crate::value::MetViews::new());
                            let rebind = |v: Value| match &met {
                                Some(m) => crate::value::rebind_in(m, v, &mut views.borrow_mut()),
                                None => v,
                            };
                            // Copy per axis. Flattening through insert_field
                            // re-routes a data key named `@t` onto the type
                            // axis (Q1).
                            for (k, v) in std::mem::take(&mut c.data) {
                                let forced = if one { rebind(v) } else { self.force_recursive(rebind(v), ctx) };
                                if !closed {
                                    new_c.effect = new_c.effect.union(forced.effect());
                                }
                                new_c.data.insert(k, forced);
                            }
                            for (k, v) in std::mem::take(&mut c.types) {
                                let forced = if one { rebind(v) } else { self.force_recursive(rebind(v), ctx) };
                                if !closed {
                                    new_c.effect = new_c.effect.union(forced.effect());
                                }
                                new_c.types.insert(k, forced);
                            }
                            for (k, v) in std::mem::take(&mut c.rules) {
                                let forced = if one { rebind(v) } else { self.force_recursive(rebind(v), ctx) };
                                if !closed {
                                    new_c.effect = new_c.effect.union(forced.effect());
                                }
                                new_c.rules.insert(k, forced);
                            }
                            for (k, v) in std::mem::take(&mut c.meta) {
                                if is_rule && k == "val" && crate::dispatch::is_deferred_body(&v) {
                                    // Q-126: the body stays code; the names
                                    // it closes over are its nodes' fields.
                                    new_c.meta.insert(k, self.read_body_on_its_nodes(v, ctx));
                                    continue;
                                }
                                // Q-126: what a function closes over is a
                                // view of the node it was written in.
                                let forced = if one {
                                    rebind(v)
                                } else if has_code && k == "closure" {
                                    self.read_closure_on_its_nodes(v, &rebind, ctx)
                                } else {
                                    self.force_recursive(rebind(v), ctx)
                                };
                                if !closed {
                                    new_c.effect = new_c.effect.union(forced.effect());
                                }
                                new_c.meta.insert(k, forced);
                            }
                            for (k, v) in std::mem::take(&mut c.system) {
                                let forced = if one { rebind(v) } else { self.force_recursive(rebind(v), ctx) };
                                if !closed {
                                    new_c.effect = new_c.effect.union(forced.effect());
                                }
                                new_c.system.insert(k, forced);
                            }
                            for (k, v) in std::mem::take(&mut c.local) {
                                let forced = if one { rebind(v) } else { self.force_recursive(rebind(v), ctx) };
                                if !closed {
                                    new_c.effect = new_c.effect.union(forced.effect());
                                }
                                new_c.local.insert(k, forced);
                            }
                            if is_rule {
                                // D109: the body set is keyed by each body's
                                // identity — its value once evaluated, its
                                // code while deferred — however it was built.
                                crate::dispatch::canonical_bodies(Value::Combo(new_c))
                            } else {
                                Value::Combo(new_c)
                            }
                        }
                        other => other,
                    }
                }
            }
            // T2 (union_cull): force each branch, then cull ⊥ (SPEC_08
            // §3.2.2 #5). Observation exit of field `|` must not leak
            // `⊥ | 5`. All-⊥ → primary member ⊥ verbatim.
            Value::Union(branches) => {
                let mut survivors: Vec<Value> = Vec::new();
                let mut culled: Vec<BottomDetail> = Vec::new();
                for b in branches {
                    let forced = self.force_recursive(b, ctx);
                    match forced {
                        Value::Bottom(d) => culled.push(*d),
                        other => survivors.push(other),
                    }
                }
                if survivors.is_empty() {
                    primary_bottom_from_culled(culled)
                } else {
                    // SPEC_01 §2.4.2: absorb after solidify+cull.
                    self.normalize_union_absorbing(survivors, ctx)
                }
            }
            _ => val,
        };
        if forcing {
            FORCING.with(|f| f.borrow_mut().pop());
        }
        ctx.depth -= 1;
        // O74 ②: after solidification, an open combo's effect is the actual
        // obstruction of its fields — not the construction-time prediction.
        // Cocoons stay exempt: closed force does not union interior effects.
        crate::eval::refuse_lying_pure(self, res, ctx)
    }

    /// D46 (i) projection for a commit. `#pure` thunks stay thunks (the
    /// derived value is not new information). The criterion is `%effect`,
    /// not what a parent commit happened to hold. Exception: ⊥ is kept
    /// (D33/D44 — a divergent definition must still say why).
    pub fn project_for_commit(
        &self,
        val: Value,
        parent: Option<&Value>,
        ctx: &mut EvalContext,
    ) -> Value {
        // Q-187 (I-408, I-334): a field's conjuncts in one normal form.
        let val = if IN_UNION.with(|c| c.get()) == 0 && !written_at().is_empty() {
            self.canon_conjuncts(val, &written_at(), ctx).0
        } else {
            val
        };
        // Q-131: a record being projected, at its coordinate.
        let node = match &val {
            Value::Combo(c) if c.node_id != 0 => Some(c.node_id),
            _ => None,
        };
        // The root: where each record of it is written.
        let top = PROJECTING.with(|p| p.borrow().is_empty()) && PROJ_PATH.with(|p| p.borrow().is_empty());
        if top {
            if let Value::Combo(c) = &val {
                fn walk(c: &ComboVal, at: &mut Vec<String>, homes: &mut HashMap<u64, Vec<String>>) {
                    for (k, v) in c.data.iter() {
                        if let Value::Combo(cc) = v {
                            at.push(k.clone());
                            if cc.node_id != 0 {
                                homes.entry(cc.node_id).or_insert_with(|| at.clone());
                            }
                            walk(cc, at, homes);
                            at.pop();
                        }
                    }
                }
                let mut homes = HashMap::new();
                walk(c, &mut Vec::new(), &mut homes);
                HOMES.with(|h| *h.borrow_mut() = homes);
                // Q-187: and the records met into each.
                fn walk_met(c: &ComboVal, at: &mut Vec<String>, homes: &mut HashMap<u64, Vec<String>>) {
                    for id in std::iter::once(c.node_id).chain(c.merged_from.iter().copied()) {
                        if id != 0 {
                            homes.entry(id).or_insert_with(|| at.clone());
                        }
                    }
                    // Q-192: a field of another axis is a node on the way too.
                    for (axis, fields) in [("", &c.data), ("@", &c.types), ("/", &c.rules), ("%", &c.meta), ("~", &c.local)] {
                        for (k, v) in fields.iter() {
                            if let Value::Combo(cc) = v {
                                at.push(if k.starts_with(axis) { k.clone() } else { format!("{axis}{k}") });
                                walk_met(cc, at, homes);
                                at.pop();
                            }
                        }
                    }
                }
                let mut met = HashMap::new();
                walk_met(c, &mut Vec::new(), &mut met);
                MET_HOMES.with(|h| *h.borrow_mut() = met);
            }
            // Q-138: what a coordinate reads is kept for this root only.
            COORDS.with(|m| m.borrow_mut().clear());
        CELL_SEEN.with(|m| m.borrow_mut().clear());
            // Q-139: so is a record kept as one value (Q-126); what an
            // effect gave stays.
            forget_kept_records();
            PROJECTING_ROOT.with(|c| c.set(true));
        }
        if let Some(n) = node {
            let at = written_at();
            PROJECTING.with(|p| p.borrow_mut().push((n, at)));
        }
        let out = self.project_for_commit_at(val, parent, ctx);
        // Q-186 (I-408): the record sides of a meet waiting for the node, as
        // committed alone and read back.
        let out = if IN_UNION.with(|c| c.get()) == 0 && !written_at().is_empty() {
            self.project_meet_sides(out, ctx)
        } else {
            out
        };
        if node.is_some() {
            PROJECTING.with(|p| p.borrow_mut().pop());
        }
        if top {
            HOMES.with(|h| h.borrow_mut().clear());
            MET_HOMES.with(|h| h.borrow_mut().clear());
            PROJECTING_ROOT.with(|c| c.set(false));
            COORDS.with(|m| m.borrow_mut().clear());
        CELL_SEEN.with(|m| m.borrow_mut().clear());
        }
        out
    }

    /// Q-186 (I-408): a meet waiting for the node, stored at the path being
    /// projected: each pure record side is written as that record committed
    /// alone at this path is (and read back), a side that is such a meet likewise.
    fn project_meet_sides(&self, v: Value, ctx: &mut EvalContext) -> Value {
        match v {
            Value::Thunk { expr, mut closure, context, effect }
                if closure.first().is_some_and(|f| crate::value::is_meet_frame(f)) =>
            {
                let mut f = (*closure[0]).clone();
                let keys: Vec<String> = f.local.keys().cloned().collect();
                for k in keys {
                    let side = f.local.shift_remove(&k).unwrap_or(Value::Top);
                    let side = match side {
                        Value::Combo(c) if Value::Combo(c.clone()).effect().is_pure() => {
                            self.project_for_commit(Value::Combo(c), None, ctx)
                        }
                        other => self.project_meet_sides(other, ctx),
                    };
                    f.local.insert(k, side);
                }
                *f.cache_id.write().unwrap() = None;
                closure[0] = std::sync::Arc::new(f);
                Value::Thunk { expr, closure, context, effect }
            }
            other => other,
        }
    }

    /// P2e (store form): a value the literal arm could not build is forced
    /// as any recipe is.
    fn project_for_commit_at_forced(&self, val: Value, ctx: &mut EvalContext) -> Value {
        self.force_each_cell(val, ctx)
    }

    fn project_for_commit_at(
        &self,
        val: Value,
        parent: Option<&Value>,
        ctx: &mut EvalContext,
    ) -> Value {
        match val {
            // SPEC_07 §4.2 P3: an open term (a free `$` with no binding
            // carried in) is stored as itself. Forcing it here observes it
            // with no enclosing evolution and stores ⊥ #no_context.
            // SYNTAX_07 §2 #4: a computation over a live reference is the
            // same kind of value — its syntax. Forcing it here reads the
            // reference against the root this commit replaces.
            Value::Thunk {
                ref expr,
                ref context,
                ..
            } if context.is_none()
                && (nlang_parser::tier::has_free_dollar(expr)
                    || crate::eval::has_live_ref(expr)) =>
            {
                val
            }
            // P2c (store form, D131): a path reader stays as written, labelled
            // with what the cell it reads stores; that cell's effect is
            // observed where that cell is written.
            Value::Thunk { ref expr, ref closure, context: None, .. }
                if matches!(expr.kind, ExprKind::Path(_)) && self.path_reader_label(expr, closure, ctx).is_some() =>
            {
                let label = self.path_reader_label(expr, closure, ctx).unwrap_or(EffectTag::Pure);
                match val {
                    Value::Thunk { expr, closure, context, .. } => Value::Thunk { expr, closure, context, effect: label },
                    other => other,
                }
            }
            // P2e (store form): a record literal that spreads a universe name
            // is the record it builds, the spread a reading (stored pending).
            // A closed one builds with what the name is now: it is stored as
            // it was written, as one that spreads no name is (D110, D144).
            Value::Thunk { ref expr, ref closure, context: None, .. }
                if literal_spreads_a_name(expr) && !matches!(expr.kind, ExprKind::Combo { closed: true, .. }) =>
            {
                let mut c = ctx.clone();
                c.scopes = closure.clone();
                let built = crate::bookkeeping(|| self.eval(expr, &mut c));
                match built {
                    Value::Combo(m) => {
                        let landed = crate::bookkeeping(|| self.land_written_spreads(m, &mut c));
                        self.project_for_commit_at(landed, parent, ctx)
                    }
                    _ => self.project_for_commit_at_forced(val, ctx),
                }
            }
            Value::Thunk { ref expr, effect, .. }
                if !effect.is_pure()
                    || matches!(
                        expr.kind,
                        ExprKind::Morphism { .. } | ExprKind::Atom(_)
                    ) =>
            {
                // Non-pure: D46 (ii). Morphisms and atoms are values, not
                // derived observations — forcing them is construction.
                // D110: unless building it read the universe (`x @T` with a
                // user type): then the recipe is what stays true.
                let pure = effect.is_pure();
                // D131: its effect is all in the cells it reads, which store
                // their answers; reading it again reads those.
                if !pure {
                    let mut at = ctx.clone();
                    if let Value::Thunk { closure, .. } = &val {
                        at.scopes = closure.clone();
                    }
                    if self.own_effect(expr, &at).is_pure() {
                        return val;
                    }
                    // Q-187 R-4: of a meet waiting for the node, each side's.
                    if at.scopes.first().is_some_and(|f| crate::value::is_meet_frame(f)) && self.without_read_labels(&val, &at).is_some() {
                        return val;
                    }
                }
                let orig = val.clone();
                let outer = READ_WORLD.with(|c| c.replace(false));
                let keep = std::mem::replace(&mut ctx.preserve_refs, false);
                let forced = self.force_each_cell(val, ctx);
                ctx.preserve_refs = keep;
                let read = READ_WORLD.with(|c| c.get());
                READ_WORLD.with(|c| c.set(outer || read));
                // I-400: an effect whose input read a name not yet written
                // did nothing; the cocoon it answers is not its answer. It
                // keeps its code, and a later write completes the input.
                let not_done = !pure && self.effect_input_open(&forced, ctx);
                if (pure && read && !matches!(forced, Value::Bottom(_))) || not_done {
                    orig
                } else {
                    forced
                }
            }
            Value::Thunk { .. } => {
                // D110: the bottom check reads what a reader reads. With
                // `preserve_refs` on, `r + 1` meets an unread reference and
                // looks like a conflict; the recipe is kept unless the
                // reading itself is ⊥.
                let orig = val.clone();
                let keep = std::mem::replace(&mut ctx.preserve_refs, false);
                let before = crate::effects_run();
                // Q-138: whether working it out does an effect is asked of
                // the cells it reaches, each once — a node met again in this
                // field reads as its home, as one on the path does (Q-131).
                // Only when it did one is it worked out as before: that value
                // is what is stored.
                // Q-139: an effect done while asking is the one the field
                // does: working it out again reads its answer (the log of
                // this field), it does not do it again.
                let outer = MET_IN_FIELD.with(|m| m.replace(Some(HashSet::new())));
                let outer_log = EFFECT_LOG.with(|l| l.replace(Some((false, Vec::new()))));
                let asked = self.force_each_cell(val.clone(), ctx);
                MET_IN_FIELD.with(|m| *m.borrow_mut() = outer);
                let forced = if crate::effects_run() != before {
                    EFFECT_LOG.with(|l| {
                        if let Some(l) = l.borrow_mut().as_mut() {
                            l.0 = true;
                        }
                    });
                    self.force_each_cell(val, ctx)
                } else {
                    asked
                };
                EFFECT_LOG.with(|l| *l.borrow_mut() = outer_log);
                ctx.preserve_refs = keep;
                // Q-126: a definition predicted pure that did an effect when
                // forced observed it; its answer is what the commit keeps
                // (SPEC_10 §2.3.1), not a recipe every reader would redo.
                if crate::effects_run() != before {
                    return forced;
                }
                match &forced {
                    // Q-187 R-2: one worked out from what a name reads keeps
                    // its definition (SPEC_10 §1.1, D110): the reading says
                    // why, and a later pin of the name is read. One that never
                    // settles, or looks past the root, stores its ⊥ (D33, D44).
                    Value::Bottom(d)
                        if !(d.cause.may_heal() && crate::unify::reads_a_name(&orig)) =>
                    {
                        forced
                    }
                    _ => orig,
                }
            }
            Value::Combo(c) => {
                if solid_combo_expansion_cost(&c).is_some() {
                    return Value::Combo(c);
                }
                // P2e (store form): a spread of a universe name is stored as a reading.
                match self.land_written_spreads(c, ctx) {
                    Value::Combo(c) => {
                        // D118: the stored fields of a met node resolve in it.
                        let mut c = crate::value::bake_met_combo(c);
                        // D120: an arrow that reads its node's names is stored
                        // as the node's other such fields are, as its syntax in
                        // the node's frame; forced, it would keep a snapshot.
                        // Q-182 (D141): so is one that reads any other bare
                        // name: the node may come to define it, and a later
                        // write meets the node (SPEC_10 §2.3.1 Q-105).
                        let node = c.clone();
                        // Q-185: a reader's label is read in this node too.
                        let this_node = std::sync::Arc::new(node.clone());
                        // Q-188: the records on the way down, by depth.
                        let _writing = crate::value::WritingNode::enter(written_at().len(), &this_node);
                        let outer_node = PROJ_NODE.with(|n| n.replace(Some(this_node)));
                        let reads_node = |v: &Value| {
                            matches!(v, Value::Thunk { expr, effect, .. }
                                if effect.is_pure() && matches!(expr.kind, ExprKind::Morphism { .. }))
                                && (crate::unify::reads_its_node(v, &node) || crate::unify::reads_a_free_name(v))
                        };
                        let parent_c = match parent {
                            Some(Value::Combo(p)) => Some(p),
                            _ => None,
                        };
                        let mut new_c = ComboVal::default();
                        new_c.closed = c.closed;
                        new_c.effect = if c.closed { c.effect } else { EffectTag::Pure };
                        new_c.relations = std::mem::take(&mut c.relations);
                        new_c.pending_spreads = std::mem::take(&mut c.pending_spreads);
                        new_c.spread_rows = std::mem::take(&mut c.spread_rows);
                        let closed = c.closed;
                        // D109: a deferred branch body is kept as code.
                        let is_rule = crate::dispatch::is_rule_cocoon(&c);
                        // Q-146: a met node.
                        let met_node = !node.merged_from.is_empty();
                        // Q-154: the record its fields are written on.
                        let holder = holder_of(&node);
                        for (k, v) in std::mem::take(&mut c.data) {
                            let p = parent_c.and_then(|pc| pc.data.get(&k));
                            PROJ_PATH.with(|p| p.borrow_mut().push(k.clone()));
                            let mut projected = if reads_node(&v) {
                                v
                            } else {
                                as_field_of(&holder, &v.clone(), || self.project_for_commit(v, p, ctx))
                            };
                            // Q-146: in a met node a field that reads its own
                            // record's names and reads an effect's answer there
                            // stores that answer, as written into the record at
                            // once it does (D131; Q-092: one root either way).
                            if met_node
                                && matches!(&projected, Value::Thunk { expr, effect, .. }
                                    if effect.is_pure() && !matches!(expr.kind, ExprKind::Morphism { .. } | ExprKind::Path(_)))
                                && crate::unify::reads_its_node(&projected, &node)
                            {
                                let read = self.force_each_cell(projected.clone(), ctx);
                                // I-400: an effect whose input is still open is not an answer.
                                if !read.effect().is_pure()
                                    && !matches!(read, Value::Bottom(_) | Value::Top)
                                    && !self.effect_input_open(&read, ctx)
                                {
                                    projected = read;
                                }
                            }
                            PROJ_PATH.with(|p| p.borrow_mut().pop());
                            if !closed {
                                new_c.effect = new_c.effect.union(projected.effect());
                            }
                            new_c.data.insert(k, projected);
                        }
                        // Q-190 R-5: a field of another axis is a node on the way too.
                        let at_own_path = |axis: char, k: &str, enter: Option<&Value>| {
                            let above = PROJ_PATH.with(|p| p.borrow().len());
                            PROJ_AXES.with(|a| {
                                let mut a = a.borrow_mut();
                                if let Some(v) = enter {
                                    if a.is_empty() {
                                        NAMES_NOTHING.with(|c| c.set(!crate::unify::reads_a_name_within(v)));
                                    }
                                    a.push((above, if k.starts_with(axis) { k.to_string() } else { format!("{axis}{k}") }));
                                } else {
                                    a.pop();
                                }
                            })
                        };
                        for (k, v) in std::mem::take(&mut c.types) {
                            let p = parent_c.and_then(|pc| pc.types.get(&k));
                            at_own_path('@', &k, Some(&v));
                            let projected = if reads_node(&v) { v } else { self.project_for_commit(v, p, ctx) };
                            at_own_path('@', &k, None);
                            if !closed {
                                new_c.effect = new_c.effect.union(projected.effect());
                            }
                            new_c.types.insert(k, projected);
                        }
                        for (k, v) in std::mem::take(&mut c.rules) {
                            let p = parent_c.and_then(|pc| pc.rules.get(&k));
                            at_own_path('/', &k, Some(&v));
                            let projected = if reads_node(&v) { v } else { self.project_for_commit(v, p, ctx) };
                            at_own_path('/', &k, None);
                            if !closed {
                                new_c.effect = new_c.effect.union(projected.effect());
                            }
                            new_c.rules.insert(k, projected);
                        }
                        for (k, v) in std::mem::take(&mut c.meta) {
                            if is_rule && k == "val" && crate::dispatch::is_deferred_body(&v) {
                                new_c.meta.insert(k, v);
                                continue;
                            }
                            let p = parent_c.and_then(|pc| pc.meta.get(&k));
                            at_own_path('%', &k, Some(&v));
                            let projected = if reads_node(&v) { v } else { self.project_for_commit(v, p, ctx) };
                            at_own_path('%', &k, None);
                            if !closed {
                                new_c.effect = new_c.effect.union(projected.effect());
                            }
                            new_c.meta.insert(k, projected);
                        }
                        for (k, v) in std::mem::take(&mut c.system) {
                            let p = parent_c.and_then(|pc| pc.system.get(&k));
                            let projected = if reads_node(&v) { v } else { self.project_for_commit(v, p, ctx) };
                            if !closed {
                                new_c.effect = new_c.effect.union(projected.effect());
                            }
                            new_c.system.insert(k, projected);
                        }
                        for (k, v) in std::mem::take(&mut c.local) {
                            let p = parent_c.and_then(|pc| pc.local.get(&k));
                            at_own_path('~', &k, Some(&v));
                            let projected = if reads_node(&v) { v } else { self.project_for_commit(v, p, ctx) };
                            at_own_path('~', &k, None);
                            if !closed {
                                new_c.effect = new_c.effect.union(projected.effect());
                            }
                            new_c.local.insert(k, projected);
                        }
                        // Q-144 (D120, D46 ②): the frame such an arrow reads its
                        // node in holds the node's fields as written; where the
                        // node stores an effect's answer, so does the frame.
                        // P2a (store form): frames that stand for nodes name them by path,
                        // before Q-144 / Q-183 would rewrite them.
                        // Q-192: a field of another axis on the way is a node of it.
                        let at = written_at();
                        PROJ_NODE.with(|n| *n.borrow_mut() = outer_node);
                        // Below another axis, where nothing reads a name, the
                        // frames say nothing and stay as they are stored.
                        let data_only = PROJ_AXES.with(|a| a.borrow().is_empty());
                        if IN_UNION.with(|c| c.get()) == 0 && (data_only || !NAMES_NOTHING.with(|c| c.get())) {
                            crate::value::frames_to_paths(&mut new_c, &node, &at);
                        }
                        crate::value::frames_take_answers(&mut new_c, &node);
                        Value::Combo(new_c)
                    }
                    other => other,
                }
            }
            Value::Union(branches) => {
                // Q-186 (I-407): the path names the union, not a record in it.
                IN_UNION.with(|c| c.set(c.get() + 1));
                let mut out = Vec::with_capacity(branches.len());
                for b in branches {
                    out.push(self.project_for_commit(b, None, ctx));
                }
                IN_UNION.with(|c| c.set(c.get() - 1));
                Value::Union(out)
            }
            Value::Range { start, end, step } => Value::Range {
                start: Box::new(self.project_for_commit(*start, None, ctx)),
                end: Box::new(self.project_for_commit(*end, None, ctx)),
                step: step.map(|s| Box::new(self.project_for_commit(*s, None, ctx))),
            },
            Value::Complement { within, without } => Value::Complement {
                within: Box::new(self.project_for_commit(*within, None, ctx)),
                without: Box::new(self.project_for_commit(*without, None, ctx)),
            },
            other => other,
        }
    }

    pub fn resolve_path(&self, path: &Path, ctx: &mut EvalContext) -> Value {
        let name_raw = if !path.segments.is_empty() {
            &path.segments[0]
        } else {
            ""
        };
        let name = name_raw.trim();

        if path.anchor == PathAnchor::Bare && path.segments.len() == 1 {
            if name == "#_|_" {
                return Value::Atom(AtomKind::TagStart, EffectTag::Pure, None);
            }
            if name == "#_" {
                return Value::Atom(AtomKind::TagEnd, EffectTag::Pure, None);
            }
            if name == "_" {
                return Value::Top;
            }
            // Dual of Top normalization: literal `_|_` is Value::Bottom
            // (Conflict), not Atom(AtomKind::Bottom) — SYNTAX_06 §4.1 absorption.
            if name == "_|_" {
                return crate::value::BottomCause::Conflict.into();
            }

            // E4: builtin `@name` that is *not* a standard-root type node
            // short-circuits to a constraint marker, so `&` still validates
            // even if the user wrote a combo on that name (`@int: {…}`).
            // Names that *do* live on the standard root (`@list` / `@option`
            // / `@result`) fall through: D68, the node *is* the type value.
            // User `@Name` and not-found Unknown keep the marker pass-through.
            if TypeConstraint::is_type_constraint_path(name) {
                let type_name = name.trim_start_matches('@');
                if TypeConstraint::is_builtin_type_name(type_name)
                    && ctx.standard_root.get_field(name).is_none()
                    && ctx.standard_root.get_local_field(name).is_none()
                {
                    return TypeConstraint::marker_value(type_name);
                }
            }

            // G6: bare single-segment Ref is returned unforced so observe can
            // treat Ref-mediated paths as structural view (SYNTAX_07 §4 #6).
            // Judgment sites (math/cmp/force_recursive) still force Refs.
            //
            // Scope-frame hits use force_lexical_name: ambient frames stay on
            // the chain (any hop depth) with soft re-entry → Top for mutual
            // sibling pins (not #divergent).
            let return_or_force =
                |oo: &Self, n: &str, val: Value, ctx: &mut EvalContext, use_coord: bool| -> Value {
                    if matches!(&val, Value::Ref(_)) {
                        return val;
                    }
                    let held = val.effect();
                    // Q-134: a coordinate of the working set is one value in
                    // this observation (Q-126 2); a later reader reads it.
                    let key = (use_coord
                        && ((ctx.staged.is_some() && ctx.memo_enabled) || PROJECTING_ROOT.with(|c| c.get()))
                        && ctx.context_value.is_none()
                        && matches!(&val, Value::Thunk { .. })
                        && !ctx.computing.contains(n)
                        && PRESET_ANSWER.with(|c| c.borrow().is_none()))
                    .then(|| CoordKey {
                        name: n.to_string(),
                        world: WORLD.with(|c| c.get()),
                        lookahead: ctx.lookahead.as_ref().map_or(0, |a| std::sync::Arc::as_ptr(a) as usize),
                        modes: memo_modes(),
                        strategy: ctx.strategy,
                        fuel_budget: ctx.fuel_budget,
                    });
                    if let Some(k) = &key {
                        let kept = COORDS.with(|m| m.borrow().get(k).cloned()).filter(|e| {
                            ctx.depth.saturating_add(e.depth_span) <= ctx.max_unification_depth as u32
                        });
                        if let Some(e) = kept {
                            if ctx.check_resources(e.mbu_cost).is_ok() {
                                DEEPEST.with(|d| d.set(d.get().max(ctx.depth.saturating_add(e.depth_span))));
                                OPEN_READS.with(|s| {
                                    if let Some(top) = s.borrow_mut().last_mut() {
                                        top.extend(e.open.iter().cloned());
                                    }
                                });
                                WORK_READS.with(|r| {
                                    if let Some(r) = r.borrow_mut().as_mut() {
                                        r.extend(e.reads.iter().cloned());
                                    }
                                });
                                READ_WORLD.with(|c| c.set(true));
                                EFFECTS_SKIPPED.with(|c| c.set(c.get() + e.skipped));
                                OTHER_SKIPPED.with(|c| c.set(c.get() + e.other_skipped));
                                if !e.recipes.is_empty() {
                                    EFFECT_RECIPES.with(|r| r.borrow_mut().extend(e.recipes.iter().cloned()));
                                }
                                if e.lazy {
                                    LAZY_HIT.with(|c| c.set(true));
                                }
                                let walked = |v: &Value, e: EffectTag| match v {
                                    Value::Combo(c) if !c.closed && path.segments.len() > 1 => EffectTag::Pure,
                                    _ => e,
                                };
                                note_seen(walked(&e.value, held), walked(&e.value, e.value.effect()));
                                return e.value;
                            }
                        }
                    }
                    let before = key.as_ref().map(|_| {
                        OPEN_READS.with(|s| s.borrow_mut().push(HashSet::new()));
                        (
                            effects_run(),
                            EFFECTS_SKIPPED.with(|c| c.get()),
                            OTHER_SKIPPED.with(|c| c.get()),
                            DOLLAR_READ.with(|c| c.get()),
                            LAZY_HIT.with(|c| c.replace(false)),
                            EFFECT_RECIPES.with(|r| r.borrow().clone()),
                            ctx.fuel,
                            DEEPEST.with(|d| d.replace(ctx.depth)),
                            CYCLES.with(|c| c.get()),
                            WORK_READS.with(|r| r.borrow_mut().as_mut().map(std::mem::take)),
                        )
                    });
                    // Q-168: kept under the name below; not again under the cell.
                    if key.is_some() {
                        NAME_KEPT.with(|c| c.set(true));
                    }
                    let out = other_recipe(n, &val, || if use_coord {
                        oo.force_coord(n, val.clone(), ctx)
                    } else {
                        oo.force(val.clone(), ctx)
                    });
                    NAME_KEPT.with(|c| c.set(false));
                    if let (Some(k), Some((run, skipped, other, dollars, lazy, recipes, fuel, deepest, cycles, outer_reads))) = (key, before) {
                        let open = OPEN_READS.with(|s| {
                            let mut s = s.borrow_mut();
                            let mine = s.pop().unwrap_or_default();
                            if let Some(up) = s.last_mut() {
                                up.extend(mine.iter().cloned());
                            }
                            mine
                        });
                        let reads = WORK_READS.with(|r| {
                            let mut r = r.borrow_mut();
                            match (r.as_mut(), outer_reads) {
                                (Some(cur), Some(mut outer)) => {
                                    let mine = std::mem::take(cur);
                                    outer.extend(mine.iter().cloned());
                                    *cur = outer;
                                    mine
                                }
                                _ => HashSet::new(),
                            }
                        });
                        let span_top = DEEPEST.with(|d| d.get());
                        DEEPEST.with(|d| d.set(span_top.max(deepest)));
                        let hit_lazy = LAZY_HIT.with(|c| c.get());
                        LAZY_HIT.with(|c| c.set(lazy || hit_lazy));
                        let new_recipes: HashSet<String> =
                            EFFECT_RECIPES.with(|r| r.borrow().difference(&recipes).cloned().collect());
                        // Not kept: an effect done, a `$` read, a cycle met
                        // (its value is the cycle's from where it was entered),
                        // the depth horizon met (another from elsewhere).
                        let clean = effects_run() == run
                            && DOLLAR_READ.with(|c| c.get()) == dollars
                            && CYCLES.with(|c| c.get()) == cycles
                            && span_top < ctx.max_unification_depth as u32
                            && !out.contains_blur()
                            && !matches!(&out, Value::Thunk { .. } | Value::Ref(_))
                            && WORLD.with(|c| c.get()) == k.world;
                        if clean {
                            let kept = CoordKept {
                                value: out.clone(),
                                mbu_cost: fuel.saturating_sub(ctx.fuel),
                                open,
                                reads,
                                depth_span: span_top.saturating_sub(ctx.depth),
                                skipped: EFFECTS_SKIPPED.with(|c| c.get()) - skipped,
                                other_skipped: OTHER_SKIPPED.with(|c| c.get()) - other,
                                recipes: new_recipes,
                                lazy: hit_lazy,
                                world_read: true,
                            };
                            COORDS.with(|m| m.borrow_mut().insert(k, kept));
                        }
                    }
                    // Q-127 step 19: what it read carried this label.
                    // P2h (甲): a record walked through carries no label of its own.
                    let walked = |v: &Value, e: EffectTag| match v {
                        Value::Combo(c) if !c.closed && path.segments.len() > 1 => EffectTag::Pure,
                        _ => e,
                    };
                    note_seen(walked(&out, held), walked(&out, out.effect()));
                    out
                };

            // Iterate by index so we can call force_lexical without holding
            // a borrow on ctx.scopes.
            for i in (0..ctx.scopes.len()).rev() {
                let scope = self.scope_view(ctx.scopes[i].clone(), ctx);
                // Scope frames: lexical force (parameter rebinding is not a
                // coordinate cycle — force_coord here false-triggers HOFs).
                if let Some(val) = scope.get_field(name).cloned() {
                    return self.force_lexical_name(name, val, ctx, false, Some(ctx.scopes[i].clone()));
                }
                if let Some(val) = scope.get_local_field(name).cloned() {
                    return self.force_lexical_name(name, val, ctx, false, Some(ctx.scopes[i].clone()));
                }
                let prefixes = vec!["/", "@", "~", "~%"];
                for p in prefixes {
                    let alt_name = if name.starts_with(p) {
                        name.trim_start_matches(p).to_string()
                    } else {
                        format!("{}{}", p, name)
                    };
                    if let Some(val) = scope.get_field(&alt_name).cloned() {
                        return self.force_lexical_name(&alt_name, val, ctx, false, Some(ctx.scopes[i].clone()));
                    }
                    if let Some(val) = scope.get_local_field(&alt_name).cloned() {
                        return self.force_lexical_name(&alt_name, val, ctx, false, Some(ctx.scopes[i].clone()));
                    }
                }
            }
            self.mark_world_read(ctx, name);
            // SPEC_09 §6: ~%Config binding = effective (genesis ∧ overrides),
            // never the staged fragment alone (display + path reads).
            if name == "~%Config" {
                if let Some(eff) = crate::universe::effective_config(
                    &ctx.root,
                    &ctx.standard_root,
                    ctx.staged.as_deref(),
                ) {
                    self.record_dep(ctx, "~%Config");
                    return Value::Combo(eff);
                }
            }
            if let Some(ref s) = ctx.staged {
                // Public staged fields use force_coord (self/mutual cycles).
                // Local (~private) fields: plain force — re-entry during HOF
                // application is not a lattice cycle (list.fold + ~f).
                if let Some(val) = s.get_field(name) {
                    // Q-127: the working-set names a try read, in that order.
                    WORK_READS.with(|r| {
                        if let Some(r) = r.borrow_mut().as_mut() {
                            r.insert(name.to_string());
                        }
                    });
                    return return_or_force(self, name, val.clone(), ctx, true);
                }
                if let Some(val) = s.get_local_field(name) {
                    return return_or_force(self, name, val.clone(), ctx, false);
                }
                let prefixes = vec!["/", "@", "~", "~%"];
                for p in prefixes {
                    let alt_name = if name.starts_with(p) {
                        name.trim_start_matches(p).to_string()
                    } else {
                        format!("{}{}", p, name)
                    };
                    if let Some(val) = s.get_field(&alt_name) {
                        return return_or_force(self, &alt_name, val.clone(), ctx, true);
                    }
                    if let Some(val) = s.get_local_field(&alt_name) {
                        return return_or_force(self, &alt_name, val.clone(), ctx, false);
                    }
                }
            }
            // Q-134: past the working set: a later landing of this name is
            // what a kept value that read it did not see.
            note_open_read(name);
            // Q-127: a name this write writes, not yet in the working set.
            if let Some(la) = ctx.lookahead.clone() {
                if !ctx.lookahead_skip.iter().any(|c| c == name) {
                    let held = la.get_field(name).map(|v| (v.clone(), true)).or_else(|| la.get_local_field(name).map(|v| (v.clone(), false)));
                    if let Some((val, data)) = held {
                        WORK_READS.with(|r| {
                            if let Some(r) = r.borrow_mut().as_mut() {
                                r.insert(name.to_string());
                            }
                        });
                        return return_or_force(self, name, val, ctx, data);
                    }
                }
            }
            if let Some(val) = ctx.root.get_field(name) {
                let v = val.clone();
                self.record_dep(ctx, name);
                return return_or_force(self, name, v, ctx, true);
            }
            if let Some(val) = ctx.root.get_local_field(name) {
                let v = val.clone();
                self.record_dep(ctx, name);
                return return_or_force(self, name, v, ctx, false);
            }
            let prefixes = vec!["/", "@", "~", "~%"];
            for p in prefixes {
                let alt_name = if name.starts_with(p) {
                    name.trim_start_matches(p).to_string()
                } else {
                    format!("{}{}", p, name)
                };
                if let Some(val) = ctx.root.get_field(&alt_name) {
                    return return_or_force(self, &alt_name, val.clone(), ctx, true);
                }
                if let Some(val) = ctx.root.get_local_field(&alt_name) {
                    return return_or_force(self, &alt_name, val.clone(), ctx, false);
                }
            }

            // Standard names are a final lookup layer.  They are not
            // hydrated into the user root, so a user definition above wins.
            if let Some(val) = ctx.standard_root.get_field(name) {
                let v = val.clone();
                self.record_dep(ctx, name);
                return return_or_force(self, name, v, ctx, true);
            }
            if let Some(val) = ctx.standard_root.get_local_field(name) {
                let v = val.clone();
                self.record_dep(ctx, name);
                return return_or_force(self, name, v, ctx, false);
            }
            for p in ["/", "@", "~", "~%"] {
                let alt_name = if name.starts_with(p) {
                    name.trim_start_matches(p).to_string()
                } else {
                    format!("{}{}", p, name)
                };
                if let Some(val) = ctx.standard_root.get_field(&alt_name) {
                    return return_or_force(self, &alt_name, val.clone(), ctx, true);
                }
                if let Some(val) = ctx.standard_root.get_local_field(&alt_name) {
                    return return_or_force(self, &alt_name, val.clone(), ctx, false);
                }
            }

            // Non-builtin @Name not found → Unknown marker (same shape as
            // the old always-marker path; validate = unconditional pass).
            if TypeConstraint::is_type_constraint_path(name) {
                return TypeConstraint::marker_value(name.trim_start_matches('@'));
            }
            // Closed world on `~%` only: the engine minted every name on
            // this axis, so an absent one is `#missing_key`, not `_`.
            if name.starts_with("~%") {
                return BottomCause::MissingKey.into();
            }
        }
        self.resolve_path_internal(path, ctx)
    }

    /// A scope frame whose spreads have not landed yet answers from what
    /// the spreads bring in. A frame being expanded answers from its
    /// literal fields only.
    pub(crate) fn scope_view(
        &self,
        frame: std::sync::Arc<ComboVal>,
        ctx: &mut EvalContext,
    ) -> std::sync::Arc<ComboVal> {
        // P2a (store form): a path frame is the node at that path of the
        // universe this is forced in.
        if let Some(p) = crate::value::frame_path(&frame) {
            return self.node_at(&p, ctx);
        }
        if frame.pending_spreads.is_empty() {
            return frame;
        }
        let id = std::sync::Arc::as_ptr(&frame) as usize;
        let busy = EXPANDING_FRAMES.with(|s| s.borrow().contains(&id));
        if busy {
            return frame;
        }
        let key = (
            id,
            std::sync::Arc::as_ptr(&ctx.root) as usize,
            ctx.staged.as_ref().map(|s| std::sync::Arc::as_ptr(s) as usize).unwrap_or(0),
            memo_modes(),
        );
        if let Some(hit) = SCOPE_VIEWS.with(|m| m.borrow().get(&key).map(|e| e.0.clone())) {
            return hit;
        }
        EXPANDING_FRAMES.with(|s| s.borrow_mut().push(id));
        let out = self.expand_combo_pending((*frame).clone(), ctx);
        EXPANDING_FRAMES.with(|s| {
            let mut v = s.borrow_mut();
            if let Some(p) = v.iter().rposition(|x| *x == id) {
                v.remove(p);
            }
        });
        match out {
            Value::Combo(c) => {
                let out = std::sync::Arc::new(c);
                let (root, staged) = (ctx.root.clone(), ctx.staged.clone());
                SCOPE_VIEWS.with(|m| {
                    let mut m = m.borrow_mut();
                    if m.len() > 256 {
                        m.clear();
                    }
                    m.insert(key, (out.clone(), frame.clone(), root, staged));
                });
                out
            }
            _ => frame,
        }
    }

    /// P2a (store form): the node at `path` of the universe `ctx` reads —
    /// HEAD, with the working set's fields met in.
    fn node_at(&self, path: &[String], ctx: &mut EvalContext) -> std::sync::Arc<ComboVal> {
        let key = (
            path.join("."),
            std::sync::Arc::as_ptr(&ctx.root) as usize,
            ctx.staged.as_ref().map(|s| std::sync::Arc::as_ptr(s) as usize).unwrap_or(0),
        );
        if let Some(hit) = NODE_AT.with(|m| m.borrow().get(&key).map(|e| e.0.clone())) {
            return hit;
        }
        let root = ctx.root.clone();
        let staged = ctx.staged.clone();
        let from_root =
            if path.is_empty() { Value::Combo((*root).clone()) } else { self.navigate_node(&root, path, ctx) };
        let from_staged = match &staged {
            Some(s) if !path.is_empty() => Some(self.navigate_node(s, path, ctx)),
            Some(s) => Some(Value::Combo((**s).clone())),
            None => None,
        };
        // Q-192 R-2: a node held as a meet waiting for the node above it is the
        // record that meet makes, not an empty one.
        let mut made = |v: Value| match &v {
            Value::Thunk { closure, .. } if closure.first().is_some_and(|f| crate::value::is_meet_frame(f)) => self.force(v, ctx),
            _ => v,
        };
        let from_root = made(from_root);
        let from_staged = from_staged.map(&mut made);
        let mut out = match from_root {
            Value::Combo(c) => c,
            _ => ComboVal::default(),
        };
        // Q-192 R-2: the set's node may be HEAD's with the set met in already:
        // it is the node then. Met with HEAD's once more, a field written
        // once reads in two nodes, one without what the set wrote.
        if matches!(&from_staged, Some(Value::Combo(s)) if out.node_id != 0 && s.merged_from.contains(&out.node_id)) {
            out = ComboVal::default();
        }
        if let Some(Value::Combo(s)) = from_staged {
            for (o, w) in [
                (&mut out.data, &s.data),
                (&mut out.local, &s.local),
                (&mut out.rules, &s.rules),
                (&mut out.types, &s.types),
                (&mut out.meta, &s.meta),
                (&mut out.system, &s.system),
            ] {
                for (k, v) in w.iter() {
                    let nv = match o.get(k) {
                        Some(x) if !std::ptr::eq(x, v) => crate::value::pending_meet(x.clone(), v.clone()),
                        _ => v.clone(),
                    };
                    o.insert(k.clone(), nv);
                }
            }
        }
        let out = std::sync::Arc::new(out);
        NODE_AT.with(|m| {
            let mut m = m.borrow_mut();
            if m.len() > 256 {
                m.clear();
            }
            m.insert(key, (out.clone(), root, staged));
        });
        out
    }

    fn resolve_path_internal(&self, path: &Path, ctx: &mut EvalContext) -> Value {
        let read = self.resolve_path_found(path, ctx);
        if matches!(read, Value::Top | Value::TopCaused { .. }) {
            NAME_MISSED.with(|m| m.set(true));
        }
        read
    }

    fn resolve_path_found(&self, path: &Path, ctx: &mut EvalContext) -> Value {
        let start_val: Value = match path.anchor {
            PathAnchor::Root => {
                READ_WORLD.with(|c| c.set(true));
                // Q-125: at evolve, the universe a definition reads is HEAD and
                // the working set — `_.n` reads what the root-level name `n`
                // reads there, not HEAD alone.
                if ctx.observing
                    && ctx.staged.is_some()
                    && path.segments.first().is_some_and(|n| !n.trim().starts_with('~'))
                {
                    let bare = Path {
                        anchor: PathAnchor::Bare,
                        segments: path.segments.clone(),
                        ..path.clone()
                    };
                    let scopes = std::mem::take(&mut ctx.scopes);
                    let v = self.resolve_path_internal(&bare, ctx);
                    ctx.scopes = scopes;
                    return v;
                }
                // Q-170: the root is read where it lies, not copied per read.
                if !path.segments.is_empty() {
                    let root = ctx.root.clone();
                    return self.navigate_frame(&root, &path.segments, ctx);
                }
                Value::Combo((*ctx.root).clone())
            }
            PathAnchor::Bare => {
                let name = if !path.segments.is_empty() {
                    path.segments[0].trim()
                } else {
                    ""
                };
                WORK_READS.with(|r| {
                    if let Some(r) = r.borrow_mut().as_mut() {
                        r.insert(name.to_string());
                    }
                });
                let mut found = None;
                // D118: a hit on a scope frame is a lexical read — the same
                // force as the single-segment name, in the frame it was on.
                let mut lexical_hit: Option<(String, std::sync::Arc<ComboVal>)> = None;
                // A table frame answers a bare name from the branch its key
                // spells — the same read as `.name` on that table.
                let mut table_hit: Option<(Value, Value, String)> = None;
                let views: Vec<std::sync::Arc<ComboVal>> = (0..ctx.scopes.len())
                    .rev()
                    .map(|i| ctx.scopes[i].clone())
                    .collect();
                for frame in views.into_iter() {
                    let scope = self.scope_view(frame.clone(), ctx);
                    let scope = &scope;
                    if let Some(val) = scope.get_field(name) {
                        found = Some(val.clone());
                        lexical_hit = Some((name.to_string(), frame.clone()));
                        break;
                    }
                    if let Some(val) = scope.get_local_field(name) {
                        found = Some(val.clone());
                        lexical_hit = Some((name.to_string(), frame.clone()));
                        break;
                    }
                    if let Some(hit) = dispatch::table_branch_for_name(scope, name) {
                        table_hit = Some(hit);
                        break;
                    }
                    let prefixes = vec!["/", "@", "~", "~%"];
                    for p in prefixes {
                        let alt_name = if name.starts_with(p) {
                            name.trim_start_matches(p).to_string()
                        } else {
                            format!("{}{}", p, name)
                        };
                        if let Some(val) = scope.get_field(&alt_name) {
                            found = Some(val.clone());
                            lexical_hit = Some((alt_name.clone(), frame.clone()));
                            break;
                        }
                        if let Some(val) = scope.get_local_field(&alt_name) {
                            found = Some(val.clone());
                            lexical_hit = Some((alt_name.clone(), frame.clone()));
                            break;
                        }
                    }
                    if found.is_some() {
                        break;
                    }
                }
                if found.is_none() {
                    if let Some((rule, pattern, bname)) = table_hit.take() {
                        found = Some(self.read_branch(rule, pattern, bname, ctx));
                    }
                }
                if found.is_none() {
                    if let Some((rule, pattern, bname)) =
                        dispatch::table_branch_for_name(&ctx.root, name)
                    {
                        found = Some(self.read_branch(rule, pattern, bname, ctx));
                    }
                }
                if found.is_none() {
                    self.mark_world_read(ctx, name);
                }
                // SPEC_09 §6: never bind staged Config fragment as ~%Config;
                // multi-segment reads (~%Config.timeout) need genesis ∧ override.
                if found.is_none() && name == "~%Config" {
                    if let Some(eff) = crate::universe::effective_config(
                        &ctx.root,
                        &ctx.standard_root,
                        ctx.staged.as_deref(),
                    ) {
                        found = Some(Value::Combo(eff));
                        self.record_dep(ctx, "~%Config");
                    }
                }
                // Q-170: a record found here is read in place (`bare_record_in_place`).
                if found.is_none() {
                    if let Some(s) = ctx.staged.clone() {
                        if let Some(val) = s.get_field(name).or_else(|| s.get_local_field(name)) {
                            self.record_dep(ctx, name);
                            if let Some(out) = self.bare_record_in_place(name, val, path, ctx) {
                                return out;
                            }
                            found = Some(val.clone());
                        } else {
                            let prefixes = vec!["/", "@", "~", "~%"];
                            for p in prefixes {
                                let alt_name = if name.starts_with(p) {
                                    name.trim_start_matches(p).to_string()
                                } else {
                                    format!("{}{}", p, name)
                                };
                                if let Some(val) = s
                                    .get_field(&alt_name)
                                    .or_else(|| s.get_local_field(&alt_name))
                                {
                                    self.record_dep(ctx, &alt_name);
                                    if let Some(out) = self.bare_record_in_place(name, val, path, ctx) {
                                        return out;
                                    }
                                    found = Some(val.clone());
                                    break;
                                }
                            }
                        }
                    }
                }
                if found.is_none() {
                    note_open_read(name);
                }
                if found.is_none() {
                    let root = ctx.root.clone();
                    if let Some(val) = root.get_field(name).or_else(|| root.get_local_field(name)) {
                        self.record_dep(ctx, name);
                        if let Some(out) = self.bare_record_in_place(name, val, path, ctx) {
                            return out;
                        }
                        found = Some(val.clone());
                    } else {
                        let prefixes = vec!["/", "@", "~", "~%"];
                        for p in prefixes {
                            let alt_name = if name.starts_with(p) {
                                name.trim_start_matches(p).to_string()
                            } else {
                                format!("{}{}", p, name)
                            };
                            if let Some(val) = root
                                .get_field(&alt_name)
                                .or_else(|| root.get_local_field(&alt_name))
                            {
                                self.record_dep(ctx, &alt_name);
                                if let Some(out) = self.bare_record_in_place(name, val, path, ctx) {
                                    return out;
                                }
                                found = Some(val.clone());
                                break;
                            }
                        }
                    }
                }
                // Standard names are a final lookup layer here too: the
                // bare-name path above consults ctx.root first, and a
                // projection of the same name must mean the same thing by it
                // (O58 work order §2.1 -- the direction must not change).
                if found.is_none() {
                    if let Some(val) = ctx
                        .standard_root
                        .get_field(name)
                        .or_else(|| ctx.standard_root.get_local_field(name))
                    {
                        found = Some(val.clone());
                        self.record_dep(ctx, name);
                    } else {
                        for p in ["/", "@", "~", "~%"] {
                            let alt_name = if name.starts_with(p) {
                                name.trim_start_matches(p).to_string()
                            } else {
                                format!("{}{}", p, name)
                            };
                            if let Some(val) = ctx
                                .standard_root
                                .get_field(&alt_name)
                                .or_else(|| ctx.standard_root.get_local_field(&alt_name))
                            {
                                found = Some(val.clone());
                                self.record_dep(ctx, &alt_name);
                                break;
                            }
                        }
                    }
                }
                match found {
                    None if name.starts_with("~%") => {
                        return BottomCause::MissingKey.into();
                    }
                    // D68: `@X.f` is field access on the type value. A name
                    // with no standard-root node is still a type (open world);
                    // mint the marker and navigate the rest of the path so
                    // `@int.%name` agrees with `(@int).%name`.
                    None if TypeConstraint::is_type_constraint_path(name) => {
                        let minted =
                            TypeConstraint::marker_value(name.trim_start_matches('@'));
                        if path.segments.len() > 1 {
                            return self.navigate_segments(
                                minted,
                                &path.segments[1..],
                                ctx,
                                name,
                            );
                        }
                        minted
                    }
                    Some(v) if lexical_hit.is_some() => {
                        let (hit, frame) = lexical_hit.unwrap();
                        let forced = self.force_lexical_name(&hit, v, ctx, false, Some(frame));
                        if path.segments.len() > 1 {
                            return self.navigate_segments(forced, &path.segments[1..], ctx, name);
                        }
                        forced
                    }
                    Some(v) => {
                        // force_coord only for public root/staged coordinates;
                        // private/local re-entry during HOF is not a cycle.
                        let forced = other_recipe(name, &v, || if name.starts_with('~') {
                            self.force(v.clone(), ctx)
                        } else {
                            self.force_coord(name, v.clone(), ctx)
                        });
                        // Q-127 step 19: a path's first segment is a read too.
                        // P2h (甲): a record walked through carries no label of its own.
                        let walked = |v: &Value| match v {
                            Value::Combo(c) if !c.closed && path.segments.len() > 1 => EffectTag::Pure,
                            other => other.effect(),
                        };
                        note_seen(walked(&v), walked(&forced));
                        if path.segments.len() > 1 {
                            // SYNTAX_07 §2 #4: navigating through a reference
                            // reads the coordinate. It does not bind `$`.
                            return self.navigate_segments(forced, &path.segments[1..], ctx, name);
                        }
                        // Single-segment: return the deref'd value. No `$`
                        // is bound here (SPEC_07 §4.2 P1).
                        forced
                    }
                    None => Value::Top,
                }
            }
            // F4b + caret Q1: parent-anchor ascent on the container chain.
            // Encoding (parser, unchanged): Parent(0) = `^.`, Parent(1) = `^^.`,
            // … — `n` is "extra carets past the first". hops = n+1 levels up
            // from the *current* container (scopes.last()). Chain outermost is
            // the root universe (beyond scopes[0]); hop past root →
            // #out_of_horizon. Strict coordinate access after landing (Q2):
            // missing key at that level is open `_`, no further ancestor walk.
            PathAnchor::Parent(count) => {
                // Parent(0)=^ → 1 hop to parent (NOT the current frame).
                let hops = count as usize + 1;
                let len = ctx.scopes.len();
                // Still inside sealed frames: scopes[len-1] is current,
                // scopes[len-1-hops] is the designated ancestor. Exactly
                // through all frames → root universe.
                let frame = if hops < len {
                    ctx.scopes[len - 1 - hops].clone()
                } else if hops == len {
                    // Q-190 R-4: the universe, as `_.p` reads it.
                    crate::READ_WORLD.with(|c| c.set(true));
                    ctx.root.clone()
                } else {
                    // Past root.
                    return BottomCause::OutOfHorizon.into();
                };
                // Q-190 R-4: a stored frame says by path which node it is.
                let frame = if crate::value::frame_path(&frame).is_some() { self.scope_view(frame, ctx) } else { frame };
                // Q-192: code found on the frame reads in it (D118), as a name does.
                if hops < len {
                    if let Some(seg) = path.segments.first().map(|s| s.trim()).filter(|s| !s.starts_with('~')) {
                        if let Some(v @ Value::Thunk { .. }) = frame.get_field(seg) {
                            let mut v = crate::value::rebind_to_met(&frame, v.clone());
                            if let Value::Thunk { closure, .. } = &mut v {
                                crate::value::found_on(closure, &frame);
                            }
                            if path.segments.len() == 1 {
                                return v;
                            }
                            return self.navigate_segments(v, &path.segments[1..], ctx, seg);
                        }
                    }
                }
                // Q-170: the frame is read where it lies, not copied per read.
                if !path.segments.is_empty() {
                    return self.navigate_frame(&frame, &path.segments, ctx);
                }
                Value::Combo((*frame).clone())
            }
            PathAnchor::Current => {
                let frame = match ctx.scopes.last() {
                    Some(top) => top.clone(),
                    None => ctx.root.clone(),
                };
                if !path.segments.is_empty() {
                    return self.navigate_frame(&frame, &path.segments, ctx);
                }
                Value::Combo((*frame).clone())
            }
            // Local store only (this arc). Missing address is a named
            // refusal, never silent `_` (§4.2). The act of resolving is
            // pure (§4.3 / O70 ④): do not tag IO onto whatever came back.
            PathAnchor::Address {
                algo: AddressAlgo::Sha256,
                digest,
            } => {
                let hex = hex::encode(digest);
                let addr_label = format!("sha256:{hex}");
                let hash = crate::value::ContentHash::v1(digest.to_vec());
                match self.store.get_value(&hash) {
                    Ok(v) => v,
                    Err(e) => {
                        // Q-031 class: do not fold "held but unopenable" into
                        // absence. Unreadable is a fifth answer (the store
                        // could not be read); it is not MissingKey. No new
                        // %cause: `#object_undecodable` is the registered
                        // tag for "integrity unknown".
                        use crate::storage::StoreReadError;
                        let (cause, message) = match e.downcast_ref::<StoreReadError>() {
                            Some(StoreReadError::NotFound { .. }) => {
                                (BottomCause::MissingKey, addr_label.clone())
                            }
                            Some(err @ StoreReadError::CaidMismatch { .. }) => {
                                (BottomCause::CaidMismatch, err.to_string())
                            }
                            Some(err @ StoreReadError::ObjectUndecodable { .. }) => {
                                (BottomCause::ObjectUndecodable, err.to_string())
                            }
                            Some(err @ StoreReadError::Unreadable { .. }) => {
                                (BottomCause::ObjectUndecodable, err.to_string())
                            }
                            Some(err @ StoreReadError::StandardRootUnavailable { .. }) => {
                                (BottomCause::StandardRootUnavailable, err.to_string())
                            }
                            None => (BottomCause::Conflict, e.to_string()),
                        };
                        Value::Bottom(Box::new(crate::value::BottomDetail {
                            cause,
                            path: Some(addr_label.clone()),
                            message: Some(message),
                            expected: None,
                            found: None,
                            involved: vec![],
                            ..Default::default()
                        }))
                    }
                }
            }
        };
        if !path.segments.is_empty() && !matches!(path.anchor, PathAnchor::Bare) {
            self.navigate_segments(start_val, &path.segments, ctx, "")
        } else {
            start_val
        }
    }

    /// Shallow-force public + local fields and test for embedded type markers.
    /// Used by derived `%super` for user field-types whose `@T` fields are
    /// still Stage-2 Thunks at observation (not yet solid markers).
    fn combo_embeds_type_marker_shallow(&self, c: &ComboVal, ctx: &mut EvalContext) -> bool {
        let check = |v: Value, oo: &Self, ctx: &mut EvalContext| -> bool {
            let mut v = v;
            let mut n = 0u32;
            while matches!(&v, Value::Thunk { .. }) && n < 8 {
                v = oo.force(v, ctx);
                n += 1;
            }
            match v {
                Value::Combo(ref inner) if is_type_constraint_combo(inner) => true,
                Value::Combo(ref inner) => oo.combo_embeds_type_marker_shallow(inner, ctx),
                _ => false,
            }
        };
        for (_, v) in c.all_fields_iter() {
            if check(v, self, ctx) {
                return true;
            }
        }
        for v in c.local.values() {
            if check(v.clone(), self, ctx) {
                return true;
            }
        }
        false
    }

    /// Q-160/Q-161: `%len` of a numeric combo, computed at observation
    /// (SPEC_03 §5.5): `max(index | Combo[index] != _|_) + 1`, `0` when no
    /// element stands. A list (`%kind: #list`) or a tuple (a closed combo of
    /// numeric keys, SPEC_03 §5.3). Other combos: `None`. Indices are tried
    /// from the largest down; an element still a Thunk is forced to see
    /// whether it is ⊥, so only the tail of conflicts is forced.
    pub(crate) fn derived_len(&self, c: &ComboVal, ctx: &mut EvalContext) -> Option<usize> {
        let is_list = c
            .get_field("%kind")
            .map(|k| k.to_string_plain().trim_start_matches('#') == "list")
            .unwrap_or(false);
        if !is_list && !Self::is_tuple_shape(c) {
            return None;
        }
        let mut idx: Vec<(usize, &Value)> =
            c.data.iter().filter_map(|(k, v)| k.parse::<usize>().ok().map(|i| (i, v))).collect();
        idx.sort_unstable_by(|a, b| b.0.cmp(&a.0));
        for (i, v) in idx {
            let mut v = v.clone();
            let mut n = 0u32;
            while matches!(&v, Value::Thunk { .. }) && n < 8 {
                v = self.force(v, ctx);
                n += 1;
            }
            if !matches!(v, Value::Bottom(_)) {
                return Some(i + 1);
            }
        }
        Some(0)
    }

    fn is_tuple_shape(c: &ComboVal) -> bool {
        c.closed
            && !c.data.is_empty()
            && c.relations.is_empty()
            && c.get_field("%kind").is_none()
            && c.data.keys().all(|k| k.parse::<usize>().is_ok())
    }

    /// Q-160: `%kind` derived at observation when not declared (SPEC_05 §4,
    /// SPEC_03 §4): logic, type, data (`%val`), enum (poset), tuple, else combo.
    fn derived_kind(&self, c: &ComboVal, ctx: &mut EvalContext) -> &'static str {
        if c.get_field("%morphism").is_some() || !c.rules.is_empty() {
            "logic"
        } else if is_type_value_combo(c)
            || is_user_field_type_combo(c)
            || self.combo_embeds_type_marker_shallow(c, ctx)
        {
            "type"
        } else if c.get_field("%val").is_some() {
            "data"
        } else if !c.relations.is_empty()
            || (!c.data.is_empty()
                && c.data.iter().all(|(k, v)| {
                    matches!(v, Value::Atom(AtomKind::Tag(_), _, Some(_))) && *k == v.to_string_plain()
                }))
        {
            // A poset read back from the store keeps its members, each under
            // its own spelling with its rank, not its relations.
            "enum"
        } else if Self::is_tuple_shape(c) {
            "tuple"
        } else {
            "combo"
        }
    }

    fn navigate_segments(
        &self,
        start: Value,
        segments: &[String],
        ctx: &mut EvalContext,
        path_prefix: &str,
    ) -> Value {
        // Q-155: a field of a record a name reads as reads as that name's
        // field (`x.r` with `x` given `p` is `p.r`).
        let head = match &start {
            Value::Combo(c) => c.read_as.clone(),
            _ => None,
        };
        let out = self.navigate_segments_unmarked(start, segments, ctx, path_prefix);
        // P2h (甲): what the walk reached is what was read.
        note_seen(out.effect(), out.effect());
        let first = segments.first().map(|s| s.trim().to_string());
        match head.as_ref().zip(first.as_ref()).map(|(h, f)| h.of(f)) {
            Some(os) if os.len() == 1 => {
                let mut p = os[0].path.clone();
                p.segments.extend(segments.iter().map(|s| s.trim().to_string()));
                crate::value::read_as_path(out, &p, &os[0].scopes)
            }
            _ => out,
        }
    }

    /// Q-170: a path read where its records lie. Reading a field of a record
    /// costs the read, not a copy of the record (D132): a step looks the
    /// field up on the record in place and copies only what it reads. Each
    /// step does what `navigate_segments` does to a record that needs no
    /// work to be read — charges the step, forces the record (which leaves it
    /// as it is), gathers its effect — and a step it cannot take that way is
    /// taken by `navigate_segments_from`, where the walk stopped. None: not
    /// one step taken; read the path as before.
    fn navigate_in_place(
        &self,
        start: &ComboVal,
        segments: &[String],
        ctx: &mut EvalContext,
        path_prefix: &str,
    ) -> Option<Value> {
        // Q-155: a record a name reads as has its own head (`navigate_segments`).
        if segments.is_empty() || start.read_as.is_some() {
            return None;
        }
        // P2h (甲): an open record passed through adds nothing; a cocoon its own.
        let passed = |c: &ComboVal| if c.closed { c.effect } else { EffectTag::Pure };
        let mut acc = passed(start);
        let mut path_so_far = path_prefix.to_string();
        let mut cur: &ComboVal = start;
        for (i, raw) in segments.iter().enumerate() {
            let seg = raw.trim();
            let field = if record_in_place(cur) && !seg.starts_with('%') && !seg.starts_with('~') {
                cur.get_field(seg)
                    .or_else(|| cur.get_field(&format!("/{}", seg)))
                    .or_else(|| cur.get_field(&format!("@{}", seg)))
            } else {
                None
            };
            let Some(field) = field else {
                if i == 0 {
                    return None;
                }
                return Some(self.navigate_segments_from(
                    Value::Combo(cur.clone()),
                    &segments[i..],
                    ctx,
                    &path_so_far,
                    acc,
                ));
            };
            if let Err(e) = ctx.check_resources(mbu::SUBSPACE_EXPANSION) {
                return Some(handle_resource_exhausted(e, ctx.strategy, &*ctx, None, acc));
            }
            forced_a_record();
            acc = acc.union(passed(cur));
            path_so_far = if path_so_far.is_empty() {
                seg.to_string()
            } else {
                format!("{}.{}", path_so_far, seg)
            };
            let last = i + 1 == segments.len();
            match field {
                // A field of a node no meet made is itself (`rebind_to_met`).
                Value::Combo(next) if !last && cur.merged_from.is_empty() => cur = next,
                _ => {
                    let owned = crate::value::rebind_to_met(cur, field.clone());
                    if last {
                        return Some(owned.with_effect(acc));
                    }
                    return Some(self.navigate_segments_from(owned, &segments[i + 1..], ctx, &path_so_far, acc));
                }
            }
        }
        None
    }

    /// Q-170: a path from a frame (the root, a record's frame) read in place;
    /// `OO_Q170_SHADOW=1` reads it as before too, after (`=2`: before), and
    /// stops on a difference.
    /// P2c (store form, D131): the label of the cell a path reader reads, as
    /// stored -- followed through other path readers, never forced. None
    /// where the path does not reach a stored cell.
    fn path_reader_label(
        &self,
        expr: &Expr,
        closure: &[std::sync::Arc<ComboVal>],
        ctx: &EvalContext,
    ) -> Option<EffectTag> {
        fn walk<'a>(start: &'a ComboVal, segs: &[String]) -> Option<&'a Value> {
            let (last, init) = segs.split_last()?;
            let mut cur = start;
            for s in init {
                match cur.data.get(s)? {
                    Value::Combo(x) => cur = x,
                    _ => return None,
                }
            }
            cur.data.get(last)
        }
        let mut e = expr.clone();
        let mut frames: Vec<std::sync::Arc<ComboVal>> = closure.to_vec();
        let proj_node = PROJ_NODE.with(|n| n.borrow().clone());
        for _ in 0..100_000 {
            let ExprKind::Path(p) = &e.kind else { return None };
            let target = match p.anchor {
                nlang_parser::ast::PathAnchor::Root => walk(&ctx.root, &p.segments)?,
                nlang_parser::ast::PathAnchor::Bare => {
                    let first = p.segments.first()?;
                    match frames.iter().rev().find(|f| f.data.contains_key(first)) {
                        Some(f) => walk(f, &p.segments)?,
                        None => match proj_node.as_ref().filter(|n| n.data.contains_key(first)) {
                            Some(n) => walk(n, &p.segments)?,
                            None => walk(&ctx.root, &p.segments)?,
                        },
                    }
                }
                _ => return None,
            };
            match target {
                Value::Thunk { expr: e2, closure: c2, context: None, .. } if matches!(e2.kind, ExprKind::Path(_)) => {
                    let (ne, nf) = ((**e2).clone(), c2.clone());
                    e = ne;
                    frames = nf;
                }
                Value::Thunk { context: Some(_), .. } | Value::Bottom(_) => return None,
                other => return Some(other.effect()),
            }
        }
        None
    }

    /// Q-192: the node a path frame names. Code written in a private record
    /// reads in it; a path from outside may not walk there.
    fn navigate_node(&self, frame: &std::sync::Arc<ComboVal>, path: &[String], ctx: &mut EvalContext) -> Value {
        let Some(i) = path.iter().position(|s| s.starts_with('~') && !s.starts_with("~%")) else {
            return self.navigate_frame(frame, path, ctx);
        };
        let above = if i == 0 {
            frame.clone()
        } else {
            match self.navigate_frame(frame, &path[..i], ctx) {
                Value::Combo(c) => std::sync::Arc::new(c),
                other => return other,
            }
        };
        let Some(v) = above.get_local_field(&path[i]).cloned() else { return Value::Top };
        match self.force(v, ctx) {
            Value::Combo(c) if i + 1 < path.len() => self.navigate_node(&std::sync::Arc::new(c), &path[i + 1..], ctx),
            v => v,
        }
    }

    fn navigate_frame(
        &self,
        frame: &std::sync::Arc<ComboVal>,
        segments: &[String],
        ctx: &mut EvalContext,
    ) -> Value {
        let before = (q170_shadow() == 2)
            .then(|| self.navigate_segments(Value::Combo((**frame).clone()), segments, ctx, ""));
        match self.navigate_in_place(frame, segments, ctx, "") {
            Some(v) => {
                let old = match before {
                    Some(old) => Some(old),
                    None if q170_shadow() == 1 => {
                        Some(self.navigate_segments(Value::Combo((**frame).clone()), segments, ctx, ""))
                    }
                    None => None,
                };
                if let Some(old) = old {
                    q170_check(&v, &old, segments);
                }
                // P2h (甲): what the walk reached is what was read.
                note_seen(v.effect(), v.effect());
                v
            }
            None => match before {
                Some(old) => old,
                None => self.navigate_segments(Value::Combo((**frame).clone()), segments, ctx, ""),
            },
        }
    }

    /// Q-170: a bare name whose coordinate holds a record, read with more
    /// segments. Forcing the coordinate leaves the record as it is (no pending
    /// spread: no gate, `force_once` gives it back); the rest is read in place.
    fn bare_record_in_place(&self, name: &str, v: &Value, path: &Path, ctx: &mut EvalContext) -> Option<Value> {
        let Value::Combo(c) = v else { return None };
        if path.segments.len() < 2 || !c.pending_spreads.is_empty() {
            return None;
        }
        let rest = &path.segments[1..];
        forced_a_record();
        // Q-127 step 19: a path's first segment is a read too.
        // P2h (甲): a record walked through carries no label of its own.
        let passed = if c.closed { c.effect } else { EffectTag::Pure };
        note_seen(passed, passed);
        let before = (q170_shadow() == 2).then(|| self.navigate_segments(v.clone(), rest, ctx, name));
        let out = match self.navigate_in_place(c, rest, ctx, name) {
            Some(out) => {
                let old = match before {
                    Some(old) => Some(old),
                    None if q170_shadow() == 1 => Some(self.navigate_segments(v.clone(), rest, ctx, name)),
                    None => None,
                };
                if let Some(old) = old {
                    q170_check(&out, &old, &path.segments);
                }
                // P2h (甲): what the walk reached is what was read.
                note_seen(out.effect(), out.effect());
                out
            }
            None => match before {
                Some(old) => old,
                None => self.navigate_segments(v.clone(), rest, ctx, name),
            },
        };
        Some(out)
    }

    fn navigate_segments_unmarked(
        &self,
        start: Value,
        segments: &[String],
        ctx: &mut EvalContext,
        path_prefix: &str,
    ) -> Value {
        self.navigate_segments_from(start, segments, ctx, path_prefix, EffectTag::Pure)
    }

    /// `init`: the effect the steps before `start` gathered (Q-170).
    fn navigate_segments_from(
        &self,
        start: Value,
        segments: &[String],
        ctx: &mut EvalContext,
        path_prefix: &str,
        init: EffectTag,
    ) -> Value {
        let mut val = start;
        // P2h (甲): an open record passed through adds nothing (its label is
        // its fields'); a cocoon its own; what forcing a step did, all of it.
        let passed = |v: &Value| match v {
            Value::Combo(c) if !c.closed => EffectTag::Pure,
            other => other.effect(),
        };
        let mut accumulated_effect = init.union(match &val {
            Value::Thunk { .. } => EffectTag::Pure,
            v => passed(v),
        });
        let mut path_so_far = path_prefix.to_string();
        for seg in segments {
            if let Err(e) = ctx.check_resources(mbu::SUBSPACE_EXPANSION) {
                return handle_resource_exhausted(e, ctx.strategy, &*ctx, None, accumulated_effect);
            }
            let seg = seg.trim();
            // Q-162: a reference reads what its path names. Q-164: forcing a
            // reference follows it to what it holds (`chase_refs`), so the
            // navigation step needs no chase of its own.
            let mut current = self.force(val, ctx);
            accumulated_effect = accumulated_effect.union(passed(&current));
            // forward_spread: expand deferred sources before field ops so
            // ⊥/blur absorb and field merge are visible to this segment.
            if let Value::Combo(c) = current {
                if !c.pending_spreads.is_empty() {
                    current = self.expand_combo_pending(c, ctx);
                    accumulated_effect = accumulated_effect.union(current.effect());
                } else {
                    current = Value::Combo(c);
                }
            }
            while let Value::Combo(ref c) = current {
                if c.is_pure_wrapper() {
                    // Meta / present-key access hits the pure-wrapper shell
                    // (C2 atom spread `{%val: v}` must answer `.%val`). Peel
                    // only when the next segment is not on the shell and is
                    // non-meta — value-context collapse for data descent.
                    let on_shell = c.get_field(seg).is_some()
                        || seg.starts_with('%')
                        || seg == "%id"
                        || seg == "%rank";
                    if on_shell {
                        break;
                    }
                    if let Some(inner) = c.get_field("%val") {
                        current = self.force(inner.clone(), ctx);
                        accumulated_effect = accumulated_effect.union(current.effect());
                    } else {
                        break;
                    }
                } else if crate::value::is_structural_view(c) {
                    // G6 acceptance repair: the structural-view mark is a
                    // display filter, transparent to navigation — <<…>>
                    // bindings navigate exactly like the underlying node
                    // (SYNTAX_07 §4 #7: post-`>>` field access collapses).
                    if let Some(inner) = crate::value::structural_node(c) {
                        current = self.force(inner.clone(), ctx);
                        accumulated_effect = accumulated_effect.union(current.effect());
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            }
            if seg == "%id" {
                // %id is an OBSERVATION of content identity — hash the
                // solidified content, not the lazy plumbing. Sealed frames in
                // Thunk closures are evaluation machinery: hashing them split
                // %id across nesting depths for identical spellings
                // (`a1 = {k:5,d:k+1}` vs `b1.q2` same literal → different
                // %id), a content lie. force_recursive is the same
                // solidification the observe exit uses; fuel-guarded.
                let solid = self.force_recursive(current.clone(), ctx);
                return Value::Atom(
                    AtomKind::Str(solid.content_hash_with_salt(&ctx.horizon_salt).to_string()),
                    EffectTag::Pure,
                    None,
                )
                .with_effect(accumulated_effect);
            }
            if seg == "%rank" {
                if let Value::Atom(_, _, Some(r)) = current {
                    return Value::Atom(AtomKind::Int(BigInt::from(r)), EffectTag::Pure, None)
                        .with_effect(accumulated_effect);
                }
            }
            // Q-160: an atom's reflection — `%kind` is #data (SPEC_03 §4),
            // a string's `%len` counts its characters (SPEC_09 §6).
            if let Value::Atom(ref k, _, _) = current {
                if !matches!(k, AtomKind::Top | AtomKind::Bottom) {
                    if seg == "%kind" {
                        return Value::Atom(AtomKind::Tag("data".to_string()), EffectTag::Pure, None)
                            .with_effect(accumulated_effect);
                    }
                    if let (true, AtomKind::Str(s)) = (seg == "%len", k) {
                        return Value::Atom(
                            AtomKind::Int(BigInt::from(s.chars().count())),
                            EffectTag::Pure,
                            None,
                        )
                        .with_effect(accumulated_effect);
                    }
                }
            }
            // SPEC_08 §4.1 元欄觀測 (effect_meta): `.%effect` → effect tag
            // atom. Pure carrier (no re-taint via accumulated_effect — the
            // answer *is* the tag; `#io  ;; %effect: #io` would lie).
            // ⊥ / #blur handled below on their whitelist arms (F1 / absorb);
            // Combo path: field lookup first (spoof), then this lens before
            // closed-miss. Non-combo values answer here after force.
            if seg == "%effect"
                && !matches!(
                    &current,
                    Value::Bottom(_) | Value::Blur(_) | Value::Combo(_) | Value::Union(_)
                )
            {
                return effect_tag_atom(current.effect());
            }

            if let Value::Bottom(ref d) = current {
                if seg == "%cause" {
                    return d.as_cause_combo().with_effect(accumulated_effect);
                }
                // %type alias retired (cocoon_shape 2026-07-19): non-meta on
                // ⊥ passes the bottom through (F1 compositionality).
                // F1: ⊥ navigation is compositional (x.a.b ≡ (x.a).b) — same
                // shape as the Blur continue repair. Non-meta segments pass
                // the bottom through so a later meta segment still answers.
                val = current;
                continue;
            }
            // SPEC_12 §1.1 / SPEC_01 §2.4.2: caused Top provenance —
            // meta-only readability (#static_cycle / #no_coordinate).
            if let Value::TopCaused {
                ref cause,
                ref members,
            } = current
            {
                if seg == "%cause" {
                    return crate::value::caused_top_cause_combo(cause, members)
                        .with_effect(accumulated_effect);
                }
                // Non-meta on caused Top: consumption evaporates cause → bare Top.
                val = Value::Top;
                continue;
            }
            // G3 R4 + Blur boundary #4/#5: #blur meta whitelist and
            // coordinate-context absorption (SPEC_08 §3.2.2).
            // Whitelist = %cause / %caid only (%type fossil retired).
            if let Value::Blur(bd) = current {
                if seg == "%cause" {
                    return Value::Atom(
                        AtomKind::Tag(bd.cause.as_str().to_string()),
                        EffectTag::Pure,
                        None,
                    )
                    .with_effect(accumulated_effect);
                }
                if seg == "%caid" {
                    // Snapshot identity string (totally decidable via ==).
                    return Value::Atom(
                        AtomKind::Str(bd.blur_caid().to_string()),
                        EffectTag::Pure,
                        None,
                    )
                    .with_effect(accumulated_effect);
                }
                // #5 non-meta nav on #blur: pass the horizon out unchanged
                // (never mint #invalid_path — nothing is known behind a
                // horizon). Navigation stays compositional (x.a.b ≡ (x.a).b):
                // remaining segments continue on the blur so a later meta
                // segment (%cause/%caid) still answers honestly.
                let mut bd = bd;
                bd.effect = bd.effect.union(accumulated_effect);
                val = Value::Blur(bd);
                continue;
            }

            match current {
                Value::Combo(c) => {
                    // O74 ②: a `#pure` declaration is a claim about this
                    // value. Reading a field (including `.%effect`) must
                    // still see the obstruction — construction no longer
                    // judges predict_effect, so solidify here.
                    let c = if crate::eval::declared_pure_meta(&c, self, ctx) {
                        match self.force_recursive(Value::Combo(c), ctx) {
                            Value::Bottom(d) => return Value::Bottom(d),
                            Value::Combo(c2) => c2,
                            other => {
                                val = other;
                                continue;
                            }
                        }
                    } else {
                        c
                    };
                    // SPEC_04 §3.1 #3/#5: dotted descent into a private (`~`)
                    // segment is external locating → ⊥ #private_access_violation.
                    // System axis `~%…` is exempt (not the local axis).
                    if seg.starts_with('~') && !seg.starts_with("~%") {
                        return BottomCause::PrivateAccessViolation.into();
                    }
                    let found = c
                        .get_field(seg)
                        .or_else(|| c.get_field(&format!("/{}", seg)))
                        .or_else(|| c.get_field(&format!("@{}", seg)))
                        .cloned()
                        .map(|v| crate::value::rebind_to_met(&c, v));
                    // On a table, `.k` reads the branch the key spells.
                    // `$` in that body is the constraint. No branch stays a
                    // miss: it does not read the `_:` default.
                    let found = match found {
                        Some(v) => Some(v),
                        None => dispatch::table_branch_for_name(&c, seg).map(|(rule, pattern, name)| {
                            self.read_branch(rule, pattern, name, ctx)
                        }),
                    };
                    if !path_so_far.is_empty() {
                        path_so_far = format!("{}.{}", path_so_far, seg);
                    } else {
                        path_so_far = seg.to_string();
                    }
                    // SPEC_08 §4.1: explicit `%effect` field (SYNTAX_08) wins;
                    // else engine tag lens — *before* closed-miss so cocoon
                    // `.%effect` is #pure shield, not #missing_key.
                    // type_super R1: `.%super` is DERIVED hierarchy reflection
                    // (SPEC_09 §2.1 tree) — intercept before closed-miss /
                    // open-miss so type markers answer the parent marker.
                    // Q-161: `%len` is reflection (SPEC_08 §1.1): a stored
                    // `%len` — written by a user or by a builtin — is ignored
                    // on read (SYNTAX_08 §4 #1 (b)); the engine's count answers.
                    let found = if seg == "%len" { None } else { found };
                    let derived_len = if seg == "%len" { self.derived_len(&c, ctx) } else { None };
                    let target = match found {
                        Some(v) => v,
                        None if seg == "%effect" => {
                            return effect_tag_atom(c.effect);
                        }
                        // Q-160: reflection fields answered at observation.
                        None if derived_len.is_some() => {
                            let n = derived_len.unwrap_or(0);
                            return Value::Atom(AtomKind::Int(BigInt::from(n)), EffectTag::Pure, None)
                                .with_effect(accumulated_effect);
                        }
                        None if seg == "%kind" => {
                            let k = self.derived_kind(&c, ctx);
                            return Value::Atom(AtomKind::Tag(k.to_string()), EffectTag::Pure, None)
                                .with_effect(accumulated_effect);
                        }
                        None if seg == "%super" => {
                            if is_type_value_combo(&c) {
                                match get_type_constraint_name(&c)
                                    .as_deref()
                                    .and_then(TypeConstraint::super_parent)
                                {
                                    // @any (⊤): no super — honest open-miss.
                                    None => Value::Top,
                                    Some(parent) => TypeConstraint::marker_value(parent)
                                        .with_effect(accumulated_effect),
                                }
                            } else if is_user_field_type_combo(&c)
                                || self.combo_embeds_type_marker_shallow(&c, ctx)
                            {
                                // User field-structure type → @combo.
                                // Fields may still be Thunks of `@T` at
                                // observation — shallow-force to see markers.
                                TypeConstraint::marker_value("combo")
                                    .with_effect(accumulated_effect)
                            } else {
                                // Non-type value: ordinary open-miss.
                                crate::value::no_coordinate_top()
                            }
                        }
                        None if c.closed && !seg.starts_with('%') => {
                            // SPEC_03 §1.2 #1 / §1.3: Cocoon eigenstate —
                            // undefined coordinate → ⊥ #missing_key.
                            // %-meta is another axis (F-series open; pins).
                            return Value::Bottom(Box::new(crate::value::BottomDetail {
                                cause: BottomCause::MissingKey,
                                path: Some(path_so_far.clone()),
                                message: Some(format!("Key '{}' missing in closed Cocoon", seg)),
                                expected: None,
                                found: None,
                                involved: vec![],
                                ..Default::default()
                            }))
                            .with_effect(accumulated_effect);
                        }
                        // Open-combo missing key: caused Top #no_coordinate
                        // (ruling C — diagnostic member, not bare lattice Top).
                        None => crate::value::no_coordinate_top(),
                    };
                    // Leave the field unforced (Stage 2: open terms stay Thunk
                    // until observation). Cycle detection for the full path is
                    // handled in `force` when the thunk's expr is that path.
                    val = target;
                }
                // G4: path nav over Union = per-branch projection (SPEC_07
                // 平等演化). Drop ⊥ survivors; keep Top (open-miss); then
                // normalize_union. Single-segment recursion — remaining
                // segments continue on the aggregated result (no double
                // projection of the full tail).
                // T1 (union_cull): projected field may be a Stage-2 Thunk
                // that forces to ⊥ — shallow-force before the Bottom match
                // (do NOT force_recursive the whole branch; nested combo
                // fields stay lazy). Collect full BottomDetail; all-⊥ →
                // primary member ⊥ verbatim (REAL_04 §4 supplement).
                Value::Union(branches) => {
                    let mut survivors: Vec<Value> = Vec::new();
                    let mut culled: Vec<BottomDetail> = Vec::new();
                    let mut branch_effect = accumulated_effect;
                    for b in branches {
                        let mut projected = self.navigate_segments(b, &[seg.to_string()], ctx, "");
                        // Shallow force peel — expose thunk-⊥ to cull.
                        let mut peel = 0u32;
                        while matches!(&projected, Value::Thunk { .. }) && peel < 32 {
                            projected = self.force(projected, ctx);
                            peel += 1;
                        }
                        match projected {
                            Value::Bottom(d) => {
                                // Drop — compatible-survivor rule; keep
                                // full detail for all-⊥ primary pick.
                                branch_effect =
                                    branch_effect.union(Value::Bottom(d.clone()).effect());
                                culled.push(*d);
                            }
                            other => {
                                branch_effect = branch_effect.union(other.effect());
                                survivors.push(other);
                            }
                        }
                    }
                    if survivors.is_empty() {
                        // F4c + T3: primary-rank member ⊥ out verbatim.
                        return primary_bottom_from_culled(culled).with_effect(branch_effect);
                    }
                    // SPEC_08 §4.1: union distributes `.%effect` per branch;
                    // answers are pure tag atoms — do not re-taint with the
                    // path's accumulated IO/nondet (would print
                    // `#io ;; %effect: #io | #pure ;; %effect: #io`).
                    if seg == "%effect" {
                        return self.normalize_union_absorbing(survivors, ctx);
                    }
                    if !path_so_far.is_empty() {
                        path_so_far = format!("{}.{}", path_so_far, seg);
                    } else {
                        path_so_far = seg.to_string();
                    }
                    val = self.normalize_union_absorbing(survivors, ctx);
                    accumulated_effect = branch_effect;
                }
                // F3+F4a: atom/Top/other non-navigable → open miss with
                // cause #no_coordinate (ruling C). Never mint abolished
                // #invalid_path. Compositional further segments continue.
                _ => {
                    if !path_so_far.is_empty() {
                        path_so_far = format!("{}.{}", path_so_far, seg);
                    } else {
                        path_so_far = seg.to_string();
                    }
                    val = crate::value::no_coordinate_top();
                }
            }
        }
        val.with_effect(accumulated_effect)
    }

    fn inject_path(
        &self,
        target: &mut ComboVal,
        segments: &[String],
        val: Value,
    ) -> std::result::Result<(), BottomCause> {
        if segments.is_empty() {
            return Ok(());
        }
        let key = segments[0].trim();
        if segments.len() == 1 {
            target.insert_field(key, val);
        } else {
            let mut sub = match target.get_field(key) {
                Some(Value::Combo(c)) => c.clone(),
                _ => ComboVal::new(
                    IndexMap::new(),
                    false,
                    IndexMap::new(),
                    EffectTag::Pure,
                    vec![],
                ),
            };
            self.inject_path(&mut sub, &segments[1..], val)?;
            target.insert_field(key, Value::Combo(sub));
        }
        Ok(())
    }

    const MAX_REFINE_HOPS: usize = 16;

    pub fn follow_refine(&self, caid: &ContentHash) -> Result<ContentHash, BottomCause> {
        let mut current = caid.to_string();
        let mut visited = std::collections::HashSet::new();
        for _ in 0..Self::MAX_REFINE_HOPS {
            if !visited.insert(current.clone()) {
                return Err(BottomCause::Divergent);
            }
            let map = self.refine_map.read().map_err(|_| BottomCause::Conflict)?;
            match map.get(&current) {
                None => break,
                Some(targets) if targets.is_empty() => break,
                Some(targets) => {
                    current = targets[0].clone();
                }
            }
        }
        // F4 abolition: InvalidPath minting stopped. Malformed refine-map
        // targets are a store integrity conflict, not a path-syntax error.
        ContentHash::parse(&current).map_err(|_| BottomCause::Conflict)
    }

    pub fn get_live_value(&self, caid: &ContentHash) -> Result<Value> {
        // Split honest messages: Divergent = cycle; Conflict = parse/store
        // integrity; other causes pass their tag through.
        let resolved = self.follow_refine(caid).map_err(|cause| match cause {
            BottomCause::Divergent => anyhow::anyhow!("Refinement cycle detected"),
            BottomCause::Conflict => {
                anyhow::anyhow!("Invalid refinement target (store integrity conflict)")
            }
            other => anyhow::anyhow!("Refinement follow failed: {}", other.as_tag()),
        })?;
        self.store.get_value(&resolved)
    }

    pub fn sub_context(&self, ctx: &EvalContext) -> EvalContext {
        // F2 (§3-fix, open): ctx.clone() deep-copies root (ComboVal). Each
        // force(thunk) creates a sub_context; in a self-referential Ref chain
        // (observe v with v:<<_.>>), force_recursive iterates root's N fields,
        // each thunk-force cloning root again — O(depth × N × |root|) memory.
        // The probe test uses a minimal-root build_universe_with(dir, true)
        // and passes. With stdlib-heavy root (build_universe_with(dir, false)),
        // memory exhaustion outruns the fuel horizon. Fix: share root via
        // Arc<ComboVal> so sub_context clones are cheap; requires making
        // root access patterns Arc-compatible (tests mutate root directly).
        // L2-17: do NOT clear `in_flight` or `computing` — nested force/eval
        // must see the parent observation's cycle set (re-entry → #divergent).
        // `call_history` remains a per-subsession reset.
        let mut sub = ctx.clone();
        sub.call_history.clear();
        sub
    }

    /// Force a binding under a coordinate key. Re-entering the same coordinate
    /// in this observation = cycle → ⊥ #divergent (L2-17). Covers path cycles
    /// (`s.v` → `s.v`) where fresh thunk instances may not share a content-hash.
    /// A coordinate whose definition yields a live reference is that
    /// reference (SYNTAX_07 §2 #4), as a top-level `r: <<t>>` is: one step
    /// (`force_once`), so observing it sees a reference (§4 #6) and its user
    /// reads through it when forcing the reference.
    fn force_coord(&self, coord: &str, val: Value, ctx: &mut EvalContext) -> Value {
        // Private / system locals: not lattice cycle coordinates.
        if coord.starts_with('~') {
            return self.force_once(val, ctx);
        }
        // Gate re-entry for Thunk / Ref, and for Combo still holding deferred
        // spreads (forward_spread): expanding `...al` that aliases back to
        // this coord must hit #divergent, not re-enter expand forever.
        let needs_gate = matches!(val, Value::Thunk { .. } | Value::Ref(_))
            || matches!(&val, Value::Combo(c) if !c.pending_spreads.is_empty());
        if needs_gate {
            if ctx.computing.contains(coord) {
                return cycle_reentry(ctx, Some(coord), coord);
            }
            ctx.computing.insert(coord.to_string());
            ctx.entry_hops.insert(coord.to_string(), ctx.taint_hops);
            ctx.cycle_chain.push(coord.to_string());
            let res = self.force_once(val, ctx);
            // Expand deferred spreads WHILE still under this coord so
            // alias-detour re-entry (`...al` → `a`) sees computing and
            // chain_transform_taint (forward_spread C4).
            let res = match res {
                Value::Combo(c) if !c.pending_spreads.is_empty() => {
                    self.expand_combo_pending(c, ctx)
                }
                other => other,
            };
            if ctx.cycle_chain.last().map(|s| s == coord).unwrap_or(false) {
                ctx.cycle_chain.pop();
            }
            ctx.computing.remove(coord);
            drop_idle_hops(ctx, coord);
            res
        } else {
            self.force_once(val, ctx)
        }
    }

    /// SPEC_04 §2.1: force a value found on a scope-frame field. Marks the
    /// bare name in `lexical_forcing` so force keeps ambient frames
    /// (unbounded sibling-chain depth). SPEC_12 §1.1: re-entry is
    /// cycle_reentry (static → caused Top / transform → #divergent).
    fn force_lexical_name(
        &self,
        name: &str,
        val: Value,
        ctx: &mut EvalContext,
        use_coord: bool,
        frame: Option<std::sync::Arc<ComboVal>>,
    ) -> Value {
        if matches!(&val, Value::Ref(_)) {
            return val;
        }
        // D118: a pending meet's two sides are not names anyone wrote; a
        // nested pending meet uses the same two (cycles stay caught by the
        // thunk's in-flight identity).
        let meet_side = name.starts_with("~__nlang_meet_");
        // Q-165: a name is one coordinate only on the frame it was found
        // on (SPEC_12 §1.1 rule 1): `b` in two records is two coordinates.
        let key = match &frame {
            Some(f) => format!("{name}@{:x}", std::sync::Arc::as_ptr(f) as usize),
            None => name.to_string(),
        };
        if !meet_side && ctx.lexical_forcing.contains(&key) {
            return cycle_reentry(ctx, Some(name), &key);
        }
        let track = !meet_side && matches!(&val, Value::Thunk { .. });
        if track {
            ctx.lexical_forcing.insert(key.clone());
            ctx.entry_hops.insert(key.clone(), ctx.taint_hops);
            ctx.cycle_chain.push(name.to_string());
        }
        let val = match &frame {
            // Q-192 R-1: a path frame stands for the node as it is met now.
            Some(f) if crate::value::frame_path(f).is_some() => {
                let node = self.scope_view(f.clone(), ctx);
                crate::value::rebind_shared(&node, val)
            }
            Some(f) => crate::value::rebind_to_met(f, val),
            None => val,
        };
        let is_thunk = matches!(&val, Value::Thunk { .. });
        // A pending meet's side is found on its synthetic frame, which is
        // no node: appending it would let a nested pending meet read the
        // outer one's sides as its own.
        if is_thunk && !meet_side {
            ctx.lexical_frame = frame;
        }
        let res = if use_coord {
            self.force_coord(name, val, ctx)
        } else {
            self.force(val, ctx)
        };
        ctx.lexical_frame = None;
        if track {
            if ctx.cycle_chain.last().map(|s| s == name).unwrap_or(false) {
                ctx.cycle_chain.pop();
            }
            ctx.lexical_forcing.remove(&key);
            drop_idle_hops(ctx, &key);
        }
        res
    }

    /// Fetch a value from a remote peer via OODP (REAL_02 §3.2) and re-verify
    /// its address (REAL_03 §6.6). Peer `%status` is a claim, never trust.
    ///
    /// - `Ok(val)` — `#success` and address matches the requested CAID
    /// - `Err(MissingKey)` — peer `#not_found` (absence, not conflict)
    /// - `Err(CaidMismatch)` — peer `#conflict`, bad envelope, or address fail
    /// - `Err(Peer(PeerTimeout))` — the deadline fired
    /// - `Err(Peer(PeerClosed))` — accepted, then closed before an answer (D78)
    /// - `Err(Peer(PeerUnreachable))` — the connection was never established (D77)
    /// - `Err(Local(_))` — this node's key could not be read
    pub fn remote_fetch(
        &self,
        addr: &str,
        hash: &ContentHash,
    ) -> Result<Value, crate::oodp::FetchFail> {
        crate::oodp::remote_fetch_oodp(self, addr, hash)
    }

    /// History newest-first: (hash, meta, kind). Kind is required so privileged
    /// commits (`CommitKind::Pin`) are auditable from `oo log` without living
    /// inside values (SPEC_08 §6.2).
    pub fn log(
        &self,
        base_dir: &std::path::Path,
    ) -> Result<Vec<(ContentHash, CommitMeta, CommitKind)>> {
        if let Some(head) = self.store.get_head(base_dir)? {
            let mut history = Vec::new();
            let mut curr = Some(head);
            let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
            while let Some(h) = curr {
                let d = hex::encode(&h.digest);
                if !seen.insert(d.clone()) {
                    break;
                }
                let (h, commit) = self.store.open_commit(&h)?;
                history.push((h.clone(), commit.meta.clone(), commit.kind));
                curr = crate::savepoint::previous_commit(base_dir, &commit, &d)?;
            }
            return Ok(history);
        }
        if crate::savepoint::records_a_commit(base_dir)? {
            anyhow::bail!("{}", crate::savepoint::LOST_CONTEXT);
        }
        Ok(Vec::new())
    }
    pub fn tropical_weight(&self, val: &Value) -> u64 {
        val.tropical_weight()
    }
}

thread_local! {
    pub(crate) static EXPANDING_FRAMES: std::cell::RefCell<Vec<usize>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

thread_local! {
    /// Q-188: a name read was found nowhere.
    static NAME_MISSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Q-188: `f`, and whether a name it read was found nowhere.
pub(crate) fn noting_misses<T>(f: impl FnOnce() -> T) -> (T, bool) {
    let outer = NAME_MISSED.with(|m| m.replace(false));
    let out = f();
    let missed = NAME_MISSED.with(|m| m.replace(outer || m.get()));
    (out, missed)
}

/// Q-135: is this thunk one a bookkeeping walk is already inside?
pub(crate) fn walking(at: &ContentHash) -> bool {
    WALKING.with(|w| w.borrow().contains(at))
}

/// Q-135: walk `f` inside the thunk `at` (see `walking`).
pub(crate) fn walking_in<T>(at: ContentHash, f: impl FnOnce() -> T) -> T {
    WALKING.with(|w| w.borrow_mut().push(at));
    let out = f();
    WALKING.with(|w| w.borrow_mut().pop());
    out
}

/// Q-135: the next walk starts on the thunk just put on `WALKING`.
pub(crate) fn walk_entered() {
    WALK_ENTERED.with(|c| c.set(true));
}

/// Q-135: a thunk's walk key (as L2-17 keys a thunk under force).
/// Q-168: a written cell's identity — its syntax and the frames it resolves
/// in, the lexical frame included as `force_once_inner` adds it. However the
/// cell is reached (a bare name, a path, a sibling in its record), this is
/// the same.
pub(crate) fn cell_id(v: &Value, frame: Option<&std::sync::Arc<ComboVal>>) -> Option<ContentHash> {
    match v {
        Value::Thunk { expr, closure, context, effect } => match frame {
            Some(f) if !closure.iter().any(|l| std::sync::Arc::ptr_eq(l, f) || (f.node_id != 0 && l.node_id == f.node_id)) => {
                let mut c = closure.clone();
                c.push(f.clone());
                Some(thunk_cycle_id(expr, &c, context, *effect))
            }
            _ => Some(thunk_cycle_id(expr, closure, context, *effect)),
        },
        _ => None,
    }
}

/// Q-168: a cell's identity with the place it is written: two written
/// alike are two cells (D109).
pub(crate) fn placed(h: ContentHash, v: &Value, frame: Option<&std::sync::Arc<ComboVal>>) -> ContentHash {
    match v {
        Value::Thunk { expr, closure, .. } => {
            let mut d = sha2::Sha256::new();
            d.update(&h.digest);
            d.update(format!("@{}-{}", expr.span.start, expr.span.end).as_bytes());
            // The records it sits in: two written alike are two nodes.
            for f in closure.iter().chain(frame) {
                d.update(format!("#{}", f.node_id).as_bytes());
            }
            ContentHash::v1(d.finalize().to_vec())
        }
        _ => h,
    }
}

pub(crate) fn walk_key(v: &Value) -> Option<ContentHash> {
    match v {
        Value::Thunk { expr, closure, context, effect } => Some(thunk_cycle_id(expr, closure, context, *effect)),
        _ => None,
    }
}
