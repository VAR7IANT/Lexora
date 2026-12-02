//! 原生库集成测试，所有输入来自仓库内的合成词库。
#![cfg(feature = "native")]

use std::fs;
use std::path::Path;
use std::process::Command;

use lexora_engine::{Engine, EngineError, FieldKind, InputContext, Query};
use lexora_rime::{RimeEngine, MAX_INPUT_BYTES};

fn files(path: &Path) -> Vec<(std::ffi::OsString, Vec<u8>)> {
    let mut files: Vec<_> = fs::read_dir(path)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (entry.file_name(), fs::read(entry.path()).unwrap())
        })
        .collect();
    files.sort_by(|left, right| left.0.cmp(&right.0));
    files
}

#[test]
fn native_full_pinyin_selection_and_privacy() {
    let temp = tempfile::tempdir().unwrap();
    let shared = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let user = temp.path().join("deployer");
    let bundle = temp.path().join("bundle");
    fs::create_dir(&user).unwrap();
    fs::create_dir(&bundle).unwrap();

    let deployer =
        std::env::var_os("LEXORA_RIME_DEPLOYER").unwrap_or_else(|| "rime_deployer".into());
    let deployment = Command::new(deployer)
        .arg("--build")
        .args([&user, &shared, &bundle])
        .output()
        .expect("install librime-bin or set LEXORA_RIME_DEPLOYER");
    assert!(
        deployment.status.success(),
        "{}",
        String::from_utf8_lossy(&deployment.stderr)
    );
    let before = files(&bundle);
    let deployer_files = files(&user);
    assert!(matches!(
        RimeEngine::new(&user),
        Err(EngineError::NotReady(_))
    ));

    let mut engine = RimeEngine::new(&bundle).unwrap();
    let mut other = RimeEngine::new(&bundle).unwrap();
    let context = InputContext::default();
    let candidates = engine
        .candidates(&Query::new("nihao", 10, &context))
        .unwrap();
    assert_eq!(candidates.first().map(|c| c.text.as_str()), Some("你好"));
    assert!(candidates
        .windows(2)
        .all(|pair| pair[0].score >= pair[1].score));
    assert!(candidates.iter().any(|c| c.text == "你"));

    let independent = other
        .candidates(&Query::new("shijie", 1, &context))
        .unwrap();
    assert_eq!(independent.len(), 1);
    assert_eq!(independent[0].text, "世界");
    assert_eq!(other.select_candidate(1), Err(EngineError::NoSuchCandidate));
    assert_eq!(other.select_candidate(0).unwrap().as_deref(), Some("世界"));

    let partial = candidates.iter().position(|c| c.text == "你").unwrap();
    assert_eq!(engine.candidate_page(partial, 1).unwrap()[0].text, "你");
    assert_eq!(engine.select_candidate(0).unwrap(), None);
    assert_eq!(engine.candidate_page(0, 1).unwrap()[0].text, "好");
    assert_eq!(engine.select_candidate(0).unwrap().as_deref(), Some("你好"));
    assert!(engine.candidate_page(0, 10).unwrap().is_empty());
    assert_eq!(
        engine.select_candidate(0),
        Err(EngineError::NoSuchCandidate)
    );

    for code in ["ni'hao", "nh"] {
        let candidates = engine.candidates(&Query::new(code, 1, &context)).unwrap();
        assert_eq!(candidates[0].text, "你好");
        engine.reset();
    }

    let private = InputContext::new(FieldKind::Private, true);
    assert_eq!(
        engine.candidates(&Query::new("ni", 1, &private)).unwrap()[0].text,
        "你"
    );
    assert_eq!(engine.select_candidate(0).unwrap().as_deref(), Some("你"));
    assert!(!engine
        .candidates(&Query::new("hao", 1, &context))
        .unwrap()
        .is_empty());
    let password = InputContext::new(FieldKind::Password, false);
    assert!(engine
        .candidates(&Query::new("hao", 1, &password))
        .unwrap()
        .is_empty());
    assert_eq!(
        engine.select_candidate(0),
        Err(EngineError::NoSuchCandidate)
    );

    let long = "a".repeat(MAX_INPUT_BYTES + 1);
    for code in ["NI", "ni\0hao", "你好", long.as_str()] {
        assert_eq!(
            engine.candidates(&Query::new(code, 1, &context)),
            Err(EngineError::BadInput)
        );
    }

    drop(engine);
    drop(other);
    assert_eq!(files(&bundle), before);
    assert_eq!(files(&user), deployer_files);
}
