use crate::value::{CaidVersion, ComboVal, Commit, ContentHash, EffectTag, HashAlgorithm, Value};
use crate::StandardRootSet;
use anyhow::Result;
use serde::Serialize;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

fn cannot_read(what: impl std::fmt::Display, err: &io::Error) -> anyhow::Error {
    anyhow::anyhow!("cannot read {what}: {}", crate::operator_io_reason(err))
}

fn cannot_write(what: impl std::fmt::Display, err: &io::Error) -> anyhow::Error {
    anyhow::anyhow!("cannot write {what}: {}", crate::operator_io_reason(err))
}

/// Read a store file. Absence keeps its existing sentence; any other host
/// error is named by the engine, never by errno.
fn read_named_file(path: &Path, named: &str, absent: &str) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(s),
        Err(e) if e.kind() == io::ErrorKind::NotFound => anyhow::bail!("{absent}"),
        Err(e) => Err(cannot_read(named, &e)),
    }
}

/// Write `contents` so a concurrent reader never sees a truncated (or briefly
/// absent) target. Same-directory temp + `fsync` + `rename`. The temp is
/// removed on any failure; success leaves no sidecar under the parent.
///
/// Atomicity of `rename` holds only within one filesystem — the temp is
/// created in the target's parent for that reason (atomic_writes arc).
pub fn atomic_write(path: &Path, contents: impl AsRef<[u8]>) -> Result<()> {
    let contents = contents.as_ref();
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| cannot_write(parent.display(), &e))?;

    // Prefix avoids the letters "tmp" so a leaked file cannot pass for an
    // object shard name under P1's leftover scan — and leading-dot keeps it
    // out of casual directory listings.
    let mut tmp = tempfile::Builder::new()
        .prefix(".partial-")
        .tempfile_in(parent)
        .map_err(|e| cannot_write(parent.display(), &e))?;
    tmp.write_all(contents)
        .map_err(|e| cannot_write(path.display(), &e))?;
    tmp.as_file()
        .sync_all()
        .map_err(|e| cannot_write(path.display(), &e))?;

    // persist = rename over the target; on failure the TempPath still deletes
    // the temp when dropped, so nothing is left for a directory walk to find.
    tmp.persist(path)
        .map_err(|e| cannot_write(path.display(), &e.error))?;
    Ok(())
}

/// Distinct CAS read outcomes (SPEC_08 / REAL_03 §8; cas_integrity arc).
/// Callers must not collapse these into one "not found" string.
#[derive(Debug, Clone)]
pub enum StoreReadError {
    /// No object at the digest-keyed path.
    NotFound { requested: ContentHash },
    /// Object present and decoded, but recomputed address ≠ requested
    /// (`#caid_mismatch` — the bytes are lying).
    CaidMismatch {
        requested: ContentHash,
        recomputed: ContentHash,
    },
    /// Object present but cannot be deserialized; integrity unknown
    /// (`#object_undecodable`).
    ObjectUndecodable {
        requested: ContentHash,
        detail: String,
    },
    /// Object is held, but its format-3 standard root is not shipped by this
    /// engine, so it cannot be opened.
    StandardRootUnavailable {
        requested: ContentHash,
        standard_digest: String,
    },
    /// The digest path could not be read. Distinct from [`Self::NotFound`]:
    /// an unreadable store is not an absent object (REAL_03 §6.6). `reason`
    /// is [`crate::operator_io_reason`], never host Display.
    Unreadable {
        requested: ContentHash,
        reason: &'static str,
    },
}

impl std::fmt::Display for StoreReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreReadError::NotFound { requested } => {
                write!(f, "CAID not found in local store: {requested}")
            }
            StoreReadError::CaidMismatch {
                requested,
                recomputed,
            } => write!(
                f,
                "#caid_mismatch: object at digest path is corrupt (integrity failure); \
                 requested {}, recomputed {recomputed}",
                hex::encode(&requested.digest)
            ),
            StoreReadError::ObjectUndecodable { requested, detail } => write!(
                f,
                "#object_undecodable: object present for {requested} but cannot be decoded \
                 (integrity unknown): {detail}"
            ),
            StoreReadError::StandardRootUnavailable {
                requested,
                standard_digest,
            } => write!(
                f,
                "refusing root: standard root digest {standard_digest} is unavailable for {requested}"
            ),
            StoreReadError::Unreadable { requested, reason } => {
                write!(f, "cannot read object {requested}: {reason}")
            }
        }
    }
}

impl std::error::Error for StoreReadError {}

/// Full v2 CAID match for values (digest + lattice_sketch + masa_ref).
/// v1 requests compare digest only (REAL_03 §9.2 digest-only door).
/// Shared by local store reads and peer-fetch (REAL_03 §6.6) — one comparator.
pub fn value_address_matches(requested: &ContentHash, recomputed: &ContentHash) -> bool {
    if requested.digest != recomputed.digest {
        return false;
    }
    match requested.version {
        CaidVersion::V1 => true,
        CaidVersion::V2 => {
            recomputed.version == CaidVersion::V2
                && requested.masa_ref == recomputed.masa_ref
                && requested.lattice_sketch == recomputed.lattice_sketch
        }
    }
}

/// A stored address matches the current encoding, or, if that misses, the
/// frozen v0.84.0 encoding (Q-083 / D106). A store declaring encoding ≤5
/// writes the frozen encoding; encoding=6 writes the current one.
pub fn value_matches_stored_address(requested: &ContentHash, value: &Value) -> bool {
    if value_address_matches(requested, &value.content_hash()) {
        return true;
    }
    let inline = crate::bn_serial::with_frames_inline(|| value.content_hash());
    if value_address_matches(requested, &inline) {
        return true;
    }
    let hidden = crate::bn_serial::with_hidden_facets_as_local(|| value.content_hash());
    if value_address_matches(requested, &hidden) {
        return true;
    }
    let legacy = crate::bn_serial::with_legacy_identity(|| value.content_hash());
    value_address_matches(requested, &legacy)
}

/// P2a' (store form, 甲): a value read back, its markers made frames.
fn frames_from_paths_of(v: Value) -> Value {
    match v {
        Value::Combo(mut c) => {
            crate::value::frames_from_paths(&mut c);
            Value::Combo(c)
        }
        other => other,
    }
}

fn reject_unless_stored_address(requested: &ContentHash, value: &Value) -> Result<()> {
    if value_matches_stored_address(requested, value) {
        Ok(())
    } else {
        Err(StoreReadError::CaidMismatch {
            requested: requested.clone(),
            recomputed: value.content_hash(),
        }
        .into())
    }
}

