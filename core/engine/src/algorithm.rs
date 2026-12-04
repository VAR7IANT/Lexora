//! Versioned offline ranking boundary. No inference framework, model loader or network.
//!
//! Candidate identities are stable within one request and never reconstructed from text.
//! The one-worker runtime bounds outstanding work and stops waiting at the deadline.

use std::collections::HashSet;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

pub const INTERFACE_VERSION: u32 = 1;
pub const MAX_INPUT_BYTES: usize = 128;
pub const MAX_CANDIDATES: usize = 64;
pub const MAX_CANDIDATE_BYTES: usize = 4096;
pub const MAX_CONTEXT_BYTES: usize = 64;

static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

/// Explicit platform scope: absence of a sensitive flag is not normal-field consent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputSafety {
    NormalText,
    Unknown,
    Sensitive,
    Private,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CandidateId {
    pub request: u64,
    pub ordinal: u16,
}

/// Byte offsets in the lowercase ASCII composition, never surrounding document text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputSpan {
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, PartialEq, Eq)]
pub struct CandidateInput {
    pub text: String,
    /// Absolute native index, not the displayed page position. None = host-owned candidate.
    pub native_index: Option<usize>,
    /// None when the native session alone owns segmentation (Rime consumed == 0).
    pub span: Option<InputSpan>,
}

impl fmt::Debug for CandidateInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CandidateInput")
            .field("native_index", &self.native_index)
            .field("span", &self.span)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RankedInput {
    pub id: CandidateId,
    pub candidate: CandidateInput,
}

#[derive(Clone)]
pub struct RankingRequest {
    id: u64,
    safety: InputSafety,
    input: String,
    previous: Option<String>,
    candidates: Vec<RankedInput>,
}

