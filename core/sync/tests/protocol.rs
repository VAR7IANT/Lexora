//! 协议原语测试。所有密钥在运行时随机生成，载荷为虚构数据。

use lexora_sync::devicelog::{Action, DeviceLog, Issuer, LogHead};
use lexora_sync::envelope::{self, Envelope, EnvelopeKind, Header};
use lexora_sync::epoch::EpochKey;
use lexora_sync::recovery::RecoveryKey;
use lexora_sync::{AccountId, DeviceIdentity, SyncError};

fn header(acc: AccountId, me: &DeviceIdentity, epoch: u32, seq: u64, prev: [u8; 32]) -> Header {
    Header {
        kind: EnvelopeKind::Delta,
        account: acc,
        device: me.device_id(),
        epoch,
        seq,
        prev_hash: prev,
    }
}

#[test]
fn envelope_round_trip_padding_and_tamper() {
    let acc = AccountId::generate().unwrap();
    let a = DeviceIdentity::generate();
    let ek = EpochKey::generate(0).unwrap();
    let bytes = envelope::seal(&header(acc, &a, 0, 1, [0; 32]), &a, &ek, b"{\"op\":1}").unwrap();
    // 填充到 256 的倍数：长度不随小载荷变化。
    let bytes2 = envelope::seal(&header(acc, &a, 0, 1, [0; 32]), &a, &ek, b"{}").unwrap();
    assert_eq!(bytes.len(), bytes2.len());
    let env = Envelope::parse(bytes.clone()).unwrap();
    env.verify(&a.public()).unwrap();
    assert_eq!(env.open(&ek).unwrap(), b"{\"op\":1}");
    // 篡改头、密文或签名都会失败。
    for pos in [10, 45, 120, bytes.len() - 1] {
        let mut t = bytes.clone();
        t[pos] ^= 1;
        let r = Envelope::parse(t).and_then(|e| e.verify(&a.public()));
        assert!(r.is_err(), "pos {pos}");
    }
    // 其他设备的公钥不能验证；错误纪元密钥不能解密。
    let b = DeviceIdentity::generate();
    assert_eq!(env.verify(&b.public()), Err(SyncError::UnknownDevice));
    let other = EpochKey::generate(0).unwrap();
    assert!(env.open(&other).is_err());
    assert_eq!(
        env.open(&EpochKey::generate(1).unwrap()).unwrap_err(),
        SyncError::MissingEpochKey(0)
    );
}

#[test]
fn envelope_rejects_bad_magic_version_and_seq_zero() {
    let acc = AccountId::generate().unwrap();
    let a = DeviceIdentity::generate();
    let ek = EpochKey::generate(0).unwrap();
    assert!(envelope::seal(&header(acc, &a, 0, 0, [0; 32]), &a, &ek, b"x").is_err());
    let good = envelope::seal(&header(acc, &a, 0, 1, [0; 32]), &a, &ek, b"x").unwrap();
    let mut m = good.clone();
    m[0] = b'X';
    assert!(Envelope::parse(m).is_err());
    let mut v = good.clone();
    v[4] = 9;
    assert_eq!(Envelope::parse(v).unwrap_err(), SyncError::Version(9));
    assert!(Envelope::parse(good[..50].to_vec()).is_err());
}

#[test]
fn epoch_key_wraps_to_device_and_recovery_only() {
    let acc = AccountId::generate().unwrap();
    let a = DeviceIdentity::generate();
    let b = DeviceIdentity::generate();
    let ek = EpochKey::generate(3).unwrap();
    let blob = ek.wrap_for_device(acc, &b.public()).unwrap();
    let got = EpochKey::unwrap_for_device(acc, 3, &b, &blob).unwrap();
    assert_eq!(
        got.envelope_key().unwrap().expose(),
        ek.envelope_key().unwrap().expose()
    );
    // 不是收件设备、纪元或账户不符都无法解开。
    assert!(EpochKey::unwrap_for_device(acc, 3, &a, &blob).is_err());
    assert!(EpochKey::unwrap_for_device(acc, 4, &b, &blob).is_err());
    assert!(EpochKey::unwrap_for_device(AccountId::generate().unwrap(), 3, &b, &blob).is_err());
    let rk = RecoveryKey::generate().unwrap();
    let rblob = ek.wrap_for_recovery(acc, &rk.wrap_key().unwrap()).unwrap();
    let r = EpochKey::unwrap_for_recovery(acc, 3, &rk.wrap_key().unwrap(), &rblob).unwrap();
    assert_eq!(
        r.envelope_key().unwrap().expose(),
        ek.envelope_key().unwrap().expose()
    );
    let rk2 = RecoveryKey::generate().unwrap();
    assert!(EpochKey::unwrap_for_recovery(acc, 3, &rk2.wrap_key().unwrap(), &rblob).is_err());
}

#[test]
fn recovery_key_display_parse_round_trip() {
    let rk = RecoveryKey::generate().unwrap();
    let shown = rk.display();
    assert_eq!(shown.len(), 52 + 12);
    assert_eq!(shown.split('-').count(), 13);
    let back = RecoveryKey::parse(&shown.to_lowercase().replace('-', " ")).unwrap();
    assert_eq!(back.recovery_id().unwrap(), rk.recovery_id().unwrap());
    assert!(RecoveryKey::parse(&shown[..40]).is_err());
    assert!(RecoveryKey::parse(&format!("{}U", &shown[..shown.len() - 1])).is_err());
    assert_eq!(format!("{rk:?}"), "RecoveryKey(..)");
}

