//! 用 keyring-core 的内存模拟存储测试逻辑；真实系统密钥库的测试见 `os_store`，默认忽略。

use std::sync::Arc;
use std::thread;

use keyring_core::mock;
use lexora_crypto::keystore::{load_or_create_local_root, LOCAL_ROOT};
use lexora_crypto::{KeyStore, SecretKey};
use lexora_keystore::OsKeyStore;

fn mock_store(dir: &std::path::Path) -> OsKeyStore {
    OsKeyStore::with_store(mock::Store::new().unwrap(), "dev.lexora.test", dir).unwrap()
}

#[test]
fn round_trip_and_delete() {
    let dir = tempfile::tempdir().unwrap();
    let ks = mock_store(dir.path());
    assert!(ks.load("records").unwrap().is_none());
    let k = SecretKey::generate().unwrap();
    ks.store("records", &k).unwrap();
    assert_eq!(ks.load("records").unwrap().unwrap().expose(), k.expose());
    ks.delete("records").unwrap();
    assert!(ks.load("records").unwrap().is_none());
    // 删除不存在的条目是幂等的。
    ks.delete("records").unwrap();
}

#[test]
fn rejects_bad_names_and_services() {
    let dir = tempfile::tempdir().unwrap();
    let ks = mock_store(dir.path());
    for bad in ["", "../x", "Upper", "a b", &"x".repeat(65)] {
        assert!(ks.load(bad).is_err(), "{bad:?}");
    }
    let store = mock::Store::new().unwrap();
    assert!(OsKeyStore::with_store(store, "bad service", dir.path()).is_err());
}

#[test]
fn concurrent_initialization_agrees_on_one_key() {
    let dir = tempfile::tempdir().unwrap();
    let ks = Arc::new(mock_store(dir.path()));
    let keys: Vec<_> = (0..8)
        .map(|_| {
            let ks = ks.clone();
            thread::spawn(move || *load_or_create_local_root(ks.as_ref()).unwrap().expose())
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|h| h.join().unwrap())
        .collect();
    assert!(keys.windows(2).all(|w| w[0] == w[1]));
    assert_eq!(ks.load(LOCAL_ROOT).unwrap().unwrap().expose(), &keys[0]);
}

#[test]
fn wrong_length_secret_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let store = mock::Store::new().unwrap();
    let e = keyring_core::Entry::new_in_store(
        &(store.clone() as Arc<keyring_core::CredentialStore>),
        "dev.lexora.test",
        "short",
    )
    .unwrap();
    e.set_secret(&[1, 2, 3]).unwrap();
    let ks = OsKeyStore::with_store(store, "dev.lexora.test", dir.path()).unwrap();
    assert!(ks.load("short").is_err());
}

/// 写入真实系统密钥库。只在设置了 LEXORA_OS_KEYSTORE_TEST=1 时运行（CI 的 macOS / Windows）。
#[test]
fn os_store() {
    if std::env::var("LEXORA_OS_KEYSTORE_TEST").as_deref() != Ok("1") {
        eprintln!("跳过：未设置 LEXORA_OS_KEYSTORE_TEST=1");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let suffix = hex(&lexora_crypto::random_bytes::<6>().unwrap());
    let service = format!("dev.lexora.ci-{suffix}");
    let ks = OsKeyStore::with_store(
        lexora_keystore::platform_store().unwrap(),
        &service,
        dir.path(),
    )
    .unwrap();
    let k = SecretKey::generate().unwrap();
    let got = ks.store_if_absent("ci-key", &k).unwrap();
    assert_eq!(got.expose(), k.expose());
    let other = SecretKey::generate().unwrap();
    assert_eq!(
        ks.store_if_absent("ci-key", &other).unwrap().expose(),
        k.expose()
    );
    assert_eq!(ks.load("ci-key").unwrap().unwrap().expose(), k.expose());
    ks.delete("ci-key").unwrap();
    assert!(ks.load("ci-key").unwrap().is_none());
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// 没有系统密钥库服务时必须返回错误而不是崩溃，调用方据此退回文件存储。
#[test]
fn platform_store_never_panics() {
    let _ = lexora_keystore::platform_store();
}