/// An object that verified only under the frozen encoding still carries that
/// epoch's branch names. Re-key them to the epoch now in force. An object
/// that matches the encoding already in force is left alone, so a write that
/// is itself inside `with_legacy_identity` does not rename epoch-1 bytes.
fn adopt_stored_epoch(hash: &ContentHash, value: Value) -> Value {
    if value_address_matches(hash, &value.content_hash()) {
        value
    } else {
        crate::dispatch::rekey_identity_names(value)
    }
}

fn is_caid_mismatch(err: &anyhow::Error) -> bool {
    matches!(
        err.downcast_ref::<StoreReadError>(),
        Some(StoreReadError::CaidMismatch { .. })
    )
}

fn commit_address_matches(requested: &ContentHash, recomputed: &ContentHash) -> bool {
    // Same rule as a value (REAL_03 §6.6). A v2 commit address is the value
    // address: digest, lattice_sketch and masa_ref all have to match. A v1
    // request, including a 64-hex note, compares the digest only.
    value_address_matches(requested, recomputed)
}

/// The `.oo/` layout and the CAS encoding are independent declarations.
/// Legacy stores used one bare number for both; new stores name each axis.
///
/// `STORE_LAYOUT_VERSION` is what this engine writes. Layouts in
/// `STORE_LAYOUT_MIGRATABLE_FROM` are the previous split-axis form this
/// engine once wrote: still openable, and the source `oo migrate` advances.
/// A `layout=N` in neither set is a declaration from an engine we are not
/// — including every future N (`layout=10`, `layout=99`). The past is a
/// closed list, not "any value other than current".
pub const STORE_LAYOUT_VERSION: u32 = 9;
pub const OBJECT_ENCODING_VERSION: u32 = 12;
/// Q-185 (store form): a committed field has one stored form (path frames,
/// pending spreads, members as a commit writes them). A store declaring an
/// earlier encoding was written in the forms this engine no longer reads:
/// it is refused by name, not migrated.
pub const STORE_FORM_ENCODING: u32 = 12;
/// D112: the first encoding that carries a root's spread rows.
pub const SPREAD_ROW_ENCODING: u32 = 7;
/// D114: the first encoding whose documents write a closure frame once.
pub const SHARED_FRAME_ENCODING: u32 = 8;
/// D115: hidden type and hidden logic keys take identity axes 7 and 8.
/// A store declaring less receives the v0.99.0 rule (axis 6, prefixed name).
pub const HIDDEN_FACET_ENCODING: u32 = 9;
/// D116: a complement value (`!0`, `@int & !0`). A store declaring less
/// has no form for one and refuses it by name.
pub const COMPLEMENT_ENCODING: u32 = 10;
/// D126: a thunk's closure frame enters its identity by digest. A store
/// declaring less receives the v0.118.0 rule (each frame written in full).
pub const FRAME_DIGEST_ENCODING: u32 = 11;
/// First layout whose new commits are addressed as the n/ value (D74).
const VALUE_COMMIT_LAYOUT: u32 = 6;
/// First layout whose `refine --sign` signs the whole commit (D76).
/// Not `STORE_LAYOUT_VERSION`: layout=7 still signs after layout=8 exists.
const SIGN_COMMIT_LAYOUT: u32 = 7;
/// First layout whose savepoints record the point they stood on (D80).
const POINT_LAYOUT: u32 = 8;
/// First layout whose one-shot observations write an observation
/// savepoint (D91). `layout=8` still answers and does not write one.
const OBSERVATION_LAYOUT: u32 = 9;
/// Split-axis layouts this engine has written. Not a range: `layout=1`
/// was never a form (that era was a bare number), and a future `layout=10`
/// must not slip through while current is 9.
/// `layout=5` still receives legacy commits. `layout=6` addresses commits
/// as values and still receives the old source/target signature (D76).
/// `layout=7` signs the whole commit and still writes a savepoint with no
/// point (D80). `layout=8` records that point and does not record an
/// observation savepoint (D91).
const STORE_LAYOUT_MIGRATABLE_FROM: &[u32] = &[2, 3, 4, 5, 6, 7, 8];
const MIN_READABLE_STORE_FORMAT_VERSION: u32 = 1;

fn split_layout_number(declaration: &str) -> Option<u32> {
    declaration.strip_prefix("layout=")?.parse().ok()
}

fn split_layout_is_known(n: u32) -> bool {
    n == STORE_LAYOUT_VERSION || STORE_LAYOUT_MIGRATABLE_FROM.contains(&n)
}

/// Trimmed `.oo/format` body. A missing file is the same refusal as open.
pub fn read_layout_declaration(base_dir: &Path) -> Result<String> {
    let raw = read_named_file(
        &base_dir.join(".oo").join("format"),
        "`.oo/format`",
        "cannot determine this store's layout: `.oo/format` is absent; refusing to open",
    )?;
    Ok(raw.trim().to_string())
}

/// True only for the layout this engine writes. Migratable past layouts
/// (`layout=2`, `layout=3`, `layout=4`) are known and openable, but they are
/// not current — S9 uses this so a marked commit cannot land on them, and
/// Q-040 so a discharged injection (the `effect_tags` frame) cannot land
/// on them either.
pub fn layout_declaration_is_current(declaration: &str) -> bool {
    declaration == format!("layout={STORE_LAYOUT_VERSION}")
}

/// Layouts that already carry the fields introduced at layout 5
/// (`effect_tags`, `reported_bottoms`). Not "whatever this engine writes":
/// a layout=5 store keeps those fields and keeps the legacy commit address.
pub fn layout_has_layout5_frames(declaration: &str) -> bool {
    split_layout_number(declaration).is_some_and(|n| n >= 5 && split_layout_is_known(n))
}

/// New commits in this store are addressed as the n/ value on disk.
pub fn layout_addresses_commits_as_values(declaration: &str) -> bool {
    split_layout_number(declaration)
        .is_some_and(|n| n >= VALUE_COMMIT_LAYOUT && split_layout_is_known(n))
}

/// `refine --sign` in this store signs the whole commit (D76). Older
/// declarations keep the source/target signature until an explicit migrate.
pub fn layout_signs_the_commit(declaration: &str) -> bool {
    split_layout_number(declaration)
        .is_some_and(|n| n >= SIGN_COMMIT_LAYOUT && split_layout_is_known(n))
}

/// Savepoints in this store record the commit they stood on (D80). Older
/// declarations keep the old form until an explicit migrate.
pub fn layout_records_the_point(declaration: &str) -> bool {
    split_layout_number(declaration)
        .is_some_and(|n| n >= POINT_LAYOUT && split_layout_is_known(n))
}

