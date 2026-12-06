#![cfg(feature = "native")]
#![allow(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use lexora_desktop::*;

fn shared_bundle() -> &'static PathBuf {
    static BUNDLE: OnceLock<(tempfile::TempDir, PathBuf)> = OnceLock::new();
    &BUNDLE
        .get_or_init(|| {
            let temp = tempfile::tempdir().unwrap();
            let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../rime/tests/data");
            let deploy = temp.path().join("deploy");
            let bundle = temp.path().join("bundle");
            std::fs::create_dir(&deploy).unwrap();
            std::fs::create_dir(&bundle).unwrap();
            let tool =
                std::env::var_os("LEXORA_RIME_DEPLOYER").unwrap_or_else(|| "rime_deployer".into());
            let result = Command::new(tool)
                .arg("--build")
                .args([&deploy, &fixture, &bundle])
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            (temp, bundle)
        })
        .1
}

fn key(id: u64, kind: u32, value: u32) -> LexoraState {
    let mut state = LexoraState::default();
    assert_eq!(unsafe { lexora_event(id, kind, value, &mut state) }, 0);
    state
}

fn type_code(id: u64, code: &str) -> LexoraState {
    let mut result = LexoraState::default();
    for byte in code.bytes() {
        result = key(id, 1, u32::from(byte));
        assert_eq!(result.flags & 3, 3);
    }
    result
}

fn text(id: u64, field: u32, index: u32) -> String {
    let mut size = 0;
    // SAFETY: The size and output are local storage, with independent lifetimes.
    let result = unsafe { lexora_text(id, field, index, std::ptr::null_mut(), 0, &mut size) };
    if result == -5 {
        return String::new();
    }
    if size == 0 {
        assert_eq!(result, 0);
        return String::new();
    }
    assert_eq!(result, -4);
    let mut buf = vec![0; size as usize];
    assert_eq!(
        unsafe { lexora_text(id, field, index, buf.as_mut_ptr(), size, &mut size) },
        0
    );
    String::from_utf8(buf).unwrap()
}

