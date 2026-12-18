//! End-to-end integration tests for `lexora-personal-trainer`, including real-model
//! validation when `v3_gru_6m_kd_20261206_113634.lxmd` is present in the workspace.

use std::fs;
use std::path::PathBuf;

use lexora_intelligence::{
    FieldKind, InputContext, IntelligenceConfig, IntelligencePipeline, LoadedModelBundle,
};
use lexora_personal_trainer::adapter_train::AdapterTrainConfig;
use lexora_personal_trainer::archive::{ArchivePolicy, HabitArchive, HabitEventInput};
use lexora_personal_trainer::gate::GateConfig;
use lexora_personal_trainer::hotwords::{fetch_hotwords, HotwordPolicy};
use lexora_personal_trainer::signing::{
    generate_keypair_files, verify_adapter_bytes, AdapterSignatureManifest,
};
use lexora_personal_trainer::{run_incremental_cycle, RunCycleOptions};

#[test]
fn end_to_end_real_v3_model_archive_train_gate_sign_and_hotload() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir.parent().unwrap();
    let base_model = repo_root.join("models/weights/v3_gru_6m_kd_20261206_113634.lxmd");
    let gate_tsv = repo_root.join("benchmarks/quality/homophone_context.tsv");
    if !base_model.exists() || !gate_tsv.exists() {
        eprintln!("skipping real v3 model test: model weight or gate TSV not present");
        return;
    }

    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("habits.sqlite3");
    let key_dir = tmp.path().join("keys");
    let out_dir = tmp.path().join("out");
    let replay_path = tmp.path().join("replay.txt");
    let (priv_key, pub_hex) = generate_keypair_files(&key_dir).unwrap();

    // Small general Chinese replay pool to anchor general fluency during incremental updates
    let replay_lines = [
        "今天天气很好我们去公园散步吧",
        "数学推导需要用到这个公式来证明",
        "团队讨论后终于达成一致的共识",
        "不要浪费宝贵的时间去争论小事",
        "理论必须结合工程实践才能落地",
        "我们必须尊重用户的合法权利",
        "我明天坐高铁去北京出差两天",
        "请介绍一下这个项目的历史背景",
        "这座海滨城市的风景非常迷人",
        "我们设计了完善的回退机制保证安全",
        "晚上和朋友一起吃火锅聊聊天",
        "人工智能正在改变日常办公方式",
    ];
    fs::write(&replay_path, replay_lines.join("\n")).unwrap();

    // Realistic personal habit archive: repeated personal domain terms across varied contexts
    // (so deterministic 10% holdout contains unseen contexts of the user's real habit vocabulary)
    let now = 1_796_620_800u64;
    let personal_contexts: &[(&str, &str, &str, Option<&str>, bool)] = &[
        ("我们需要把新版本", "部署", "bushu", Some("版本"), true),
        ("把容器镜像直接", "部署", "bushu", Some("直接"), true),
        ("今晚在测试环境", "部署", "bushu", Some("环境"), true),
        ("灰度完成后全量", "部署", "bushu", Some("全量"), false),
        ("准备到生产环境", "部署", "bushu", Some("环境"), true),
        ("把新节点接入到", "集群", "jiqun", Some("接入"), true),
        ("监控一下主备的", "集群", "jiqun", Some("主备"), true),
        ("凌晨扩容了整个", "集群", "jiqun", Some("整个"), false),
        ("检查一下节点的", "负载", "fuzai", Some("节点"), true),
        ("单核机器的实时", "负载", "fuzai", Some("实时"), true),
        ("高峰期看看系统", "负载", "fuzai", Some("系统"), false),
        ("个人词库开启加密", "同步", "tongbu", Some("加密"), true),
        ("多台设备之间自动", "同步", "tongbu", Some("自动"), true),
        ("增量日志实时完成", "同步", "tongbu", Some("完成"), false),
        ("夜间定时任务开始", "归档", "guidang", Some("开始"), true),
        ("按周把历史习惯做", "归档", "guidang", Some("习惯"), true),
        ("旧数据自动压缩并", "归档", "guidang", Some("压缩"), true),
        ("模型量化完成后做", "校验", "xiaoyan", Some("完成"), true),
        ("客户端加载前强制", "校验", "xiaoyan", Some("强制"), true),
        ("每次发布都要签名", "校验", "xiaoyan", Some("签名"), false),
        ("排查一下内存是否", "泄漏", "xielou", Some("是否"), true),
        ("连续压测防止内存", "泄漏", "xielou", Some("内存"), true),
        ("修改配置文件后先", "重启", "chongqi", Some("后先"), false),
        ("平滑升级不需要硬", "重启", "chongqi", Some("要硬"), false),
        ("这个接口出现了高", "延迟", "yanchi", Some("了高"), true),
        ("本地推理要压低尾", "延迟", "yanchi", Some("压低"), true),
        ("对比一下同音词的", "排序", "paixu", Some("词的"), true),
        ("优化上下文重排的", "排序", "paixu", Some("重排"), true),
        ("清理掉过期的本地", "缓存", "huancun", Some("本地"), false),
        ("命中的时候走前缀", "缓存", "huancun", Some("前缀"), true),
    ];

    let mut events = Vec::new();
    for rep in 0..3u64 {
        for &(prefix, committed, code, prev, is_corr) in personal_contexts {
            events.push(HabitEventInput {
                prefix: prefix.to_owned(),
                committed: committed.to_owned(),
                code: code.to_owned(),
                prev_word: prev.map(ToOwned::to_owned),
                domain: Some("dev".to_owned()),
                was_correction: is_corr,
                timestamp_sec: now - rep * 3600,
            });
        }
    }
    // Inject sensitive events that MUST be dropped by defense-in-depth filter
    events.push(HabitEventInput {
        prefix: "我的密钥是".to_owned(),
        committed: "sk-proj-abc1234567890XYZ987654321".to_owned(),
        code: "sk".to_owned(),
        prev_word: None,
        domain: None,
        was_correction: true,
        timestamp_sec: now,
    });
    events.push(HabitEventInput {
        prefix: "身份证号".to_owned(),
        committed: "11010519491231002X".to_owned(),
        code: "sfz".to_owned(),
        prev_word: None,
        domain: None,
        was_correction: false,
        timestamp_sec: now,
    });

    let mut archive = HabitArchive::open(&db_path).unwrap();
    let ingest_rep = archive
        .ingest_events(&events, now, &ArchivePolicy::default())
        .unwrap();
    assert_eq!(ingest_rep.rejected_sensitive_or_invalid, 2);
    assert_eq!(ingest_rep.accepted, personal_contexts.len() * 3);

    // Run incremental training + dual quality gate + Ed25519 signing
    let opts = RunCycleOptions {
        db_path: db_path.clone(),
        base_model_path: base_model.clone(),
        expected_base_sha256: None,
        out_dir: out_dir.clone(),
        replay_corpus_path: Some(replay_path),
        homophone_gate_tsv: Some(gate_tsv.clone()),
        signing_key_path: Some(priv_key),
        archive_policy: ArchivePolicy::default(),
        train_config: AdapterTrainConfig {
            bottleneck_dim: 32,
            alpha: 0.5,
            steps: 35,
            batch_size: 8,
            learning_rate: 8e-4,
            delta_bias_lr_scale: 0.15,
            lambda_kl: 1.5,
            replay_ratio: 0.35,
            ema_decay: 0.70,
            max_train_secs: 120,
            seed: 42,
            ..Default::default()
        },
        gate_config: GateConfig::default(),
        max_personal_tokens: 1000,
        max_replay_tokens: 300,
        max_personal_bigrams: 500,
        hotword_policy: HotwordPolicy::default(),
        max_hotwords: 3_000,
        now_unix_sec: Some(now),
    };

    let report = run_incremental_cycle(&opts).unwrap();
    eprintln!(
        "E2E v3 cycle 1: size={}B elapsed={:.2}s tok/s={:.1} general={:.1}%->{:.1}% personal_ppl={:.2}->{:.2} promoted={}",
        report.adapter_bytes,
        report.train_summary.elapsed_secs,
        report.train_summary.tokens_per_sec,
        report.gate_report.general_top1_base_pct,
        report.gate_report.general_top1_adapted_pct,
        report.gate_report.personal_ppl_base,
        report.gate_report.personal_ppl_adapted,
        report.promoted
    );

    assert!(report.adapter_bytes > 5_000 && report.adapter_bytes < 512_000);
    assert!(report.train_summary.final_loss < report.train_summary.initial_loss);
    assert!(
        report.promoted,
        "expected promotion, gate reason: {}",
        report.gate_report.reason
    );
    assert!(
        report.gate_report.personal_ppl_adapted < report.gate_report.personal_ppl_base,
        "personal holdout PPL should strictly improve"
    );

    // Verify detached Ed25519 signature and hot-load into IntelligencePipeline
    let cur_adapter = out_dir.join("current.lxmd");
    let cur_sig = out_dir.join("current.sig.json");
    let adapter_bytes = fs::read(&cur_adapter).unwrap();
    let sig_manifest: AdapterSignatureManifest =
        serde_json::from_slice(&fs::read(&cur_sig).unwrap()).unwrap();

    let base_bundle = LoadedModelBundle::load_file(&base_model, None).unwrap();
    verify_adapter_bytes(
        &adapter_bytes,
        &sig_manifest,
        &pub_hex,
        &base_bundle.sha256_hex,
    )
    .unwrap();

    let mut pipeline = IntelligencePipeline::new(IntelligenceConfig::default());
    pipeline.load_model_file(&base_model, None).unwrap();
    pipeline
        .load_personal_adapter_file(&cur_adapter, Some(&sig_manifest.adapter_sha256))
        .unwrap();
    assert!(pipeline.model.as_ref().unwrap().personal_adapter.is_some());

    // Ensure a second cycle reuses cached features (0 newly cached) and applies EMA cleanly
    let report2 = run_incremental_cycle(&opts).unwrap();
    assert_eq!(report2.newly_cached_habits, 0);
    assert!(
        report2.promoted,
        "cycle 2 gate reason: {}",
        report2.gate_report.reason
    );
}