/// One-shot observations in this store write an observation savepoint
/// (D91). Older declarations answer and leave the directory alone.
pub fn layout_records_observations(declaration: &str) -> bool {
    split_layout_number(declaration)
        .is_some_and(|n| n >= OBSERVATION_LAYOUT && split_layout_is_known(n))
}

/// Encoding `migrate_layout` writes for a store that currently declares
/// `declared`. Encoding 4 and above is brought up to this engine's encoding;
/// an older encoding is left as declared. One formula for the write and for
/// "both declarations are already what this engine would write".
pub fn encoding_after_migration(declared: u32) -> u32 {
    if declared >= 4 {
        OBJECT_ENCODING_VERSION
    } else {
        declared
    }
}

/// Layouts that already declare the Q-016a injection frame (`id`,
/// `pin_coords`, `absorbs`). Pin intent is expressible there; `effect_tags`
/// is not. Not `layout_declaration_is_current`: after this engine writes
/// `layout=5`, a `layout=4` store must still accept `--pin`.
pub fn layout_writes_pin_frame(declaration: &str) -> bool {
    match split_layout_number(declaration) {
        Some(n) if split_layout_is_known(n) => n >= 4,
        _ => false,
    }
}

pub struct ObjectStore {
    root: PathBuf,
    encoding: u32,
    /// Layout 6 and later. Selects `put_commit`'s address, not `get_commit`'s:
    /// a read uses the version on the address it was given.
    value_commits: bool,
    /// Layout 7 and later. `refine --sign` signs the commit, not only its
    /// sources and targets.
    sign_commits: bool,
}

fn ensure_supported_encoding(v: u32) -> Result<()> {
    if (MIN_READABLE_STORE_FORMAT_VERSION..=OBJECT_ENCODING_VERSION).contains(&v) {
        Ok(())
    } else {
        anyhow::bail!(
            "object encoding version {v} is not supported by this engine \
             (understands encoding {MIN_READABLE_STORE_FORMAT_VERSION} through {OBJECT_ENCODING_VERSION}); refusing to open"
        )
    }
}

/// A directory already holds a universe (D82). An unreadable `.oo` counts
/// as present: a permission error is not absence, and a caller must not
/// replace it with an empty store.
pub fn durable_store_present(base_dir: &Path) -> bool {
    match universe_content(base_dir) {
        Ok(present) => present,
        Err(_) => true,
    }
}

