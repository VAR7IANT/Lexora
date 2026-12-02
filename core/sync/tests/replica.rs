//! 多设备同步场景测试。设备与密钥在运行时随机生成，词条为虚构数据。

use std::collections::BTreeMap;

use lexora_dictionary::{EntryKind, EntrySource, UserDictionary};
use lexora_sync::devicelog::{Action, DeviceLog, Issuer};
use lexora_sync::epoch::EpochKey;
use lexora_sync::payload::Payload;
use lexora_sync::recovery::RecoveryKey;
use lexora_sync::replica::{Replica, ReplicaState};
use lexora_sync::{AccountId, DeviceIdentity, SyncError};

/// 用随机种子生成身份，测试可以复制出同一设备的第二份私钥（模拟作恶设备）。
fn seeded() -> ([u8; 32], [u8; 32]) {
    (
        lexora_crypto::random_bytes().unwrap(),
        lexora_crypto::random_bytes().unwrap(),
    )
}

struct Dev {
    seeds: ([u8; 32], [u8; 32]),
    rep: Replica,
    dict: UserDictionary,
}

impl Dev {
    fn ident(&self) -> DeviceIdentity {
        DeviceIdentity::from_seeds(&self.seeds.0, &self.seeds.1)
    }

    fn push(&mut self) -> Vec<u8> {
        let b = self.dict.take_batch();
        self.rep.seal(&Payload::delta(&b)).unwrap()
    }

    fn pull(&mut self, env: &[u8]) -> Result<usize, SyncError> {
        let got = self.rep.receive(env.to_vec())?;
        for r in &got {
            r.payload.apply(&mut self.dict, 50_000).unwrap();
        }
        Ok(got.len())
    }

    fn view(&self) -> String {
        let mut v: Vec<_> = self.dict.entries().cloned().collect();
        v.sort_by_key(|e| e.id);
        serde_json::to_string(&v).unwrap()
    }
}

struct World {
    acc: AccountId,
    rk: RecoveryKey,
    ek: EpochKey,
    devs: Vec<Dev>,
}

fn world(n: usize) -> World {
    let acc = AccountId::generate().unwrap();
    let rk = RecoveryKey::generate().unwrap();
    let seeds: Vec<_> = (0..n).map(|_| seeded()).collect();
    let ids: Vec<_> = seeds
        .iter()
        .map(|s| DeviceIdentity::from_seeds(&s.0, &s.1))
        .collect();
    let mut log = DeviceLog::genesis(acc, &ids[0], &rk, 1_000).unwrap();
    for d in &ids[1..] {
        log.append(
            Action::Add {
                device: d.public(),
                recovery_pk: None,
            },
            Issuer::Device(&ids[0]),
            2_000,
        )
        .unwrap();
    }
    let ek = EpochKey::generate(0).unwrap();
    let devs = seeds
        .into_iter()
        .zip(ids)
        .map(|(s, id)| {
            let blob = ek.wrap_for_device(acc, &id.public()).unwrap();
            let k = EpochKey::unwrap_for_device(acc, 0, &id, &blob).unwrap();
            let dict =
                UserDictionary::new(lexora_dictionary::DeviceId::from_bytes(id.device_id().0));
            let mut rep = Replica::new(id, log.clone(), ReplicaState::default()).unwrap();
            rep.add_epoch_key(k);
            Dev {
                seeds: s,
                rep,
                dict,
            }
        })
        .collect();
    World { acc, rk, ek, devs }
}

#[test]
fn concurrent_edits_converge_in_any_order() {
    let mut w = world(3);
    let [a, b, c] = &mut w.devs[..] else {
        unreachable!()
    };
    let id = a
        .dict
        .add(EntryKind::Word, "ce shi", "测试词甲", EntrySource::User, 10)
        .unwrap();
    let e1 = a.push();
    b.pull(&e1).unwrap();
    c.pull(&e1).unwrap();
    // 三台设备同时编辑同一词条并各自提升词频。墙钟取大于 pull 时观察到的 50_000，
    // 避免 HLC 相同而由随机设备号决定胜负。
    a.dict.set_pinned(&id, Some(0), 60_100).unwrap();
    a.dict.record_use(&id).unwrap();
    b.dict.set_weight_adjust(&id, 5, 60_101).unwrap();
    b.dict.record_use(&id).unwrap();
    b.dict.record_use(&id).unwrap();
    c.dict.set_weight_adjust(&id, -3, 60_102).unwrap();
    let (ea, eb, ec) = (a.push(), b.push(), c.push());
    a.pull(&ec).unwrap();
    a.pull(&eb).unwrap();
    b.pull(&ea).unwrap();
    b.pull(&ec).unwrap();
    c.pull(&eb).unwrap();
    c.pull(&ea).unwrap();
    // 重复投递不改变结果。
    assert_eq!(a.pull(&eb).unwrap(), 0);
    assert_eq!(a.view(), b.view());
    assert_eq!(b.view(), c.view());
    let e = a.dict.get(&id).unwrap();
    assert_eq!(e.weight_adjust.value, -3, "较新的 HLC 胜出");
    assert_eq!(e.freq.total(), 3, "各设备计数求和，不膨胀");
}