#[test]
fn quality_gate_rejects_overfitted_adapter_without_publishing() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir.parent().unwrap();
    let base_model = repo_root.join("models/weights/v3_gru_6m_kd_20261206_113634.lxmd");
    let gate_tsv = repo_root.join("benchmarks/quality/homophone_context.tsv");
    if !base_model.exists() || !gate_tsv.exists() {
        return;
    }

    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("habits.sqlite3");
    let out_dir = tmp.path().join("out");
    let now = 1_796_620_800u64;

    // Deliberately disjoint dataset (>= 3 holdout rows) + aggressive LR + zero KL anchor -> MUST be blocked by gate!
    let mut archive = HabitArchive::open(&db_path).unwrap();
    let disjoint_words = [
        "西瓜", "香蕉", "苹果", "橙子", "草莓", "葡萄", "樱桃", "芒果", "菠萝", "柚子", "老虎",
        "狮子", "大象", "熊猫", "海豚", "企鹅", "孔雀", "猎豹", "袋鼠", "河马", "钢琴", "吉他",
        "小提", "长笛", "古筝", "二胡", "唢呐", "琵琶", "手鼓", "萨克", "行星", "彗星", "银河",
        "星云", "黑洞", "太阳", "月亮", "火星", "木星", "土星",
    ];
    let mut events = Vec::new();
    for (i, &w) in disjoint_words.iter().enumerate() {
        events.push(HabitEventInput {
            prefix: format!("完全无关的随机句子编号{i}"),
            committed: w.to_owned(),
            code: "test".to_owned(),
            prev_word: None,
            domain: None,
            was_correction: true,
            timestamp_sec: now,
        });
    }
    archive
        .ingest_events(&events, now, &ArchivePolicy::default())
        .unwrap();
    assert!(
        archive.load_habits(Some(true)).unwrap().len() >= 3,
        "test fixture requires at least 3 holdout rows"
    );

    let opts = RunCycleOptions {
        db_path,
        base_model_path: base_model,
        expected_base_sha256: None,
        out_dir: out_dir.clone(),
        replay_corpus_path: None,
        homophone_gate_tsv: Some(gate_tsv),
        signing_key_path: None,
        archive_policy: ArchivePolicy::default(),
        train_config: AdapterTrainConfig {
            bottleneck_dim: 32,
            alpha: 1.0,
            steps: 60,
            batch_size: 4,
            learning_rate: 8e-2, // intentionally destructive LR
            delta_bias_lr_scale: 1.0,
            lambda_kl: 0.0, // intentionally disabled KL anchor
            ..Default::default()
        },
        gate_config: GateConfig::default(),
        max_personal_tokens: 200,
        max_replay_tokens: 0,
        max_personal_bigrams: 100,
        hotword_policy: HotwordPolicy::default(),
        max_hotwords: 3_000,
        now_unix_sec: Some(now),
    };

    let report = run_incremental_cycle(&opts).unwrap();
    assert!(
        !report.promoted,
        "destructive adapter must be rejected (gate: {:?})",
        report.gate_report
    );
    assert!(!out_dir.join("current.lxmd").exists());
}