#[test]
fn abi_composes_and_applies_learning_only_after_opt_in_and_insertion() {
    let bundle = shared_bundle();
    let path = bundle.to_str().unwrap();
    let mut session = 0;
    assert_eq!(lexora_abi_version(), 1);
    assert_eq!(std::mem::size_of::<LexoraState>(), 12);
    assert_eq!(
        unsafe { lexora_open(path.as_ptr(), path.len() as u32, &mut session) },
        0
    );
    assert_ne!(session, 0);

    let candidates = type_code(session, "nihao").candidate_count;
    assert_eq!(text(session, 2, 0), "你好");
    let partial = (0..candidates)
        .find(|&i| text(session, 2, i) == "你")
        .unwrap();
    let state = key(session, 8, partial);
    assert_eq!(state.flags & 6, 2);
    assert!(text(session, 1, 0).starts_with("你"));
    assert_eq!(text(session, 2, 0), "好");
    assert_eq!(key(session, 4, 0).flags & 4, 4);
    assert_eq!(text(session, 3, 0), "你好");
    assert_eq!(lexora_finish_commit(session, 1), 0);

    type_code(session, "nihaoshijie");
    assert!(text(session, 2, 0).starts_with("你好"));
    key(session, 3, 0);

    type_code(session, "nihao");
    assert_eq!(key(session, 5, 0).flags & 6, 4);
    assert_eq!(text(session, 3, 0), "nihao");
    assert_eq!(lexora_finish_commit(session, 1), 0);

    type_code(session, "pyhton");
    assert_eq!(text(session, 2, 0), "python");
    assert_eq!(key(session, 4, 0).flags & 6, 4);
    assert_eq!(text(session, 3, 0), "python");
    assert_eq!(lexora_finish_commit(session, 1), 0);

    assert_eq!(lexora_set_scope(session, 1), 0);

    type_code(session, "ni");
    let usual = text(session, 2, 0);
    let alternative = text(session, 2, 1);
    assert_ne!(usual, alternative);
    key(session, 8, 1);
    assert_eq!(lexora_finish_commit(session, 1), 0);
    type_code(session, "ni");
    assert_eq!(text(session, 2, 0), usual);
    assert_eq!(lexora_option(session, 1, 1), 0);
    key(session, 8, 1);
    assert_eq!(lexora_finish_commit(session, 0), 0);
    type_code(session, "ni");
    assert_eq!(text(session, 2, 0), usual);
    key(session, 8, 1);
    assert_eq!(lexora_finish_commit(session, 1), 0);
    type_code(session, "ni");
    assert_eq!(text(session, 2, 0), alternative);

    assert_eq!(lexora_option(session, 2, 1), 0);
    type_code(session, "ni");
    assert_eq!(text(session, 2, 0), usual);
    assert_eq!(lexora_option(session, 2, 0), 0);
    assert_eq!(lexora_clear_learning(session), 0);
    type_code(session, "ni");
    assert_eq!(text(session, 2, 0), usual);
    assert_eq!(lexora_reset(session), 0);

    // Pure English word learning via Enter (e.g., "security"): learned only when accepted.
    type_code(session, "badtypo");
    assert_eq!(key(session, 5, 0).flags & 6, 4);
    assert_eq!(text(session, 3, 0), "badtypo");
    assert_eq!(lexora_finish_commit(session, 0), 0);
    type_code(session, "badty");
    assert_ne!(text(session, 2, 0), "badtypo");
    assert_eq!(lexora_reset(session), 0);

    type_code(session, "security");
    assert_eq!(key(session, 5, 0).flags & 6, 4);
    assert_eq!(text(session, 3, 0), "security");
    assert_eq!(lexora_finish_commit(session, 1), 0);
    type_code(session, "secur");
    assert_eq!(text(session, 2, 0), "security");
    assert_eq!(lexora_reset(session), 0);
    type_code(session, "securty");
    assert_eq!(text(session, 2, 0), "security");
    assert_eq!(lexora_reset(session), 0);

    // Privacy mode disables learned English suggestions too.
    assert_eq!(lexora_option(session, 2, 1), 0);
    type_code(session, "secur");
    assert_ne!(text(session, 2, 0), "security");
    assert_eq!(lexora_option(session, 2, 0), 0);
    assert_eq!(lexora_clear_learning(session), 0);

    // Non-word identifiers must not enter learning through hydration either.
    let untrusted = b"hello123";
    assert_ne!(
        unsafe {
            lexora_record_learned(
                session,
                untrusted.as_ptr(),
                untrusted.len() as u32,
                untrusted.as_ptr(),
                untrusted.len() as u32,
                1,
            )
        },
        0
    );

    // Explicit hydration via lexora_record_learned.
    let seed = b"security";
    assert_eq!(
        unsafe {
            lexora_record_learned(
                session,
                seed.as_ptr(),
                seed.len() as u32,
                seed.as_ptr(),
                seed.len() as u32,
                2,
            )
        },
        0
    );
    type_code(session, "secur");
    assert_eq!(text(session, 2, 0), "security");
    assert_eq!(lexora_clear_learning(session), 0);
    assert_eq!(lexora_reset(session), 0);

    let (code, word) = ("ni hao", "虚构词");
    assert_eq!(
        unsafe {
            lexora_add_word(
                session,
                code.as_ptr(),
                code.len() as u32,
                word.as_ptr(),
                word.len() as u32,
            )
        },
        0
    );
    type_code(session, "ni'hao");
    assert_eq!(text(session, 2, 0), word);
    for extra in ["词一", "词二", "词三"] {
        assert_eq!(
            unsafe {
                lexora_add_word(
                    session,
                    b"ni".as_ptr(),
                    2,
                    extra.as_ptr(),
                    extra.len() as u32,
                )
            },
            0
        );
    }
    assert_eq!(lexora_reset(session), 0);
    let page0 = type_code(session, "ni");
    assert_eq!(page0.page, 0);
    assert_eq!(page0.candidate_count, 5);
    assert_eq!(lexora_would_handle(session, 7, 0), 1);
    let page1 = key(session, 7, 0);
    assert_eq!(page1.page, 1);
    assert_eq!(page1.candidate_count, 1);
    let page1_word = text(session, 2, 0);
    assert_eq!(page1_word, "拟");
    assert_eq!(lexora_would_handle(session, 6, 0), 1);
    assert_eq!(key(session, 6, 0).page, 0);
    assert_eq!(key(session, 7, 0).page, 1);
    assert_eq!(key(session, 8, 0).flags & 4, 4);
    assert_eq!(text(session, 3, 0), page1_word);
    assert_eq!(lexora_finish_commit(session, 1), 0);
    assert_eq!(lexora_set_scope(session, 0), 0);
    type_code(session, "nihao");
    assert_eq!(text(session, 2, 0), "你好");
    assert_eq!(lexora_set_scope(session, 2), 0);
    assert_eq!(lexora_would_handle(session, 1, u32::from(b'a')), 0);
    assert_eq!(key(session, 1, u32::from(b'a')).flags & 7, 0);
    assert_eq!(lexora_set_scope(session, 0), 0);
    assert_eq!(key(session, 9, 0).flags & 8, 0);
    assert_eq!(lexora_would_handle(session, 1, u32::from(b'a')), 0);

    let readers: Vec<_> = (0..4)
        .map(|_| {
            std::thread::spawn(move || {
                for _ in 0..40 {
                    let result = lexora_would_handle(session, 9, 0);
                    assert!(result == 1 || result == -2);
                }
            })
        })
        .collect();
    assert_eq!(lexora_close(session), 0);
    for reader in readers {
        reader.join().unwrap();
    }
    assert_eq!(lexora_close(session), -2);
    assert!(!bundle.join(".lexora-no-user-data").exists());
}