#[test]
fn delete_versus_older_edit_does_not_resurrect() {
    let mut w = world(2);
    let [a, b] = &mut w.devs[..] else {
        unreachable!()
    };
    let id = a
        .dict
        .add(EntryKind::Word, "ce shi", "测试词乙", EntrySource::User, 10)
        .unwrap();
    let e = a.push();
    b.pull(&e).unwrap();
    b.dict.set_weight_adjust(&id, 2, 20).unwrap();
    a.dict.delete(&id, 30).unwrap();
    let (ea, eb) = (a.push(), b.push());
    a.pull(&eb).unwrap();
    b.pull(&ea).unwrap();
    assert_eq!(a.view(), b.view());
    assert!(a.dict.get(&id).unwrap().deleted.value);
}

#[test]
fn out_of_order_delivery_after_long_offline() {
    let mut w = world(2);
    let [a, b] = &mut w.devs[..] else {
        unreachable!()
    };
    let mut envs = Vec::new();
    for i in 0..30u64 {
        a.dict
            .add(
                EntryKind::Word,
                "ce",
                &format!("测试词{i}"),
                EntrySource::User,
                10 + i,
            )
            .unwrap();
        envs.push(a.push());
    }
    // 倒序到达：全部缓存，直到序号 1 到达后一次性按序应用。
    for e in envs.iter().rev().take(29) {
        assert_eq!(b.pull(e).unwrap(), 0);
    }
    assert!(b.rep.gaps().contains(&a.rep.device_id()));
    assert_eq!(b.pull(&envs[0]).unwrap(), 30);
    assert!(b.rep.gaps().is_empty());
    assert_eq!(a.view(), b.view());
}

#[test]
fn equivocation_and_chain_break_are_rejected() {
    let mut w = world(2);
    let ek = w.ek.clone();
    let [a, b] = &mut w.devs[..] else {
        unreachable!()
    };
    a.dict
        .add(EntryKind::Word, "a", "测试词丙", EntrySource::User, 10)
        .unwrap();
    let e1 = a.push();
    b.pull(&e1).unwrap();
    // 同一设备私钥的第二个副本对 seq=1 签出不同内容。
    let mut evil = Replica::new(a.ident(), a.rep.log().clone(), ReplicaState::default()).unwrap();
    evil.add_epoch_key(ek);
    let forged = evil.seal(&Payload::delta(&Default::default())).unwrap();
    assert_eq!(b.pull(&forged).unwrap_err(), SyncError::Equivocation);
    // seq=2 但 prev_hash 指向伪造分支：哈希链不匹配。
    let forged2 = evil.seal(&Payload::delta(&Default::default())).unwrap();
    assert_eq!(b.pull(&forged2).unwrap_err(), SyncError::ChainMismatch);
}

#[test]
fn tampered_or_foreign_envelopes_change_nothing() {
    let mut w = world(2);
    let [a, b] = &mut w.devs[..] else {
        unreachable!()
    };
    a.dict
        .add(EntryKind::Word, "a", "测试词丁", EntrySource::User, 10)
        .unwrap();
    let e = a.push();
    let before = b.rep.state().clone();
    let mut t = e.clone();
    let n = t.len();
    t[n - 70] ^= 1;
    assert!(b.pull(&t).is_err());
    assert_eq!(b.rep.state(), &before);
    // 不在设备日志中的设备。
    let mut other = world(1);
    other.devs[0]
        .dict
        .add(EntryKind::Word, "x", "测试词戊", EntrySource::User, 1)
        .unwrap();
    let foreign = other.devs[0].push();
    assert!(b.pull(&foreign).is_err());
    assert_eq!(b.rep.state(), &before);
    b.pull(&e).unwrap();
}