/// Universe content under `.oo/`, not node settings. Witnesses: the layout
/// declaration (`format`), `HEAD`, `staged`, `effect_pending`,
/// `pin_pending`, `abandoned`, or any file under `objects/`, `injections/`,
/// or `savepoints/`. `objects.format` is written before `format` and is not
/// a witness: a concurrent creator must still be creating, and a reader
/// who requires `format` never sees the layout line without its pair.
/// `discovery.n`, `peers/`, and `architects.json` are node settings and are
/// not witnesses. An empty `.oo/` is not a universe. `NotFound` is absence.
/// Any other IO error is unreadable, not absence.
pub fn universe_content(base_dir: &Path) -> Result<bool> {
    let oo = base_dir.join(".oo");
    match oo.try_exists() {
        Ok(false) => return Ok(false),
        Err(e) => return Err(cannot_read(".oo", &e)),
        Ok(true) => {}
    }
    for name in [
        "format",
        "HEAD",
        "staged",
        "effect_pending",
        "pin_pending",
        "abandoned",
    ] {
        match oo.join(name).try_exists() {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(e) => return Err(cannot_read(format!(".oo/{name}"), &e)),
        }
    }
    for name in ["objects", "injections", "savepoints"] {
        if directory_holds_a_file(&oo.join(name))? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn directory_holds_a_file(path: &Path) -> Result<bool> {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(cannot_read(path.display(), &e)),
    };
    for entry in entries {
        let entry = entry.map_err(|e| cannot_read(path.display(), &e))?;
        let kind = entry.file_type().map_err(|e| cannot_read(path.display(), &e))?;
        if kind.is_file() {
            return Ok(true);
        }
        if kind.is_dir() && directory_holds_a_file(&entry.path())? {
            return Ok(true);
        }
    }
    Ok(false)
}

impl ObjectStore {
    pub fn encoding_version(&self) -> u32 {
        self.encoding
    }

    fn declared_encoding(base_dir: &Path) -> Result<u32> {
        let oo = base_dir.join(".oo");
        let raw = read_named_file(
            &oo.join("format"),
            "`.oo/format`",
            "cannot determine this store's layout: `.oo/format` is absent; refusing to open",
        )?;
        let declaration = raw.trim();
        if let Some(n) = split_layout_number(declaration) {
            if !split_layout_is_known(n) {
                anyhow::bail!("store layout declaration {declaration:?} is not supported")
            }
            let objects = read_named_file(
                &oo.join("objects.format"),
                "`.oo/objects.format`",
                "cannot determine this store's object encoding: `.oo/objects.format` is absent; refusing to open",
            )?;
            objects.trim().strip_prefix("encoding=").and_then(|v| v.parse::<u32>().ok()).ok_or_else(|| {
                anyhow::anyhow!("object encoding declaration {:?} is not supported", objects.trim())
            })
        } else if let Ok(v) = declaration.parse::<u32>() {
            Ok(v)
        } else {
            anyhow::bail!("store layout declaration {declaration:?} is not supported")
        }
    }

    /// Verify declarations without writing them. An absent declaration carries
    /// no trustworthy information about a store the engine did not create.
    pub fn ensure_format(base_dir: &Path) -> Result<()> {
        let oo = base_dir.join(".oo");
        if !oo.exists() {
            return Ok(());
        }
        let layout = oo.join("format");
        let raw = read_named_file(
            &layout,
            "`.oo/format`",
            "cannot determine this store's layout: `.oo/format` is absent; refusing to open",
        )?;
        let declaration = raw.trim();
        if let Some(n) = split_layout_number(declaration) {
            if !split_layout_is_known(n) {
                anyhow::bail!("store layout declaration {declaration:?} is not supported; refusing to open");
            }
            let objects = read_named_file(
                &oo.join("objects.format"),
                "`.oo/objects.format`",
                "cannot determine this store's object encoding: `.oo/objects.format` is absent; refusing to open",
            )?;
            let Some(v) = objects.trim().strip_prefix("encoding=").and_then(|v| v.parse::<u32>().ok()) else {
                anyhow::bail!("object encoding declaration {:?} is not supported; refusing to open", objects.trim());
            };
            ensure_supported_encoding(v)?;
        } else if let Ok(v) = declaration.parse::<u32>() {
            // Legacy conflated declaration: layout 1, encoding N. Reading it
            // is compatible and intentionally non-mutating.
            ensure_supported_encoding(v)?;
        } else {
            anyhow::bail!("store layout declaration {declaration:?} is not supported; refusing to open");
        }
        Ok(())
    }

    pub fn init(base_dir: &Path) -> Result<Self> {
        let oo = base_dir.join(".oo");
        // Creating a universe is this function. Callers that only read must
        // not reach the `new_store` arm. Node settings are not witnesses.
        // Proposals, objects, or `format` without a readable pair are an
        // existing universe: `ensure_format` refuses a missing `format` and
        // writes nothing (D82, REAL_02 §5.1.1). `objects.format` alone is
        // not that witness; it is written first.
        //
        // Land `objects.format` first so any observer that sees `format`
        // already sees a complete split-axis pair. Do not retry.
        let new_store = match universe_content(base_dir)? {
            true => false,
            false => true,
        };
        if new_store {
            fs::create_dir_all(&oo).map_err(|e| cannot_write(oo.display(), &e))?;
            atomic_write(
                &oo.join("objects.format"),
                format!("encoding={OBJECT_ENCODING_VERSION}\n"),
            )?;
            atomic_write(
                &oo.join("format"),
                format!("layout={STORE_LAYOUT_VERSION}\n"),
            )?;
        } else {
            Self::ensure_format(base_dir)?;
        }
        let encoding = if new_store {
            OBJECT_ENCODING_VERSION
        } else {
            Self::declared_encoding(base_dir)?
        };
        let (value_commits, sign_commits) = if new_store {
            (true, true)
        } else {
            let d = read_layout_declaration(base_dir).unwrap_or_default();
            (
                layout_addresses_commits_as_values(&d),
                layout_signs_the_commit(&d),
            )
        };
        let root = oo.join("objects");
        if !root.exists() {
            fs::create_dir_all(&root).map_err(|e| cannot_write(root.display(), &e))?;
        }
        Ok(Self {
            root,
            encoding,
            value_commits,
            sign_commits,
        })
    }

    pub fn signs_the_commit(&self) -> bool {
        self.sign_commits
    }

    /// Digest path for an object (sha256/ab/cdef…).
    pub fn digest_path(&self, digest_hex: &str) -> PathBuf {
        let algo_dir = "sha256";
        self.root
            .join(algo_dir)
            .join(&digest_hex[0..2])
            .join(&digest_hex[2..])
    }

    pub fn object_exists_digest(&self, digest_hex: &str) -> bool {
        if digest_hex.len() < 4 {
            return false;
        }
        // `Path::exists` collapses EACCES to false, so GC would walk an
        // unreadable object as absent (REAL_03 §6.6). Err → treat as
        // present and let the reader name the failure.
        match self.digest_path(digest_hex).try_exists() {
            Ok(b) => b,
            Err(_) => true,
        }
    }

    /// List every object digest (64 hex) under the store.
    pub fn list_digests(&self) -> Result<Vec<(String, u64)>> {
        let mut out = Vec::new();
        let sha = self.root.join("sha256");
        let entries = match fs::read_dir(&sha) {
            Ok(rd) => rd,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(cannot_read("store objects", &e)),
        };
        for a in entries {
            let a = a.map_err(|e| cannot_read("store objects", &e))?;
            if !a.path().is_dir() {
                continue;
            }
            let pre = a.file_name().to_string_lossy().to_string();
            let nested = fs::read_dir(a.path()).map_err(|e| cannot_read("store objects", &e))?;
            for b in nested {
                let b = b.map_err(|e| cannot_read("store objects", &e))?;
                if !b.path().is_file() {
                    continue;
                }
                let rest = b.file_name().to_string_lossy().to_string();
                let len = b.metadata().map_err(|e| cannot_read("store objects", &e))?.len();
                out.push((format!("{pre}{rest}"), len));
            }
        }
        Ok(out)
    }

    pub fn remove_digest(&self, digest_hex: &str) -> Result<()> {
        let p = self.digest_path(digest_hex);
        if p.exists() {
            fs::remove_file(&p).map_err(|e| cannot_write(p.display(), &e))?;
        }
        // Empty two-hex-digit directory.
        if let Some(parent) = p.parent() {
            if parent.exists() {
                let mut rd = fs::read_dir(parent).map_err(|e| cannot_read(parent.display(), &e))?;
                if rd.next().is_none() {
                    let _ = fs::remove_dir(parent);
                }
            }
        }
        Ok(())
    }

    pub fn read_raw_digest(&self, digest_hex: &str) -> Result<Vec<u8>> {
        let p = self.digest_path(digest_hex);
        match fs::read(&p) {
            Ok(b) => Ok(b),
            Err(e) if e.kind() == io::ErrorKind::NotFound => anyhow::bail!("not found"),
            Err(e) => Err(cannot_read("store object", &e)),
        }
    }

    pub fn put_value(&self, value: &Value) -> Result<ContentHash> {
        self.refuse_before_store_form()?;
        // REAL_02 §5.1.1: a store declaring encoding ≤5 receives epoch-1 bytes,
        // including the names written into the value.
        if self.encoding <= 5 && !crate::bn_serial::identity_is_legacy() {
            return crate::bn_serial::with_legacy_identity(|| {
                self.put_value(&crate::dispatch::rekey_identity_names(value.clone()))
            });
        }
        if self.encoding < HIDDEN_FACET_ENCODING && !crate::bn_serial::hidden_facets_as_local() {
            return crate::bn_serial::with_hidden_facets_as_local(|| self.put_value(value));
        }
        if self.encoding < FRAME_DIGEST_ENCODING && !crate::bn_serial::frames_inline() {
            return crate::bn_serial::with_frames_inline(|| self.put_value(value));
        }
        self.refuse_complement(value)?;
        let durable = if self.encoding < 4 {
            value.for_legacy_cas_storage()
        } else {
            value.for_cas_storage()
        };
        let hash = durable.content_hash();
        self.refuse_collision(&hash, &durable)?;
        let content = self.encode_cas_value(&durable)?;
        self.write_object(&hash, content)?;
        Ok(hash)
    }

    /// Persist a universe root. The standard-library axis is engine-owned and
    /// immutable for one engine build, so history names that table by content
    /// digest rather than copying its body into every root.
    pub fn put_root(&self, root: &ComboVal, standard: &ComboVal) -> Result<ContentHash> {
        self.refuse_before_store_form()?;
        if self.encoding <= 5 && !crate::bn_serial::identity_is_legacy() {
            return crate::bn_serial::with_legacy_identity(|| {
                let Value::Combo(r) =
                    crate::dispatch::rekey_identity_names(Value::Combo(root.clone()))
                else {
                    unreachable!()
                };
                self.put_root(&r, standard)
            });
        }
        if self.encoding < HIDDEN_FACET_ENCODING && !crate::bn_serial::hidden_facets_as_local() {
            return crate::bn_serial::with_hidden_facets_as_local(|| self.put_root(root, standard));
        }
        if self.encoding < FRAME_DIGEST_ENCODING && !crate::bn_serial::frames_inline() {
            return crate::bn_serial::with_frames_inline(|| self.put_root(root, standard));
        }
        self.refuse_complement(&Value::Combo(root.clone()))?;
        if self.encoding < 4 {
            // O73 ② is about pre-sentinel stores, not "encoding < 4". The
            // read path already tells them apart with `has_standard`
            // (`encoding < 4 && has_standard` at get_root). On write the
            // incoming root does not yet carry the sentinel — that is what
            // `project_standard_root` adds — so the matching question is
            // whether the standard table itself is blank.
            // `standard_for_root` returns `ComboVal::default()` for
            // formats 1/2; projecting that blank table named `47dc540c…`
            // and never stored it. Encoding 3 is sentinel form (O63): the
            // table is there, roots name it by digest, address is the
            // hydrated body.
            if standard_table_is_blank(standard) {
                let value = Value::Combo(root.clone());
                let durable = value.for_legacy_cas_storage();
                let hash = durable.content_hash();
                self.refuse_collision(&hash, &durable)?;
                self.write_object(&hash, encode_readable_cas_json(&durable)?)?;
                return Ok(hash);
            }
            let mut logical_root = root.clone();
            hydrate_standard_root(&mut logical_root, standard);
            let value = Value::Combo(logical_root);
            let hash = value.content_hash();
            let mut durable = value.for_legacy_cas_storage();
            let Value::Combo(ref mut durable_root) = durable else { unreachable!() };
            project_standard_root(durable_root, standard);
            self.refuse_collision(&hash, &durable)?;
            self.write_object(&hash, encode_readable_cas_json(&durable)?)?;
            return Ok(hash);
        }
        // The named table is a first-class CAS object.  Its digest is the
        // sentinel's dependency and it must be fetchable on a fresh store.
        let standard = Value::Combo(standard.clone()).for_cas_storage();
        let standard_hash = standard.content_hash();
        // A table is a real CAS Combo, stored without the root Value envelope.
        // `get_value` accepts this representation under the same CAID.
        let Value::Combo(standard_combo) = &standard else { unreachable!() };
        if self.encoding >= 5 {
            self.refuse_collision(&standard_hash, &standard)?;
            self.write_object(&standard_hash, self.encode_cas_value(&standard)?)?;
        } else {
            let raw_combo = canonical_cas_json(standard_combo)?;
            let packed = format!("standard-root:{}", hex::encode(raw_combo));
            self.write_object(&standard_hash, canonical_cas_json(&packed)?)?;
        }

        let value = Value::Combo(root.clone());
        let mut durable = value.for_cas_storage();
        let Value::Combo(ref mut durable_root) = durable else { unreachable!() };
        project_standard_root(durable_root, match &standard { Value::Combo(root) => root, _ => unreachable!() });
        let hash = durable.content_hash();
        self.refuse_collision(&hash, &durable)?;
        let content = self.encode_readable_cas_value(&durable)?;
        self.write_object(&hash, content)?;
        Ok(hash)
    }

    /// Decode a universe root and resolve its format-3 standard-library
    /// dependency against this engine's table. A digest mismatch is a refusal,
    /// not a best-effort substitution with today's builtins.
    pub fn get_root(&self, hash: &ContentHash, standards: &StandardRootSet) -> Result<ComboVal> {
        let content = self.read_object_raw(hash)?;
        let value: Value = self.decode_cas_value(&content).map_err(|e| StoreReadError::ObjectUndecodable {
            requested: hash.clone(), detail: e.to_string(),
        })?;
        let has_standard = match &value {
            Value::Combo(root) => root.system.contains_key(SYSTEM_DIGEST_KEY),
            _ => anyhow::bail!("Invalid root"),
        };
        // Formats 1 and 2 stored their roots self-contained. Only a format-3
        // root carries the digest sentinel that authorises engine-owned table
        // hydration (and therefore standard-root validation).
        if has_standard {
            let Value::Combo(root) = &value else { unreachable!() };
            resolve_standard_root(root, standards, hash)?;
        }
        if self.encoding < 4 && has_standard {
            let mut hydrated = value.clone();
            let Value::Combo(ref mut hydrated_root) = hydrated else { unreachable!() };
            let standard = resolve_standard_root(hydrated_root, standards, hash)?.clone();
            // Encoding 3's logical value had every nested system table
            // hydrated before its address was computed.  Restoring only the
            // top-level standard coordinates is not the historical rule.
            hydrate_system_table(hydrated_root, standards, hash)?;
            hydrate_standard_root(hydrated_root, &standard);
            reject_unless_stored_address(hash, &hydrated)?;
            let Value::Combo(mut root) = adopt_stored_epoch(hash, hydrated) else { unreachable!() };
            crate::value::frames_from_paths(&mut root);
            return Ok(root);
        }
        reject_unless_stored_address(hash, &value)?;
        let Value::Combo(mut root) = adopt_stored_epoch(hash, value) else { unreachable!() };
        // P2a' (store form, 甲): after the address check, markers become frames.
        crate::value::frames_from_paths(&mut root);
        Ok(root)
    }

    pub fn get_value(&self, hash: &ContentHash) -> Result<Value> {
        let content = self.read_object_raw(hash)?;
        let mut value: Value = self.decode_cas_value(&content).map_err(|e| {
            StoreReadError::ObjectUndecodable {
                requested: hash.clone(),
                detail: e.to_string(),
            }
        })?;
        if let Value::Combo(root) = &mut value {
            if root.system.contains_key(SYSTEM_DIGEST_KEY) {
                // All ordinary readers use one decoder. A format-3 root has
                // no valid standalone Value interpretation: resolve it before
                // judging its address, rather than making every caller guess.
                let engine = crate::Ouroboros::new_in_memory();
                resolve_standard_root(root, &engine.standard_roots, hash)?;
            }
        }
        if self.encoding < 4 {
            if let Value::Combo(root) = &mut value {
                if root.system.contains_key(SYSTEM_DIGEST_KEY) {
                    let engine = crate::Ouroboros::new_in_memory();
                    let standard =
                        resolve_standard_root(root, &engine.standard_roots, hash)?.clone();
                    hydrate_system_table(root, &engine.standard_roots, hash)?;
                    hydrate_standard_root(root, &standard);
                    reject_unless_stored_address(hash, &value)?;
                    return Ok(frames_from_paths_of(adopt_stored_epoch(hash, value)));
                }
            }
        }
        reject_unless_stored_address(hash, &value)?;
        Ok(frames_from_paths_of(adopt_stored_epoch(hash, value)))
    }

    /// Read the root's declared standard-library dependency without resolving
    /// it. Used by `oo status` so availability is observable before a load.
    pub fn root_standard_digest(&self, hash: &ContentHash) -> Result<Option<String>> {
        let content = self.read_object_raw(hash)?;
        let value: Value = self.decode_cas_value(&content).map_err(|e| StoreReadError::ObjectUndecodable {
            requested: hash.clone(), detail: e.to_string(),
        })?;
        let Value::Combo(root) = value else { anyhow::bail!("Invalid root") };
        Ok(match root.system.get(SYSTEM_DIGEST_KEY) {
            Some(Value::Atom(nlang_parser::ast::AtomKind::Str(digest), _, _)) => Some(digest.clone()),
            _ => None,
        })
    }

    pub fn put_commit(&self, commit: &Commit) -> Result<ContentHash> {
        if self.encoding <= 5 && !crate::bn_serial::identity_is_legacy() {
            return crate::bn_serial::with_legacy_identity(|| self.put_commit(commit));
        }
        if self.encoding < HIDDEN_FACET_ENCODING && !crate::bn_serial::hidden_facets_as_local() {
            return crate::bn_serial::with_hidden_facets_as_local(|| self.put_commit(commit));
        }
        if self.encoding < FRAME_DIGEST_ENCODING && !crate::bn_serial::frames_inline() {
            return crate::bn_serial::with_frames_inline(|| self.put_commit(commit));
        }
        let content;
        let hash;
        if self.encoding >= 5 {
            let body = crate::store_codec::commit_body(commit);
            hash = if self.value_commits {
                crate::store_codec::commit_body_address(&body)?
            } else {
                commit.content_hash()
            };
            content = format!("{} commit\n{body}", crate::store_codec::FRAME);
        } else {
            hash = commit.content_hash();
            content = canonical_cas_json(commit)?;
        };
        self.write_object(&hash, content)?;
        Ok(hash)
    }

    pub fn get_commit(&self, hash: &ContentHash) -> Result<Commit> {
        let content = self.read_object_raw(hash)?;
        let commit: Commit = if crate::store_codec::is_framed(&content) {
            crate::store_codec::decode_commit(&content).map_err(|e| StoreReadError::ObjectUndecodable {
                requested: hash.clone(),
                detail: e.to_string(),
            })?
        } else {
            serde_json::from_str(&content).map_err(|e| StoreReadError::ObjectUndecodable {
                requested: hash.clone(),
                detail: e.to_string(),
            })?
        };
        // JSON commits are the pre-frame era. They are never value-addressed,
        // even if a pointer copied a v2 wrapper onto their digest. Digest
        // only: a v1 algorithm has no sketch or masa to compare.
        if !crate::store_codec::is_framed(&content) {
            let legacy = commit.content_hash();
            if legacy.digest != hash.digest {
                return Err(StoreReadError::CaidMismatch {
                    requested: hash.clone(),
                    recomputed: legacy,
                }
                .into());
            }
            return Ok(commit);
        }
        match hash.version {
            CaidVersion::V1 => {
                let recomputed = commit.content_hash();
                if !commit_address_matches(hash, &recomputed) {
                    return Err(StoreReadError::CaidMismatch {
                        requested: hash.clone(),
                        recomputed,
                    }
                    .into());
                }
            }
            CaidVersion::V2 => {
                let body = content.split_once('\n').map(|(_, b)| b).unwrap_or(&content);
                let value = crate::store_codec::commit_body_as_value(body).map_err(|e| {
                    StoreReadError::ObjectUndecodable {
                        requested: hash.clone(),
                        detail: e.to_string(),
                    }
                })?;
                reject_unless_stored_address(hash, &value)?;
            }
        }
        Ok(commit)
    }

    /// Open a commit named by `hash`. A bare v1 built from 64 hex (the ○
    /// `ancestor:` / `commit:` notes) does not say which algorithm produced
    /// the digest. The legacy algorithm is tried first: if it matches, the
    /// commit is legacy and fields outside that address stay unattested.
    /// Only when it does not match, and the value address of the stored
    /// body has the same digest, is the commit the layout-6 value.
    pub fn open_commit(&self, hash: &ContentHash) -> Result<(ContentHash, Commit)> {
        match self.get_commit(hash) {
            Ok(commit) => Ok((hash.clone(), commit)),
            Err(err) if hash.version == CaidVersion::V1 && is_caid_mismatch(&err) => {
                let content = self.read_object_raw(hash)?;
                let body = content.split_once('\n').map(|(_, b)| b).unwrap_or(&content);
                let Ok(value) = crate::store_codec::commit_body_as_value(body) else {
                    return Err(err);
                };
                let current = value.content_hash();
                let addr = if current.digest == hash.digest {
                    current
                } else {
                    let legacy = crate::bn_serial::with_legacy_identity(|| value.content_hash());
                    if legacy.digest != hash.digest {
                        return Err(err);
                    }
                    legacy
                };
                let commit = self.get_commit(&addr)?;
                Ok((addr, commit))
            }
            Err(err) => Err(err),
        }
    }

    pub fn get_head(&self, base_dir: &Path) -> Result<Option<ContentHash>> {
        let head_path = base_dir.join(".oo").join("HEAD");
        let s = match fs::read_to_string(&head_path) {
            Ok(s) => s,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(cannot_read(".oo/HEAD", &e)),
        };
        ContentHash::parse(&s.trim())
            .map(Some)
            .map_err(|e| anyhow::anyhow!("{:?}", e))
    }

    pub fn set_head(&self, base_dir: &Path, hash: &ContentHash) -> Result<()> {
        let oo_dir = base_dir.join(".oo");
        if !oo_dir.exists() {
            fs::create_dir_all(&oo_dir).map_err(|e| cannot_write(oo_dir.display(), &e))?;
        }
        let head_path = oo_dir.join("HEAD");
        atomic_write(&head_path, hash.to_string())?;
        Ok(())
    }

    // O42 R-1: get_horizon_salt removed — clock salt is forbidden in blur CAID.

    /// D116: below encoding 10 a complement has no form. Refused by name
    /// before anything is written; the way out is the explicit migrate.
    /// Q-185: this engine writes a committed field in one stored form, which a
    /// store declaring less than encoding 12 has no form for. Reading it is
    /// as before; writing into it is refused by name.
    pub fn refuse_before_store_form(&self) -> Result<()> {
        if self.encoding >= STORE_FORM_ENCODING {
            return Ok(());
        }
        if encoding_after_migration(self.encoding) >= STORE_FORM_ENCODING {
            anyhow::bail!(
                "this store declares encoding={}; this engine writes a committed field in one stored form, \
                 which has no form below encoding={STORE_FORM_ENCODING}. Run `oo migrate --grant migrate`",
                self.encoding
            )
        }
        // As the #identity_collision refusal: name migrate only where it
        // advances the encoding. encoding=3 keeps its pre-v0.26.0 root rule.
        anyhow::bail!(
            "this store declares encoding={}; this engine writes a committed field in one stored form, \
             which has no form below encoding={STORE_FORM_ENCODING}, and `oo migrate` does not advance \
             encoding={} (its roots keep the address rule from before v0.26.0): this store is read, not written",
            self.encoding,
            self.encoding
        )
    }

    pub fn refuse_complement(&self, value: &Value) -> Result<()> {
        if self.encoding >= COMPLEMENT_ENCODING {
            return Ok(());
        }
        if let Some(c) = value.first_complement() {
            anyhow::bail!(
                "this store declares encoding={}; a complement (`{}`) has no form below \
                 encoding={COMPLEMENT_ENCODING}. Run `oo migrate --grant migrate`",
                self.encoding,
                c.to_nlang(0)
            );
        }
        Ok(())
    }

    /// Epoch-1 addresses cannot tell some values apart (D106). A value whose
    /// frozen address already holds a different value is refused before it
    /// is written. The way out is the explicit migrate.
    fn refuse_collision(&self, hash: &ContentHash, value: &Value) -> Result<()> {
        if self.encoding > 5 || !self.hash_to_path(hash).exists() {
            return Ok(());
        }
        let content = self.read_object_raw(hash)?;
        let Ok(existing) = self.decode_cas_value(&content) else {
            return Ok(());
        };
        if crate::dispatch::rekey_identity_names(existing)
            == crate::dispatch::rekey_identity_names(value.clone())
        {
            return Ok(());
        }
        // Name `migrate` only where it advances the encoding. It leaves
        // encoding=3 as it is (pre-v0.26.0 root rule, O63), and there the
        // same write would be refused again after it.
        let way_out = if encoding_after_migration(self.encoding) > 5 {
            format!("run `oo migrate --grant migrate` (encoding={OBJECT_ENCODING_VERSION}) to write it")
        } else {
            format!(
                "`oo migrate` does not advance encoding={} (its roots keep the address rule \
                 from before v0.26.0), so this value cannot be written to this store",
                self.encoding
            )
        };
        anyhow::bail!(
            "#identity_collision: this store declares encoding={} and its addresses cannot tell \
             this value apart from the one already at {}; {}",
            self.encoding,
            hex::encode(&hash.digest),
            way_out
        )
    }

    fn write_object(&self, hash: &ContentHash, content: String) -> Result<()> {
        let path = self.hash_to_path(hash);
        // Content-addressed: same bytes → same path. Skip when already present
        // (idempotent). First install is temp+rename so a concurrent reader
        // never sees a truncated object, and two racing first-writers both
        // rename the same payload (no TOCTOU "check then write" gap).
        if path.exists() {
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| cannot_write(parent.display(), &e))?;
        }
        atomic_write(&path, content)?;
        Ok(())
    }

    /// Advance the container layout only (O73 ③/④). Does not move HEAD, rewrite
    /// any object, or name a standard-root digest. The encoding written is the
    /// one this store already declared — never a guessed current-engine value.
    pub fn migrate_layout(&self, base_dir: &Path) -> Result<()> {
        let oo = base_dir.join(".oo");
        if !oo.exists() {
            anyhow::bail!("no store at {}", oo.display());
        }
        Self::ensure_format(base_dir)?;
        atomic_write(
            &oo.join("format"),
            format!("layout={STORE_LAYOUT_VERSION}\n"),
        )?;
        let encoding = encoding_after_migration(self.encoding);
        atomic_write(
            &oo.join("objects.format"),
            format!("encoding={encoding}\n"),
        )?;
        Ok(())
    }

    /// Read raw bytes at the digest path. Absence → `NotFound` (not IO prose).
    /// A host error other than NotFound is `Unreadable`, never "not found":
    /// `Path::exists` returns false on EACCES, which is how an unreadable
    /// `.oo/objects` used to be reported as an intact miss.
    fn read_object_raw(&self, hash: &ContentHash) -> Result<String> {
        let path = self.hash_to_path(hash);
        match fs::read_to_string(path) {
            Ok(s) => Ok(s),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Err(StoreReadError::NotFound {
                requested: hash.clone(),
            }
            .into()),
            // Present, but not UTF-8: a flipped byte is an integrity event,
            // not an opaque store (wire_says_why R4). Permission / EACCES
            // stay Unreadable.
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                Err(StoreReadError::ObjectUndecodable {
                    requested: hash.clone(),
                    detail: crate::operator_io_reason(&e).to_string(),
                }
                .into())
            }
            Err(e) => Err(StoreReadError::Unreadable {
                requested: hash.clone(),
                reason: crate::operator_io_reason(&e),
            }
            .into()),
        }
    }

    pub fn save_architects(
        &self,
        base_dir: &Path,
        architects: &std::collections::HashSet<String>,
    ) -> anyhow::Result<()> {
        let dir = base_dir.join(".oo");
        std::fs::create_dir_all(&dir).map_err(|e| cannot_write(dir.display(), &e))?;
        let path = dir.join("architects.json");
        let list: Vec<&String> = architects.iter().collect();
        let json = serde_json::to_string(&list)?;
        atomic_write(&path, json)?;
        Ok(())
    }

    pub fn load_architects(
        &self,
        base_dir: &Path,
    ) -> anyhow::Result<std::collections::HashSet<String>> {
        let path = base_dir.join(".oo").join("architects.json");
        // Absence is an empty set (bootstrap exemption). Any other host
        // error is named: the caller must not turn it into empty.
        let json = match std::fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(std::collections::HashSet::new());
            }
            Err(e) => return Err(cannot_read(".oo/architects.json", &e)),
        };
        let list: Vec<String> = serde_json::from_str(&json).map_err(|e| {
            anyhow::anyhow!("cannot parse .oo/architects.json: {e}")
        })?;
        Ok(list.into_iter().collect())
    }

    fn hash_to_path(&self, hash: &ContentHash) -> PathBuf {
        let algo_dir = match hash.algorithm {
            HashAlgorithm::Sha256 => "sha256",
        };
        let hex = hex::encode(&hash.digest);
        self.root.join(algo_dir).join(&hex[0..2]).join(&hex[2..])
    }
}