#[test]
fn intelligence_features_toggles_context_and_corrupt_model_fallback() {
    let temp = tempfile::tempdir().unwrap();
    let bundle = shared_bundle();
    let path = bundle.to_str().unwrap();
    let mut session = 0;
    assert_eq!(
        unsafe { lexora_open(path.as_ptr(), path.len() as u32, &mut session) },
        0
    );
    assert_eq!(lexora_set_scope(session, 1), 0);

    // 1. Missing/empty SHA-256 and corrupt / tampered model MUST fail safely and NEVER break input
    let bad_model = temp.path().join("corrupt.lxmd");
    std::fs::write(&bad_model, b"NOT_VALID_LXMD_DATA").unwrap();
    let bad_str = bad_model.to_str().unwrap();
    // Reject NULL SHA-256 (mandatory integrity verification)
    assert_eq!(
        unsafe {
            lexora_load_model(
                session,
                bad_str.as_ptr(),
                bad_str.len() as u32,
                std::ptr::null(),
                0,
            )
        },
        -1
    );
    // Reject mismatched 64-hex SHA-256
    let wrong_sha = "0".repeat(64);
    assert_ne!(
        unsafe {
            lexora_load_model(
                session,
                bad_str.as_ptr(),
                bad_str.len() as u32,
                wrong_sha.as_ptr(),
                wrong_sha.len() as u32,
            )
        },
        0
    );
    // Valid empty LXMD header with exact SHA-256 succeeds cleanly
    let mut valid_hdr = vec![0u8; 32];
    valid_hdr[0..4].copy_from_slice(b"LXMD");
    valid_hdr[4..8].copy_from_slice(&1u32.to_le_bytes());
    let ok_model = temp.path().join("valid_hdr.lxmd");
    std::fs::write(&ok_model, &valid_hdr).unwrap();
    let ok_sha = lexora_intelligence::model::compute_file_sha256(&ok_model).unwrap();
    let ok_str = ok_model.to_str().unwrap();
    assert_eq!(
        unsafe {
            lexora_load_model(
                session,
                ok_str.as_ptr(),
                ok_str.len() as u32,
                ok_sha.as_ptr(),
                ok_sha.len() as u32,
            )
        },
        0
    );
    type_code(session, "nihao");
    assert_eq!(text(session, 2, 0), "你好");
    assert_eq!(lexora_reset(session), 0);

    // 2. Mixed EN-ZH composition works offline
    type_code(session, "aiwangguan");
    assert_eq!(text(session, 2, 0), "AI 网关");
    assert_eq!(lexora_reset(session), 0);

    // 3. Jianpin expansion works offline
    type_code(session, "jntq");
    assert_eq!(text(session, 2, 0), "今天天气");
    assert_eq!(lexora_reset(session), 0);

    // 4. Next-word association works in normal field and is blocked in privacy/sensitive mode
    let ctx = "服务器";
    assert_eq!(
        unsafe { lexora_set_context(session, ctx.as_ptr(), ctx.len() as u32) },
        0
    );
    let pred0 = text(session, 4, 0);
    assert!(
        !pred0.is_empty(),
        "expected next-word prediction after 服务器"
    );

    // Privacy mode MUST drop context and predictions immediately
    assert_eq!(lexora_option(session, 2, 1), 0);
    assert_eq!(text(session, 4, 0), "");
    assert_eq!(lexora_option(session, 2, 0), 0);

    // Sensitive field (password box) MUST block context and predictions
    assert_eq!(lexora_set_scope(session, 2), 0);
    assert_eq!(
        unsafe { lexora_set_context(session, ctx.as_ptr(), ctx.len() as u32) },
        0
    );
    assert_eq!(text(session, 4, 0), "");
    assert_eq!(lexora_set_scope(session, 1), 0);

    // 5. Traditional Chinese toggle converts regional & one-to-many terms cleanly
    assert_eq!(lexora_option(session, 5, 1), 0);
    type_code(session, "fuwuqi");
    assert_eq!(text(session, 2, 0), "伺服器");
    assert_eq!(lexora_reset(session), 0);
    assert_eq!(lexora_option(session, 5, 0), 0);

    // 6. Shuangpin schemes (Xiaohe & Microsoft) decode cleanly into native Rime composition
    assert_eq!(lexora_option(session, 8, 1), 0); // Xiaohe: ni + hc (hao) = 你好
    type_code(session, "nihc");
    assert_eq!(text(session, 2, 0), "你好");
    assert_eq!(lexora_reset(session), 0);
    assert_eq!(lexora_option(session, 8, 0), 0);

    assert_eq!(lexora_option(session, 9, 1), 0); // Microsoft: ni + hk (hao) = 你好
    type_code(session, "nihk");
    assert_eq!(text(session, 2, 0), "你好");
    assert_eq!(lexora_reset(session), 0);
    assert_eq!(lexora_option(session, 9, 0), 0);

    // 7. Master intelligence toggle disables enhancements and falls back to pure native Rime
    assert_eq!(lexora_option(session, 3, 0), 0);
    type_code(session, "nihao");
    assert_eq!(text(session, 2, 0), "你好");
    assert_eq!(lexora_reset(session), 0);
    assert_eq!(lexora_option(session, 3, 1), 0);

    assert_eq!(lexora_close(session), 0);
}

