//! world.evr directory package loader for the v1 host path.
//!
//! Implements WORLD_EVR_PACKAGE_SPEC_V1 (package file, manifest, restore and proof
//! bindings, package_hash stream) plus the #115 v1 addendum A2-A4: refusal codes,
//! the one-entry runtime allowlist and the derivation of the VM input roots.
//! There is no fallback of any kind: a load failure is a refusal.
//!
//! Check order (O-14), first failing check wins:
//!  1. path exists (PKG_NOT_FOUND), is a directory (PKG_FORMAT_UNSUPPORTED)
//!  2. directory walk: only regular files and directories, UTF-8 names (PKG_FORMAT_UNSUPPORTED)
//!  3. hash-manifest.json present (PKG_FORMAT_UNSUPPORTED), parses (PKG_JSON_PARSE),
//!     closed shape (PKG_SCHEMA_CLOSURE)
//!  4. hash-manifest.files sorted byte-lex, no duplicates (PKG_HASH_MANIFEST_ORDER)
//!  5. every listed file exists (PKG_FILE_MISSING)
//!  6. every listed sha256 equals sha256(file bytes) (PKG_FILE_DIGEST)
//!  7. no file outside hash-manifest.files except the two control files (PKG_UNHASHED_FILE)
//!  8. package_hash equals expected-package-hash.txt when present (PKG_HASH_MISMATCH)
//!  9. every listed .json file parses (PKG_JSON_PARSE)
//! 10. manifest.spec_version is V1 (PKG_SPEC_VERSION)
//! 11. manifest is a closed object at every level (PKG_SCHEMA_CLOSURE), format is world.evr
//!     (PKG_FORMAT_UNSUPPORTED), required files present (PKG_FILE_MISSING)
//! 12. manifest binding and proof binding (PKG_MANIFEST_BINDING)
//! 13. runtime allowlist (PKG_RUNTIME_UNSUPPORTED)
//! 14. restore binding (PKG_RESTORE_BINDING)
//! 15. continuity root recomputation (PKG_CONTINUITY_ROOT)

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::ErrorKind,
    path::Path,
};

use execution_core::{civilization::CivilizationPackage, vm::VmExecutionInput};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

pub type Hash = [u8; 32];

pub const HASH_MANIFEST_FILE: &str = "hash-manifest.json";
pub const EXPECTED_HASH_FILE: &str = "expected-package-hash.txt";
pub const MANIFEST_FILE: &str = "manifest.json";
pub const GENESIS_FILE: &str = "genesis/genesis.json";
pub const RUNTIME_FILE: &str = "runtime/runtime.json";
pub const WORLD_CONTRACT_FILE: &str = "world-contract/world-contract.json";
pub const CERTIFICATION_FILE: &str = "proof/certification.json";
pub const RESTORE_CHECKPOINT_FILE: &str = "restore/checkpoint.json";
pub const RESTORE_JOURNAL_FILE: &str = "restore/journal.json";
pub const SPEC_VERSION_V1: &str = "V1";
pub const PACKAGE_FORMAT: &str = "world.evr";
/// The one runtime the v1 host accepts (addendum A2.4).
pub const ALLOWED_RUNTIME_ID: &str = "everarcade-world-factory-runtime";
pub const ALLOWED_RUNTIME_VERSION: &str = "0.1.0";
/// Domain prefix of every derived VM input root (O-3).
pub const ROOT_DOMAIN: &str = "everarcade/world-evr/v1/";

/// Load refusal codes of the v1 path (addendum A3, Step 1 subset plus the catch-all).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusalCode {
    PkgNotFound,
    PkgFormatUnsupported,
    PkgSpecVersion,
    PkgJsonParse,
    PkgSchemaClosure,
    PkgHashManifestOrder,
    PkgFileMissing,
    PkgFileDigest,
    PkgUnhashedFile,
    PkgHashMismatch,
    PkgManifestBinding,
    PkgRuntimeUnsupported,
    PkgRestoreBinding,
    PkgContinuityRoot,
    InternalFailClosed,
}

