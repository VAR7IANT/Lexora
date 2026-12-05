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