#[test]
fn server_rollback_and_withholding_are_detected() {
    let mut w = world(2);
    let [a, b] = &mut w.devs[..] else {
        unreachable!()
    };
    a.dict
        .add(EntryKind::Word, "a", "测试词己", EntrySource::User, 10)
        .unwrap();
    let e1 = a.push();
    a.dict
        .add(EntryKind::Word, "b", "测试词庚", EntrySource::User, 11)
        .unwrap();
    let e2 = a.push();
    b.pull(&e1).unwrap();
    b.pull(&e2).unwrap();
    let a_id = a.rep.device_id();
    let b_id = b.rep.device_id();
    // 服务器恢复了旧备份，只承认 A 的 seq 1。
    let heads = BTreeMap::from([(a_id, 1u64), (b_id, 0)]);
    assert_eq!(b.rep.check_server_heads(&heads), Err(SyncError::Rollback));
    let ok = BTreeMap::from([(a_id, 2u64), (b_id, 0)]);
    b.rep.check_server_heads(&ok).unwrap();
    // A 继续写并发出链头声明；服务器扣下 seq 3，只转发声明（seq 4）。
    a.dict
        .add(EntryKind::Word, "c", "测试词辛", EntrySource::User, 12)
        .unwrap();
    let e3 = a.push();
    let claim = a.rep.chain_head(13).unwrap().unwrap();
    b.pull(&claim).unwrap();
    assert_eq!(b.rep.withheld(), vec![a_id]);
    b.pull(&e3).unwrap();
    assert!(b.rep.withheld().is_empty());
}

#[test]
fn revoked_device_is_frozen_and_excluded_from_new_epoch() {
    let mut w = world(3);
    let acc = w.acc;
    let (a_id, c_id) = (w.devs[0].rep.device_id(), w.devs[2].rep.device_id());
    w.devs[2]
        .dict
        .add(EntryKind::Word, "a", "测试词壬", EntrySource::User, 10)
        .unwrap();
    let before = w.devs[2].push();
    let a_ident = w.devs[0].ident();
    let mut log = w.devs[0].rep.log().clone();
    log.append(
        Action::Revoke { device: c_id },
        Issuer::Device(&a_ident),
        3_000,
    )
    .unwrap();
    // C 撤销后又发出一个信封。
    w.devs[2]
        .dict
        .add(EntryKind::Word, "b", "测试词癸", EntrySource::User, 11)
        .unwrap();
    let after = w.devs[2].push();
    let b = &mut w.devs[1];
    b.pull(&before).unwrap();
    b.rep.update_log(log.clone()).unwrap();
    assert_eq!(b.pull(&after).unwrap_err(), SyncError::UnknownDevice);
    // 撤销后轮换：新纪元密钥只封装给 A、B。
    let a = &mut w.devs[0];
    a.rep.update_log(log).unwrap();
    let (k1, wrapped) = a.rep.rotate().unwrap();
    assert_eq!(k1.epoch, 1);
    let ids: Vec<_> = wrapped.iter().map(|(d, _)| *d).collect();
    assert!(ids.contains(&a_id) && !ids.contains(&c_id) && ids.len() == 2);
    let c_ident = w.devs[2].ident();
    for (_, blob) in &wrapped {
        assert!(EpochKey::unwrap_for_device(acc, 1, &c_ident, blob).is_err());
    }
}

#[test]
fn all_devices_lost_recovery_reads_history() {
    let mut w = world(1);
    let acc = w.acc;
    let a = &mut w.devs[0];
    a.dict
        .add(EntryKind::Word, "hui fu", "测试恢复", EntrySource::User, 10)
        .unwrap();
    let env = a.push();
    let wrapped_r =
        w.ek.wrap_for_recovery(acc, &w.rk.wrap_key().unwrap())
            .unwrap();
    let mut log = a.rep.log().clone();
    let shown = w.rk.display();
    // 设备全部丢失：用户输入恢复密钥，新设备通过恢复身份加入。
    let rk = RecoveryKey::parse(&shown).unwrap();
    let n = DeviceIdentity::generate();
    log.append(
        Action::Add {
            device: n.public(),
            recovery_pk: None,
        },
        Issuer::Recovery(&rk),
        9_000,
    )
    .unwrap();
    let k0 = EpochKey::unwrap_for_recovery(acc, 0, &rk.wrap_key().unwrap(), &wrapped_r).unwrap();
    let mut rep = Replica::new(n, log, ReplicaState::default()).unwrap();
    rep.add_epoch_key(k0);
    let got = rep.receive(env).unwrap();
    let mut dict = UserDictionary::new(lexora_dictionary::DeviceId::from_bytes([1; 16]));
    got[0].payload.apply(&mut dict, 10_000).unwrap();
    assert!(dict.entries().any(|e| e.text == "测试恢复"));
}

