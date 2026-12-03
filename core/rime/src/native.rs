#![allow(unsafe_code)]

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use lexora_engine::{
    Candidate, CandidateSource, Engine, EngineError, EngineInfo, InputContext, Query,
};

pub const MAX_INPUT_BYTES: usize = 128;
pub const MAX_CANDIDATES: usize = 128;

// librime configuration and its service are process-wide. Serialize every call.
static RUNTIME: Mutex<Runtime> = Mutex::new(Runtime::Uninitialized);

enum Runtime {
    Uninitialized,
    Ready { bundle: PathBuf, version: String },
    Failed,
}

type CandidateVisitor = extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
type TextVisitor = extern "C" fn(*mut c_void, *const c_char) -> c_int;

unsafe extern "C" {
    fn lexora_rime_start(bundle: *const c_char, disabled_dir: *const c_char) -> *const c_char;
    fn lexora_rime_open_session() -> usize;
    fn lexora_rime_close_session(session: usize);
    fn lexora_rime_input(session: usize, input: *const c_char, reset: c_int) -> c_int;
    fn lexora_rime_preedit(session: usize, visit: TextVisitor, output: *mut c_void) -> c_int;
    fn lexora_rime_candidates(
        session: usize,
        offset: c_int,
        limit: usize,
        visit: CandidateVisitor,
        output: *mut c_void,
    ) -> c_int;
    fn lexora_rime_select(
        session: usize,
        index: usize,
        visit: TextVisitor,
        output: *mut c_void,
    ) -> c_int;
}

fn runtime() -> Result<MutexGuard<'static, Runtime>, EngineError> {
    RUNTIME
        .lock()
        .map_err(|_| EngineError::Backend("librime 运行时不可用"))
}

fn c_path(path: &Path) -> Result<CString, EngineError> {
    path.to_str()
        .and_then(|path| CString::new(path).ok())
        .ok_or(EngineError::NotReady("librime 资源路径必须是有效的 UTF-8"))
}

fn initialize(bundle: &Path) -> Result<String, EngineError> {
    let bundle = bundle
        .canonicalize()
        .map_err(|_| EngineError::NotReady("librime 资源目录缺失"))?;
    let mut runtime = runtime()?;
    match &*runtime {
        Runtime::Ready {
            bundle: active,
            version,
        } if *active == bundle => return Ok(version.clone()),
        Runtime::Ready { .. } => {
            return Err(EngineError::NotReady("进程已加载另一套 librime 资源"))
        }
        Runtime::Failed => {
            return Err(EngineError::NotReady(
                "librime 初始化失败，需要重新启动进程",
            ))
        }
        Runtime::Uninitialized => {}
    }

    for file in [
        "default.yaml",
        "lexora_pinyin.schema.yaml",
        "lexora_pinyin.table.bin",
        "lexora_pinyin.prism.bin",
        "lexora_pinyin.reverse.bin",
    ] {
        if !bundle
            .join(file)
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.is_file())
        {
            return Err(EngineError::NotReady("librime 预编译资源缺失"));
        }
    }
    let disabled_dir = bundle.join(".lexora-no-user-data");
    if !disabled_dir
        .symlink_metadata()
        .is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound)
    {
        return Err(EngineError::NotReady("librime 用户数据目录必须留空"));
    }
    let c_bundle = c_path(&bundle)?;
    let c_disabled_dir = c_path(&disabled_dir)?;
    // A failed native initialization leaves the process-wide runtime unusable.
    *runtime = Runtime::Failed;
    // SAFETY: Both paths are live C strings, copied by librime during setup. The
    // mutex is held and the returned version is a library-owned static string.
    let version = unsafe {
        let version = lexora_rime_start(c_bundle.as_ptr(), c_disabled_dir.as_ptr());
        if version.is_null() {
            return Err(EngineError::NotReady("librime 版本或离线方案不可用"));
        }
        CStr::from_ptr(version).to_string_lossy().into_owned()
    };
    *runtime = Runtime::Ready {
        bundle,
        version: version.clone(),
    };
    Ok(version)
}

