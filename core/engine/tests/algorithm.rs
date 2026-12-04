use lexora_engine::algorithm::*;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    mpsc, Arc,
};
use std::time::Duration;

fn candidates() -> Vec<CandidateInput> {
    vec![
        CandidateInput {
            text: "你好".into(),
            native_index: Some(17),
            span: None,
        },
        CandidateInput {
            text: "你好".into(),
            native_index: Some(39),
            span: Some(InputSpan { start: 0, end: 5 }),
        },
        CandidateInput {
            text: "拟好".into(),
            native_index: None,
            span: Some(InputSpan { start: 0, end: 5 }),
        },
    ]
}
fn request() -> RankingRequest {
    RankingRequest::new("nihao", InputSafety::NormalText, None, candidates()).unwrap()
}
fn limits() -> InferenceLimits {
    InferenceLimits {
        timeout: Duration::from_secs(2),
        ..InferenceLimits::default()
    }
}

#[derive(Clone, Copy)]
enum Mode {
    Reverse,
    Equal,
    NaN,
    Duplicate,
    Stale,
    Omission,
    BadConfidence,
    Failure,
    Version,
}
struct Mock {
    mode: Mode,
    calls: Arc<AtomicUsize>,
}
impl CandidateRanker for Mock {
    fn resident_bytes(&self) -> u64 {
        1024
    }
    fn rank(&mut self, req: &RankingRequest) -> Result<RankingResponse, ModelError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if matches!(self.mode, Mode::Failure) {
            return Err(ModelError::Unavailable);
        }
        let mut scores: Vec<_> = req
            .candidates()
            .iter()
            .enumerate()
            .map(|(i, item)| CandidateScore {
                id: item.id,
                score: if matches!(self.mode, Mode::Equal) {
                    0.0
                } else {
                    i as f32
                },
                confidence: 0.9,
            })
            .collect();
        let mut version = INTERFACE_VERSION;
        match self.mode {
            Mode::NaN => scores[0].score = f32::NAN,
            Mode::Duplicate => scores[1].id = scores[0].id,
            Mode::Stale => scores[0].id.request += 1,
            Mode::Omission => {
                scores.pop();
            }
            Mode::BadConfidence => scores[0].confidence = 1.1,
            Mode::Version => version += 1,
            _ => (),
        }
        Ok(RankingResponse {
            interface_version: version,
            request: req.id(),
            scores,
        })
    }
}
fn runtime(mode: Mode) -> RankingRuntime {
    RankingRuntime::new(
        Some(Box::new(Mock {
            mode,
            calls: Arc::new(AtomicUsize::new(0)),
        })),
        limits(),
    )
}