fn build_test_gru_lxmd(vocab: &[&str], hidden_dim: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let v = vocab.len();
    let push_sec = |buf: &mut Vec<u8>, id: u32, payload: &[u8]| {
        buf.extend_from_slice(&id.to_le_bytes());
        buf.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        buf.extend_from_slice(payload);
    };
    let push_i8 = |buf: &mut Vec<u8>, name: &str, r: usize, c: usize| {
        let mut p = Vec::new();
        let nb = name.as_bytes();
        p.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        p.extend_from_slice(nb);
        p.extend_from_slice(&(r as u32).to_le_bytes());
        p.extend_from_slice(&(c as u32).to_le_bytes());
        let scale = 0.05f32 / 127.0;
        for _ in 0..r {
            p.extend_from_slice(&scale.to_le_bytes());
        }
        for _ in 0..(r * c) {
            p.push(127u8);
        }
        push_sec(buf, 3, &p);
    };
    let push_f32 = |buf: &mut Vec<u8>, name: &str, vals: &[f32]| {
        let mut p = Vec::new();
        let nb = name.as_bytes();
        p.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        p.extend_from_slice(nb);
        p.push(1u8);
        p.extend_from_slice(&(vals.len() as u32).to_le_bytes());
        for &val in vals {
            p.extend_from_slice(&val.to_le_bytes());
        }
        push_sec(buf, 2, &p);
    };

    out.extend_from_slice(b"LXMD");
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes()); // MODEL_TYPE_GRU
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&(v as u32).to_le_bytes());
    out.extend_from_slice(&(hidden_dim as u32).to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());

    let mut vp = Vec::new();
    vp.extend_from_slice(&(v as u32).to_le_bytes());
    for &tok in vocab {
        let tb = tok.as_bytes();
        vp.extend_from_slice(&(tb.len() as u16).to_le_bytes());
        vp.extend_from_slice(tb);
    }
    push_sec(&mut out, 1, &vp);
    push_i8(&mut out, "embed", v, hidden_dim);
    push_i8(&mut out, "gru.0.w_ih", 3 * hidden_dim, hidden_dim);
    push_i8(&mut out, "gru.0.w_hh", 3 * hidden_dim, hidden_dim);
    push_f32(&mut out, "gru.0.b_ih", &vec![0.0; 3 * hidden_dim]);
    push_f32(&mut out, "gru.0.b_hh", &vec![0.0; 3 * hidden_dim]);
    push_f32(&mut out, "out_bias", &vec![0.0; v]);
    out
}