#[test]
fn snapshot_bootstraps_new_device_and_skips_sensitive_settings() {
    let mut w = world(2);
    let [a, b] = &mut w.devs[..] else {
        unreachable!()
    };
    a.dict
        .add(
            EntryKind::Word,
            "kuai zhao",
            "测试快照",
            EntrySource::User,
            10,
        )
        .unwrap();
    a.dict
        .set_setting("input.candidate_count", &serde_json::json!(7), 11);
    a.dict
        .set_setting("local.window_pos", &serde_json::json!([1, 2]), 12);
    let _ = a.dict.take_batch();
    let snap = Payload::snapshot(&a.dict, &a.rep.state().seen);
    let env = a.rep.seal(&snap).unwrap();
    b.pull(&env).unwrap();
    assert!(b.dict.entries().any(|e| e.text == "测试快照"));
    assert!(b.dict.setting("input.candidate_count").is_some());
    assert!(b.dict.setting("local.window_pos").is_none());
}

fn add_word(d: &mut Dev, code: &str, text: &str) {
    d.dict
        .add(EntryKind::Word, code, text, EntrySource::User, 10)
        .unwrap();
}

#[test]
fn new_device_bootstraps_from_later_snapshot() {
    let mut w = world(3);
    let [a, b, c] = &mut w.devs[..] else {
        unreachable!()
    };
    // A 和 C 先产生若干增量，B 一条都没收到。
    add_word(a, "jia yi", "测试甲一");
    let _ = a.push();
    add_word(a, "jia er", "测试甲二");
    let a2 = a.push();
    add_word(c, "bing yi", "测试丙一");
    let c1 = c.push();
    a.pull(&c1).unwrap();
    let _ = a2;
    // A 上传快照（序号 3），B 只从快照起步。
    let snap = Payload::snapshot(&a.dict, &a.rep.state().seen);
    let s = a.rep.seal(&snap).unwrap();
    assert_eq!(b.pull(&s).unwrap(), 1);
    for t in ["测试甲一", "测试甲二", "测试丙一"] {
        assert!(b.dict.entries().any(|e| e.text == t), "{t}");
    }
    // 快照之后的增量按常规接续。
    add_word(a, "jia san", "测试甲三");
    let a4 = a.push();
    add_word(c, "bing er", "测试丙二");
    let c2 = c.push();
    assert_eq!(b.pull(&a4).unwrap(), 1);
    assert_eq!(b.pull(&c2).unwrap(), 1);
    assert!(b.rep.gaps().is_empty());
    assert!(b.dict.entries().any(|e| e.text == "测试丙二"));
    // 快照已覆盖的旧增量是重复，不再应用。
    assert_eq!(b.pull(&c1).unwrap(), 0);
}

#[test]
fn queued_envelope_waits_for_missing_epoch_key() {
    let mut w = world(2);
    let acc = w.acc;
    let [a, b] = &mut w.devs[..] else {
        unreachable!()
    };
    add_word(a, "ji yuan", "测试纪元一");
    let e1 = a.push();
    let (_k1, wrapped) = a.rep.rotate().unwrap();
    add_word(a, "ji yuan er", "测试纪元二");
    let e2 = a.push();
    // 新纪元的 seq 2 先到并缓存，随后 seq 1 到达。
    assert_eq!(b.pull(&e2).unwrap(), 0);
    assert_eq!(b.pull(&e1).unwrap(), 1);
    assert_eq!(b.rep.missing_epochs(), [1].into_iter().collect());
    assert!(!b.rep.gaps().is_empty(), "缓存的信封必须保留");
    let blob = &wrapped
        .iter()
        .find(|(id, _)| *id == b.rep.device_id())
        .unwrap()
        .1;
    let k1 = EpochKey::unwrap_for_device(acc, 1, &b.ident(), blob).unwrap();
    b.rep.add_epoch_key(k1);
    let got = b.rep.resume();
    assert_eq!(got.len(), 1);
    got[0].payload.apply(&mut b.dict, 50_000).unwrap();
    assert!(b.dict.entries().any(|e| e.text == "测试纪元二"));
    assert!(b.rep.missing_epochs().is_empty());
    assert!(b.rep.gaps().is_empty());
}
