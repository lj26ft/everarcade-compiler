use std::path::Path;

use serde_json::Value;

use crate::{
    error::HostError,
    world_evr::{HostPackage, Refusal, RefusalCode},
    world_evr_state::{read_json, recorded_package_hash, recorded_receipts, STATE_MANIFEST_REL},
};

fn is_lower_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// State-only check (no package supplied): the package_hash recorded in the checkpoint is
/// well formed and is the package_root of every recorded receipt and of the host manifest.
/// Recomputing package_hash needs the package itself: see verify_package_against_state.
pub fn verify_package_artifacts(state: &Path) -> bool {
    let Ok(recorded) = recorded_package_hash(state) else {
        return false;
    };
    if !is_lower_hex64(&recorded) {
        return false;
    }
    let Ok(receipts) = recorded_receipts(state) else {
        return false;
    };
    if receipts.is_empty()
        || receipts
            .iter()
            .any(|r| r.get("package_root").and_then(Value::as_str) != Some(recorded.as_str()))
    {
        return false;
    }
    match read_json(&state.join(STATE_MANIFEST_REL)) {
        Ok(m) => m.get("package_root_hex").and_then(Value::as_str) == Some(recorded.as_str()),
        Err(_) => false,
    }
}

/// With a package: its recomputed package_hash must equal the hash recorded in the state
/// folder, else PKG_HASH_MISMATCH.
pub fn verify_package_against_state(package: &HostPackage, state: &Path) -> Result<(), HostError> {
    let recorded = recorded_package_hash(state)?;
    if recorded != package.package_hash_hex() {
        return Err(HostError::Refusal(Refusal::new(
            RefusalCode::PkgHashMismatch,
            "recorded package_hash differs from the supplied package",
        )));
    }
    if !verify_package_artifacts(state) {
        return Err(HostError::VerificationFailed(
            "state records do not all carry the recorded package_hash".into(),
        ));
    }
    Ok(())
}