#[test]
fn long_running_stability_and_isolation_stress_test() {
    let bundle = shared_bundle();
    let path = bundle.to_str().unwrap();
    let mut session = 0;
    assert_eq!(
        unsafe { lexora_open(path.as_ptr(), path.len() as u32, &mut session) },
        0
    );
    assert_eq!(lexora_set_scope(session, 1), 0);

    let samples = [
        "nihao",
        "zhongguo",
        "jntq",
        "aiwangguan",
        "diannao",
        "shishi",
        "chengxuyuan",
        "gongshi",
    ];
    let mut total_keys = 0usize;
    for cycle in 0..100 {
        let code = samples[cycle % samples.len()];
        // Toggle privacy / sensitive scope periodically to verify zero state leak or crash
        if cycle % 25 == 0 {
            assert_eq!(lexora_set_scope(session, 2), 0);
            let mut pw_state = LexoraState::default();
            for b in b"secret" {
                assert_eq!(
                    unsafe { lexora_event(session, 1, u32::from(*b), &mut pw_state) },
                    0
                );
                // Password fields must NEVER intercept or compose user keystrokes
                assert_eq!(pw_state.flags & 3, 0);
            }
            assert_eq!(text(session, 4, 0), "");
            assert_eq!(lexora_reset(session), 0);
            assert_eq!(lexora_set_scope(session, 1), 0);
            total_keys += 6;
        }
        if cycle % 20 == 0 {
            assert_eq!(lexora_option(session, 2, 1), 0);
            type_code(session, "yinsi");
            assert_eq!(lexora_reset(session), 0);
            assert_eq!(lexora_option(session, 2, 0), 0);
            total_keys += 5;
        }
        let ctx = "今天我们要讨论这个";
        assert_eq!(
            unsafe { lexora_set_context(session, ctx.as_ptr(), ctx.len() as u32) },
            0
        );
        let mut state = LexoraState::default();
        for b in code.bytes() {
            assert_eq!(
                unsafe { lexora_event(session, 1, u32::from(b), &mut state) },
                0
            );
            total_keys += 1;
        }
        // Page forward/back and reset cleanly
        let _ = unsafe { lexora_event(session, 7, 0, &mut state) };
        let _ = unsafe { lexora_event(session, 6, 0, &mut state) };
        assert_eq!(lexora_reset(session), 0);
    }
    assert!(total_keys >= 650);
    // Session remains completely healthy after stress cycles
    type_code(session, "nihao");
    assert_eq!(text(session, 2, 0), "你好");
    assert_eq!(lexora_close(session), 0);
}

#[test]
fn learned_chinese_beats_english_corrections_for_the_same_code() {
    let path = shared_bundle().to_str().unwrap();
    for intelligence in [1, 0] {
        let mut session = 0;
        assert_eq!(
            unsafe { lexora_open(path.as_ptr(), path.len() as u32, &mut session) },
            0
        );
        assert_eq!(lexora_set_scope(session, 1), 0);
        assert_eq!(lexora_option(session, 1, 1), 0);
        assert_eq!(lexora_option(session, 3, intelligence), 0);

        let state = type_code(session, "kend");
        let baseline: Vec<_> = (0..state.candidate_count)
            .map(|i| text(session, 2, i))
            .collect();
        eprintln!("intelligence={intelligence}, before learning: {baseline:?}");
        assert_ne!(text(session, 2, 0), "肯定");
        assert!(
            baseline.iter().any(|w| w == "肯定"),
            "Chinese candidate missing: {baseline:?}"
        );

        // Four accepted selections follow the actual event/commit acknowledgement path.
        for _ in 0..4 {
            let index = (0..5).find(|&i| text(session, 2, i) == "肯定").unwrap();
            assert_eq!(key(session, 8, index).flags & 4, 4);
            assert_eq!(text(session, 3, 0), "肯定");
            assert_eq!(lexora_finish_commit(session, 1), 0);
            type_code(session, "kend");
            assert_eq!(
                text(session, 2, 0),
                "肯定",
                "one confirmed selection should already affect the next query"
            );
        }
        assert_eq!(
            text(session, 2, 0),
            "肯定",
            "learned Chinese must outrank English corrections (intelligence={intelligence})"
        );
        assert_eq!(key(session, 4, 0).flags & 4, 4);
        assert_eq!(
            text(session, 3, 0),
            "肯定",
            "display order must preserve native selection indices"
        );
        assert_eq!(lexora_finish_commit(session, 1), 0);

        // A different code still uses its original English correction.
        type_code(session, "pyhton");
        assert_eq!(text(session, 2, 0), "python");
        assert_eq!(lexora_reset(session), 0);

        // Learning is ignored in private and unknown fields, and restored on return.
        assert_eq!(lexora_option(session, 2, 1), 0);
        type_code(session, "kend");
        assert_ne!(text(session, 2, 0), "肯定");
        assert_eq!(lexora_option(session, 2, 0), 0);
        assert_eq!(lexora_set_scope(session, 0), 0);
        type_code(session, "kend");
        assert_ne!(text(session, 2, 0), "肯定");
        assert_eq!(lexora_set_scope(session, 1), 0);
        type_code(session, "kend");
        assert_eq!(text(session, 2, 0), "肯定");

        assert_eq!(lexora_clear_learning(session), 0);
        type_code(session, "kend");
        assert_eq!(text(session, 2, 0), baseline[0]);
        assert_eq!(lexora_reset(session), 0);
        let state = type_code(session, "kend");
        let index = (0..state.candidate_count)
            .find(|&i| text(session, 2, i) == "肯定")
            .unwrap();
        key(session, 8, index);
        assert_eq!(lexora_finish_commit(session, 0), 0);
        type_code(session, "kend");
        assert_eq!(
            text(session, 2, 0),
            baseline[0],
            "rejected commits must not change priority"
        );
        assert_eq!(lexora_reset(session), 0);
        // Existing persisted records must receive the same priority after hydration.
        let (code, word) = ("kend", "肯定");
        assert_eq!(
            unsafe {
                lexora_record_learned(
                    session,
                    code.as_ptr(),
                    code.len() as u32,
                    word.as_ptr(),
                    word.len() as u32,
                    5,
                )
            },
            0
        );
        type_code(session, code);
        assert_eq!(text(session, 2, 0), word);
        if lexora_would_handle(session, 7, 0) == 1 {
            key(session, 7, 0);
            key(session, 6, 0);
            assert_eq!(
                text(session, 2, 0),
                word,
                "paging must preserve the learned order"
            );
        }
        assert_eq!(lexora_reset(session), 0);
        let manual = "手动词";
        assert_eq!(
            unsafe {
                lexora_add_word(
                    session,
                    code.as_ptr(),
                    code.len() as u32,
                    manual.as_ptr(),
                    manual.len() as u32,
                )
            },
            0
        );
        type_code(session, code);
        assert_eq!(
            text(session, 2, 0),
            manual,
            "explicit user words retain priority"
        );
        assert_eq!(text(session, 2, 1), word);
        assert_eq!(lexora_close(session), 0);
    }
}

