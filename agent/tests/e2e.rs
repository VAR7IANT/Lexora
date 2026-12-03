//! Rust 同步代理 ↔ Go 自托管服务器端到端联调（docs/sync-protocol.md §12）。
//!
//! 每个测试启动一个独立的 `lexora-server` 进程（临时 SQLite 数据库、回环地址），
//! 经真实 HTTP 走完整流程。设备、密钥与词条均在运行时随机生成或为虚构数据。
//!
//! 需要服务器二进制：`LEXORA_SERVER_BIN=/path/to/lexora-server`（见 `scripts/e2e-sync.sh`）。
//! 未设置时跳过；设置 `LEXORA_E2E_REQUIRE=1` 则缺少二进制视为失败（CI 使用）。

use std::cell::RefCell;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use lexora_dictionary::{EntryKind, EntrySource, UserDictionary};
use lexora_sync::recovery::RecoveryKey;
use lexora_sync::{DeviceIdentity, SyncError};
use lexora_sync_agent::pairing::{PendingJoin, QrInvite, SasJoin};
use lexora_sync_agent::{
    AgentError, AgentState, ApiClient, HttpTransport, Origin, Request, Response, SyncAgent,
    Transport,
};

// ---------------------------------------------------------------- 服务器进程

struct Server {
    bin: PathBuf,
    dir: tempfile::TempDir,
    port: u16,
    child: Option<Child>,
}

impl Server {
    fn start() -> Option<Self> {
        let bin = match std::env::var_os("LEXORA_SERVER_BIN") {
            Some(b) => PathBuf::from(b),
            None => {
                assert!(
                    std::env::var_os("LEXORA_E2E_REQUIRE").is_none(),
                    "LEXORA_E2E_REQUIRE 已设置但缺少 LEXORA_SERVER_BIN"
                );
                eprintln!("跳过端到端测试：未设置 LEXORA_SERVER_BIN");
                return None;
            }
        };
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut s = Self {
            bin,
            dir: tempfile::tempdir().unwrap(),
            port,
            child: None,
        };
        s.spawn();
        Some(s)
    }

    fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn db(&self) -> PathBuf {
        self.dir.path().join("lexora.db")
    }