fn standard_table_digest(standard: &ComboVal) -> String {
    hex::encode(Value::Combo(standard.clone()).content_hash().digest)
}

/// Formats 1/2 have no engine-owned table on the write path. Encoding 3
/// does. Axes, not encoding number: a closed empty Combo is still blank.
fn standard_table_is_blank(standard: &ComboVal) -> bool {
    standard.data.is_empty()
        && standard.types.is_empty()
        && standard.rules.is_empty()
        && standard.meta.is_empty()
        && standard.system.is_empty()
        && standard.local.is_empty()
}

const SYSTEM_DIGEST_KEY: &str = "__nlang_system_digest";

fn project_standard_root(root: &mut ComboVal, standard: &ComboVal) {
    for (actual, base) in [
        (&mut root.data, &standard.data), (&mut root.types, &standard.types),
        (&mut root.rules, &standard.rules), (&mut root.meta, &standard.meta),
        (&mut root.system, &standard.system), (&mut root.local, &standard.local),
    ] {
        actual.retain(|key, value| base.get(key) != Some(value));
    }
    root.system.clear();
    root.system.insert(SYSTEM_DIGEST_KEY.to_string(), Value::Atom(
        nlang_parser::ast::AtomKind::Str(standard_table_digest(standard)), EffectTag::Pure, None,
    ));
}

