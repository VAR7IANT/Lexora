#![cfg(windows)]

use std::sync::{Arc, Barrier};

use lexora_crypto::keystore::{load_or_create_local_root, KeyStore, LOCAL_ROOT};
use lexora_crypto::{DpapiKeyStore, SecretKey};

#[test]
fn round_trip_and_authenticate_key_name() {
    let directory = tempfile::tempdir().unwrap();
    let store = DpapiKeyStore::new(directory.path());
    let key = SecretKey::generate().unwrap();
    assert!(store.load("absent").unwrap().is_none());
    store.store("round-trip", &key).unwrap();
    let disk = std::fs::read(directory.path().join("round-trip.dpapi")).unwrap();
    assert!(!disk.windows(32).any(|window| window == key.expose()));
    assert!(
        DpapiKeyStore::new(directory.path())
            .load("round-trip")
            .unwrap()
            .unwrap()
            .expose()
            == key.expose()
    );
    std::fs::copy(
        directory.path().join("round-trip.dpapi"),
        directory.path().join("other-name.dpapi"),
    )
    .unwrap();
    assert!(store.load("other-name").is_err());
    store.delete("round-trip").unwrap();
    assert!(store.load("round-trip").unwrap().is_none());
}

#[test]
fn concurrent_initialization_returns_the_persisted_winner() {
    let directory = tempfile::tempdir().unwrap();
    let gate = Arc::new(Barrier::new(6));
    let threads: Vec<_> = (0..6)
        .map(|_| {
            let store = DpapiKeyStore::new(directory.path());
            let gate = gate.clone();
            std::thread::spawn(move || {
                gate.wait();
                load_or_create_local_root(&store).unwrap()
            })
        })
        .collect();
    let keys: Vec<_> = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect();
    let on_disk = DpapiKeyStore::new(directory.path())
        .load(LOCAL_ROOT)
        .unwrap()
        .unwrap();
    assert!(keys.iter().all(|key| key.expose() == on_disk.expose()));
}
