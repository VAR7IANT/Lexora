use lexora_engine::model::*;

fn manifest() -> ModelManifest {
    ModelManifest {
        format_version: 1,
        interface_version: 1,
        model_id: "neon-mock".into(),
        model_version: "0.1.0".into(),
        runtime: "mock".into(),
        resident_bytes: 1024,
        files: vec![ModelFile {
            name: "model.bin".into(),
            bytes: 64,
            sha256: "a".repeat(64),
        }],
    }
}
#[test]
fn admits_framework_neutral_metadata_with_explicit_limits() {
    assert_eq!(manifest().validate_structure(1024, 64), Ok(()));
    assert_eq!(
        manifest().validate_structure(1023, 64),
        Err(ManifestError::ResourceLimit)
    );
    assert_eq!(
        manifest().validate_structure(1024, 63),
        Err(ManifestError::ResourceLimit)
    );
}
#[test]
fn rejects_traversal_absolute_paths_and_windows_aliases() {
    for name in [
        "../model.bin",
        "a/weights",
        "a\\weights",
        "C:weights",
        ".hidden",
        "CON.bin",
        "aux",
        "model.",
    ] {
        let mut m = manifest();
        m.files[0].name = name.into();
        assert_eq!(
            m.validate_structure(4096, 4096),
            Err(ManifestError::InvalidFiles)
        );
    }
    let mut m = manifest();
    let mut alias = m.files[0].clone();
    alias.name = "MODEL.BIN".into();
    m.files.push(alias);
    assert_eq!(
        m.validate_structure(4096, 4096),
        Err(ManifestError::InvalidFiles)
    );
}
#[test]
fn rejects_incompatible_hashes_and_size_overflow() {
    let mut m = manifest();
    m.interface_version = 2;
    assert_eq!(
        m.validate_structure(4096, 4096),
        Err(ManifestError::Incompatible)
    );
    for hash in ["A".repeat(64), "f".repeat(63), "g".repeat(64)] {
        let mut m = manifest();
        m.files[0].sha256 = hash;
        assert_eq!(
            m.validate_structure(4096, 4096),
            Err(ManifestError::InvalidFiles)
        );
    }
    let mut m = manifest();
    m.files[0].bytes = u64::MAX;
    let mut second = m.files[0].clone();
    second.name = "second.bin".into();
    m.files.push(second);
    assert_eq!(
        m.validate_structure(4096, u64::MAX),
        Err(ManifestError::ResourceLimit)
    );
}