impl RefusalCode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::PkgNotFound => "PKG_NOT_FOUND",
            Self::PkgFormatUnsupported => "PKG_FORMAT_UNSUPPORTED",
            Self::PkgSpecVersion => "PKG_SPEC_VERSION",
            Self::PkgJsonParse => "PKG_JSON_PARSE",
            Self::PkgSchemaClosure => "PKG_SCHEMA_CLOSURE",
            Self::PkgHashManifestOrder => "PKG_HASH_MANIFEST_ORDER",
            Self::PkgFileMissing => "PKG_FILE_MISSING",
            Self::PkgFileDigest => "PKG_FILE_DIGEST",
            Self::PkgUnhashedFile => "PKG_UNHASHED_FILE",
            Self::PkgHashMismatch => "PKG_HASH_MISMATCH",
            Self::PkgManifestBinding => "PKG_MANIFEST_BINDING",
            Self::PkgRuntimeUnsupported => "PKG_RUNTIME_UNSUPPORTED",
            Self::PkgRestoreBinding => "PKG_RESTORE_BINDING",
            Self::PkgContinuityRoot => "PKG_CONTINUITY_ROOT",
            Self::InternalFailClosed => "INTERNAL_FAIL_CLOSED",
        }
    }
}

/// A load refusal: the code goes to stdout as `refusal=<CODE>`, the detail to stderr.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub code: RefusalCode,
    pub detail: String,
}

impl Refusal {
    pub fn new(code: RefusalCode, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }
}

fn refuse<T>(code: RefusalCode, detail: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal::new(code, detail))
}

/// Where a loaded package came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackageSource {
    /// A WORLD_EVR_PACKAGE_SPEC_V1 directory (the v1 path).
    WorldEvrDirectory,
    /// A bincode CanonicalPackage file, accepted only behind the explicit flag.
    BincodeFile,
}

/// The package as the host consumes it: one package_hash and the four VM input roots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostPackage {
    pub source: PackageSource,
    pub package_hash: Hash,
    pub execution_root: Hash,
    pub replay_root: Hash,
    pub proof_root: Hash,
    pub checkpoint_root: Hash,
}

impl HostPackage {
    /// Bincode path (flag on): package_hash is sha256 of the exact file bytes; the four
    /// roots are the decoded CivilizationPackage roots.
    pub fn from_civilization_package(package: &CivilizationPackage, file_bytes: &[u8]) -> Self {
        Self {
            source: PackageSource::BincodeFile,
            package_hash: sha256(file_bytes),
            execution_root: package.execution_root,
            replay_root: package.replay_root,
            proof_root: package.proof_root,
            checkpoint_root: package.checkpoint_root,
        }
    }

    /// VM input: package_manifest_root carries package_hash, so receipt.package_root and
    /// the receipt id bind the supplied package; the pre-state is the package's own
    /// initial state (replay_root), never a value taken from a receipt.
    pub fn vm_input(&self) -> VmExecutionInput {
        VmExecutionInput {
            package_manifest_root: self.package_hash,
            civilization_root: self.execution_root,
            pre_state_root: self.replay_root,
            prior_replay_root_value: self.replay_root,
            checkpoint_root: self.checkpoint_root,
            payload_root: self.proof_root,
        }
    }

    pub fn package_hash_hex(&self) -> String {
        hex::encode(self.package_hash)
    }
}

pub fn sha256(bytes: &[u8]) -> Hash {
    Sha256::digest(bytes).into()
}

/// sha256(ROOT_DOMAIN || tag || 0x00 || part_1 || ... || part_n), each part a raw 32-byte digest.
pub fn domain_root(tag: &str, parts: &[&Hash]) -> Hash {
    let mut h = Sha256::new();
    h.update(ROOT_DOMAIN.as_bytes());
    h.update(tag.as_bytes());
    h.update([0u8]);
    for p in parts {
        h.update(p.as_slice());
    }
    h.finalize().into()
}

/// The spec V1 package_hash stream over (path, sha256 hex) entries already in byte-lex order:
/// path_utf8 || 0x00 || sha256_hex || 0x0a.
pub fn package_hash_of_entries(entries: &[(String, String)]) -> Hash {
    let mut h = Sha256::new();
    for (path, digest_hex) in entries {
        h.update(path.as_bytes());
        h.update([0u8]);
        h.update(digest_hex.as_bytes());
        h.update([0x0au8]);
    }
    h.finalize().into()
}

