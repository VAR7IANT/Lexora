//! 跨语言测试向量：`protocol/fixtures/device-log-v1.json` 由本文件的忽略测试生成，
//! Rust 与 Go 服务器都必须能验证它。文件只含公开数据（账户 ID、公钥、签名、链头），
//! 密钥在生成时随机产生后即丢弃。
//!
//! 重新生成：`cargo test -p lexora-sync --test fixture -- --ignored`

use lexora_sync::devicelog::{Action, DeviceLog, Issuer, LogEntry, LogHead};
use lexora_sync::recovery::RecoveryKey;
use lexora_sync::{AccountId, DeviceIdentity};
use serde::{Deserialize, Serialize};

const PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../protocol/fixtures/device-log-v1.json"
);

#[derive(Serialize, Deserialize)]
struct Fixture {
    account: AccountId,
    entries: Vec<LogEntry>,
    head: LogHead,
    active: usize,
}

#[test]
#[ignore = "生成测试向量"]
fn generate() {
    let acc = AccountId::generate().unwrap();
    let a = DeviceIdentity::generate();
    let b = DeviceIdentity::generate();
    let c = DeviceIdentity::generate();
    let rk = RecoveryKey::generate().unwrap();
    let rk2 = RecoveryKey::generate().unwrap();
    let mut log = DeviceLog::genesis(acc, &a, &rk, 1_000).unwrap();
    log.append(
        Action::Add {
            device: b.public(),
            recovery_pk: None,
        },
        Issuer::Device(&a),
        2_000,
    )
    .unwrap();
    log.append(
        Action::Revoke {
            device: a.device_id(),
        },
        Issuer::Device(&b),
        3_000,
    )
    .unwrap();
    log.append(
        Action::Add {
            device: c.public(),
            recovery_pk: None,
        },
        Issuer::Recovery(&rk),
        4_000,
    )
    .unwrap();
    log.append(
        Action::RecoveryRotate {
            recovery_pk: rk2.public().unwrap(),
        },
        Issuer::Device(&c),
        5_000,
    )
    .unwrap();
    let f = Fixture {
        account: acc,
        entries: log.entries().to_vec(),
        head: log.head(),
        active: log.active().count(),
    };
    std::fs::write(PATH, serde_json::to_string_pretty(&f).unwrap() + "\n").unwrap();
}

#[test]
fn fixture_verifies() {
    let f: Fixture = serde_json::from_str(&std::fs::read_to_string(PATH).unwrap()).unwrap();
    let log = DeviceLog::verify(f.account, f.entries).unwrap();
    assert_eq!(log.head(), f.head);
    assert_eq!(log.active().count(), f.active);
}