#[test]
fn end_to_end_hotwords_fetch_archive_train_sign_and_hotload() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("habits.sqlite3");
    let key_dir = tmp.path().join("keys");
    let out_dir = tmp.path().join("out");
    let fixture_path = tmp.path().join("hotwords.json");
    let base_model = tmp.path().join("base_gru.lxmd");

    let (priv_key, pub_hex) = generate_keypair_files(&key_dir).unwrap();
    fs::write(
        &base_model,
        build_test_gru_lxmd(
            &["<pad>", "<unk>", "<bos>", "<eos>", "具", "身", "智", "能", "低", "空", "经", "济"],
            8,
        ),
    )
    .unwrap();
    fs::write(
        &fixture_path,
        r#"{
            "data": {
                "cards": [
                    {
                        "content": [
                            {"word": "具身智能"},
                            {"word": "低空经济"},
                            {"word": "黑神话悟空"},
                            {"word": "sk-proj-secret123456789012345"},
                            {"word": "13812345678"}
                        ]
                    }
                ]
            }
        }"#,
    )
    .unwrap();

    let hw_policy = HotwordPolicy {
        sources: vec![format!("file:{}", fixture_path.display())],
        max_hotwords: 100,
        ..Default::default()
    };
    let fetch_rep = fetch_hotwords(&hw_policy);
    assert!(fetch_rep.accepted.iter().any(|h| h.text == "具身智能"));
    assert!(fetch_rep.accepted.iter().any(|h| h.text == "低空经济"));
    assert!(fetch_rep.accepted.iter().any(|h| h.text == "黑神话悟空"));
    assert!(fetch_rep
        .accepted
        .iter()
        .all(|h| !h.text.contains("sk-") && h.text != "13812345678"));

    let now = 1_796_620_800u64;
    let mut archive = HabitArchive::open(&db_path).unwrap();
    let archive_policy = ArchivePolicy::default();
    let upsert_rep = archive
        .upsert_hotwords(&fetch_rep.accepted, now, &hw_policy, &archive_policy)
        .unwrap();
    assert_eq!(upsert_rep.inserted, 3);
    assert!(upsert_rep.collocations_ingested >= 2);

    let opts = RunCycleOptions {
        db_path: db_path.clone(),
        base_model_path: base_model.clone(),
        expected_base_sha256: None,
        out_dir: out_dir.clone(),
        replay_corpus_path: None,
        homophone_gate_tsv: None,
        signing_key_path: Some(priv_key),
        archive_policy,
        train_config: AdapterTrainConfig {
            bottleneck_dim: 4,
            alpha: 0.5,
            steps: 10,
            batch_size: 4,
            seed: 42,
            ..Default::default()
        },
        gate_config: GateConfig::default(),
        max_personal_tokens: 500,
        max_replay_tokens: 0,
        max_personal_bigrams: 500,
        hotword_policy: hw_policy,
        max_hotwords: 100,
        now_unix_sec: Some(now),
    };

    let report = run_incremental_cycle(&opts).unwrap();
    assert_eq!(report.hotwords_exported, 3);
    assert!(report.promoted, "gate rejected: {}", report.gate_report.reason);

    let cur_adapter = out_dir.join("current.lxmd");
    let cur_sig = out_dir.join("current.sig.json");
    let adapter_bytes = fs::read(&cur_adapter).unwrap();
    let sig_manifest: AdapterSignatureManifest =
        serde_json::from_slice(&fs::read(&cur_sig).unwrap()).unwrap();
    let base_bundle = LoadedModelBundle::load_file(&base_model, None).unwrap();
    verify_adapter_bytes(
        &adapter_bytes,
        &sig_manifest,
        &pub_hex,
        &base_bundle.sha256_hex,
    )
    .unwrap();

    let mut pipeline = IntelligencePipeline::new(IntelligenceConfig::default());
    pipeline.load_model_file(&base_model, None).unwrap();
    pipeline
        .load_personal_adapter_file(&cur_adapter, Some(&sig_manifest.adapter_sha256))
        .unwrap();

    let normal = InputContext::default();
    let private_ctx = InputContext::new(FieldKind::Normal, true);

    let full = pipeline.rank(
        "jushenzhineng",
        &normal,
        &["据申支能".to_owned()],
        &[],
        now,
        |_, _| Vec::new(),
    );
    assert_eq!(full[0].text, "具身智能");

    let jianpin = pipeline.rank(
        "dkjj",
        &normal,
        &["大卡".to_owned()],
        &[],
        now,
        |_, _| Vec::new(),
    );
    assert_eq!(jianpin[0].text, "低空经济");

    pipeline.set_short_context(&normal, Some("具身"));
    let nexts = pipeline.predict_next(&normal, now, 5);
    assert_eq!(nexts.first().map(String::as_str), Some("智能"));

    assert!(pipeline.predict_next(&private_ctx, now, 5).is_empty());
}