fn is_lower_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_control_file(rel: &str) -> bool {
    rel == HASH_MANIFEST_FILE || rel == EXPECTED_HASH_FILE
}

fn safe_relative_path(p: &str) -> bool {
    !p.is_empty()
        && !p.starts_with('/')
        && !p.contains('\\')
        && !p.contains('\0')
        && p.split('/').all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

/// Every regular file under `root`, as '/'-separated relative paths. Symlinks, special
/// files and non-UTF-8 names are refused.
fn walk_files(root: &Path) -> Result<BTreeSet<String>, Refusal> {
    let mut out = BTreeSet::new();
    let mut stack: Vec<(std::path::PathBuf, String)> = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let entries = fs::read_dir(&dir).map_err(|e| {
            Refusal::new(
                RefusalCode::InternalFailClosed,
                format!("cannot read directory {}: {e}", dir.display()),
            )
        })?;
        for entry in entries {
            let entry = entry.map_err(|e| {
                Refusal::new(RefusalCode::InternalFailClosed, format!("directory entry: {e}"))
            })?;
            let name = match entry.file_name().into_string() {
                Ok(n) => n,
                Err(_) => {
                    return refuse(RefusalCode::PkgFormatUnsupported, "non UTF-8 file name")
                }
            };
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let ft = entry.file_type().map_err(|e| {
                Refusal::new(RefusalCode::InternalFailClosed, format!("file type {rel}: {e}"))
            })?;
            if ft.is_symlink() {
                return refuse(RefusalCode::PkgFormatUnsupported, format!("symlink in package: {rel}"));
            } else if ft.is_dir() {
                stack.push((entry.path(), rel));
            } else if ft.is_file() {
                out.insert(rel);
            } else {
                return refuse(
                    RefusalCode::PkgFormatUnsupported,
                    format!("special file in package: {rel}"),
                );
            }
        }
    }
    Ok(out)
}

fn read_file(root: &Path, rel: &str) -> Result<Vec<u8>, Refusal> {
    fs::read(root.join(rel)).map_err(|e| {
        if e.kind() == ErrorKind::NotFound {
            Refusal::new(RefusalCode::PkgFileMissing, format!("missing file: {rel}"))
        } else {
            Refusal::new(RefusalCode::InternalFailClosed, format!("cannot read {rel}: {e}"))
        }
    })
}

fn parse_json(rel: &str, bytes: &[u8]) -> Result<Value, Refusal> {
    serde_json::from_slice(bytes)
        .map_err(|e| Refusal::new(RefusalCode::PkgJsonParse, format!("{rel}: {e}")))
}

fn as_object<'a>(v: &'a Value, what: &str) -> Result<&'a Map<String, Value>, Refusal> {
    v.as_object()
        .ok_or_else(|| Refusal::new(RefusalCode::PkgSchemaClosure, format!("{what} is not an object")))
}

/// Exact key set: any unknown or missing key is PKG_SCHEMA_CLOSURE.
fn closed_keys(obj: &Map<String, Value>, keys: &[&str], what: &str) -> Result<(), Refusal> {
    let want: BTreeSet<&str> = keys.iter().copied().collect();
    for k in obj.keys() {
        if !want.contains(k.as_str()) {
            return refuse(RefusalCode::PkgSchemaClosure, format!("{what}: unknown key {k}"));
        }
    }
    for k in keys {
        if !obj.contains_key(*k) {
            return refuse(RefusalCode::PkgSchemaClosure, format!("{what}: missing key {k}"));
        }
    }
    Ok(())
}

fn str_field<'a>(obj: &'a Map<String, Value>, key: &str, what: &str) -> Result<&'a str, Refusal> {
    obj.get(key).and_then(Value::as_str).ok_or_else(|| {
        Refusal::new(
            RefusalCode::PkgSchemaClosure,
            format!("{what}.{key} is not a string"),
        )
    })
}

fn obj_field<'a>(
    obj: &'a Map<String, Value>,
    key: &str,
    what: &str,
) -> Result<&'a Map<String, Value>, Refusal> {
    obj.get(key).and_then(Value::as_object).ok_or_else(|| {
        Refusal::new(
            RefusalCode::PkgSchemaClosure,
            format!("{what}.{key} is not an object"),
        )
    })
}

