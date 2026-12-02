use lexora_crypto::keystore::{self, KeyStore};
use lexora_crypto::wrap::{self, Kek};
use lexora_crypto::{
    aead, kdf, CryptoError, KdfParams, MemoryKeyStore, Passphrase, PassphraseFileStore, SecretKey,
};

/// 只用于测试的低成本参数，正式封装会拒绝。
const FAST: KdfParams = KdfParams {
    m_kib: 64,
    t: 1,
    p: 1,
};

fn pass(s: &str) -> Passphrase {
    Passphrase::new(s).unwrap()
}

#[test]
fn aead_round_trip_and_fresh_nonce() {
    let k = SecretKey::generate().unwrap();
    let (n1, c1) = aead::seal(&k, b"entry\0a", "你好世界".as_bytes()).unwrap();
    let (n2, c2) = aead::seal(&k, b"entry\0a", "你好世界".as_bytes()).unwrap();
    assert_ne!(n1, n2);
    assert_ne!(c1, c2);
    assert_eq!(
        aead::open(&k, &n1, b"entry\0a", &c1).unwrap(),
        "你好世界".as_bytes()
    );
}

#[test]
fn aead_rejects_wrong_key_aad_and_tamper() {
    let k = SecretKey::generate().unwrap();
    let other = SecretKey::generate().unwrap();
    let (n, c) = aead::seal(&k, b"entry\0a", b"payload").unwrap();
    assert_eq!(
        aead::open(&other, &n, b"entry\0a", &c),
        Err(CryptoError::Decrypt)
    );
    assert_eq!(
        aead::open(&k, &n, b"entry\0b", &c),
        Err(CryptoError::Decrypt)
    );
    let mut bad = c.clone();
    bad[0] ^= 1;
    assert_eq!(
        aead::open(&k, &n, b"entry\0a", &bad),
        Err(CryptoError::Decrypt)
    );
    assert_eq!(
        aead::open(&k, &n, b"entry\0a", &c[..4]),
        Err(CryptoError::Decrypt)
    );
    assert!(matches!(
        aead::open(&k, &n[..12], b"entry\0a", &c),
        Err(CryptoError::BadLength { .. })
    ));
}

#[test]
fn hkdf_is_deterministic_and_domain_separated() {
    let root = SecretKey::generate().unwrap();
    let a = kdf::derive(&root, b"", kdf::info::LOCAL_RECORDS).unwrap();
    let b = kdf::derive(&root, b"", kdf::info::LOCAL_RECORDS).unwrap();
    let c = kdf::derive(&root, b"", kdf::info::LOCAL_BACKUP).unwrap();
    assert_eq!(a.expose(), b.expose());
    assert_ne!(a.expose(), c.expose());
    assert_ne!(a.expose(), root.expose());
}

#[test]
fn debug_never_prints_key_material() {
    let k = SecretKey::from_bytes([7u8; 32]);
    assert_eq!(format!("{k:?}"), "SecretKey(..)");
    assert_eq!(format!("{:?}", pass("x")), "Passphrase(..)");
}

#[test]
fn passphrase_is_nfc_normalized() {
    let salt = [1u8; 16];
    // “é” 的预组合形式与分解形式应派生出同一密钥。
    let composed = lexora_crypto::passphrase::derive(&pass("caf\u{e9}"), &salt, FAST).unwrap();
    let decomposed = lexora_crypto::passphrase::derive(&pass("cafe\u{301}"), &salt, FAST).unwrap();
    assert_eq!(composed.expose(), decomposed.expose());
    assert!(Passphrase::new("").is_err());
}

#[test]
fn kdf_params_bounds() {
    assert!(KdfParams::RECOMMENDED.meets_minimum());
    assert!(!FAST.meets_minimum());
    assert!(KdfParams {
        m_kib: 1 << 30,
        t: 3,
        p: 1
    }
    .validate()
    .is_err());
    assert!(KdfParams {
        m_kib: 64,
        t: 0,
        p: 1
    }
    .validate()
    .is_err());
}

#[test]
fn wrap_with_key_round_trip_and_binding() {
    let kek = SecretKey::generate().unwrap();
    let key = SecretKey::generate().unwrap();
    let w = wrap::wrap_with_key(&kek, &key, "local-root").unwrap();
    let json = w.to_json().unwrap();
    let back = lexora_crypto::WrappedKey::from_json(&json).unwrap();
    assert_eq!(
        back.unwrap_with_key(&kek, "local-root").unwrap().expose(),
        key.expose()
    );
    // 用途标签不符、被改标签、错误密钥均失败。
    assert!(back.unwrap_with_key(&kek, "other").is_err());
    let mut relabeled = back.clone();
    relabeled.label = "other".into();
    assert_eq!(
        relabeled.unwrap_with_key(&kek, "other").unwrap_err(),
        CryptoError::Decrypt
    );
    let wrong = SecretKey::generate().unwrap();
    assert_eq!(
        back.unwrap_with_key(&wrong, "local-root").unwrap_err(),
        CryptoError::Decrypt
    );
    // 封装文件中不出现明文密钥。
    assert!(!json.contains(&lexora_crypto_hex(key.expose())));
}