fn hydrate_standard_root(root: &mut ComboVal, standard: &ComboVal) {
    for (actual, base) in [
        (&mut root.data, &standard.data),
        (&mut root.types, &standard.types),
        (&mut root.rules, &standard.rules),
        (&mut root.meta, &standard.meta),
        (&mut root.system, &standard.system),
        (&mut root.local, &standard.local),
    ] {
        for (key, value) in base {
            actual.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
}

fn resolve_standard_root<'a>(
    combo: &ComboVal,
    standards: &'a StandardRootSet,
    requested: &ContentHash,
) -> Result<&'a ComboVal> {
    let Some(Value::Atom(nlang_parser::ast::AtomKind::Str(digest), _, _)) = combo.system.get(SYSTEM_DIGEST_KEY) else {
        anyhow::bail!("root does not name a standard root");
    };
    standards.get(digest).ok_or_else(|| {
        StoreReadError::StandardRootUnavailable {
            requested: requested.clone(),
            standard_digest: digest.clone(),
        }
        .into()
    })
}

/// Encoding 3 represented every Combo system table by a digest sentinel on
/// disk but computed the address from the recursively hydrated logical value.
/// This is deliberately selected by the container gate, never by which
/// standard-root digest happens to be named.
fn hydrate_system_table(
    combo: &mut ComboVal,
    standards: &StandardRootSet,
    requested: &ContentHash,
) -> Result<()> {
    if combo.system.contains_key(SYSTEM_DIGEST_KEY) {
        let standard = resolve_standard_root(combo, standards, requested)?;
        combo.system = standard.system.clone();
    }
    for value in combo
        .data
        .values_mut()
        .chain(combo.types.values_mut())
        .chain(combo.rules.values_mut())
        .chain(combo.meta.values_mut())
        .chain(combo.system.values_mut())
        .chain(combo.local.values_mut())
        .chain(combo.pending_spreads.iter_mut())
    {
        hydrate_systems_in_value(value, standards, requested)?;
    }
    Ok(())
}