fn str_array<'a>(obj: &'a Map<String, Value>, key: &str, what: &str) -> Result<Vec<&'a str>, Refusal> {
    let arr = obj.get(key).and_then(Value::as_array).ok_or_else(|| {
        Refusal::new(RefusalCode::PkgSchemaClosure, format!("{what}.{key} is not an array"))
    })?;
    arr.iter()
        .map(|v| {
            v.as_str().ok_or_else(|| {
                Refusal::new(
                    RefusalCode::PkgSchemaClosure,
                    format!("{what}.{key} has a non-string entry"),
                )
            })
        })
        .collect()
}

/// A string field of a bound file (genesis, runtime, contract, restore, proof): absence or
/// a wrong type is a binding failure of the given code.
fn bound_str<'a>(v: &'a Value, key: &str, code: RefusalCode, what: &str) -> Result<&'a str, Refusal> {
    v.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| Refusal::new(code, format!("{what}.{key} missing or not a string")))
}

fn check_eq(code: RefusalCode, what: &str, got: &str, want: &str) -> Result<(), Refusal> {
    if got == want {
        Ok(())
    } else {
        refuse(code, format!("{what}: '{got}' != '{want}'"))
    }
}

const MANIFEST_KEYS: &[&str] = &[
    "canonicalization",
    "format",
    "genesis",
    "optional_files",
    "package_name",
    "proof",
    "required_files",
    "restore",
    "runtime",
    "spec_version",
    "world_contract",
    "world_id",
];

