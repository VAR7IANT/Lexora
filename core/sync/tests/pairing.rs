//! 配对测试：模拟恶意服务器替换公钥。所有密钥运行时生成。

use lexora_crypto::SecretKey;
use lexora_sync::devicelog::DeviceLog;
use lexora_sync::pairing;
use lexora_sync::recovery::RecoveryKey;
use lexora_sync::{AccountId, DeviceIdentity, DevicePublic};

fn setup() -> (DevicePublic, DevicePublic, lexora_sync::devicelog::LogHead) {
    let a = DeviceIdentity::generate();
    let b = DeviceIdentity::generate();
    let log = DeviceLog::genesis(
        AccountId::generate().unwrap(),
        &a,
        &RecoveryKey::generate().unwrap(),
        1,
    )
    .unwrap();
    (a.public(), b.public(), log.head())
}

#[test]
fn qr_pairing_rejects_substituted_keys() {
    let (a, b, head) = setup();
    let ps = SecretKey::generate().unwrap();
    let pid: [u8; 16] = lexora_crypto::random_bytes().unwrap();
    let mac = pairing::qr_mac(&ps, &pid, &head, &a, &b).unwrap();
    pairing::qr_verify(&ps, &pid, &head, &a, &b, &mac).unwrap();
    // 服务器只替换 B 的密钥协商公钥。
    let mut swapped = b;
    swapped.kx_pk = DeviceIdentity::generate().public().kx_pk;
    assert!(pairing::qr_verify(&ps, &pid, &head, &a, &swapped, &mac).is_err());
    // 服务器不知道 ps，无法为替换后的公钥重新计算 MAC。
    let guess = SecretKey::generate().unwrap();
    let forged = pairing::qr_mac(&guess, &pid, &head, &a, &swapped).unwrap();
    assert!(pairing::qr_verify(&ps, &pid, &head, &a, &swapped, &forged).is_err());
    // 配对会话 ID 不同也失败。
    assert!(pairing::qr_verify(&ps, &[0; 16], &head, &a, &b, &mac).is_err());
}

#[test]
fn sas_commitment_binds_new_device_keys() {
    let (a, b, head) = setup();
    let n_b: [u8; 32] = lexora_crypto::random_bytes().unwrap();
    let n_a: [u8; 32] = lexora_crypto::random_bytes().unwrap();
    let c = pairing::sas_commit(&b, &n_b);
    pairing::sas_check_commit(&c, &b, &n_b).unwrap();
    let code = pairing::sas_code(&head, &a, &b, &n_a, &n_b);
    assert_eq!(code.len(), 6);
    assert!(code.bytes().all(|x| x.is_ascii_digit()));
    // 双方计算一致。
    assert_eq!(code, pairing::sas_code(&head, &a, &b, &n_a, &n_b));
    // 中间人换掉 B 的公钥：承诺不符；即使绕过承诺，SAS 也不同（概率约 1e-6 相同）。
    let mallory = DeviceIdentity::generate().public();
    assert!(pairing::sas_check_commit(&c, &mallory, &n_b).is_err());
    assert_ne!(code, pairing::sas_code(&head, &a, &mallory, &n_a, &n_b));
}

#[test]
fn auth_message_binds_origin() {
    let ch: [u8; 32] = lexora_crypto::random_bytes().unwrap();
    let id = DeviceIdentity::generate();
    let m1 = lexora_sync::auth::challenge_message("https://sync.example.invalid", &ch);
    let m2 = lexora_sync::auth::challenge_message("https://other.example.invalid", &ch);
    let sig = id.sign(&m1);
    id.public().verify(&m1, &sig).unwrap();
    assert!(id.public().verify(&m2, &sig).is_err());
}
