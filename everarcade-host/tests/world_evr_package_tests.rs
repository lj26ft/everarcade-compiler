//! #115 Step 1: the world.evr directory package through run, verify and replay-verify,
//! the refusal codes, and the explicit-flag bincode path. Offline; temp folders only.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use everarcade_host::{
    package_loader::{load_package, LoadOptions},
    world_evr::{load_world_evr, sha256, RefusalCode},
};

const EXIT_LOAD_REFUSAL: i32 = 2;
const EXIT_REPLAY_MISMATCH: i32 = 3;

fn committed_package() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../examples/world-factory/frontier-settlement/out/world.evr")
}

fn host(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_everarcade-host"))
        .args(args)
        .output()
        .unwrap()
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn files_under(root: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        for e in fs::read_dir(&dir).unwrap() {
            let e = e.unwrap();
            let name = e.file_name().into_string().unwrap();
            let rel = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
            if e.file_type().unwrap().is_dir() {
                stack.push((e.path(), rel));
            } else {
                out.insert(rel);
            }
        }
    }
    out
}

fn copy_package(src: &Path, dst: &Path) {
    for rel in files_under(src) {
        let to = dst.join(&rel);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::copy(src.join(&rel), to).unwrap();
    }
}

/// Listing digest of a folder: names plus per-file sha256.
fn state_digest(dir: &Path) -> String {
    let mut acc = String::new();
    for rel in files_under(dir) {
        acc.push_str(&format!("{rel} {}\n", hex::encode(sha256(&fs::read(dir.join(&rel)).unwrap()))));
    }
    hex::encode(sha256(acc.as_bytes()))
}

/// The spec V1 stream computed independently of the host loader.
fn stream_hash(dir: &Path) -> String {
    let mut stream = Vec::new();
    for rel in files_under(dir) {
        if rel == "hash-manifest.json" || rel == "expected-package-hash.txt" {
            continue;
        }
        stream.extend_from_slice(rel.as_bytes());
        stream.push(0);
        stream.extend_from_slice(hex::encode(sha256(&fs::read(dir.join(&rel)).unwrap())).as_bytes());
        stream.push(b'\n');
    }
    hex::encode(sha256(&stream))
}

fn rebuild_hash_manifest(dir: &Path, swap_first_two: bool) {
    let mut entries: Vec<String> = files_under(dir)
        .into_iter()
        .filter(|r| r != "hash-manifest.json" && r != "expected-package-hash.txt")
        .collect();
    if swap_first_two {
        entries.swap(0, 1);
    }
    let files: Vec<serde_json::Value> = entries
        .iter()
        .map(|r| {
            serde_json::json!({
                "path": r,
                "sha256": hex::encode(sha256(&fs::read(dir.join(r)).unwrap())),
            })
        })
        .collect();
    let hm = serde_json::json!({
        "hash_alg": "sha256",
        "file_order": "lexicographic-by-path",
        "files": files,
    });
    fs::write(dir.join("hash-manifest.json"), serde_json::to_vec_pretty(&hm).unwrap()).unwrap();
}

fn rebuild_expected(dir: &Path) {
    fs::write(dir.join("expected-package-hash.txt"), format!("{}\n", stream_hash(dir))).unwrap();
}

fn edit_first(dir: &Path, rel: &str, old: &str, new: &str) {
    let p = dir.join(rel);
    let text = fs::read_to_string(&p).unwrap();
    assert!(text.contains(old), "edit target not found in {rel}");
    fs::write(&p, text.replacen(old, new, 1)).unwrap();
}

fn derived(root: &Path, name: &str) -> PathBuf {
    let d = root.join(name);
    copy_package(&committed_package(), &d);
    d
}

fn expected_hash() -> String {
    fs::read_to_string(committed_package().join("expected-package-hash.txt"))
        .unwrap()
        .trim_end_matches('\n')
        .to_string()
}