    fn spawn(&mut self) {
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.path().join("server.log"))
            .unwrap();
        let child = Command::new(&self.bin)
            .arg("serve")
            .arg("-db")
            .arg(self.db())
            .arg("-listen")
            .arg(format!("127.0.0.1:{}", self.port))
            .arg("-admin-listen")
            .arg("")
            .arg("-origin")
            .arg(self.origin())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .expect("启动 lexora-server");
        self.child = Some(child);
        let deadline = Instant::now() + Duration::from_secs(20);
        let api = self.api();
        while api.health().is_err() {
            assert!(Instant::now() < deadline, "服务器未在 20 秒内就绪");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    fn invite(&self) -> String {
        let out = Command::new(&self.bin)
            .arg("invite")
            .arg("-db")
            .arg(self.db())
            .output()
            .unwrap();
        assert!(out.status.success(), "生成邀请码失败");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    fn files(&self) -> Vec<PathBuf> {
        ["", "-wal", "-shm"]
            .iter()
            .map(|s| PathBuf::from(format!("{}{s}", self.db().display())))
            .collect()
    }

    /// 停机状态下复制数据库（含 WAL），模拟管理员备份。
    fn backup(&mut self, name: &str) {
        self.stop();
        for f in self.files() {
            let to = self.dir.path().join(format!(
                "{name}.{}",
                f.file_name().unwrap().to_string_lossy()
            ));
            let _ = std::fs::remove_file(&to);
            if f.exists() {
                std::fs::copy(&f, &to).unwrap();
            }
        }
        self.spawn();
    }

    /// 停机并恢复旧备份（服务器回滚）。
    fn restore(&mut self, name: &str) {
        self.stop();
        for f in self.files() {
            let from = self.dir.path().join(format!(
                "{name}.{}",
                f.file_name().unwrap().to_string_lossy()
            ));
            let _ = std::fs::remove_file(&f);
            if from.exists() {
                std::fs::copy(&from, &f).unwrap();
            }
        }
        self.spawn();
    }

    /// 服务器落盘的全部字节（数据库与 WAL）。
    fn disk_bytes(&self) -> Vec<u8> {
        self.files()
            .iter()
            .filter(|f| f.exists())
            .flat_map(|f| std::fs::read(f).unwrap())
            .collect()
    }

    fn api(&self) -> ApiClient<HttpTransport> {
        ApiClient::new(Origin::parse(&self.origin()).unwrap(), HttpTransport::new())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

macro_rules! server {
    () => {
        match Server::start() {
            Some(s) => s,
            None => return,
        }
    };
}

// ---------------------------------------------------------------- 设备

/// 一台设备：私钥种子（模拟系统密钥库）、词库与同步代理。
struct Dev<T: Transport> {
    seeds: ([u8; 32], [u8; 32]),
    dict: UserDictionary,
    agent: SyncAgent<T>,
}

fn new_seeds() -> ([u8; 32], [u8; 32]) {
    (
        lexora_crypto::random_bytes().unwrap(),
        lexora_crypto::random_bytes().unwrap(),
    )
}

fn ident(s: &([u8; 32], [u8; 32])) -> DeviceIdentity {
    DeviceIdentity::from_seeds(&s.0, &s.1)
}

fn dict_for(id: &DeviceIdentity) -> UserDictionary {
    UserDictionary::new(lexora_dictionary::DeviceId::from_bytes(id.device_id().0))
}

impl<T: Transport> Dev<T> {
    fn new(seeds: ([u8; 32], [u8; 32]), agent: SyncAgent<T>) -> Self {
        Self {
            dict: dict_for(&ident(&seeds)),
            seeds,
            agent,
        }
    }

    fn sync(&mut self, now: u64) -> lexora_sync_agent::SyncReport {
        self.agent.sync(&mut self.dict, now).unwrap()
    }

    fn has(&self, text: &str) -> bool {
        self.dict.entries().any(|e| e.text == text && e.is_live())
    }

    fn view(&self) -> String {
        let mut v: Vec<_> = self.dict.entries().cloned().collect();
        v.sort_by_key(|e| e.id);
        serde_json::to_string(&v).unwrap()
    }
}

fn create(srv: &Server) -> (Dev<HttpTransport>, RecoveryKey) {
    let seeds = new_seeds();
    let (agent, rk) =
        SyncAgent::create_account(srv.api(), &srv.invite(), ident(&seeds), 1_000).unwrap();
    (Dev::new(seeds, agent), rk)
}

/// 二维码配对：`host` 授权一台新设备。
fn pair_qr<T: Transport>(host: &mut Dev<T>, srv: &Server) -> Dev<HttpTransport> {
    let seeds = new_seeds();
    let me = ident(&seeds);
    let h = host.agent.pair_qr_begin().unwrap();
    let uri = h.invite().to_uri();
    let inv = QrInvite::parse(&uri).unwrap();
    let pending = PendingJoin::join_qr(&srv.api(), &inv, &me).unwrap();
    assert!(matches!(
        pending.complete(srv.api(), ident(&seeds)),
        Err(AgentError::NotReady)
    ));
    host.agent.pair_qr_finish(&h, 2_000).unwrap();
    let agent = pending.complete(srv.api(), me).unwrap();
    Dev::new(seeds, agent)
}

fn add(
    d: &mut Dev<impl Transport>,
    code: &str,
    text: &str,
    now: u64,
) -> lexora_dictionary::EntryId {
    d.dict
        .add(EntryKind::Word, code, text, EntrySource::User, now)
        .unwrap()
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

// ---------------------------------------------------------------- 测试

#[test]
fn qr_pairing_bidirectional_sync_and_server_sees_only_ciphertext() {
    let srv = server!();
    let (mut a, _rk) = create(&srv);
    add(&mut a, "duan dao duan", "端到端甲词", 10_000);
    add(&mut a, "mi wen", "密文乙词", 10_001);
    let r = a.sync(10_100);
    assert_eq!(r.uploaded, 2, "增量 + 链头声明");

    let mut b = pair_qr(&mut a, &srv);
    assert_eq!(b.agent.log().active().count(), 2);
    let r = b.sync(20_000);
    assert!(r.applied >= 1);
    assert!(b.has("端到端甲词") && b.has("密文乙词"));

    // B 修改并新增，A 拉取。
    let id = b
        .dict
        .lookup(EntryKind::Word, "mi wen")
        .first()
        .map(|e| e.id)
        .unwrap();
    b.dict.set_weight_adjust(&id, 7, 30_000).unwrap();
    add(&mut b, "bing xing", "并行丙词", 30_001);
    b.sync(30_100);
    a.sync(40_000);
    assert!(a.has("并行丙词"));
    assert_eq!(a.dict.get(&id).unwrap().weight_adjust.value, 7);
    assert_eq!(a.view(), b.view());

    // 持久化状态后重新打开：不重复应用、不重复上传。
    let saved = serde_json::to_string(a.agent.state()).unwrap();
    let state: AgentState = serde_json::from_str(&saved).unwrap();
    assert!(!saved.contains("端到端甲词"), "代理状态不含明文");
    let acc = a.agent.account();
    let mut a2 = Dev {
        agent: SyncAgent::open(srv.api(), acc, ident(&a.seeds), state).unwrap(),
        dict: std::mem::replace(&mut a.dict, dict_for(&ident(&a.seeds))),
        seeds: a.seeds,
    };
    let r = a2.sync(50_000);
    assert_eq!((r.applied, r.uploaded), (0, 0), "{r:?}");

    // 服务器落盘数据中搜索测试词条明文与编码：零命中。
    let disk = srv.disk_bytes();
    assert!(!disk.is_empty());
    for needle in [
        "端到端甲词",
        "密文乙词",
        "并行丙词",
        "duan dao duan",
        "mi wen",
        "bing xing",
    ] {
        assert!(
            !contains(&disk, needle.as_bytes()),
            "服务器数据中出现明文 {needle}"
        );
    }
}

#[test]
fn sas_pairing_codes_match_and_tampered_qr_mac_is_rejected() {
    let srv = server!();
    let (mut a, _rk) = create(&srv);
    add(&mut a, "pei dui", "配对丁词", 10_000);
    a.sync(10_100);

    // SAS：承诺 → A 公开 → B 公开 → 双方各自计算短码并比对。
    let mut host = a.agent.pair_sas_begin().unwrap();
    assert_eq!(host.code().len(), 8);
    let seeds = new_seeds();
    let api_b = srv.api();
    let mut join = SasJoin::start(&api_b, host.code(), &ident(&seeds)).unwrap();
    assert!(matches!(
        join.reveal(&api_b, &ident(&seeds)),
        Err(AgentError::NotReady)
    ));
    a.agent.pair_sas_reveal(&host).unwrap();
    let code_b = join.reveal(&api_b, &ident(&seeds)).unwrap();
    let code_a = a.agent.pair_sas_code(&mut host).unwrap();
    assert_eq!(code_a.len(), 6);
    assert_eq!(code_a, code_b, "双方 SAS 一致");
    a.agent.pair_sas_confirm(&host, 11_000).unwrap();
    let pending = join.confirmed().unwrap();
    let mut b = Dev::new(seeds, pending.complete(srv.api(), ident(&seeds)).unwrap());
    b.sync(12_000);
    assert!(b.has("配对丁词"));

    // 二维码被篡改（配对秘密不符）：A 验证 MAC 失败，不添加设备。
    let h = a.agent.pair_qr_begin().unwrap();
    let mut uri = h.invite().to_uri().to_string();
    let k = uri.find("&k=").unwrap() + 3;
    let flipped = if uri.as_bytes()[k] == b'A' { "B" } else { "A" };
    uri.replace_range(k..k + 1, flipped);
    let bad = QrInvite::parse(&uri).unwrap();
    let c_seeds = new_seeds();
    let pending = PendingJoin::join_qr(&srv.api(), &bad, &ident(&c_seeds)).unwrap();
    assert!(matches!(
        a.agent.pair_qr_finish(&h, 13_000),
        Err(AgentError::Sync(SyncError::PairingFailed))
    ));
    assert_eq!(a.agent.log().active().count(), 2);
    assert!(matches!(
        pending.complete(srv.api(), ident(&c_seeds)),
        Err(AgentError::NotReady)
    ));
}

#[test]
fn recovery_after_losing_all_devices_then_revoke_rotate_and_new_recovery_key() {
    let srv = server!();
    let (mut a, rk) = create(&srv);
    let shown = rk.display();
    add(&mut a, "hui fu", "恢复戊词", 10_000);
    a.sync(10_100);
    let acc = a.agent.account();
    let old_a = a.agent.device_id();

    // 所有设备丢失：用户只抄下了恢复密钥。
    let rk = RecoveryKey::parse(&shown).unwrap();
    let c_seeds = new_seeds();
    let mut c = Dev::new(
        c_seeds,
        SyncAgent::recover(srv.api(), acc, &rk, ident(&c_seeds), 20_000).unwrap(),
    );
    c.sync(20_100);
    assert!(c.has("恢复戊词"));

    // 撤销丢失的设备并轮换纪元（新纪元同时封装给恢复身份），随后上传快照。
    c.agent
        .revoke(old_a, &mut c.dict, Some(&rk), 21_000)
        .unwrap();
    assert!(c.agent.log().is_revoked(&old_a));
    assert_eq!(c.agent.state().unpublished_keys, None);
    add(&mut c, "lun huan", "轮换己词", 22_000);
    c.sync(22_100);

    // 被撤销的设备再也无法认证或同步。
    match a.agent.sync(&mut a.dict, 23_000) {
        Err(AgentError::Revoked) | Err(AgentError::Unauthorized) => {}
        r => panic!("被撤销设备仍可同步：{r:?}"),
    }
    assert!(!a.has("轮换己词"));

    // 再次恢复：恢复身份能解开轮换后的新纪元，读到轮换后的数据。
    let d_seeds = new_seeds();
    let mut d = Dev::new(
        d_seeds,
        SyncAgent::recover(srv.api(), acc, &rk, ident(&d_seeds), 30_000).unwrap(),
    );
    d.sync(30_100);
    assert!(d.has("恢复戊词") && d.has("轮换己词"));

    // 更换恢复密钥：旧恢复密钥立即失效，新恢复密钥可用。
    let rk2 = c.agent.rotate_recovery(31_000).unwrap();
    assert!(SyncAgent::recover(srv.api(), acc, &rk, ident(&new_seeds()), 32_000).is_err());
    let e_seeds = new_seeds();
    let mut e = Dev::new(
        e_seeds,
        SyncAgent::recover(srv.api(), acc, &rk2, ident(&e_seeds), 33_000).unwrap(),
    );
    e.sync(33_100);
    assert!(e.has("轮换己词"));
}

#[test]
fn server_restoring_old_backup_is_detected_and_healed() {
    let mut srv = server!();
    let (mut a, _rk) = create(&srv);
    let mut b = pair_qr(&mut a, &srv);
    add(&mut a, "bei fen", "备份庚词", 10_000);
    a.sync(10_100);
    b.sync(10_200);

    srv.backup("old");
    add(&mut a, "xin ci", "新增辛词", 20_000);
    a.sync(20_100);
    b.sync(20_200);
    assert!(b.has("新增辛词"));

    // 服务器恢复旧备份：B 发现服务器落后于本地已见，但不回退、不丢数据。
    srv.restore("old");
    let r = b.sync(30_000);
    assert!(r.server_behind.contains(&a.agent.device_id()), "{r:?}");
    assert!(b.has("新增辛词"));
    // A 发现自己已确认的信封丢失，按原样重新上传。
    let r = a.sync(30_100);
    assert!(r.server_rolled_back, "{r:?}");
    assert_eq!(r.uploaded, 2);
    let r = b.sync(30_200);
    assert!(r.server_behind.is_empty(), "{r:?}");
    assert_eq!(r.applied, 0, "已见信封幂等忽略");
    // 新设备从修复后的服务器取得全部数据。
    let mut c = pair_qr(&mut a, &srv);
    c.sync(31_000);
    assert!(c.has("备份庚词") && c.has("新增辛词"));

    // 设备日志被回滚（隐藏新加入的设备）：客户端拒绝更短的日志。
    srv.backup("log");
    let _d = pair_qr(&mut a, &srv);
    srv.restore("log");
    assert!(matches!(
        a.agent.sync(&mut a.dict, 40_000),
        Err(AgentError::Sync(SyncError::Rollback))
    ));
}

#[test]
fn concurrent_edits_over_server_converge() {
    let srv = server!();
    let (mut a, _rk) = create(&srv);
    let mut b = pair_qr(&mut a, &srv);
    let mut c = pair_qr(&mut a, &srv);
    let shared = add(&mut a, "bing fa", "并发壬词", 10_000);
    let doomed = add(&mut a, "shan chu", "删除癸词", 10_001);
    a.sync(10_100);
    b.sync(10_200);
    c.sync(10_300);

    // 同时编辑同一词条、同时提升词频、一端删除一端修改（删除较新）。
    a.dict.set_pinned(&shared, Some(0), 60_100).unwrap();
    a.dict.record_use(&shared).unwrap();
    b.dict.set_weight_adjust(&shared, 5, 60_101).unwrap();
    b.dict.record_use(&shared).unwrap();
    b.dict.record_use(&shared).unwrap();
    c.dict.set_weight_adjust(&shared, -3, 60_102).unwrap();
    b.dict.set_note(&doomed, "旧修改", 60_200).unwrap();
    c.dict.delete(&doomed, 60_300).unwrap();
    c.sync(61_000);
    a.sync(61_100);
    b.sync(61_200);
    // 再一轮让所有人看到全部改动；重复同步不改变结果。
    for _ in 0..2 {
        a.sync(62_000);
        b.sync(62_100);
        c.sync(62_200);
    }
    assert_eq!(a.view(), b.view());
    assert_eq!(b.view(), c.view());
    // 收敛后不再产生任何上传：收到的改动不会被再次广播。
    for d in [&mut a, &mut b, &mut c] {
        assert_eq!(d.sync(63_000).uploaded, 0);
    }
    let e = a.dict.get(&shared).unwrap();
    assert_eq!(e.weight_adjust.value, -3, "较新的 HLC 胜出");
    assert_eq!(e.freq.total(), 3, "各设备计数求和，不膨胀");
    assert!(
        a.dict.get(&doomed).unwrap().deleted.value,
        "较旧的修改不复活"
    );
}

// ---------------------------------------------------------------- 恶意服务器 / 断网

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Pass,
    /// 篡改拉取到的每个信封的一个密文字节。
    Tamper,
    /// 隐藏某设备某序号的信封。
    Withhold([u8; 16], u64),
    /// 上传信封时断网。
    DropUploads,
}

struct Mitm {
    inner: HttpTransport,
    mode: Rc<RefCell<Mode>>,
}

fn seq_of(env: &[u8]) -> ([u8; 16], u64) {
    (
        env[22..38].try_into().unwrap(),
        u64::from_be_bytes(env[42..50].try_into().unwrap()),
    )
}

impl Transport for Mitm {
    fn send(&self, req: Request) -> lexora_sync_agent::Result<Response> {
        let mode = *self.mode.borrow();
        let listing = req.method == "GET" && req.url.contains("/v1/envelopes?");
        if mode == Mode::DropUploads && req.method == "POST" && req.url.ends_with("/v1/envelopes") {
            return Err(AgentError::Transport("连接中断".into()));
        }
        let mut res = self.inner.send(req)?;
        if !listing || mode == Mode::Pass || res.status != 200 {
            return Ok(res);
        }
        let mut v: serde_json::Value = serde_json::from_slice(&res.body).unwrap();
        let list = v["envelopes"].as_array_mut().unwrap();
        list.retain_mut(|e| {
            let mut data = B64.decode(e["data"].as_str().unwrap()).unwrap();
            match mode {
                Mode::Tamper => {
                    data[120] ^= 0x40;
                    e["data"] = B64.encode(&data).into();
                    true
                }
                Mode::Withhold(dev, seq) => seq_of(&data) != (dev, seq),
                _ => true,
            }
        });
        res.body = serde_json::to_vec(&v).unwrap();
        Ok(res)
    }
}

#[test]
fn malicious_server_tampering_withholding_and_dropped_uploads() {
    let srv = server!();
    let (mut a, _rk) = create(&srv);
    // B 经可控中间层连接（模拟恶意服务器）。
    let mode = Rc::new(RefCell::new(Mode::Pass));
    let seeds = new_seeds();
    let h = a.agent.pair_qr_begin().unwrap();
    let inv = QrInvite::parse(&h.invite().to_uri()).unwrap();
    let mitm = || {
        ApiClient::new(
            Origin::parse(&srv.origin()).unwrap(),
            Mitm {
                inner: HttpTransport::new(),
                mode: mode.clone(),
            },
        )
    };
    let pending = PendingJoin::join_qr(&mitm(), &inv, &ident(&seeds)).unwrap();
    a.agent.pair_qr_finish(&h, 2_000).unwrap();
    let mut b = Dev::new(seeds, pending.complete(mitm(), ident(&seeds)).unwrap());

    // 篡改：签名验证失败，拒绝且不合并；恢复正常后重新拉取到真实数据。
    add(&mut a, "cuan gai", "篡改子词", 10_000);
    a.sync(10_100);
    *mode.borrow_mut() = Mode::Tamper;
    let r = b.sync(11_000);
    assert!(r.rejected >= 1 && r.applied == 0, "{r:?}");
    assert!(!b.has("篡改子词"));
    *mode.borrow_mut() = Mode::Pass;
    let r = b.sync(12_000);
    assert!(r.applied >= 1, "{r:?}");
    assert!(b.has("篡改子词"));

    // 隐藏数据：B 收到 A 的链头声明却取不到对应增量 → 报告“服务器可能隐藏了数据”。
    add(&mut a, "yin cang", "隐藏丑词", 20_000);
    a.sync(20_100);
    let a_id = a.agent.device_id();
    let delta_seq = a
        .agent
        .state()
        .retained
        .keys()
        .rev()
        .nth(1)
        .copied()
        .unwrap();
    *mode.borrow_mut() = Mode::Withhold(a_id.0, delta_seq);
    let r = b.sync(21_000);
    assert!(
        r.withheld.contains(&a_id) && r.gaps.contains(&a_id),
        "{r:?}"
    );
    assert!(!b.has("隐藏丑词"));
    *mode.borrow_mut() = Mode::Pass;
    let r = b.sync(22_000);
    assert!(r.withheld.is_empty() && r.gaps.is_empty(), "{r:?}");
    assert!(b.has("隐藏丑词"));

    // 同步中途断网：改动已封装进本地保留区，不丢失；恢复网络后补传。
    add(&mut b, "duan wang", "断网寅词", 30_000);
    *mode.borrow_mut() = Mode::DropUploads;
    let err = b.agent.sync(&mut b.dict, 30_100).unwrap_err();
    assert!(err.is_retryable(), "{err:?}");
    assert!(!b.dict.has_outbound(), "改动已封装，不会重复生成");
    *mode.borrow_mut() = Mode::Pass;
    let r = b.sync(31_000);
    assert_eq!(r.uploaded, 2, "{r:?}");
    a.sync(32_000);
    assert!(a.has("断网寅词"));
    assert_eq!(a.view(), b.view());
}