#[test]
fn custom_english_learning_survives_confirmation_and_hydration() {
    let path = shared_bundle().to_str().unwrap();
    let mut session = 0;
    assert_eq!(
        unsafe { lexora_open(path.as_ptr(), path.len() as u32, &mut session) },
        0
    );
    assert_eq!(lexora_set_scope(session, 1), 0);
    assert_eq!(lexora_option(session, 1, 1), 0);
    // User-entered custom words need not exist in the built-in English lexicon.
    for word in ["nodeseek", "lexoraword"] {
        assert_eq!(lexora_reset(session), 0);
        type_code(session, word);
        key(session, 5, 0);
        assert_eq!(text(session, 3, 0), word);
        assert_eq!(lexora_finish_commit(session, 0), 0);
        let prefix = &word[..word.len() - 2];
        type_code(session, prefix);
        assert_ne!(
            text(session, 2, 0),
            word,
            "rejected custom word was learned"
        );
        assert_eq!(lexora_reset(session), 0);
        type_code(session, word);
        key(session, 5, 0);
        assert_eq!(lexora_finish_commit(session, 1), 0);
        type_code(session, prefix);
        assert_eq!(
            text(session, 2, 0),
            word,
            "accepted custom English word was not learned"
        );
        assert_eq!(lexora_reset(session), 0);
        assert_eq!(lexora_option(session, 2, 1), 0);
        type_code(session, prefix);
        assert_ne!(text(session, 2, 0), word);
        assert_eq!(lexora_option(session, 2, 0), 0);
    }
    type_code(session, "nodseek");
    assert_eq!(
        text(session, 2, 0),
        "nodeseek",
        "learned English typo correction lost"
    );
    assert_eq!(lexora_clear_learning(session), 0);
    let word = "nodeseek";
    assert_eq!(
        unsafe {
            lexora_record_learned(
                session,
                word.as_ptr(),
                word.len() as u32,
                word.as_ptr(),
                word.len() as u32,
                5,
            )
        },
        0
    );
    type_code(session, "nodes");
    assert_eq!(
        text(session, 2, 0),
        word,
        "persisted custom words must hydrate after restart"
    );
    assert_eq!(lexora_close(session), 0);
}

fn candidates(id: u64, count: u32) -> Vec<String> {
    (0..count).map(|i| text(id, 2, i)).collect()
}

#[test]
fn unfinished_last_syllable_keeps_rime_reading_first() {
    let path = shared_bundle().to_str().unwrap();
    for intelligence in [1, 0] {
        let mut session = 0;
        assert_eq!(
            unsafe { lexora_open(path.as_ptr(), path.len() as u32, &mut session) },
            0
        );
        assert_eq!(lexora_set_scope(session, 1), 0);
        assert_eq!(lexora_option(session, 3, intelligence), 0);

        // `tayes` is ta+ye plus an unfinished `s` (same shape as `woyes`). Completing the tail
        // to one guessed syllable (`tayesi` -> 他也死) or a two-edit English word (`tabs`) must
        // not beat Rime's reading.
        let state = type_code(session, "tayes");
        let list = candidates(session, state.candidate_count);
        assert_eq!(list[0], "他也是", "intelligence={intelligence}: {list:?}");
        assert_eq!(key(session, 4, 0).flags & 4, 4);
        assert_eq!(text(session, 3, 0), "他也是");
        assert_eq!(lexora_finish_commit(session, 1), 0);
        assert_eq!(lexora_close(session), 0);
    }
}