fn assert_refusal(out: &Output, code: &str) {
    assert_eq!(out.status.code(), Some(EXIT_LOAD_REFUSAL), "exit for {code}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), format!("refusal={code}\n"));
}

#[test]
fn committed_package_loads_and_its_hash_matches_both_routes() {
    let pkg = load_world_evr(&committed_package()).expect("committed package loads");
    assert_eq!(pkg.package_hash_hex(), expected_hash());
    assert_eq!(pkg.package_hash_hex(), stream_hash(&committed_package()));
    // O-3: the four roots are distinct and derived, not constants.
    let roots = [pkg.execution_root, pkg.replay_root, pkg.proof_root, pkg.checkpoint_root];
    let unique: BTreeSet<_> = roots.iter().collect();
    assert_eq!(unique.len(), 4);
    assert!(roots.iter().all(|r| *r != pkg.package_hash));
}

#[test]
fn run_verify_and_replay_bind_one_package_hash() {
    let tmp = tempfile::tempdir().unwrap();
    let pkg = derived(tmp.path(), "pkg");
    let state = tmp.path().join("state");
    fs::create_dir(&state).unwrap();
    let want = expected_hash();

    let out = host(&["run", "--package", s(&pkg), "--state", s(&state)]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let lines: Vec<&str> = stdout.lines().filter(|l| l.starts_with("package_hash=")).collect();
    assert_eq!(lines, vec![format!("package_hash={want}").as_str()]);

    let cp: serde_json::Value =
        serde_json::from_slice(&fs::read(state.join("world-evr/checkpoint.json")).unwrap()).unwrap();
    assert_eq!(cp["package_hash"], want.as_str());
    let hm: serde_json::Value =
        serde_json::from_slice(&fs::read(state.join("world-evr/host-manifest.json")).unwrap()).unwrap();
    assert_eq!(hm["package_root_hex"], want.as_str());
    let receipts = files_under(&state.join("world-evr/receipts"));
    assert_eq!(receipts.len(), 1);
    for r in &receipts {
        let v: serde_json::Value =
            serde_json::from_slice(&fs::read(state.join("world-evr/receipts").join(r)).unwrap()).unwrap();
        assert_eq!(v["package_root"], want.as_str());
    }

    let out = host(&["verify", "--package", s(&pkg)]);
    assert!(out.status.success());
    let out = host(&["verify", "--package", s(&pkg), "--state", s(&state)]);
    assert!(out.status.success());
    let out = host(&["verify", "--state", s(&state)]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let out = host(&["replay-verify", "--package", s(&pkg), "--state", s(&state)]);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout), "replay_verify=ok\n");

    // One LF appended to proof/certification.json: both refuse, state unchanged.
    let edited = derived(tmp.path(), "one-byte");
    let cert = edited.join("proof/certification.json");
    let mut bytes = fs::read(&cert).unwrap();
    bytes.push(b'\n');
    fs::write(&cert, bytes).unwrap();
    let before = state_digest(&state);
    assert_refusal(&host(&["verify", "--package", s(&edited)]), "PKG_FILE_DIGEST");
    assert_refusal(
        &host(&["replay-verify", "--package", s(&edited), "--state", s(&state)]),
        "PKG_FILE_DIGEST",
    );
    assert_eq!(state_digest(&state), before);

    // A recorded receipt changed after the run: replay reports a mismatch.
    let r = state.join("world-evr/receipts").join(receipts.iter().next().unwrap());
    let mut v: serde_json::Value = serde_json::from_slice(&fs::read(&r).unwrap()).unwrap();
    v["next_replay_root"] = serde_json::Value::String("00".repeat(32));
    fs::write(&r, serde_json::to_vec_pretty(&v).unwrap()).unwrap();
    let out = host(&["replay-verify", "--package", s(&pkg), "--state", s(&state)]);
    assert_eq!(out.status.code(), Some(EXIT_REPLAY_MISMATCH));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "replay_verify=mismatch\n");
}