fn genesis() -> (AccountId, DeviceIdentity, RecoveryKey, DeviceLog) {
    let acc = AccountId::generate().unwrap();
    let a = DeviceIdentity::generate();
    let rk = RecoveryKey::generate().unwrap();
    let log = DeviceLog::genesis(acc, &a, &rk, 1_000).unwrap();
    (acc, a, rk, log)
}

#[test]
fn device_log_add_revoke_and_reverify() {
    let (acc, a, _rk, mut log) = genesis();
    let b = DeviceIdentity::generate();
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
    assert!(log.device(&a.device_id()).is_none());
    assert!(log.is_revoked(&a.device_id()));
    // 被撤销的设备不能再签发，也不能被重新添加。
    let c = DeviceIdentity::generate();
    assert_eq!(
        log.clone()
            .append(
                Action::Add {
                    device: c.public(),
                    recovery_pk: None
                },
                Issuer::Device(&a),
                4_000
            )
            .unwrap_err(),
        SyncError::UnknownDevice
    );
    assert!(log
        .clone()
        .append(
            Action::Add {
                device: a.public(),
                recovery_pk: None
            },
            Issuer::Device(&b),
            4_000
        )
        .is_err());
    // JSON 往返后重新验证得到同一链头。
    let json = serde_json::to_string(log.entries()).unwrap();
    let again = DeviceLog::verify(acc, serde_json::from_str(&json).unwrap()).unwrap();
    assert_eq!(again.head(), log.head());
}

#[test]
fn device_log_detects_forgery_rollback_and_fork() {
    let (acc, a, _rk, mut log) = genesis();
    let b = DeviceIdentity::generate();
    log.append(
        Action::Add {
            device: b.public(),
            recovery_pk: None,
        },
        Issuer::Device(&a),
        2_000,
    )
    .unwrap();
    let known: LogHead = log.head();
    // 服务器替换 kx 公钥：签名失败。
    let mut forged = log.entries().to_vec();
    if let Action::Add { device, .. } = &mut forged[1].action {
        device.kx_pk[0] ^= 1;
    }
    assert_eq!(
        DeviceLog::verify(acc, forged).unwrap_err(),
        SyncError::BadSignature
    );
    // 服务器返回更短的日志：回滚。
    let short = DeviceLog::verify(acc, log.entries()[..1].to_vec()).unwrap();
    assert_eq!(short.check_extends(&known), Err(SyncError::Rollback));
    // 分叉：同一序号不同条目。
    let mut fork = DeviceLog::verify(acc, log.entries()[..1].to_vec()).unwrap();
    let c = DeviceIdentity::generate();
    fork.append(
        Action::Add {
            device: c.public(),
            recovery_pk: None,
        },
        Issuer::Device(&a),
        2_500,
    )
    .unwrap();
    assert!(fork.check_extends(&known).is_err());
    log.check_extends(&known).unwrap();
    // 账户不符。
    assert_eq!(
        DeviceLog::verify(AccountId::generate().unwrap(), log.entries().to_vec()).unwrap_err(),
        SyncError::WrongAccount
    );
}

#[test]
fn recovery_identity_can_only_add_devices() {
    let (_acc, a, rk, mut log) = genesis();
    let n = DeviceIdentity::generate();
    log.append(
        Action::Add {
            device: n.public(),
            recovery_pk: None,
        },
        Issuer::Recovery(&rk),
        2_000,
    )
    .unwrap();
    assert!(log.device(&n.device_id()).is_some());
    assert!(log
        .clone()
        .append(
            Action::Revoke {
                device: a.device_id()
            },
            Issuer::Recovery(&rk),
            3_000
        )
        .is_err());
    // 轮换恢复密钥后旧恢复身份失效。
    let rk2 = RecoveryKey::generate().unwrap();
    log.append(
        Action::RecoveryRotate {
            recovery_pk: rk2.public().unwrap(),
        },
        Issuer::Device(&a),
        3_000,
    )
    .unwrap();
    let m = DeviceIdentity::generate();
    assert!(log
        .clone()
        .append(
            Action::Add {
                device: m.public(),
                recovery_pk: None
            },
            Issuer::Recovery(&rk),
            4_000
        )
        .is_err());
    log.append(
        Action::Add {
            device: m.public(),
            recovery_pk: None,
        },
        Issuer::Recovery(&rk2),
        4_000,
    )
    .unwrap();
}

#[test]
fn ids_and_keys_serialize_as_lowercase_hex() {
    let acc = AccountId::generate().unwrap();
    let j = serde_json::to_string(&acc).unwrap();
    assert_eq!(j.len(), 34);
    assert!(j
        .trim_matches('"')
        .bytes()
        .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)));
    let back: AccountId = serde_json::from_str(&j).unwrap();
    assert_eq!(back, acc);
    assert!(serde_json::from_str::<AccountId>(&j.to_uppercase()).is_err());
}