#[test]
fn phrase_picked_piece_by_piece_is_learned_whole() {
    let path = shared_bundle().to_str().unwrap();
    for intelligence in [1, 0] {
        let mut session = 0;
        assert_eq!(
            unsafe { lexora_open(path.as_ptr(), path.len() as u32, &mut session) },
            0
        );
        assert_eq!(lexora_set_scope(session, 1), 0);
        assert_eq!(lexora_option(session, 1, 1), 0);
        assert_eq!(lexora_option(session, 3, intelligence), 0);

        let state = type_code(session, "niken");
        let before = candidates(session, state.candidate_count);
        assert_ne!(before[0], "呢肯", "intelligence={intelligence}: {before:?}");
        // Pick 呢 for `ni`, then 肯 for the rest: the engine commits 呢肯 in one go.
        let piece = before.iter().position(|w| w == "呢").unwrap() as u32;
        let partial = key(session, 8, piece);
        assert_eq!(partial.flags & 6, 2);
        let second = candidates(session, partial.candidate_count)
            .iter()
            .position(|w| w == "肯")
            .unwrap() as u32;
        assert_eq!(key(session, 8, second).flags & 4, 4);
        assert_eq!(text(session, 3, 0), "呢肯");
        assert_eq!(lexora_finish_commit(session, 1), 0);

        let state = type_code(session, "niken");
        let after = candidates(session, state.candidate_count);
        assert_eq!(after[0], "呢肯", "intelligence={intelligence}: {after:?}");
        assert_eq!(key(session, 4, 0).flags & 4, 4);
        assert_eq!(text(session, 3, 0), "呢肯");
        assert_eq!(lexora_finish_commit(session, 1), 0);

        // Private mode neither learns nor shows what was learned.
        assert_eq!(lexora_option(session, 2, 1), 0);
        let state = type_code(session, "niken");
        assert_ne!(candidates(session, state.candidate_count)[0], "呢肯");
        assert_eq!(lexora_reset(session), 0);
        assert_eq!(lexora_option(session, 2, 0), 0);
        assert_eq!(lexora_close(session), 0);
    }
}

fn p0_test_session(intelligence: u32) -> u64 {
    let path = shared_bundle().to_str().unwrap();
    let mut session = 0;
    assert_eq!(
        unsafe { lexora_open(path.as_ptr(), path.len() as u32, &mut session) },
        0
    );
    assert_eq!(lexora_set_scope(session, 1), 0);
    assert_eq!(lexora_option(session, 1, 1), 0);
    assert_eq!(lexora_option(session, 3, intelligence), 0);
    session
}

fn learning_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn hydrate_v2(session: u64, code: &str, word: &str, total: u32, ms: u64, corrections: u32) {
    assert_eq!(
        unsafe {
            lexora_record_learned_v2(
                session,
                code.as_ptr(),
                code.len() as u32,
                word.as_ptr(),
                word.len() as u32,
                total,
                ms,
                corrections,
            )
        },
        0
    );
}

fn preview_v2(session: u64, code: &str, word: &str) {
    assert_eq!(
        unsafe {
            lexora_preview_learned(
                session,
                code.as_ptr(),
                code.len() as u32,
                word.as_ptr(),
                word.len() as u32,
                1,
            )
        },
        0
    );
}

#[test]
fn p0_recent_explicit_correction_beats_old_frequency_and_survives_reopen() {
    let now = learning_epoch_ms();
    let old = now - 180 * 24 * 60 * 60 * 1000;
    for mode in [0, 1] {
        let session = p0_test_session(mode);
        hydrate_v2(session, "ni", "你", 1000, old, 0);
        let state = type_code(session, "ni");
        let before = candidates(session, state.candidate_count);
        let alternative = before
            .iter()
            .position(|word| word == "呢")
            .expect("fixture correction must be selectable");
        assert_eq!(before.first().map(String::as_str), Some("你"));
        assert_ne!(alternative, 0);
        let selection = key(session, 8, alternative as u32);
        assert_ne!(selection.flags & 4, 0);
        assert_eq!(text(session, 3, 0), "呢");
        assert_eq!(lexora_finish_commit(session, 0), 0);

        // A host may acknowledge insertion while still withholding durable confirmation.
        preview_v2(session, "ni", "呢");
        let state = type_code(session, "ni");
        let after_preview = candidates(session, state.candidate_count);
        assert_eq!(after_preview.first().map(String::as_str), Some("呢"));
        eprintln!("mode={mode} ni before={before:?} preview={after_preview:?}");
        assert_eq!(lexora_reset(session), 0);
        assert_eq!(lexora_cancel_learning_preview(session), 0);
        type_code(session, "ni");
        assert_eq!(
            text(session, 2, 0),
            "你",
            "undo left a temporary preference"
        );

        hydrate_v2(session, "ni", "呢", 1, now, 1);
        assert_eq!(lexora_reset(session), 0);
        type_code(session, "ni");
        assert_eq!(
            text(session, 2, 0),
            "呢",
            "one confirmed selection must win"
        );
        assert_eq!(lexora_reset(session), 0);
        assert_eq!(lexora_close(session), 0);

        let reopened = p0_test_session(mode);
        hydrate_v2(reopened, "ni", "你", 1000, old, 0);
        hydrate_v2(reopened, "ni", "呢", 2, now, 2);
        type_code(reopened, "ni");
        assert_eq!(text(reopened, 2, 0), "呢");
        let first_restore = p0_candidate_diagnostic(reopened, 0);
        assert_eq!(lexora_reset(reopened), 0);

        // Re-reading absolute DPAPI stats must not increase the underlying frequency.
        hydrate_v2(reopened, "ni", "呢", 2, now, 2);
        let state = type_code(reopened, "ni");
        let after_restore = candidates(reopened, state.candidate_count);
        assert_eq!(after_restore.first().map(String::as_str), Some("呢"));
        let replay_restore = p0_candidate_diagnostic(reopened, 0);
        let field = |s: &str| {
            s.split_whitespace()
                .find_map(|part| part.strip_prefix("learning="))
                .unwrap()
                .parse::<f32>()
                .unwrap()
        };
        assert!(
            (field(&first_restore) - field(&replay_restore)).abs() <= 0.002,
            "replay changed frequency: {first_restore} / {replay_restore}"
        );
        eprintln!("mode={mode} ni after absolute restore={after_restore:?}");
        assert_ne!(key(reopened, 8, 0).flags & 4, 0);
        assert_eq!(text(reopened, 3, 0), "呢", "promotion corrupted selection");
        assert_eq!(lexora_finish_commit(reopened, 0), 0);
        assert_eq!(lexora_option(reopened, 2, 1), 0);
        type_code(reopened, "ni");
        assert_eq!(text(reopened, 2, 0), "你");
        assert_eq!(lexora_reset(reopened), 0);
        assert_eq!(lexora_option(reopened, 2, 0), 0);
        assert_eq!(lexora_set_scope(reopened, 0), 0);
        type_code(reopened, "ni");
        assert_eq!(text(reopened, 2, 0), "你");
        assert_eq!(lexora_close(reopened), 0);
    }
}