fn lexora_crypto_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[test]
fn wrap_with_passphrase_round_trip_and_param_tamper() {
    let key = SecretKey::generate().unwrap();
    let w =
        wrap::wrap_passphrase_unchecked(&pass("测试口令-甲"), &key, "local-root", FAST).unwrap();
    let got = w
        .unwrap_with_passphrase(&pass("测试口令-甲"), "local-root")
        .unwrap();
    assert_eq!(got.expose(), key.expose());
    assert_eq!(
        w.unwrap_with_passphrase(&pass("测试口令-乙"), "local-root")
            .unwrap_err(),
        CryptoError::Decrypt
    );
    // 篡改 KDF 参数：AAD 绑定参数，解封失败。
    let mut t = w.clone();
    if let Kek::Argon2id { params, .. } = &mut t.kek {
        params.t = 2;
    }
    assert!(t
        .unwrap_with_passphrase(&pass("测试口令-甲"), "local-root")
        .is_err());
    // 正式接口拒绝弱参数。
    assert_eq!(
        wrap::wrap_with_passphrase_params(&pass("x"), &key, "local-root", FAST).unwrap_err(),
        CryptoError::BadParams
    );
}

#[test]
fn unsupported_version_is_rejected() {
    let kek = SecretKey::generate().unwrap();
    let mut w = wrap::wrap_with_key(&kek, &SecretKey::generate().unwrap(), "local-root").unwrap();
    w.v = 9;
    assert_eq!(
        w.unwrap_with_key(&kek, "local-root").unwrap_err(),
        CryptoError::UnsupportedVersion(9)
    );
}

#[test]
fn memory_store_and_local_root() {
    let store = MemoryKeyStore::new();
    let a = keystore::load_or_create_local_root(&store).unwrap();
    let b = keystore::load_or_create_local_root(&store).unwrap();
    assert_eq!(a.expose(), b.expose());
    let r = keystore::records_key(&a).unwrap();
    assert_ne!(r.expose(), a.expose());
    store.delete(keystore::LOCAL_ROOT).unwrap();
    assert!(store.load(keystore::LOCAL_ROOT).unwrap().is_none());
    assert!(store.load("../escape").is_err());
    assert!(store.load("Upper").is_err());
}

#[test]
fn passphrase_file_store_persists_without_plaintext() {
    let dir = tempfile::tempdir().unwrap();
    let store = PassphraseFileStore::with_params(dir.path(), pass("测试口令-甲"), FAST);
    let key = keystore::load_or_create_local_root(&store).unwrap();
    let file = dir.path().join("local-root.lexkey");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(!text.contains(&lexora_crypto_hex(key.expose())));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    // 重新打开（模拟重启）得到同一密钥。
    let again = PassphraseFileStore::with_params(dir.path(), pass("测试口令-甲"), FAST);
    assert_eq!(
        again.load("local-root").unwrap().unwrap().expose(),
        key.expose()
    );
    // 口令错误不能解封。
    let wrong = PassphraseFileStore::with_params(dir.path(), pass("测试口令-乙"), FAST);
    assert_eq!(wrong.load("local-root").unwrap_err(), CryptoError::Decrypt);
    // 文件被改为另一用途的封装，也不能当作根密钥使用。
    again
        .store("backup", &SecretKey::generate().unwrap())
        .unwrap();
    std::fs::copy(dir.path().join("backup.lexkey"), &file).unwrap();
    assert!(again.load("local-root").is_err());
    again.delete("local-root").unwrap();
    again.delete("local-root").unwrap();
    assert!(again.load("local-root").unwrap().is_none());
}

#[test]
fn concurrent_root_initialization_yields_one_key() {
    let mem = std::sync::Arc::new(MemoryKeyStore::new());
    let dir = tempfile::tempdir().unwrap();
    let file = std::sync::Arc::new(PassphraseFileStore::with_params(
        dir.path(),
        pass("测试口令-甲"),
        FAST,
    ));
    for store in [
        mem as std::sync::Arc<dyn KeyStore>,
        file as std::sync::Arc<dyn KeyStore>,
    ] {
        let keys: Vec<_> = (0..8)
            .map(|_| {
                let s = store.clone();
                std::thread::spawn(move || keystore::load_or_create_local_root(s.as_ref()).unwrap())
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect();
        let persisted = store.load(keystore::LOCAL_ROOT).unwrap().unwrap();
        assert!(keys.iter().all(|k| k.expose() == persisted.expose()));
    }
    // 不留下临时文件。
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
}