#[test]
fn malformed_packages_refuse_with_one_line_and_write_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut cases: Vec<(String, PathBuf, &str)> = Vec::new();

    cases.push(("c01".into(), root.join("c01-does-not-exist"), "PKG_NOT_FOUND"));
    let c02 = root.join("c02-ten-bytes");
    fs::write(&c02, b"0123456789").unwrap();
    cases.push(("c02".into(), c02, "PKG_FORMAT_UNSUPPORTED"));
    let c03 = root.join("c03-400-bytes");
    fs::write(&c03, vec![b'0'; 400]).unwrap();
    cases.push(("c03".into(), c03, "PKG_FORMAT_UNSUPPORTED"));

    let c04 = derived(root, "c04");
    edit_first(&c04, "proof/certification.json", "}", "}\n");
    cases.push(("c04".into(), c04, "PKG_FILE_DIGEST"));

    let c05 = derived(root, "c05");
    let cert = c05.join("proof/certification.json");
    let mut b = fs::read(&cert).unwrap();
    b.push(b'\n');
    fs::write(&cert, b).unwrap();
    rebuild_hash_manifest(&c05, false);
    cases.push(("c05".into(), c05, "PKG_HASH_MISMATCH"));

    let c06 = derived(root, "c06");
    fs::write(c06.join("extra.txt"), b"extra\n").unwrap();
    cases.push(("c06".into(), c06, "PKG_UNHASHED_FILE"));

    let c07 = derived(root, "c07");
    fs::remove_file(c07.join("proof/certification.json")).unwrap();
    cases.push(("c07".into(), c07, "PKG_FILE_MISSING"));

    let c08 = derived(root, "c08");
    edit_first(&c08, "manifest.json", "{", "{\n  \"zz_extra_key\": 1,");
    rebuild_hash_manifest(&c08, false);
    rebuild_expected(&c08);
    cases.push(("c08".into(), c08, "PKG_SCHEMA_CLOSURE"));

    let c09 = derived(root, "c09");
    let rid = "everarcade-world-factory-runtime";
    for rel in ["runtime/runtime.json", "genesis/genesis.json", "proof/certification.json", "manifest.json"] {
        let p = c09.join(rel);
        let t = fs::read_to_string(&p).unwrap();
        fs::write(&p, t.replace(rid, "ea-unknown-runtime")).unwrap();
    }
    for (rel, key) in [("runtime/runtime.json", "runtime"), ("genesis/genesis.json", "genesis")] {
        let old = hex::encode(sha256(&fs::read(committed_package().join(rel)).unwrap()));
        let new = hex::encode(sha256(&fs::read(c09.join(rel)).unwrap()));
        assert_ne!(old, new, "{key} digest must change");
        edit_first(&c09, "manifest.json", &old, &new);
    }
    rebuild_hash_manifest(&c09, false);
    rebuild_expected(&c09);
    cases.push(("c09".into(), c09, "PKG_RUNTIME_UNSUPPORTED"));

    let c11 = derived(root, "c11");
    edit_first(&c11, "manifest.json", "\"spec_version\": \"V1\"", "\"spec_version\": \"V2\"");
    rebuild_hash_manifest(&c11, false);
    rebuild_expected(&c11);
    cases.push(("c11".into(), c11, "PKG_SPEC_VERSION"));

    let c12 = derived(root, "c12");
    fs::write(c12.join("proof/certification.json"), b"{\n").unwrap();
    rebuild_hash_manifest(&c12, false);
    rebuild_expected(&c12);
    cases.push(("c12".into(), c12, "PKG_JSON_PARSE"));

    let c13 = derived(root, "c13");
    rebuild_hash_manifest(&c13, true);
    cases.push(("c13".into(), c13, "PKG_HASH_MANIFEST_ORDER"));

    let c14 = derived(root, "c14");
    edit_first(
        &c14,
        "manifest.json",
        "\"world_id\": \"frontier-settlement-demo\"",
        "\"world_id\": \"frontier-settlement-demo-x\"",
    );
    rebuild_hash_manifest(&c14, false);
    rebuild_expected(&c14);
    cases.push(("c14".into(), c14, "PKG_MANIFEST_BINDING"));

    let c15 = derived(root, "c15");
    edit_first(
        &c15,
        "restore/checkpoint.json",
        "\"root_package\": \"frontier-settlement-demo\"",
        "\"root_package\": \"frontier-settlement-demo-x\"",
    );
    rebuild_hash_manifest(&c15, false);
    rebuild_expected(&c15);
    cases.push(("c15".into(), c15, "PKG_RESTORE_BINDING"));

    let c16 = derived(root, "c16");
    let cp_text = fs::read_to_string(c16.join("restore/checkpoint.json")).unwrap();
    let cp: serde_json::Value = serde_json::from_str(&cp_text).unwrap();
    let cr = cp["roots"]["continuity_root"].as_str().unwrap().to_string();
    let mut cr2 = cr.clone();
    let last = cr2.pop().unwrap();
    cr2.push(if last == '0' { '1' } else { '0' });
    edit_first(&c16, "restore/checkpoint.json", &cr, &cr2);
    rebuild_hash_manifest(&c16, false);
    rebuild_expected(&c16);
    cases.push(("c16".into(), c16, "PKG_CONTINUITY_ROOT"));

    let c10 = root.join("c10-bincode-sample");
    assert!(host(&["generate-fixture", "--output", s(&c10)]).status.success());
    cases.push(("c10".into(), c10, "PKG_FORMAT_UNSUPPORTED"));

    let mut covered = BTreeSet::new();
    for (name, path, code) in &cases {
        let state = root.join(format!("state-{name}"));
        fs::create_dir(&state).unwrap();
        let before = state_digest(&state);
        let out = host(&["run", "--package", s(path), "--state", s(&state)]);
        assert_refusal(&out, code);
        assert_eq!(state_digest(&state), before, "{name} wrote to the state folder");
        assert!(files_under(&state).is_empty(), "{name} wrote to the state folder");
        covered.insert(*code);
    }
    assert_eq!(covered.len(), 14, "all 14 Step 1 load codes covered");
}