/// librime 拼音会话。资源目录由调用方提供，必须是安装包管理的只读、可信资源。
/// 每个输入焦点使用独立的会话，或在焦点切换时调用 [`Engine::reset`]。
#[derive(Debug)]
pub struct RimeEngine {
    version: String,
    session: Option<NonZeroUsize>,
    context: Option<InputContext>,
    page_start: usize,
    page_len: usize,
}

impl RimeEngine {
    pub fn new(prebuilt_bundle: impl AsRef<Path>) -> Result<Self, EngineError> {
        Ok(Self {
            version: initialize(prebuilt_bundle.as_ref())?,
            session: None,
            context: None,
            page_start: 0,
            page_len: 0,
        })
    }

    /// 更新活动组字，保留仍与输入串匹配的已选片段。
    pub fn update_composition(&mut self, query: &Query<'_>) -> Result<Vec<Candidate>, EngineError> {
        self.query(query, false)
    }

    pub fn preedit(&mut self) -> Result<Option<String>, EngineError> {
        let Some(session) = self.session else {
            return Ok(None);
        };
        let _guard = runtime()?;
        let mut text = None;
        // SAFETY: The mutex protects the live session and the native visitor
        // borrows this Option<String> only for the duration of the call.
        let result = unsafe {
            lexora_rime_preedit(
                session.get(),
                copy_commit,
                std::ptr::from_mut(&mut text).cast(),
            )
        };
        if result == 0 {
            self.close_locked();
            return Err(EngineError::Backend("librime 组字读取失败"));
        }
        Ok(text)
    }

    /// 从零基偏移量读取当前组字的候选页。分段选词后从页首重新读取。
    pub fn candidate_page(
        &mut self,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<Candidate>, EngineError> {
        self.page_len = 0;
        let Some(session) = self.session else {
            return Ok(Vec::new());
        };
        let _guard = runtime()?;
        let candidates =
            read_candidates(session, offset, limit).inspect_err(|_| self.close_locked())?;
        self.page_start = offset;
        self.page_len = candidates.len();
        Ok(candidates)
    }

    /// 选择最近一页的零基索引。部分选词返回 `None`，后续组字仍可查询。
    /// 完整上屏后销毁会话，清除 librime 的内存提交历史。
    pub fn select_candidate(&mut self, index: usize) -> Result<Option<String>, EngineError> {
        let session = self
            .session
            .filter(|_| index < self.page_len)
            .ok_or(EngineError::NoSuchCandidate)?;
        let index = self.page_start + index;
        self.page_len = 0;
        let _guard = runtime()?;
        let mut text = None::<String>;
        // SAFETY: The live session is exclusively accessed under the mutex.
        // The callback borrows text synchronously and does not retain pointers.
        let result = unsafe {
            lexora_rime_select(
                session.get(),
                index,
                copy_commit,
                std::ptr::from_mut(&mut text).cast(),
            )
        };
        if result != 1 {
            self.close_locked();
        }
        match result {
            1 | 2 => Ok(text),
            _ => Err(EngineError::Backend("librime 选词失败")),
        }
    }

    fn close_locked(&mut self) {
        if let Some(session) = self.session.take() {
            // SAFETY: All callers hold RUNTIME. The session is owned by self and
            // the lifetime ends here.
            unsafe { lexora_rime_close_session(session.get()) };
        }
        self.page_len = 0;
        self.context = None;
    }
    fn query(&mut self, query: &Query<'_>, reset: bool) -> Result<Vec<Candidate>, EngineError> {
        let _guard = runtime()?;
        self.page_len = 0;
        if !query.context.field.wants_chinese() || query.input.is_empty() {
            self.close_locked();
            return Ok(Vec::new());
        }
        if query.input.len() > MAX_INPUT_BYTES
            || !query
                .input
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte == b'\'')
        {
            self.close_locked();
            return Err(EngineError::BadInput);
        }
        let input = CString::new(query.input).map_err(|_| EngineError::BadInput)?;
        if self.context.as_ref() != Some(query.context) {
            self.close_locked();
        }
        if self.session.is_none() {
            // SAFETY: librime was initialized and the runtime mutex is held.
            self.session = NonZeroUsize::new(unsafe { lexora_rime_open_session() });
        }
        let session = self
            .session
            .ok_or(EngineError::NotReady("librime 无法打开离线方案"))?;
        // SAFETY: Session access is exclusive. librime copies this live C string.
        if unsafe { lexora_rime_input(session.get(), input.as_ptr(), i32::from(reset)) } == 0 {
            self.close_locked();
            return Err(EngineError::Backend("librime 组字失败"));
        }
        let candidates =
            read_candidates(session, 0, query.limit).inspect_err(|_| self.close_locked())?;
        self.context = Some(query.context.clone());
        self.page_start = 0;
        self.page_len = candidates.len();
        Ok(candidates)
    }
}

