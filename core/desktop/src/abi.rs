//! Fixed-width C ABI. Adapters own output buffers and serialize a session's
//! event/read/ack sequence. Integer IDs never expose Rust allocations.
#![allow(unsafe_code)]

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use lexora_rime::RimeEngine;

use crate::session::{Key, Scope, Session, SessionError};

const INVALID: i32 = -1;
const BAD_HANDLE: i32 = -2;
const BACKEND: i32 = -3;
const BUFFER: i32 = -4;
const NO_TEXT: i32 = -5;
const LIMIT: i32 = -6;
const INTERNAL: i32 = -127;
const MAX_SESSIONS: usize = 256;
// Keep the public C header and the Rust Rime edit limit synchronized.
const _: () = assert!(lexora_rime::MAX_INPUT_BYTES == 128);

type Sessions = HashMap<u64, Arc<Mutex<Session>>>;
static SESSIONS: LazyLock<Mutex<Sessions>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

/// Snapshot of the last operation. Contains flags and counts only.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct LexoraState {
    pub flags: u32,
    pub candidate_count: u32,
    pub page: u32,
}

fn guard(f: impl FnOnce() -> Result<i32, i32>) -> i32 {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(Ok(value)) | Ok(Err(value)) => value,
        Err(_) => INTERNAL,
    }
}

fn with_session(id: u64, f: impl FnOnce(&mut Session) -> Result<i32, i32>) -> Result<i32, i32> {
    let session = SESSIONS
        .lock()
        .map_err(|_| INTERNAL)?
        .get(&id)
        .cloned()
        .ok_or(BAD_HANDLE)?;
    let mut session = session.lock().map_err(|_| INTERNAL)?;
    f(&mut session)
}

fn error(error: SessionError) -> i32 {
    match error {
        SessionError::BadArgument => INVALID,
        SessionError::Limit => LIMIT,
        SessionError::Backend => BACKEND,
    }
}

unsafe fn utf8<'a>(bytes: *const u8, len: u32, max: u32) -> Result<&'a str, i32> {
    if bytes.is_null() || len == 0 || len > max {
        return Err(INVALID);
    }
    // SAFETY: The caller's ABI contract guarantees a live readable region.
    let bytes = unsafe { std::slice::from_raw_parts(bytes, len as usize) };
    let text = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
    if text.contains('\0') {
        return Err(INVALID);
    }
    Ok(text)
}

#[unsafe(no_mangle)]
pub extern "C" fn lexora_abi_version() -> u32 {
    1
}

