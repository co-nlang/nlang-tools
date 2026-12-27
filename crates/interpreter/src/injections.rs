//! Immutable working-set injections (D48 / Q-014).
//!
//! `SPEC_10` §3 clause 2: staged is the **set** of definitions injected since
//! the last commit. Each successful evolve mints one durable file; the
//! working set is the fold of those files. Local ids are random — never
//! `ids.len()+1` (`savepoint.rs::mint_id`'s disease).

use crate::store_codec::{decode_staged, encode_injection, FRAME};
use crate::value::{BottomCause, BottomDetail, ComboVal, EffectTag, Value};
use crate::Ouroboros;
use anyhow::Result;
use ring::rand::{SecureRandom, SystemRandom};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub const DIR: &str = "injections";

/// Operator-facing refusal when a member vanishes between list and read, or
/// the directory vanishes between `exists` and `read_dir`. Not a lattice ⊥:
/// TAG_REGISTRY has no concurrent-commit code, and minting `#conflict` or
/// `#caid_mismatch` would be the integrity lie REAL_03 §6.8 forbids.
pub const CONSUMED_MSG: &str = "working set consumed by a concurrent commit";

fn consumed_at(at: &str) -> anyhow::Error {
    if at.is_empty() {
        anyhow::anyhow!("{CONSUMED_MSG}")
    } else {
        anyhow::anyhow!("{CONSUMED_MSG} at {at}")
    }
}

fn refuse_io(err: std::io::Error, at: &str) -> anyhow::Error {
    if err.kind() == ErrorKind::NotFound {
        consumed_at(at)
    } else {
        let why = crate::operator_io_reason(&err);
        if at.is_empty() {
            anyhow::anyhow!("cannot read working set: {why}")
        } else {
            anyhow::anyhow!("cannot read injection {at}: {why}")
        }
    }
}

/// One immutable member of the working-set set. `id` is carried inside the
/// member: the filename is only a local storage key and cannot be allowed to
/// give a set an accidental order (D58).
#[derive(Clone, Debug)]
pub struct Injection {
    pub id: String,
    /// Process-local path this member was read from. Not on disk; commit
    /// unlinks exactly these files (S1) without listing the directory again.
    pub source: PathBuf,
    pub combo: ComboVal,
    pub pin_coords: BTreeSet<String>,
    /// Per coordinate, the members this pin observed and replaced at evolve
    /// time. Two concurrent pins name the same past but not each other, so both
    /// remain and the ordinary meet reports their conflict (D49).
    pub absorbs: BTreeMap<String, BTreeSet<String>>,
    /// Active tags a `runPure` in this member actually discharged. Layout 5
    /// persists the set on the member; layout ≤ 4 used `.oo/effect_pending`.
    /// Commit takes the union over members (D58 / Q-040).
    pub effect_tags: EffectTag,
}

pub fn dir(base: &Path) -> PathBuf {
    base.join(".oo").join(DIR)
}

/// 16 bytes of OS entropy as 32 lowercase hex digits. Does not read the
/// directory, so two concurrent mints cannot collide by sharing a count.
pub fn mint_id() -> Result<String> {
    let rng = SystemRandom::new();
    let mut bytes = [0u8; 16];
    rng.fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("injection id: no entropy"))?;
    Ok(hex::encode(bytes))
}

pub fn paths(base: &Path) -> Result<Vec<PathBuf>> {
    let d = dir(base);
    // `exists` reports EACCES as absence. A directory this process cannot
    // list is not an empty working set.
    let rd = match fs::read_dir(&d) {
        Ok(rd) => rd,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(refuse_io(e, DIR)),
    };
    let mut out = Vec::new();
    for e in rd {
        let e = match e {
            Ok(e) => e,
            Err(e) => return Err(refuse_io(e, DIR)),
        };
        let p = e.path();
        if !p.is_file() {
            continue;
        }
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        // atomic_write temps live here as `.partial-*`; they are not injections.
        if name.starts_with('.') {
            continue;
        }
        out.push(p);
    }
    out.sort();
    Ok(out)
}

/// A working-set member that is not the engine's document. The host
/// parser's "line / column" sentence stays inside the library.
fn working_set_unreadable(filename_id: &str) -> anyhow::Error {
    anyhow::anyhow!("injection {filename_id}: working set cannot be read")
}

