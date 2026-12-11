fn temp_path() -> std::path::PathBuf {
    let mut p = std::env::temp_dir();
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    p.push(format!("everarcade-test-{}", n));
    std::fs::create_dir_all(&p).unwrap();
    p
}
fn fixture_path() -> std::path::PathBuf {
    let path = temp_path().join("civilization_package.bin");
    generate_fixture_to_path(&path).unwrap();
    path
}

use everarcade_host::{
    error::HostError,
    fixture::generate_fixture_to_path,
    package_loader::{load_package, LoadOptions},
    run_package_once,
    world_evr::{sha256, RefusalCode},
    HostConfig,
};
use execution_core::vm::validate_vm_receipt;

// #115 Step 1: the bincode fixture is used only when passed explicitly with the flag on.
#[test]
fn fixture_round_trip() {
    let path = fixture_path();
    let pkg = load_package(
        path.as_path(),
        LoadOptions {
            allow_bincode_package: true,
        },
    )
    .unwrap();
    assert_eq!(pkg.package_hash, sha256(&std::fs::read(&path).unwrap()));
    let dir = temp_path();
    let out = run_package_once(HostConfig::new(path.to_str().unwrap(), dir.as_path()).with_bincode_package())
        .unwrap();
    assert!(validate_vm_receipt(&out.receipt));
    assert_eq!(out.receipt.package_root, pkg.package_hash);
}

#[test]
fn fixture_is_refused_without_the_flag() {
    let path = fixture_path();
    match load_package(path.as_path(), LoadOptions::default()) {
        Err(HostError::Refusal(r)) => assert_eq!(r.code, RefusalCode::PkgFormatUnsupported),
        other => panic!("expected PKG_FORMAT_UNSUPPORTED, got {:?}", other.map(|p| p.package_hash)),
    }
}