/// # Safety
/// `path` is readable for `length` bytes, and `id` is writable and aligned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn lexora_open(path: *const u8, length: u32, id: *mut u64) -> i32 {
    guard(|| {
        if id.is_null() {
            return Err(INVALID);
        }
        // SAFETY: See the ABI pointer contract.
        unsafe { id.write(0) };
        let path = unsafe { utf8(path, length, 32767) }?;
        {
            let sessions = SESSIONS.lock().map_err(|_| INTERNAL)?;
            if sessions.len() >= MAX_SESSIONS {
                return Err(LIMIT);
            }
        }
        // Build Rime engines outside the global SESSIONS mutex to prevent lock-order
        // inversion with RIME_LOCK and avoid blocking active input sessions during open.
        let bundle_path = Path::new(path);
        let engine = RimeEngine::new(bundle_path).map_err(|_| BACKEND)?;
        let aux_engine = RimeEngine::new(bundle_path).ok();
        let mut sessions = SESSIONS.lock().map_err(|_| INTERNAL)?;
        if sessions.len() >= MAX_SESSIONS {
            return Err(LIMIT);
        }
        // The registry lock also serializes ID allocation.
        let sequence = NEXT_SESSION.load(Ordering::Relaxed);
        NEXT_SESSION.store(sequence.checked_add(1).ok_or(LIMIT)?, Ordering::Relaxed);
        sessions.insert(
            sequence,
            Arc::new(Mutex::new(Session::new(engine, aux_engine))),
        );
        // SAFETY: id was checked before creating the session.
        unsafe { id.write(sequence) };
        Ok(0)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lexora_close(id: u64) -> i32 {
    guard(|| {
        let session = SESSIONS.lock().map_err(|_| INTERNAL)?.remove(&id);
        drop(session.ok_or(BAD_HANDLE)?);
        Ok(0)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lexora_set_scope(id: u64, scope: u32) -> i32 {
    guard(|| {
        let scope = match scope {
            0 => Scope::Unknown,
            1 => Scope::Text,
            2 => Scope::Sensitive,
            _ => return Err(INVALID),
        };
        with_session(id, |session| {
            session.set_scope(scope);
            Ok(0)
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lexora_option(id: u64, option: u32, enabled: u32) -> i32 {
    guard(|| {
        if enabled > 1 {
            return Err(INVALID);
        }
        let flag = enabled != 0;
        with_session(id, |session| {
            match option {
                1 => session.set_learning(flag),
                2 => session.set_private(flag),
                3 => session.set_intelligence_enabled(flag),
                4 => session.set_fuzzy_pinyin(flag),
                5 => session.set_traditional(flag),
                6 => session.set_next_word_enabled(flag),
                7 => session.set_neural_model_enabled(flag),
                8 => session.set_shuangpin_xiaohe(flag),
                9 => session.set_shuangpin_microsoft(flag),
                _ => return Err(INVALID),
            }
            Ok(0)
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lexora_reset(id: u64) -> i32 {
    guard(|| {
        with_session(id, |session| {
            session.reset();
            Ok(0)
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lexora_clear_learning(id: u64) -> i32 {
    guard(|| {
        with_session(id, |session| {
            session.clear_learning();
            Ok(0)
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lexora_would_handle(id: u64, kind: u32, value: u32) -> i32 {
    guard(|| {
        let key = Key::decode(kind, value).ok_or(INVALID)?;
        with_session(id, |session| Ok(i32::from(session.handles(key))))
    })
}

/// # Safety
/// `state` is writable and aligned for a `LexoraState`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn lexora_event(
    id: u64,
    kind: u32,
    value: u32,
    state: *mut LexoraState,
) -> i32 {
    guard(|| {
        if state.is_null() {
            return Err(INVALID);
        }
        // SAFETY: The caller provides valid storage for the snapshot.
        unsafe { state.write(LexoraState::default()) };
        let key = Key::decode(kind, value).ok_or(INVALID)?;
        with_session(id, |session| {
            let handled = session.event(key).map_err(|err| {
                session.reset();
                error(err)
            })?;
            let (flags, count, page) = session.snapshot(handled);
            // SAFETY: The snapshot lives in caller-owned memory.
            unsafe {
                state.write(LexoraState {
                    flags,
                    candidate_count: count as u32,
                    page: page as u32,
                })
            };
            Ok(0)
        })
    })
}

/// # Safety
/// `length` is writable and aligned. For nonzero capacity `out` is writable
/// for that many bytes, and the two output ranges do not overlap.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn lexora_text(
    id: u64,
    kind: u32,
    index: u32,
    out: *mut u8,
    capacity: u32,
    length: *mut u32,
) -> i32 {
    guard(|| {
        if length.is_null() || (out.is_null() && capacity != 0) {
            return Err(INVALID);
        }
        // SAFETY: length points to caller-owned, writable memory.
        unsafe { length.write(0) };
        with_session(id, |session| {
            let text = session.text(kind, index as usize).ok_or(NO_TEXT)?;
            let len = u32::try_from(text.len()).map_err(|_| LIMIT)?;
            // SAFETY: Caller owns these non-overlapping output ranges.
            unsafe { length.write(len) };
            if capacity < len {
                return Err(BUFFER);
            }
            if len != 0 {
                unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), out, len as usize) };
            }
            Ok(0)
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lexora_finish_commit(id: u64, accepted: u32) -> i32 {
    guard(|| {
        if accepted > 1 {
            return Err(INVALID);
        }
        with_session(id, |session| {
            session.finish_commit(accepted == 1);
            Ok(0)
        })
    })
}

/// # Safety
/// Both input ranges must remain valid and readable until return.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn lexora_add_word(
    id: u64,
    code: *const u8,
    code_len: u32,
    text: *const u8,
    text_len: u32,
) -> i32 {
    guard(|| {
        // SAFETY: The caller supplies the readable ranges.
        let code = unsafe { utf8(code, code_len, 512) }?;
        let text = unsafe { utf8(text, text_len, 1024) }?;
        with_session(id, |session| {
            session.add_word(code, text).map_err(error)?;
            Ok(0)
        })
    })
}

/// # Safety
/// Both input ranges must remain valid and readable until return.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn lexora_record_learned(
    id: u64,
    code: *const u8,
    code_len: u32,
    text: *const u8,
    text_len: u32,
    delta: u32,
) -> i32 {
    guard(|| {
        // SAFETY: The caller supplies the readable ranges.
        let code = unsafe { utf8(code, code_len, 512) }?;
        let text = unsafe { utf8(text, text_len, 1024) }?;
        with_session(id, |session| {
            session.record_learned(code, text, delta).map_err(error)?;
            Ok(0)
        })
    })
}

/// Apply absolute data from the local, trusted learning store. Repeating the
/// same hydration must not accumulate counts.
///
/// # Safety
/// Both input ranges must remain valid and readable until return.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn lexora_record_learned_v2(
    id: u64,
    code: *const u8,
    code_len: u32,
    text: *const u8,
    text_len: u32,
    count: u32,
    last_seen_ms: u64,
    corrections: u32,
) -> i32 {
    guard(|| {
        if corrections > count {
            return Err(INVALID);
        }
        let code = unsafe { utf8(code, code_len, 512) }?;
        let text = unsafe { utf8(text, text_len, 1024) }?;
        with_session(id, |session| {
            session
                .record_learned_v2(code, text, count, last_seen_ms, corrections)
                .map_err(error)?;
            Ok(0)
        })
    })
}

/// Start replacing persistent data from a fully decoded store snapshot. This
/// deliberately leaves the in-flight composition and tentative edit intact.
#[unsafe(no_mangle)]
pub extern "C" fn lexora_replace_learning_snapshot(id: u64) -> i32 {
    guard(|| {
        with_session(id, |session| {
            session.replace_learned_snapshot();
            Ok(0)
        })
    })
}

/// Temporarily rank a confirmed insertion while its undo window remains open.
/// This never updates the durable store.
///
/// # Safety
/// Both input ranges must remain valid and readable until return.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn lexora_preview_learned(
    id: u64,
    code: *const u8,
    code_len: u32,
    text: *const u8,
    text_len: u32,
    correction: u32,
) -> i32 {
    guard(|| {
        if correction > 1 {
            return Err(INVALID);
        }
        let code = unsafe { utf8(code, code_len, 512) }?;
        let text = unsafe { utf8(text, text_len, 1024) }?;
        with_session(id, |session| {
            session
                .preview_learned(code, text, correction == 1)
                .map_err(error)?;
            Ok(0)
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lexora_cancel_learning_preview(id: u64) -> i32 {
    guard(|| {
        with_session(id, |session| {
            session.cancel_learning_preview();
            Ok(0)
        })
    })
}

/// Report only a source label and score components. Do not include the
/// candidate text, typed code or context. Private scopes produce NO_TEXT.
///
/// # Safety
/// `length` is writable and aligned. For nonzero capacity `out` is writable
/// for that many bytes, and the two output ranges do not overlap.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn lexora_candidate_diagnostic(
    id: u64,
    index: u32,
    out: *mut u8,
    capacity: u32,
    length: *mut u32,
) -> i32 {
    guard(|| {
        if length.is_null() || (out.is_null() && capacity != 0) {
            return Err(INVALID);
        }
        unsafe { length.write(0) };
        with_session(id, |session| {
            let explanation = session
                .candidate_diagnostic(index as usize)
                .ok_or(NO_TEXT)?;
            let len = u32::try_from(explanation.len()).map_err(|_| LIMIT)?;
            unsafe { length.write(len) };
            if capacity < len {
                return Err(BUFFER);
            }
            if len != 0 {
                unsafe { std::ptr::copy_nonoverlapping(explanation.as_ptr(), out, len as usize) };
            }
            Ok(0)
        })
    })
}

/// Loads a verified offline `LXMD v1` model into the session with **mandatory** 64-hex SHA-256.
/// On failure (missing, corrupt, missing/invalid hash, hash mismatch), returns an error while
/// leaving existing input functionality unaffected (automatic fallback).
///
/// # Safety
/// `path` is readable for `path_len` bytes, and `sha256` is readable for `sha256_len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn lexora_load_model(
    id: u64,
    path: *const u8,
    path_len: u32,
    sha256: *const u8,
    sha256_len: u32,
) -> i32 {
    guard(|| {
        let path = unsafe { utf8(path, path_len, 32767) }?;
        if sha256.is_null() || sha256_len != 64 {
            return Err(INVALID);
        }
        let expected_sha = unsafe { utf8(sha256, sha256_len, 64) }?;
        with_session(id, |session| {
            session
                .load_model_verified(Path::new(path), expected_sha)
                .map_err(error)?;
            Ok(0)
        })
    })
}

/// Sets volatile short-term preceding text context (at most 32 chars kept in memory).
/// Ignored and cleared automatically in sensitive fields or privacy mode.
/// Pass `text_len == 0` (or `text == NULL`) to clear context.
///
/// # Safety
/// When `text_len > 0`, `text` must be readable for `text_len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn lexora_set_context(id: u64, text: *const u8, text_len: u32) -> i32 {
    guard(|| {
        let ctx_text = if text_len == 0 || text.is_null() {
            None
        } else {
            Some(unsafe { utf8(text, text_len, 1024) }?)
        };
        with_session(id, |session| {
            session.set_context(ctx_text);
            Ok(0)
        })
    })
}