#[test]
fn fixture_runs_only_when_passed_explicitly_with_the_flag() {
    let tmp = tempfile::tempdir().unwrap();
    let fixture = tmp.path().join("fixture.bin");
    assert!(host(&["generate-fixture", "--output", s(&fixture)]).status.success());

    // Flag absent: refused, nothing substituted.
    let state = tmp.path().join("state-off");
    fs::create_dir(&state).unwrap();
    assert_refusal(
        &host(&["run", "--package", s(&fixture), "--state", s(&state)]),
        "PKG_FORMAT_UNSUPPORTED",
    );
    assert!(files_under(&state).is_empty());
    match load_package(&fixture, LoadOptions::default()) {
        Err(everarcade_host::error::HostError::Refusal(r)) => {
            assert_eq!(r.code, RefusalCode::PkgFormatUnsupported)
        }
        _ => panic!("bincode accepted without the flag"),
    }

    // Flag present: the fixture runs and prints its own package_hash.
    let state = tmp.path().join("state-on");
    let out = host(&[
        "run",
        "--package",
        s(&fixture),
        "--state",
        s(&state),
        "--allow-bincode-package",
    ]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let want = format!("package_hash={}", hex::encode(sha256(&fs::read(&fixture).unwrap())));
    assert!(String::from_utf8_lossy(&out.stdout).lines().any(|l| l == want));

    // Flag present, truncated file: CodecError surfaced, no package_hash, state unchanged.
    let bytes = fs::read(&fixture).unwrap();
    let truncated = tmp.path().join("truncated.bin");
    fs::write(&truncated, &bytes[..bytes.len() / 2]).unwrap();
    let state = tmp.path().join("state-truncated");
    fs::create_dir(&state).unwrap();
    let out = host(&[
        "run",
        "--package",
        s(&truncated),
        "--state",
        s(&state),
        "--allow-bincode-package",
    ]);
    assert!(!out.status.success());
    assert!(!String::from_utf8_lossy(&out.stdout).contains("package_hash="));
    assert!(String::from_utf8_lossy(&out.stderr).contains("codec error"));
    assert!(files_under(&state).is_empty());
}
