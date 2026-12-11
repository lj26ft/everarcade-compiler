//! v1 run records inside the state folder (O-4 output paths).
//!
//! `run` writes, after the package has loaded and the receipt validated:
//!   world-evr/receipts/<receipt_id>.json   receipt, every hash as lowercase hex (package_root = package_hash)
//!   world-evr/checkpoint.json              package_hash, tick, state_root, checkpoint_root, receipt_id
//!   world-evr/host-manifest.json           host manifest (package_root_hex = package_hash)
//! The legacy state outputs (receipts/*.bin, checkpoints/*.bin, manifests/, anchors/) are
//! still written next to them.

use std::{fs, path::Path};

use execution_core::vm::VmExecutionReceipt;
use serde_json::{json, Value};

use crate::{error::HostError, evernode::host_manifest::HostManifest, world_evr::HostPackage};

pub const STATE_DIR: &str = "world-evr";
pub const STATE_RECEIPTS_REL: &str = "world-evr/receipts";
pub const STATE_CHECKPOINT_REL: &str = "world-evr/checkpoint.json";
pub const STATE_MANIFEST_REL: &str = "world-evr/host-manifest.json";

pub fn receipt_json(receipt: &VmExecutionReceipt) -> Value {
    json!({
        "receipt_id": hex::encode(receipt.receipt_id),
        "package_root": hex::encode(receipt.package_root),
        "prior_replay_root": hex::encode(receipt.prior_replay_root),
        "next_replay_root": hex::encode(receipt.next_replay_root),
        "execution_root": hex::encode(receipt.execution_root),
        "checkpoint_root": hex::encode(receipt.checkpoint_root),
        "anchor_root": hex::encode(receipt.anchor_root),
        "state_diff": serde_json::to_value(&receipt.state_diff).unwrap_or(Value::Null),
    })
}

pub fn checkpoint_json(package: &HostPackage, receipt: &VmExecutionReceipt) -> Value {
    json!({
        "package_hash": package.package_hash_hex(),
        "tick": 1,
        "state_root": hex::encode(receipt.next_replay_root),
        "checkpoint_root": hex::encode(receipt.checkpoint_root),
        "receipt_id": hex::encode(receipt.receipt_id),
    })
}

fn pretty(v: &Value) -> Result<Vec<u8>, HostError> {
    let mut bytes =
        serde_json::to_vec_pretty(v).map_err(|e| HostError::InvalidArgs(e.to_string()))?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub fn write_records(
    state: &Path,
    package: &HostPackage,
    receipt: &VmExecutionReceipt,
    manifest: &HostManifest,
) -> Result<(), HostError> {
    let receipts = state.join(STATE_RECEIPTS_REL);
    fs::create_dir_all(&receipts)?;
    fs::write(
        receipts.join(format!("{}.json", hex::encode(receipt.receipt_id))),
        pretty(&receipt_json(receipt))?,
    )?;
    fs::write(
        state.join(STATE_CHECKPOINT_REL),
        pretty(&checkpoint_json(package, receipt))?,
    )?;
    let manifest_value =
        serde_json::to_value(manifest).map_err(|e| HostError::InvalidArgs(e.to_string()))?;
    fs::write(state.join(STATE_MANIFEST_REL), pretty(&manifest_value)?)?;
    Ok(())
}

pub fn read_json(path: &Path) -> Result<Value, HostError> {
    let bytes = fs::read(path)?;
    serde_json::from_slice(&bytes)
        .map_err(|e| HostError::VerificationFailed(format!("{}: {e}", path.display())))
}

/// The recorded package_hash of a state folder (world-evr/checkpoint.json).
pub fn recorded_package_hash(state: &Path) -> Result<String, HostError> {
    let cp = read_json(&state.join(STATE_CHECKPOINT_REL))?;
    cp.get("package_hash")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| HostError::VerificationFailed("checkpoint has no package_hash".into()))
}

/// Every recorded v1 receipt, sorted by file name.
pub fn recorded_receipts(state: &Path) -> Result<Vec<Value>, HostError> {
    let dir = state.join(STATE_RECEIPTS_REL);
    let mut names: Vec<_> = fs::read_dir(&dir)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    names.sort();
    names.iter().map(|p| read_json(p)).collect()
}