#[test]
fn p0_learning_recalls_long_confirmed_phrase_but_not_under_unrelated_input() {
    let session = p0_test_session(1);
    let code = "nihaoshijienihao";
    let word = "你好世界你好";
    let now = learning_epoch_ms();
    hydrate_v2(session, code, word, 3, now, 3);
    let state = type_code(session, code);
    let list = candidates(session, state.candidate_count);
    assert!(
        list.iter().any(|item| item == word),
        "confirmed six-character phrase missing after hydration: {list:?}"
    );
    assert_eq!(list.iter().filter(|item| *item == word).count(), 1);
    assert_eq!(lexora_reset(session), 0);
    let state = type_code(session, "pyhton");
    let list = candidates(session, state.candidate_count);
    assert_eq!(list.first().map(String::as_str), Some("python"));
    assert!(!list.iter().any(|item| item == word));
    assert_eq!(lexora_close(session), 0);
}

fn p0_candidate_diagnostic(session: u64, index: u32) -> String {
    let mut count = 0;
    let mut bytes = [0; 512];
    // SAFETY: Length and output are independent writable buffers of the claimed sizes.
    assert_eq!(
        unsafe {
            lexora_candidate_diagnostic(
                session,
                index,
                bytes.as_mut_ptr(),
                bytes.len() as u32,
                &mut count,
            )
        },
        0
    );
    std::str::from_utf8(&bytes[..count as usize])
        .unwrap()
        .to_owned()
}

#[test]
fn p0_valid_partial_spelling_shares_learning_without_revealing_input() {
    let now = learning_epoch_ms();
    let session = p0_test_session(1);
    hydrate_v2(session, "nihao", "你好", 3, now, 2);

    for code in ["nh", "nih", "nihao"] {
        let state = type_code(session, code);
        let index = candidates(session, state.candidate_count)
            .iter()
            .position(|w| w == "你好")
            .expect("legitimate abbreviation lost the learned phrase");
        let diagnostic = p0_candidate_diagnostic(session, index as u32);
        if code == "nihao" {
            assert!(diagnostic.contains("match=1.00"), "{diagnostic}");
        } else {
            assert!(diagnostic.contains("match=0.66"), "{diagnostic}");
        }
        for label in [
            "source=",
            "base=",
            "pinyin=",
            "lm=",
            "learning=",
            "recency=",
            "correction=",
            "final=",
        ] {
            assert!(diagnostic.contains(label), "{diagnostic}");
        }
        assert!(!diagnostic.contains("你好"));
        assert!(!diagnostic.contains("nihao"));
        assert_eq!(lexora_reset(session), 0);
    }

    assert_eq!(lexora_option(session, 2, 1), 0);
    type_code(session, "nihao");
    let mut len = 99;
    // SAFETY: A null output with zero capacity is the length-query form.
    assert_eq!(
        unsafe { lexora_candidate_diagnostic(session, 0, std::ptr::null_mut(), 0, &mut len) },
        -5
    );
    assert_eq!(len, 0);
    assert_eq!(lexora_close(session), 0);
}