pub fn load_all(base: &Path) -> Result<Vec<Injection>> {
    let mut out = Vec::new();
    for p in paths(base)? {
        let filename_id = p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        let text = match fs::read_to_string(&p) {
            Ok(t) => t,
            Err(e) => return Err(refuse_io(e, &filename_id)),
        };
        out.push(
            if let Some(rest) = text
                .trim_start()
                .strip_prefix(&format!("{FRAME} injection\n"))
                .and_then(|s| s.strip_prefix("id: "))
            {
                let (meta, body) = rest.split_once("\n\n").ok_or_else(|| {
                    anyhow::anyhow!("injection {filename_id}: incomplete metadata frame")
                })?;
                let mut lines = meta.lines();
                let id: String = serde_json::from_str(lines.next().unwrap_or_default())
                    .map_err(|_| working_set_unreadable(&filename_id))?;
                let pin_coords: BTreeSet<String> = serde_json::from_str(
                    lines
                        .next()
                        .and_then(|l| l.strip_prefix("pin_coords: "))
                        .ok_or_else(|| {
                            anyhow::anyhow!("injection {filename_id}: pin_coords absent")
                        })?,
                )
                .map_err(|_| working_set_unreadable(&filename_id))?;
                let absorbs: BTreeMap<String, BTreeSet<String>> = serde_json::from_str(
                    lines
                        .next()
                        .and_then(|l| l.strip_prefix("absorbs: "))
                        .ok_or_else(|| {
                            anyhow::anyhow!("injection {filename_id}: absorbs absent")
                        })?,
                )
                .map_err(|_| working_set_unreadable(&filename_id))?;
                // Layout 4 ends after absorbs. Layout 5 adds `effect_tags:`.
                // Any other leftover line is still unknown metadata — that
                // strictness is what makes "the declaration is still true"
                // enforceable (Q-040 Q1). An unreadable tags value is a
                // refusal, never "no discharge" (S2).
                let effect_tags = match lines.next() {
                    None => EffectTag::Pure,
                    Some(line) => {
                        let rest = line.strip_prefix("effect_tags: ").ok_or_else(|| {
                            anyhow::anyhow!("injection {filename_id}: unknown metadata")
                        })?;
                        let bits: u8 = serde_json::from_str(rest).map_err(|_| {
                            anyhow::anyhow!("injection {filename_id}: effect_tags unreadable")
                        })?;
                        if lines.next().is_some() {
                            anyhow::bail!("injection {filename_id}: unknown metadata");
                        }
                        // B1: bits this engine cannot fully represent must
                        // refuse, not shrink to the empty set. `from_bits`
                        // still masks — that is correct where the question
                        // is "may this grant something". Here the question
                        // is "was something discharged".
                        let representable = EffectTag::IO.to_bits()
                            | EffectTag::NonDet.to_bits()
                            | EffectTag::State.to_bits();
                        if bits & !representable != 0 {
                            anyhow::bail!(
                                "injection {filename_id}: this engine cannot fully \
                                 read the persisted tag set"
                            );
                        }
                        EffectTag::from_bits(bits)
                    }
                };
                let framed_body = format!("{FRAME} injection\n{body}");
                Injection {
                    id,
                    source: p.clone(),
                    // P2g (store form): its markers made frames, as a root read back.
                    combo: {
                        let mut c = decode_staged(&framed_body)?;
                        crate::value::frames_from_paths(&mut c);
                        c
                    },
                    pin_coords,
                    absorbs,
                    effect_tags,
                }
            } else {
                // Layout <= 3 had no in-body id and pin intent lived in
                // `.oo/pin_pending`. Derive a stable compatibility id from the
                // immutable bytes: using the filename would reintroduce the
                // exact rename/order dependency D58 removes.
                let combo = if crate::store_codec::is_framed(&text) {
                    decode_staged(&text)?
                } else {
                    serde_json::from_str(&text).map_err(|_| working_set_unreadable(&filename_id))?
                };
                Injection {
                    id: format!(
                        "legacy-sha256:{}",
                        hex::encode(
                            ring::digest::digest(&ring::digest::SHA256, text.as_bytes()).as_ref()
                        )
                    ),
                    source: p.clone(),
                    combo,
                    pin_coords: BTreeSet::new(),
                    absorbs: BTreeMap::new(),
                    effect_tags: EffectTag::Pure,
                }
            },
        );
    }
    Ok(out)
}

