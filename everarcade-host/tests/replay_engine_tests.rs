use execution_core::{codec::package_encode::encode_package, vm::execute_vm_boundary};

use everarcade_host::{
    fixture::civilization_fixture::generate_civilization_fixture_package,
    replay_engine::verify_receipt_replay_from_artifacts, world_evr::HostPackage,
};

// #115 Step 1: the replay binds the package by package_hash and starts from the package's
// own initial state. The fixture is passed explicitly as a bincode package.
fn fixture_host_package() -> HostPackage {
    let package = generate_civilization_fixture_package();
    HostPackage::from_civilization_package(&package, &encode_package(&package))
}

#[test]
fn replay_engine_reconstructs_identical_receipt() {
    let package = fixture_host_package();
    let (receipt, _) = execute_vm_boundary(&package.vm_input());
    let report = verify_receipt_replay_from_artifacts(&package, &receipt).expect("replay report");

    assert!(report.receipt_canonical_valid);
    assert!(report.package_matches_receipt);
    assert!(report.deterministic_replay_match);
    assert!(report.verified());
}

#[test]
fn replay_engine_detects_tampered_receipt() {
    let package = fixture_host_package();
    let (mut receipt, _) = execute_vm_boundary(&package.vm_input());
    receipt.next_replay_root[0] ^= 0xFF;

    let report = verify_receipt_replay_from_artifacts(&package, &receipt).expect("replay report");

    assert!(!report.receipt_canonical_valid);
    assert!(!report.deterministic_replay_match);
    assert!(!report.verified());
}

#[test]
fn replay_engine_rejects_a_receipt_of_another_package() {
    let package = fixture_host_package();
    let (receipt, _) = execute_vm_boundary(&package.vm_input());
    let mut other = package.clone();
    other.package_hash[0] ^= 0x01;
    let report = verify_receipt_replay_from_artifacts(&other, &receipt).expect("replay report");
    assert!(!report.package_matches_receipt);
    assert!(!report.verified());
}