impl fmt::Debug for RankingRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RankingRequest")
            .field("id", &self.id)
            .field("safety", &self.safety)
            .field("candidate_count", &self.candidates.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestError {
    InvalidInput,
    InvalidCandidates,
    ContextTooLong,
    ExhaustedIds,
}

impl RankingRequest {
    /// `previous` must be None unless the user explicitly enabled context assistance.
    /// Private/unknown/sensitive requests are scrubbed and bypass the worker entirely.
    pub fn new(
        input: &str,
        safety: InputSafety,
        previous: Option<&str>,
        candidates: Vec<CandidateInput>,
    ) -> Result<Self, RequestError> {
        if input.is_empty()
            || input.len() > MAX_INPUT_BYTES
            || !input.bytes().all(|b| b.is_ascii_lowercase() || b == b'\'')
        {
            return Err(RequestError::InvalidInput);
        }
        if previous.is_some_and(|p| p.len() > MAX_CONTEXT_BYTES) {
            return Err(RequestError::ContextTooLong);
        }
        if candidates.len() > MAX_CANDIDATES {
            return Err(RequestError::InvalidCandidates);
        }
        let mut native = HashSet::new();
        for candidate in &candidates {
            if candidate.text.is_empty()
                || candidate.text.len() > MAX_CANDIDATE_BYTES
                || candidate.text.chars().any(char::is_control)
                || candidate.native_index.is_some_and(|i| !native.insert(i))
                || candidate
                    .span
                    .is_some_and(|s| s.start >= s.end || s.end > input.len())
            {
                return Err(RequestError::InvalidCandidates);
            }
        }
        // compare_exchange is available on the 1.89 MSRV (fetch_update is
        // deprecated on newer stable toolchains).
        let mut id = NEXT_REQUEST.load(Ordering::Relaxed);
        loop {
            let next = id.checked_add(1).ok_or(RequestError::ExhaustedIds)?;
            match NEXT_REQUEST.compare_exchange_weak(id, next, Ordering::Relaxed, Ordering::Relaxed)
            {
                Ok(_) => break,
                Err(current) => id = current,
            }
        }
        Ok(Self {
            id,
            safety,
            input: if safety == InputSafety::NormalText {
                input.to_owned()
            } else {
                String::new()
            },
            previous: if safety == InputSafety::NormalText {
                previous.map(str::to_owned)
            } else {
                None
            },
            candidates: candidates
                .into_iter()
                .enumerate()
                .map(|(ordinal, candidate)| RankedInput {
                    id: CandidateId {
                        request: id,
                        ordinal: ordinal as u16,
                    },
                    candidate,
                })
                .collect(),
        })
    }

    pub fn id(&self) -> u64 {
        self.id
    }
    pub fn input(&self) -> &str {
        &self.input
    }
    pub fn previous(&self) -> Option<&str> {
        self.previous.as_deref()
    }
    pub fn candidates(&self) -> &[RankedInput] {
        &self.candidates
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CandidateScore {
    pub id: CandidateId,
    pub score: f32,
    pub confidence: f32,
}

#[derive(Clone, Debug)]
pub struct RankingResponse {
    pub interface_version: u32,
    pub request: u64,
    /// Exactly one finite score per input candidate. Equal scores preserve native order.
    pub scores: Vec<CandidateScore>,
}

/// Additive output schema. V1 runtime applies scores only; a host must explicitly
/// opt into, validate and preview proposals before implementing any new selection semantics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProposalKind {
    Correction,
    Expansion,
    Association,
}

#[derive(Clone)]
pub struct TextProposal {
    pub request: u64,
    pub kind: ProposalKind,
    pub text: String,
    pub span: Option<InputSpan>,
    pub confidence: f32,
}

impl fmt::Debug for TextProposal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextProposal")
            .field("request", &self.request)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl RankingRequest {
    pub fn accepts_proposal(&self, proposal: &TextProposal, min_confidence: f32) -> bool {
        self.safety == InputSafety::NormalText
            && proposal.request == self.id
            && min_confidence.is_finite()
            && (0.0..=1.0).contains(&min_confidence)
            && proposal.confidence.is_finite()
            && (min_confidence..=1.0).contains(&proposal.confidence)
            && !proposal.text.is_empty()
            && proposal.text.len() <= MAX_CANDIDATE_BYTES
            && !proposal.text.chars().any(char::is_control)
            && match (proposal.kind, proposal.span) {
                (ProposalKind::Association, None) => true,
                (ProposalKind::Correction | ProposalKind::Expansion, Some(span)) => {
                    span.start < span.end && span.end <= self.input.len()
                }
                _ => false,
            }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelError {
    Unavailable,
    Incompatible,
    InvalidData,
    ResourceLimit,
}

/// Trusted offline Rust adapter, not arbitrary executable model/plugin code.
/// Implementations must never log input, perform I/O/network, or retain completed requests.
pub trait CandidateRanker: Send + 'static {
    fn interface_version(&self) -> u32 {
        INTERFACE_VERSION
    }
    /// Admission estimate; actual memory enforcement belongs in the model loader/process.
    fn resident_bytes(&self) -> u64;
    fn rank(&mut self, request: &RankingRequest) -> Result<RankingResponse, ModelError>;
    fn propose(&mut self, _request: &RankingRequest) -> Result<Vec<TextProposal>, ModelError> {
        Err(ModelError::Unavailable)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct InferenceLimits {
    pub timeout: Duration,
    pub max_model_bytes: u64,
    pub min_confidence: f32,
}

impl Default for InferenceLimits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_millis(5),
            max_model_bytes: 64 * 1024 * 1024,
            min_confidence: 0.5,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fallback {
    NoModel,
    Privacy,
    Incompatible,
    ResourceLimit,
    Busy,
    Timeout,
    ModelFailure,
    InvalidResponse,
}

#[derive(Debug)]
pub struct RankingOutcome {
    /// Entire original records are moved by identity; the model cannot replace native indices/text.
    pub candidates: Vec<RankedInput>,
    pub fallback: Option<Fallback>,
}

struct Job {
    request: RankingRequest,
    response: mpsc::SyncSender<Result<RankingResponse, ModelError>>,
}

/// At most one outstanding inference, including after timeout. A stuck adapter
/// consumes one worker; future queries fall back immediately instead of queueing.
pub struct RankingRuntime {
    jobs: Option<mpsc::SyncSender<Job>>,
    busy: Arc<AtomicBool>,
    limits: InferenceLimits,
    unavailable: Fallback,
}

impl fmt::Debug for RankingRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RankingRuntime")
            .field("available", &self.jobs.is_some())
            .finish_non_exhaustive()
    }
}

impl RankingRuntime {
    pub fn new(model: Option<Box<dyn CandidateRanker>>, limits: InferenceLimits) -> Self {
        let mut runtime = Self {
            jobs: None,
            busy: Arc::new(AtomicBool::new(false)),
            limits,
            unavailable: Fallback::NoModel,
        };
        let Some(mut model) = model else {
            return runtime;
        };
        if model.interface_version() != INTERFACE_VERSION {
            runtime.unavailable = Fallback::Incompatible;
            return runtime;
        }
        if model.resident_bytes() > limits.max_model_bytes
            || limits.timeout.is_zero()
            || !limits.min_confidence.is_finite()
            || !(0.0..=1.0).contains(&limits.min_confidence)
        {
            runtime.unavailable = Fallback::ResourceLimit;
            return runtime;
        }
        let (sender, receiver) = mpsc::sync_channel::<Job>(1);
        let busy = Arc::clone(&runtime.busy);
        let worker = std::thread::Builder::new()
            .name("lexora-ranker".into())
            .spawn(move || {
                while let Ok(job) = receiver.recv() {
                    let response = model.rank(&job.request);
                    // Late responses go to an abandoned channel, never to a later request.
                    let _ = job.response.send(response);
                    busy.store(false, Ordering::Release);
                }
            });
        if worker.is_ok() {
            runtime.jobs = Some(sender);
        } else {
            runtime.unavailable = Fallback::ModelFailure;
        }
        // No join in Drop: a faulty adapter must not stall the input-method thread.
        runtime
    }

    pub fn rank(&self, request: &RankingRequest) -> RankingOutcome {
        let original = |reason| RankingOutcome {
            candidates: request.candidates.clone(),
            fallback: Some(reason),
        };
        if request.safety != InputSafety::NormalText {
            return original(Fallback::Privacy);
        }
        let Some(jobs) = &self.jobs else {
            return original(self.unavailable);
        };
        if self
            .busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return original(Fallback::Busy);
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        if jobs
            .try_send(Job {
                request: request.clone(),
                response: sender,
            })
            .is_err()
        {
            self.busy.store(false, Ordering::Release);
            return original(Fallback::ModelFailure);
        }
        let response = match receiver.recv_timeout(self.limits.timeout) {
            Ok(Ok(response)) => response,
            Ok(Err(_)) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                return original(Fallback::ModelFailure)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => return original(Fallback::Timeout),
        };
        match apply_scores(request, response, self.limits.min_confidence) {
            Some(candidates) => RankingOutcome {
                candidates,
                fallback: None,
            },
            None => original(Fallback::InvalidResponse),
        }
    }
}

fn apply_scores(
    request: &RankingRequest,
    response: RankingResponse,
    min_confidence: f32,
) -> Option<Vec<RankedInput>> {
    if response.interface_version != INTERFACE_VERSION
        || response.request != request.id
        || response.scores.len() != request.candidates.len()
    {
        return None;
    }
    let mut scores = vec![None; request.candidates.len()];
    for item in response.scores {
        if item.id.request != request.id
            || !item.score.is_finite()
            || !item.confidence.is_finite()
            || !(min_confidence..=1.0).contains(&item.confidence)
        {
            return None;
        }
        let slot = scores.get_mut(usize::from(item.id.ordinal))?;
        if slot.replace(item.score).is_some() {
            return None;
        }
    }
    let mut order: Vec<_> = request
        .candidates
        .iter()
        .cloned()
        .zip(scores.into_iter().collect::<Option<Vec<_>>>()?)
        .collect();
    order.sort_by(|a, b| b.1.total_cmp(&a.1));
    Some(order.into_iter().map(|(candidate, _)| candidate).collect())
}