#[test]
fn no_model_returns_exact_native_and_host_candidates() {
    let req = request();
    let outcome = RankingRuntime::new(None, limits()).rank(&req);
    assert_eq!(outcome.fallback, Some(Fallback::NoModel));
    assert_eq!(outcome.candidates, req.candidates());
}
#[test]
fn reranking_preserves_duplicate_text_identity_and_native_selection_mapping() {
    let req = request();
    let outcome = runtime(Mode::Reverse).rank(&req);
    assert_eq!(outcome.fallback, None);
    let mut expected = req.candidates().to_vec();
    expected.reverse();
    assert_eq!(outcome.candidates, expected);
    assert_eq!(outcome.candidates[1].candidate.native_index, Some(39));
    assert_eq!(outcome.candidates[2].candidate.native_index, Some(17));
}
#[test]
fn ties_keep_native_order() {
    let req = request();
    assert_eq!(runtime(Mode::Equal).rank(&req).candidates, req.candidates());
}
#[test]
fn untrusted_or_incomplete_scores_fall_back_without_partial_application() {
    let req = request();
    for mode in [
        Mode::NaN,
        Mode::Duplicate,
        Mode::Stale,
        Mode::Omission,
        Mode::BadConfidence,
        Mode::Version,
    ] {
        let outcome = runtime(mode).rank(&req);
        assert_eq!(outcome.fallback, Some(Fallback::InvalidResponse));
        assert_eq!(outcome.candidates, req.candidates());
    }
    assert_eq!(
        runtime(Mode::Failure).rank(&req).fallback,
        Some(Fallback::ModelFailure)
    );
}
#[test]
fn scopes_bypass_model_and_discard_previous_context() {
    let calls = Arc::new(AtomicUsize::new(0));
    let rt = RankingRuntime::new(
        Some(Box::new(Mock {
            mode: Mode::Reverse,
            calls: calls.clone(),
        })),
        limits(),
    );
    for safety in [
        InputSafety::Unknown,
        InputSafety::Sensitive,
        InputSafety::Private,
    ] {
        let req =
            RankingRequest::new("nihao", safety, Some("do not retain"), candidates()).unwrap();
        assert_eq!(req.previous(), None);
        assert_eq!(req.input(), "");
        assert_eq!(rt.rank(&req).fallback, Some(Fallback::Privacy));
    }
    assert_eq!(calls.load(Ordering::Relaxed), 0);
}
#[test]
fn requests_have_unique_ids_and_debug_hides_all_user_text() {
    let a = request();
    let b = request();
    assert_ne!(a.id(), b.id());
    let req = RankingRequest::new(
        "privatetext",
        InputSafety::NormalText,
        Some("secret context"),
        candidates(),
    )
    .unwrap();
    let dump = format!("{req:?} {:?}", req.candidates());
    for secret in ["privatetext", "secret context", "你好", "拟好"] {
        assert!(!dump.contains(secret));
    }
}
#[test]
fn invalid_shapes_are_rejected_before_model_admission() {
    for input in ["", "ABC", "hello@example.com", "中文"] {
        assert_eq!(
            RankingRequest::new(input, InputSafety::NormalText, None, candidates()).unwrap_err(),
            RequestError::InvalidInput
        );
    }
    let mut duplicate = candidates();
    duplicate[1].native_index = Some(17);
    assert_eq!(
        RankingRequest::new("nihao", InputSafety::NormalText, None, duplicate).unwrap_err(),
        RequestError::InvalidCandidates
    );
    let mut bad_span = candidates();
    bad_span[1].span = Some(InputSpan { start: 0, end: 6 });
    assert!(RankingRequest::new("nihao", InputSafety::NormalText, None, bad_span).is_err());
    assert!(RankingRequest::new(
        "nihao",
        InputSafety::NormalText,
        Some(&"x".repeat(MAX_CONTEXT_BYTES + 1)),
        candidates()
    )
    .is_err());
    assert!(RankingRequest::new(
        "nihao",
        InputSafety::NormalText,
        None,
        vec![candidates()[2].clone(); MAX_CANDIDATES + 1]
    )
    .is_err());
}

struct Blocked {
    started: mpsc::Sender<()>,
    release: mpsc::Receiver<()>,
}
impl CandidateRanker for Blocked {
    fn resident_bytes(&self) -> u64 {
        1
    }
    fn rank(&mut self, _: &RankingRequest) -> Result<RankingResponse, ModelError> {
        let _ = self.started.send(());
        let _ = self.release.recv();
        Err(ModelError::Unavailable)
    }
}
#[test]
fn timeout_drops_late_results_and_does_not_queue_more_work() {
    let (start_tx, start_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let rt = RankingRuntime::new(
        Some(Box::new(Blocked {
            started: start_tx,
            release: release_rx,
        })),
        InferenceLimits {
            timeout: Duration::from_millis(10),
            ..limits()
        },
    );
    let req = request();
    let outcome = rt.rank(&req);
    assert_eq!(outcome.fallback, Some(Fallback::Timeout));
    assert_eq!(outcome.candidates, req.candidates());
    start_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(rt.rank(&request()).fallback, Some(Fallback::Busy));
    release_tx.send(()).unwrap();
    drop(rt); // must not join the worker on the input thread
}
#[test]
fn oversized_model_is_not_admitted() {
    let rt = RankingRuntime::new(
        Some(Box::new(Mock {
            mode: Mode::Reverse,
            calls: Arc::new(AtomicUsize::new(0)),
        })),
        InferenceLimits {
            max_model_bytes: 1,
            ..limits()
        },
    );
    assert_eq!(rt.rank(&request()).fallback, Some(Fallback::ResourceLimit));
}
#[test]
fn proposals_cannot_reuse_native_identity_or_escape_composition_bounds() {
    let req = request();
    let mut p = TextProposal {
        request: req.id(),
        kind: ProposalKind::Correction,
        text: "nihao".into(),
        span: Some(InputSpan { start: 0, end: 5 }),
        confidence: 0.95,
    };
    assert!(req.accepts_proposal(&p, 0.5));
    p.span = Some(InputSpan { start: 0, end: 6 });
    assert!(!req.accepts_proposal(&p, 0.5));
    p.kind = ProposalKind::Association;
    p.span = None;
    assert!(req.accepts_proposal(&p, 0.5));
    p.request += 1;
    assert!(!req.accepts_proposal(&p, 0.5));
    p.request = req.id();
    p.confidence = f32::INFINITY;
    assert!(!req.accepts_proposal(&p, 0.5));
    assert!(!format!("{p:?}").contains("nihao"));
}
