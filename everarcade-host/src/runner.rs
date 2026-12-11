use std::fs;

use execution_core::{
    external::anchor_emission::emit_external_anchor_receipt,
    vm::{execute_vm_boundary, validate_vm_receipt, VmExecutionReceipt},
};
use sha2::{Digest, Sha256};

use crate::{
    anchor_queue::{queue_anchor_intent, AnchorQueueItem},
    checkpoint_store::write_checkpoint_root,
    config::HostConfig,
    error::HostError,
    evernode::{
        anchor_intent::EvernodeAnchorIntent, host_manifest::HostManifest,
        instance::compute_vm_instance_root,
    },
    package_loader::{load_package, LoadOptions},
    persistence::HostPaths,
    receipt_store::write_receipt,
    world_evr_state::write_records,
    xrpl::transaction_builder::build_anchor_intent,
};

pub struct HostRunResult {
    pub receipt: VmExecutionReceipt,
    /// The recomputed package_hash of the supplied package (also receipt.package_root).
    pub package_hash: [u8; 32],
}

/// Load the supplied package, execute once and write the state records.
/// The package is loaded and the receipt validated before anything is written, so a load
/// refusal leaves the state folder untouched.
pub fn run_package_once(config: HostConfig) -> Result<HostRunResult, HostError> {
    let package = load_package(
        &config.package_path,
        LoadOptions {
            allow_bincode_package: config.allow_bincode_package,
        },
    )?;
    let input = package.vm_input();
    let (receipt, _) = execute_vm_boundary(&input);
    if !validate_vm_receipt(&receipt) {
        return Err(HostError::InvalidReceipt);
    }
    let paths = HostPaths::new(config.data_dir);
    paths.ensure()?;
    let _receipt_path = write_receipt(&paths.receipts, &receipt)?;
    let _checkpoint_path = write_checkpoint_root(&paths.checkpoints, &receipt.checkpoint_root)?;
    let external = emit_external_anchor_receipt(receipt.anchor_root);
    let xrpl_intent = build_anchor_intent(
        receipt.receipt_id,
        external.xrpl_anchor_root.unwrap_or(receipt.anchor_root),
    );

    let vm_instance = compute_vm_instance_root(receipt.package_root, receipt.receipt_id);
    let manifest = HostManifest {
        vm_instance_root_hex: hex::encode(vm_instance),
        package_root_hex: hex::encode(receipt.package_root),
        receipt_root_hex: hex::encode(receipt.receipt_id),
        checkpoint_root_hex: hex::encode(receipt.checkpoint_root),
    };
    let manifest_bytes = serde_json::to_vec(&manifest).expect("manifest serialization");
    let manifest_hash: [u8; 32] = Sha256::digest(manifest_bytes).into();
    let evernode_intent = EvernodeAnchorIntent {
        receipt_id_hex: hex::encode(receipt.receipt_id),
        manifest_hash_hex: hex::encode(manifest_hash),
    };
    fs::write(
        paths
            .manifests
            .join(format!("{}.json", hex::encode(receipt.receipt_id))),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )?;
    queue_anchor_intent(
        &paths.anchors,
        &AnchorQueueItem {
            receipt_id_hex: hex::encode(receipt.receipt_id),
            xrpl_intent: serde_json::to_value(xrpl_intent).unwrap(),
            evernode_intent: serde_json::to_value(evernode_intent).unwrap(),
        },
    )?;
    write_records(&paths.root, &package, &receipt, &manifest)?;
    Ok(HostRunResult {
        receipt,
        package_hash: package.package_hash,
    })
}