/// D128 (`SPEC_10` §2.2.3): a pin absorbs, from each member it absorbed at
/// a coordinate, the leaves it writes there — not the coordinate: what the
/// absorbed member wrote beside those leaves stays. Applied once; the
/// members come back with nothing left to absorb.
pub fn apply_absorbs(
    engine: &Ouroboros,
    mut injections: Vec<Injection>,
) -> (Vec<Injection>, BTreeSet<crate::universe::PinPath>) {
    let mut replaced = BTreeSet::new();
    let mut cuts: Vec<(String, BTreeSet<crate::universe::PinPath>)> = Vec::new();
    for b in &injections {
        for (coord, ids) in &b.absorbs {
            let one: BTreeSet<String> = [coord.clone()].into_iter().collect();
            let leaves = crate::universe::pin_leaves(engine, &b.combo, &one);
            for id in ids {
                cuts.push((id.clone(), leaves.clone()));
            }
        }
    }
    for injection in injections.iter_mut() {
        for (id, leaves) in &cuts {
            if *id == injection.id {
                injection.combo =
                    crate::universe::remove_leaves_noting(engine, &injection.combo, leaves, &mut replaced);
            }
        }
        injection.absorbs.clear();
    }
    (injections, replaced)
}

/// Engine-internal unify loop. Must not be an n/ `&` chain (recon Q16:
/// N=100 is already `#fuel_exhausted`).
pub fn fold(
    engine: &Ouroboros,
    injections: impl IntoIterator<Item = Injection>,
) -> std::result::Result<ComboVal, BottomDetail> {
    fold_over(engine, injections, &ComboVal::default())
}

/// P2d (store form): the fold over `head`, HEAD's root: whether two
/// members' recipes are two writes is judged where the commit reads them.
pub fn fold_over(
    engine: &Ouroboros,
    injections: impl IntoIterator<Item = Injection>,
    head: &ComboVal,
) -> std::result::Result<ComboVal, BottomDetail> {
    let (mut injections, _) = apply_absorbs(engine, injections.into_iter().collect());
    // Q-190 R-1: a member's id is drawn at random and members load in its
    // order; folded in the order of what they write, one set has one root.
    // Those that read a name go first: folded over a record that has the
    // name already, each is worked out again.
    injections.sort_by_cached_key(|i| {
        let written = Value::Combo(i.combo.clone());
        let mut read = std::collections::HashSet::new();
        crate::universe::collect_reads(&written, &mut read);
        (read.is_empty(), written.content_hash().to_string())
    });
    let mut names = ComboVal::default();
    for injection in &injections {
        for (k, v) in injection.combo.all_fields_iter() {
            names.insert_field(&k, v);
        }
        for (k, v) in &injection.combo.local {
            names.local.insert(k.clone(), v.clone());
        }
    }
    let seat = crate::WriteSeat {
        root: std::sync::Arc::new(head.clone()),
        staged: Some(std::sync::Arc::new(names)),
    };
    let mut acc = ComboVal::default();
    // D117: the working set is the meet of its members in any order; whether
    // it holds a conflict is judged on the whole, not on each step.
    let mut members: Vec<Value> = Vec::new();
    for injection in injections {
        let c = injection.combo;
        members.push(Value::Combo(c.clone()));
        // P2d (store form): a member is a new write landing over the members
        // before it.
        let landing = crate::LANDING.with(|f| f.replace(true));
        let folding = crate::FOLDING.with(|f| f.replace(true));
        // Q-151: judged in the write: HEAD and the working set's names.
        let met = crate::in_write(seat.clone(), || {
            engine.unify_universe(Value::Combo(acc), Value::Combo(c))
        });
        crate::FOLDING.with(|f| f.set(folding));
        crate::LANDING.with(|f| f.set(landing));
        match met {
            Value::Combo(m) => acc = m,
            Value::Bottom(d) => return Err(*d),
            _ => {
                return Err(BottomDetail {
                    cause: BottomCause::Conflict,
                    ..Default::default()
                });
            }
        }
    }
    let sides: Vec<&Value> = members.iter().collect();
    if let Some(d) = crate::unify::conflict_made(&sides, &Value::Combo(acc.clone())) {
        return Err(d);
    }
    Ok(acc)
}