impl Engine for RimeEngine {
    fn info(&self) -> EngineInfo {
        EngineInfo {
            name: "librime",
            version: self.version.clone(),
        }
    }

    fn candidates(&mut self, query: &Query<'_>) -> Result<Vec<Candidate>, EngineError> {
        self.query(query, true)
    }

    fn reset(&mut self) {
        let _guard = RUNTIME.lock().unwrap_or_else(|err| err.into_inner());
        self.close_locked();
    }
}

impl Drop for RimeEngine {
    fn drop(&mut self) {
        self.reset();
    }
}

fn read_candidates(
    session: NonZeroUsize,
    offset: usize,
    limit: usize,
) -> Result<Vec<Candidate>, EngineError> {
    let limit = limit.min(MAX_CANDIDATES.saturating_sub(offset));
    if limit == 0 {
        return Ok(Vec::new());
    }
    let mut candidates = Vec::<Candidate>::with_capacity(limit);
    // SAFETY: Both callers hold the mutex. The callback exclusively borrows the
    // live Vec and runs synchronously.
    let result = unsafe {
        lexora_rime_candidates(
            session.get(),
            offset as c_int,
            limit,
            copy_candidate,
            std::ptr::from_mut(&mut candidates).cast(),
        )
    };
    if result == 0 {
        return Err(EngineError::Backend("librime 候选读取失败"));
    }
    Ok(candidates)
}

extern "C" fn copy_candidate(
    output: *mut c_void,
    text: *const c_char,
    comment: *const c_char,
) -> c_int {
    // SAFETY: The bridge passes that Vec and a valid terminated candidate text.
    // Pointers to the candidate are valid only until this callback returns.
    let (candidates, text) =
        unsafe { (&mut *output.cast::<Vec<Candidate>>(), CStr::from_ptr(text)) };
    let Ok(text) = text.to_str() else {
        return 0;
    };
    // librime exposes rank and uses its native selection API for spans.
    let mut candidate =
        Candidate::new(text, 0, -(candidates.len() as f64), CandidateSource::Engine);
    if !comment.is_null() {
        // SAFETY: The non-null optional comment has the same lifetime as text.
        let Ok(comment) = unsafe { CStr::from_ptr(comment) }.to_str() else {
            return 0;
        };
        if !comment.is_empty() {
            candidate.comment = Some(comment.to_owned());
        }
    }
    candidates.push(candidate);
    1
}

extern "C" fn copy_commit(output: *mut c_void, text: *const c_char) -> c_int {
    // SAFETY: The bridge passes the exclusive Option<String> borrow and a
    // terminated UTF-8 string owned by librime for the callback duration.
    let (commit, text) = unsafe { (&mut *output.cast::<Option<String>>(), CStr::from_ptr(text)) };
    let Ok(text) = text.to_str() else {
        return 0;
    };
    *commit = Some(text.to_owned());
    1
}