/// Load and fully check a world.evr directory package. Nothing is written anywhere.
pub fn load_world_evr(root: &Path) -> Result<HostPackage, Refusal> {
    // 1. existence and kind
    let meta = match fs::metadata(root) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return refuse(RefusalCode::PkgNotFound, format!("{} does not exist", root.display()))
        }
        Err(e) => return refuse(RefusalCode::InternalFailClosed, format!("stat: {e}")),
    };
    if !meta.is_dir() {
        return refuse(
            RefusalCode::PkgFormatUnsupported,
            "not a world.evr directory package",
        );
    }

    // 2. walk
    let present = walk_files(root)?;

    // 3. hash-manifest.json
    if !present.contains(HASH_MANIFEST_FILE) {
        return refuse(RefusalCode::PkgFormatUnsupported, "hash-manifest.json absent");
    }
    let hm_bytes = read_file(root, HASH_MANIFEST_FILE)?;
    let hm_value = parse_json(HASH_MANIFEST_FILE, &hm_bytes)?;
    let hm = as_object(&hm_value, HASH_MANIFEST_FILE)?;
    closed_keys(hm, &["file_order", "files", "hash_alg"], HASH_MANIFEST_FILE)?;
    if str_field(hm, "hash_alg", HASH_MANIFEST_FILE)? != "sha256" {
        return refuse(RefusalCode::PkgSchemaClosure, "hash-manifest.hash_alg must be sha256");
    }
    if str_field(hm, "file_order", HASH_MANIFEST_FILE)? != "lexicographic-by-path" {
        return refuse(
            RefusalCode::PkgSchemaClosure,
            "hash-manifest.file_order must be lexicographic-by-path",
        );
    }
    let files = hm.get("files").and_then(Value::as_array).ok_or_else(|| {
        Refusal::new(RefusalCode::PkgSchemaClosure, "hash-manifest.files is not an array")
    })?;
    let mut entries: Vec<(String, String)> = Vec::with_capacity(files.len());
    for (i, e) in files.iter().enumerate() {
        let what = format!("hash-manifest.files[{i}]");
        let obj = as_object(e, &what)?;
        closed_keys(obj, &["path", "sha256"], &what)?;
        let path = str_field(obj, "path", &what)?;
        let digest = str_field(obj, "sha256", &what)?;
        if !safe_relative_path(path) || is_control_file(path) {
            return refuse(RefusalCode::PkgSchemaClosure, format!("{what}: bad path {path}"));
        }
        if !is_lower_hex64(digest) {
            return refuse(RefusalCode::PkgSchemaClosure, format!("{what}: bad sha256"));
        }
        entries.push((path.to_string(), digest.to_string()));
    }

    // 4. order
    for w in entries.windows(2) {
        if w[0].0.as_bytes() >= w[1].0.as_bytes() {
            return refuse(
                RefusalCode::PkgHashManifestOrder,
                format!("hash-manifest.files not sorted byte-lex at {}", w[1].0),
            );
        }
    }

    // 5. listed files exist
    for (path, _) in &entries {
        if !present.contains(path) {
            return refuse(RefusalCode::PkgFileMissing, format!("listed file missing: {path}"));
        }
    }

    // 6. listed digests
    let mut contents: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut digests: BTreeMap<String, Hash> = BTreeMap::new();
    for (path, digest) in &entries {
        let bytes = read_file(root, path)?;
        let d = sha256(&bytes);
        if hex::encode(d) != *digest {
            return refuse(RefusalCode::PkgFileDigest, format!("sha256 mismatch: {path}"));
        }
        digests.insert(path.clone(), d);
        contents.insert(path.clone(), bytes);
    }

    // 7. no unhashed load-bearing file
    for p in &present {
        if is_control_file(p) {
            continue;
        }
        if !digests.contains_key(p) {
            return refuse(RefusalCode::PkgUnhashedFile, format!("file outside hash-manifest: {p}"));
        }
    }

    // 8. package_hash against expected-package-hash.txt
    let package_hash = package_hash_of_entries(&entries);
    if present.contains(EXPECTED_HASH_FILE) {
        let raw = read_file(root, EXPECTED_HASH_FILE)?;
        let text = String::from_utf8(raw).map_err(|_| {
            Refusal::new(RefusalCode::PkgHashMismatch, "expected-package-hash.txt is not UTF-8")
        })?;
        let text = text.strip_suffix('\n').unwrap_or(&text);
        let text = text.strip_prefix("sha256:").unwrap_or(text);
        if !is_lower_hex64(text) || text != hex::encode(package_hash) {
            return refuse(
                RefusalCode::PkgHashMismatch,
                "package_hash differs from expected-package-hash.txt",
            );
        }
    }

    // 9. every listed JSON file parses
    let mut json: BTreeMap<String, Value> = BTreeMap::new();
    for (path, bytes) in &contents {
        if path.ends_with(".json") {
            json.insert(path.clone(), parse_json(path, bytes)?);
        }
    }
    for required in [MANIFEST_FILE, GENESIS_FILE, RUNTIME_FILE, WORLD_CONTRACT_FILE] {
        if !json.contains_key(required) {
            return refuse(RefusalCode::PkgFileMissing, format!("required file not in package: {required}"));
        }
    }

    // 10. spec version
    let manifest_value = &json[MANIFEST_FILE];
    let manifest = as_object(manifest_value, MANIFEST_FILE)?;
    if let Some(v) = manifest.get("spec_version") {
        if v.as_str() != Some(SPEC_VERSION_V1) {
            return refuse(RefusalCode::PkgSpecVersion, "manifest.spec_version is not V1");
        }
    }

    // 11. closed manifest schema, format, required files
    closed_keys(manifest, MANIFEST_KEYS, MANIFEST_FILE)?;
    let canon = obj_field(manifest, "canonicalization", "manifest")?;
    closed_keys(
        canon,
        &["file_order", "manifest_encoding", "unknown_fields"],
        "manifest.canonicalization",
    )?;
    for k in ["file_order", "manifest_encoding", "unknown_fields"] {
        str_field(canon, k, "manifest.canonicalization")?;
    }
    let genesis_m = obj_field(manifest, "genesis", "manifest")?;
    closed_keys(genesis_m, &["genesis_id", "hash_alg", "path", "sha256"], "manifest.genesis")?;
    let runtime_m = obj_field(manifest, "runtime", "manifest")?;
    closed_keys(
        runtime_m,
        &["hash_alg", "path", "runtime_id", "runtime_version", "sha256"],
        "manifest.runtime",
    )?;
    let contract_m = obj_field(manifest, "world_contract", "manifest")?;
    closed_keys(
        contract_m,
        &["contract_id", "hash_alg", "path", "sha256"],
        "manifest.world_contract",
    )?;
    let proof_m = obj_field(manifest, "proof", "manifest")?;
    closed_keys(proof_m, &["certification_path"], "manifest.proof")?;
    let restore_m = obj_field(manifest, "restore", "manifest")?;
    closed_keys(restore_m, &["checkpoint_path", "journal_path"], "manifest.restore")?;
    let required_files = str_array(manifest, "required_files", "manifest")?;
    let _optional_files = str_array(manifest, "optional_files", "manifest")?;
    let format = str_field(manifest, "format", "manifest")?;
    let package_name = str_field(manifest, "package_name", "manifest")?;
    let world_id = str_field(manifest, "world_id", "manifest")?;
    let g_id = str_field(genesis_m, "genesis_id", "manifest.genesis")?;
    let g_alg = str_field(genesis_m, "hash_alg", "manifest.genesis")?;
    let g_path = str_field(genesis_m, "path", "manifest.genesis")?;
    let g_sha = str_field(genesis_m, "sha256", "manifest.genesis")?;
    let r_alg = str_field(runtime_m, "hash_alg", "manifest.runtime")?;
    let r_path = str_field(runtime_m, "path", "manifest.runtime")?;
    let r_id = str_field(runtime_m, "runtime_id", "manifest.runtime")?;
    let r_ver = str_field(runtime_m, "runtime_version", "manifest.runtime")?;
    let r_sha = str_field(runtime_m, "sha256", "manifest.runtime")?;
    let c_id = str_field(contract_m, "contract_id", "manifest.world_contract")?;
    let c_alg = str_field(contract_m, "hash_alg", "manifest.world_contract")?;
    let c_path = str_field(contract_m, "path", "manifest.world_contract")?;
    let c_sha = str_field(contract_m, "sha256", "manifest.world_contract")?;
    let p_path = str_field(proof_m, "certification_path", "manifest.proof")?;
    let cp_path = str_field(restore_m, "checkpoint_path", "manifest.restore")?;
    let j_path = str_field(restore_m, "journal_path", "manifest.restore")?;
    let _ = g_id;
    if format != PACKAGE_FORMAT {
        return refuse(RefusalCode::PkgFormatUnsupported, "manifest.format is not world.evr");
    }
    for rf in &required_files {
        if !present.contains(*rf) {
            return refuse(RefusalCode::PkgFileMissing, format!("required file missing: {rf}"));
        }
    }

    // 12. manifest binding (spec V1) and proof binding
    let mb = RefusalCode::PkgManifestBinding;
    check_eq(mb, "manifest.genesis.path", g_path, GENESIS_FILE)?;
    check_eq(mb, "manifest.runtime.path", r_path, RUNTIME_FILE)?;
    check_eq(mb, "manifest.world_contract.path", c_path, WORLD_CONTRACT_FILE)?;
    check_eq(mb, "manifest.proof.certification_path", p_path, CERTIFICATION_FILE)?;
    check_eq(mb, "manifest.genesis.hash_alg", g_alg, "sha256")?;
    check_eq(mb, "manifest.runtime.hash_alg", r_alg, "sha256")?;
    check_eq(mb, "manifest.world_contract.hash_alg", c_alg, "sha256")?;
    let genesis = &json[GENESIS_FILE];
    let runtime = &json[RUNTIME_FILE];
    let contract = &json[WORLD_CONTRACT_FILE];
    check_eq(mb, "manifest.world_id vs genesis.world_id", world_id, bound_str(genesis, "world_id", mb, "genesis")?)?;
    check_eq(mb, "manifest.runtime.runtime_id vs runtime.runtime_id", r_id, bound_str(runtime, "runtime_id", mb, "runtime")?)?;
    check_eq(
        mb,
        "manifest.runtime.runtime_version vs runtime.runtime_version",
        r_ver,
        bound_str(runtime, "runtime_version", mb, "runtime")?,
    )?;
    check_eq(
        mb,
        "manifest.world_contract.contract_id vs contract.contract_id",
        c_id,
        bound_str(contract, "contract_id", mb, "world-contract")?,
    )?;
    check_eq(mb, "manifest.genesis.sha256", g_sha, &hex::encode(digests[GENESIS_FILE]))?;
    check_eq(mb, "manifest.runtime.sha256", r_sha, &hex::encode(digests[RUNTIME_FILE]))?;
    check_eq(
        mb,
        "manifest.world_contract.sha256",
        c_sha,
        &hex::encode(digests[WORLD_CONTRACT_FILE]),
    )?;
    if let Some(cert) = json.get(CERTIFICATION_FILE) {
        check_eq(mb, "certification.world_id", bound_str(cert, "world_id", mb, "certification")?, world_id)?;
        check_eq(mb, "certification.runtime_id", bound_str(cert, "runtime_id", mb, "certification")?, r_id)?;
    }

    // 13. runtime allowlist
    if r_id != ALLOWED_RUNTIME_ID || r_ver != ALLOWED_RUNTIME_VERSION {
        return refuse(
            RefusalCode::PkgRuntimeUnsupported,
            format!("runtime {r_id} {r_ver} is not on the allowlist"),
        );
    }

    // 14-15. restore binding and continuity root
    let rb = RefusalCode::PkgRestoreBinding;
    check_eq(rb, "manifest.restore.checkpoint_path", cp_path, RESTORE_CHECKPOINT_FILE)?;
    check_eq(rb, "manifest.restore.journal_path", j_path, RESTORE_JOURNAL_FILE)?;
    let checkpoint_present = json.contains_key(RESTORE_CHECKPOINT_FILE);
    let journal_present = json.contains_key(RESTORE_JOURNAL_FILE);
    if checkpoint_present != journal_present {
        return refuse(rb, "restore/checkpoint.json and restore/journal.json must both be present or both absent");
    }
    if checkpoint_present {
        let cp = &json[RESTORE_CHECKPOINT_FILE];
        let journal = &json[RESTORE_JOURNAL_FILE];
        check_eq(rb, "checkpoint.world_id", bound_str(cp, "world_id", rb, "checkpoint")?, world_id)?;
        check_eq(rb, "checkpoint.root_package", bound_str(cp, "root_package", rb, "checkpoint")?, package_name)?;
        check_eq(rb, "journal.root_package", bound_str(journal, "root_package", rb, "journal")?, package_name)?;
        let cp_root = bound_str(cp, "checkpoint_root", rb, "checkpoint")?;
        let from_cp = journal.get("from_checkpoint").and_then(Value::as_str);
        let j_root = journal.get("checkpoint_root").and_then(Value::as_str);
        if from_cp != Some(cp_root) && j_root != Some(cp_root) {
            return refuse(rb, "journal does not bind checkpoint.checkpoint_root");
        }
        let continuity = cp
            .get("roots")
            .and_then(|r| r.get("continuity_root"))
            .and_then(Value::as_str)
            .ok_or_else(|| Refusal::new(rb, "checkpoint.roots.continuity_root missing"))?;
        let recomputed = format!("sha256:{}", hex::encode(digests[RESTORE_JOURNAL_FILE]));
        if continuity != recomputed {
            return refuse(
                RefusalCode::PkgContinuityRoot,
                "checkpoint.roots.continuity_root differs from sha256 of restore/journal.json",
            );
        }
    }

    // O-3: the four VM input roots, derived from the bound package files (never constants).
    let execution_root = domain_root(
        "execution_root",
        &[&digests[GENESIS_FILE], &digests[RUNTIME_FILE], &digests[WORLD_CONTRACT_FILE]],
    );
    let replay_root = domain_root("replay_root", &[&digests[GENESIS_FILE]]);
    let proof_root = match digests.get(CERTIFICATION_FILE) {
        Some(d) => domain_root("proof_root", &[d]),
        None => domain_root("proof_root.absent", &[&package_hash]),
    };
    let checkpoint_root = if checkpoint_present {
        domain_root(
            "checkpoint_root",
            &[&digests[RESTORE_CHECKPOINT_FILE], &digests[RESTORE_JOURNAL_FILE]],
        )
    } else {
        domain_root("checkpoint_root.absent", &[&package_hash])
    };

    Ok(HostPackage {
        source: PackageSource::WorldEvrDirectory,
        package_hash,
        execution_root,
        replay_root,
        proof_root,
        checkpoint_root,
    })
}
