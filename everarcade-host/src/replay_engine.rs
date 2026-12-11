use std::path::Path;

use execution_core::vm::{execute_vm_boundary, validate_vm_receipt, VmExecutionReceipt};
use serde_json::Value;

use crate::{
    error::HostError,
    package_loader::{load_package, LoadOptions},
    receipt_store::read_receipt,
    world_evr::{HostPackage, Refusal, RefusalCode},
    world_evr_state::{read_json, receipt_json, recorded_receipts, STATE_CHECKPOINT_REL},
};

/// The one stdout line of a passing replay-verify (O-18).
pub const REPLAY_OK_LINE: &str = "replay_verify=ok";
/// The one stdout line of a replay-verify that found a difference (O-18; exit 3).
pub const REPLAY_MISMATCH_LINE: &str = "replay_verify=mismatch";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayVerificationReport {
    pub receipt_canonical_valid: bool,
    pub package_matches_receipt: bool,
    pub deterministic_replay_match: bool,
}

impl ReplayVerificationReport {
    pub fn verified(&self) -> bool {
        self.receipt_canonical_valid
            && self.package_matches_receipt
            && self.deterministic_replay_match
    }
}

/// Legacy form: replay one bincode receipt file against a package loaded by the v1 loader.
pub fn verify_receipt_replay(
    package_path: &Path,
    receipt_path: &Path,
    options: LoadOptions,
) -> Result<ReplayVerificationReport, HostError> {
    let package = load_package(package_path, options)?;
    let receipt = read_receipt(receipt_path)?;
    verify_receipt_replay_from_artifacts(&package, &receipt)
}

/// The package must match the receipt by package_hash, and the replay starts from the
/// package's own initial state (never from a value in the receipt being checked).
pub fn verify_receipt_replay_from_artifacts(
    package: &HostPackage,
    receipt: &VmExecutionReceipt,
) -> Result<ReplayVerificationReport, HostError> {
    let receipt_canonical_valid = validate_vm_receipt(receipt);
    let package_matches_receipt = package.package_hash == receipt.package_root;
    let (replayed_receipt, _) = execute_vm_boundary(&package.vm_input());
    let deterministic_replay_match = &replayed_receipt == receipt;

    Ok(ReplayVerificationReport {
        receipt_canonical_valid,
        package_matches_receipt,
        deterministic_replay_match,
    })
}

fn hash_mismatch(detail: impl Into<String>) -> HostError {
    HostError::Refusal(Refusal::new(RefusalCode::PkgHashMismatch, detail))
}

/// v1 form: replay the run recorded in a state folder from the supplied package.
///
/// The package_hash recomputed from the package must equal the recorded checkpoint
/// package_hash and every recorded receipt package_root (else PKG_HASH_MISMATCH). Then the
/// run is re-executed from the package's own initial state and every recorded receipt and
/// the checkpoint must be equal field for field (else HostError::ReplayMismatch).
pub fn replay_verify_state(package: &HostPackage, state: &Path) -> Result<(), HostError> {
    let want = package.package_hash_hex();
    let checkpoint = read_json(&state.join(STATE_CHECKPOINT_REL))?;
    let recorded_hash = checkpoint
        .get("package_hash")
        .and_then(Value::as_str)
        .ok_or_else(|| HostError::VerificationFailed("checkpoint has no package_hash".into()))?;
    if recorded_hash != want {
        return Err(hash_mismatch("checkpoint package_hash differs from the supplied package"));
    }
    let receipts = recorded_receipts(state)?;
    if receipts.is_empty() {
        return Err(HostError::VerificationFailed("no recorded receipts".into()));
    }
    for r in &receipts {
        if r.get("package_root").and_then(Value::as_str) != Some(want.as_str()) {
            return Err(hash_mismatch("receipt package_root differs from the supplied package"));
        }
    }
    let (replayed, _) = execute_vm_boundary(&package.vm_input());
    if !validate_vm_receipt(&replayed) {
        return Err(HostError::InvalidReceipt);
    }
    let replayed_json = receipt_json(&replayed);
    for r in &receipts {
        if *r != replayed_json {
            return Err(HostError::ReplayMismatch("recorded receipt differs".into()));
        }
    }
    let same = |key: &str, value: String| {
        checkpoint.get(key).and_then(Value::as_str) == Some(value.as_str())
    };
    if !(same("state_root", hex::encode(replayed.next_replay_root))
        && same("checkpoint_root", hex::encode(replayed.checkpoint_root))
        && same("receipt_id", hex::encode(replayed.receipt_id)))
    {
        return Err(HostError::ReplayMismatch("recorded checkpoint differs".into()));
    }
    Ok(())
}