fn hydrate_systems_in_value(
    value: &mut Value,
    standards: &StandardRootSet,
    requested: &ContentHash,
) -> Result<()> {
    match value {
        Value::Combo(combo) => hydrate_system_table(combo, standards, requested),
        Value::Union(values) => {
            for value in values {
                hydrate_systems_in_value(value, standards, requested)?;
            }
            Ok(())
        }
        Value::Thunk {
            closure, context, ..
        } => {
            for frame in closure {
                hydrate_system_table(std::sync::Arc::make_mut(frame), standards, requested)?;
            }
            if let Some(context) = context {
                hydrate_systems_in_value(std::sync::Arc::make_mut(context), standards, requested)?;
            }
            Ok(())
        }
        Value::Range { start, end, step } => {
            hydrate_systems_in_value(start, standards, requested)?;
            hydrate_systems_in_value(end, standards, requested)?;
            if let Some(step) = step {
                hydrate_systems_in_value(step, standards, requested)?;
            }
            Ok(())
        }
        Value::Complement { within, without } => {
            hydrate_systems_in_value(within, standards, requested)?;
            hydrate_systems_in_value(without, standards, requested)
        }
        _ => Ok(()),
    }
}

/// Compact, lexically ordered CAS JSON. The typed format-2 `Value` projection
/// is made before this function; `.oo/staged` never uses it. `serde_json`
/// emits its default object map in lexical order, pinned by Q-010a P4.
fn canonical_cas_json<T: Serialize>(value: &T) -> Result<String> {
    Ok(serde_json::to_string(&serde_json::to_value(value)?)?)
}