pub fn write(
    base: &Path,
    combo: &ComboVal,
    pin_coords: &BTreeSet<String>,
    absorbs: &BTreeMap<String, BTreeSet<String>>,
    effect_tags: EffectTag,
) -> Result<String> {
    // D118: a met node's fields are written resolving in it.
    let mut baked = crate::value::bake_met_combo(combo.clone());
    // P2g (store form): frames that stand for nodes name them by path.
    crate::value::member_frames_to_paths(&mut baked);
    let combo = &baked;
    let declaration = crate::storage::read_layout_declaration(base)?;
    let current = crate::storage::layout_has_layout5_frames(&declaration);
    let pin_frame = crate::storage::layout_writes_pin_frame(&declaration);
    // D60 / REAL_02 §5.1.1: a past layout must not receive a field it cannot
    // declare. Refuse before minting a member. Layout 4 already declares the
    // pin frame; it does not declare `effect_tags`.
    if !effect_tags.is_pure() && !current {
        anyhow::bail!(
            "this store declares {declaration}; a discharged injection cannot \
             land until the layout is current. Run `oo migrate --grant migrate`"
        );
    }
    let d = dir(base);
    fs::create_dir_all(&d).map_err(|e| {
        anyhow::anyhow!(
            "cannot write {}: {}",
            d.display(),
            crate::operator_io_reason(&e)
        )
    })?;
    for _ in 0..8 {
        let id = mint_id()?;
        let dest = d.join(&id);
        if dest.exists() {
            continue;
        }
        let legacy_body = encode_injection(combo);
        let body = if current {
            let combo_body = legacy_body
                .strip_prefix(&format!("{FRAME} injection\n"))
                .expect("encode_injection frame");
            format!(
                "{FRAME} injection\nid: {}\npin_coords: {}\nabsorbs: {}\neffect_tags: {}\n\n{}",
                serde_json::to_string(&id)?,
                serde_json::to_string(pin_coords)?,
                serde_json::to_string(absorbs)?,
                serde_json::to_string(&effect_tags.to_bits())?,
                combo_body,
            )
        } else if pin_frame {
            // Layout 4 form: v0.43.0 can still parse this. Never add
            // `effect_tags:` — that line is unknown metadata to it.
            let combo_body = legacy_body
                .strip_prefix(&format!("{FRAME} injection\n"))
                .expect("encode_injection frame");
            format!(
                "{FRAME} injection\nid: {}\npin_coords: {}\nabsorbs: {}\n\n{}",
                serde_json::to_string(&id)?,
                serde_json::to_string(pin_coords)?,
                serde_json::to_string(absorbs)?,
                combo_body,
            )
        } else {
            // A past layout may still receive writes whose representation it
            // already declares. It must never receive the new metadata frame:
            // an old engine would parse that as a corrupt injection.
            legacy_body
        };
        crate::storage::atomic_write(&dest, body.as_bytes())?;
        return Ok(id);
    }
    anyhow::bail!("injection id: exhausted unique names")
}

/// The directory must accept a new file, or this commit must not land.
/// The probe name starts with `.` so `paths` does not fold it. It is
/// removed before this returns. A chmod in the gap before `clear` can
/// still refuse the later unlink; `commit` restores HEAD if that happens.
pub fn ensure_directory_writable(dir: &Path) -> Result<()> {
    match fs::metadata(dir) {
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(refuse_io(e, DIR)),
    }
    let probe = dir.join(format!(".partial-writable-{}", std::process::id()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(f) => {
            drop(f);
            match fs::remove_file(&probe) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
                Err(e) => Err(anyhow::anyhow!(
                    "cannot write {}: {}",
                    probe.display(),
                    crate::operator_io_reason(&e)
                )),
            }
        }
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(anyhow::anyhow!(
            "cannot write {}: {}",
            dir.display(),
            crate::operator_io_reason(&e)
        )),
    }
}

/// Unlink only the members this commit folded. Does not list the directory
/// at call time, and does not `remove_dir`: a member minted after the fold
/// stays reachable, and `remove_dir` is the `read_dir` ENOENT path (S1/S2).
/// `NotFound` means the member is already gone. Any other host error is
/// the unlink not landing.
pub fn clear(folded: &[PathBuf]) -> Result<()> {
    for p in folded {
        match fs::remove_file(p) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => {
                return Err(anyhow::anyhow!(
                    "cannot write {}: {}",
                    p.display(),
                    crate::operator_io_reason(&e)
                ))
            }
        }
    }
    Ok(())
}
