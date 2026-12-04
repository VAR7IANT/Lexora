#![cfg(feature = "native")]
#![allow(unsafe_code)]

use std::path::Path;
use std::process::Command;

use lexora_desktop::*;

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
    let temp = tempfile::tempdir().unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../rime/tests/data");
    let deploy = temp.path().join("deploy");
    let bundle = temp.path().join("bundle");
    std::fs::create_dir(&deploy).unwrap();
    std::fs::create_dir(&bundle).unwrap();
    let tool = std::env::var_os("LEXORA_RIME_DEPLOYER").unwrap_or_else(|| "rime_deployer".into());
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

    // Unrecognized identifiers must not enter learning through hydration either.
    let untrusted = b"qwertyuiopasdf";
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