/// Encode a universe root and refuse the write if this engine cannot decode
/// the bytes (REAL_03 §6.6 family). Self-nested `<<_.>>` trees fail here
/// instead of reporting Commit successful and bricking the store.
fn encode_readable_cas_json(value: &Value) -> Result<String> {
    let content = canonical_cas_json(value)?;
    serde_json::from_str::<Value>(&content).map_err(|e| {
        anyhow::anyhow!("refusing to store a root this engine cannot read back: {e}")
    })?;
    Ok(content)
}

impl ObjectStore {
    /// D114: this store's documents write a closure frame once.
    pub fn shares_frames(&self) -> bool {
        self.encoding >= SHARED_FRAME_ENCODING
    }

    fn encode_cas_value(&self, value: &Value) -> Result<String> {
        if self.encoding >= 5 {
            Ok(crate::store_codec::encode_value(value))
        } else {
            canonical_cas_json(value)
        }
    }

    fn encode_readable_cas_value(&self, value: &Value) -> Result<String> {
        if self.encoding >= 5 {
            let content = crate::store_codec::encode_value(value);
            crate::store_codec::decode_value(&content).map_err(|e| {
                anyhow::anyhow!("refusing to store a root this engine cannot read back: {e}")
            })?;
            Ok(content)
        } else {
            encode_readable_cas_json(value)
        }
    }

    fn decode_cas_value(&self, content: &str) -> Result<Value> {
        if crate::store_codec::is_framed(content) {
            return crate::store_codec::decode_value(content);
        }
        match serde_json::from_str(content) {
            Ok(value) => Ok(value),
            Err(value_error) => match serde_json::from_str::<String>(content)
                .ok()
                .and_then(|packed| packed.strip_prefix("standard-root:").map(str::to_owned))
                .and_then(|hex| hex::decode(hex).ok())
                .and_then(|raw| serde_json::from_slice::<ComboVal>(&raw).ok())
            {
                Some(combo) => Ok(Value::Combo(combo)),
                None => Err(anyhow::anyhow!("{value_error}")),
            },
        }
    }
}