#[test]
fn p0_alias_recall_does_not_hijack_valid_shorter_full_pinyin() {
    let now = learning_epoch_ms();
    let session = p0_test_session(1);
    // `kenan` ("柯南", ke+nan) shares prefix alignment with valid 1-syllable pinyin `ken`.
    hydrate_v2(session, "kenan", "柯南", 3, now, 3);
    let state = type_code(session, "ken");
    let list = candidates(session, state.candidate_count);
    assert_eq!(
        list.first().map(String::as_str),
        Some("肯"),
        "valid full-pinyin query `ken` lost its top candidate: {list:?}"
    );
    assert!(
        !list.iter().any(|w| w == "柯南"),
        "valid full-pinyin query `ken` was hijacked by longer learned phrase: {list:?}"
    );
    assert_eq!(lexora_reset(session), 0);
    assert_eq!(lexora_close(session), 0);
}

#[test]
fn p0_recent_correction_decays_smoothly_past_thirty_minutes() {
    let now = learning_epoch_ms();
    let forty_five_min_ago = now - 45 * 60 * 1000;
    let two_hours_ago = now - 2 * 60 * 60 * 1000;
    let session = p0_test_session(1);
    hydrate_v2(session, "ni", "你", 500, two_hours_ago, 0);
    hydrate_v2(session, "ni", "呢", 1, forty_five_min_ago, 1);
    let state = type_code(session, "ni");
    let list = candidates(session, state.candidate_count);
    assert_eq!(
        list.first().map(String::as_str),
        Some("呢"),
        "recent correction dropped off abruptly after 30 minutes: {list:?}"
    );
    assert_eq!(lexora_reset(session), 0);
    assert_eq!(lexora_close(session), 0);
}

#[test]
fn latest_successful_exact_pick_floats_above_existing_preferences() {
    let now = learning_epoch_ms();
    for mode in [0, 1] {
        let id = p0_test_session(mode);
        for (code, old, selected) in [("ni", "你", "呢"), ("shi", "是", "时")] {
            hydrate_v2(id, code, old, 1000, now - 2000, 100);
            hydrate_v2(id, code, selected, 1, now, 0);
            let state = type_code(id, code);
            let choices = candidates(id, state.candidate_count);
            eprintln!("recent mode={mode} {code}: {choices:?}");
            assert_eq!(choices.first().map(String::as_str), Some(selected));
            assert_eq!(lexora_reset(id), 0);
        }
        // The stored absolute snapshot is replayable after process restart.
        assert_eq!(lexora_close(id), 0);
        let reopened = p0_test_session(mode);
        hydrate_v2(
            reopened,
            "ni",
            "你",
            1000,
            now - 3 * 24 * 60 * 60 * 1000,
            100,
        );
        hydrate_v2(reopened, "ni", "呢", 1, now - 2 * 24 * 60 * 60 * 1000, 0);
        type_code(reopened, "ni");
        assert_eq!(text(reopened, 2, 0), "呢");
        assert_eq!(lexora_close(reopened), 0);
    }
}

// The production dictionary is deliberately not bundled into the test tree. Test with the
// exact deployed assets and checked model from a release, never a user's private store.
#[test]
#[ignore = "requires verified release dictionary and offline model; see docs/learning-alpha6-acceptance.md"]
fn p0_production_dictionary_reported_cases() {
    let bundle = std::env::var("LEXORA_P0_RELEASE_RIME_BUNDLE").unwrap();
    let model = std::env::var("LEXORA_P0_RELEASE_MODEL").unwrap();
    let hash = std::env::var("LEXORA_P0_RELEASE_MODEL_SHA256").unwrap();
    let mut id = 0;
    assert_eq!(
        unsafe { lexora_open(bundle.as_ptr(), bundle.len() as u32, &mut id) },
        0
    );
    assert_eq!(lexora_set_scope(id, 1), 0);
    assert_eq!(lexora_option(id, 1, 1), 0);
    assert_eq!(
        unsafe {
            lexora_load_model(
                id,
                model.as_ptr(),
                model.len() as u32,
                hash.as_ptr(),
                hash.len() as u32,
            )
        },
        0
    );
    for (code, expected) in [("woyes", "我也是"), ("weism", "为什么")] {
        let state = type_code(id, code);
        let choices = candidates(id, state.candidate_count);
        eprintln!("fresh {code}: {choices:?}");
        assert_eq!(choices.first().map(String::as_str), Some(expected));
        assert_eq!(lexora_reset(id), 0);
    }
    let now = learning_epoch_ms();
    hydrate_v2(
        id,
        "nizhuangsha",
        "你装傻",
        500,
        now - 180 * 24 * 60 * 60 * 1000,
        0,
    );
    let state = type_code(id, "nizhuangsha");
    let old = candidates(id, state.candidate_count);
    assert_ne!(old.first().map(String::as_str), Some("你装啥"));
    eprintln!("before correction nizhuangsha: {old:?}");
    assert_eq!(lexora_reset(id), 0);
    hydrate_v2(id, "nizhuangsha", "你装啥", 1, now, 1);
    for code in ["nizhuangsha", "nizhs", "nzs"] {
        let state = type_code(id, code);
        let choices = candidates(id, state.candidate_count);
        eprintln!("after confirmed correction {code}: {choices:?}");
        assert_eq!(choices.first().map(String::as_str), Some("你装啥"));
        assert_eq!(lexora_reset(id), 0);
    }
    assert_eq!(lexora_close(id), 0);
}
