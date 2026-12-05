//! Multi-feature candidate reranker combining Rime rank, lexicon prior, pinyin
//! match quality, syllable completeness, edit confidence, contextual LM probability,
//! bigram PMI, domain relevance, mixed-EN confidence, and local personalization.

use crate::model::RerankerModel;

pub const NUM_FEATURES: usize = 12;

/// Origin of a scored candidate, preserving native Rime selection indices cleanly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandidateOrigin {
    NativeRime(usize),
    MixedEnZh,
    ProtectedEntity,
    PinyinCorrected,
    DomainOrJianpin,
    ManualUser,
}

/// Candidate item entering the multi-feature reranker.
#[derive(Clone, Debug)]
pub struct RankableCandidate {
    pub text: String,
    pub origin: CandidateOrigin,
    /// Zero-based rank from Rime (or `None` for synthesized/extended candidates).
    pub rime_rank: Option<usize>,
    /// General corpus / lexicon log-frequency prior.
    pub lexicon_prior: f32,
    /// Exact full-pinyin match indicator (1.0 exact, 0.5 partial/jianpin, 0.0 other).
    pub pinyin_match: f32,
    /// Syllable completeness ratio `[0.0, 1.0]`.
    pub completeness: f32,
    /// Contextual neural LM average log-prob per char (0.0 if unavailable or no context).
    pub context_lm_score: f32,
    /// Word-level bigram / collocation PMI score with preceding context.
    pub bigram_score: f32,
    /// Domain relevance boost (only positive when short-term context matches domain).
    pub domain_boost: f32,
    /// Decayed personalized learning score (0.0 in privacy/sensitive mode).
    pub personal_score: f32,
    /// Recency bonus (0.0 in privacy/sensitive mode).
    pub recency_score: f32,
    /// Correction confidence (1.0 for uncorrected input, `< 1.0` for typo/fuzzy corrections).
    pub correction_confidence: f32,
    /// Mixed Chinese-English / protected entity confidence (`0.0` for normal Chinese).
    pub mixed_confidence: f32,
    /// Phrase length quality feature.
    pub length_feature: f32,
}

impl RankableCandidate {
    pub fn to_features(&self) -> [f32; NUM_FEATURES] {
        let rime_rr = match self.rime_rank {
            Some(r) => 1.0 / (1.0 + r as f32),
            None => 0.0,
        };
        [
            rime_rr,
            self.lexicon_prior,
            self.pinyin_match,
            self.completeness,
            self.context_lm_score,
            self.bigram_score,
            self.domain_boost,
            self.personal_score,
            self.recency_score,
            self.correction_confidence,
            self.mixed_confidence,
            self.length_feature,
        ]
    }
}

/// Calibrated linear baseline weights when no trained MLP reranker is loaded.
/// Balances Rime rank, lexicon/jianpin match, contextual LM disambiguation,
/// typo correction confidence, mixed EN-ZH confidence, and personalization.
const DEFAULT_WEIGHTS: [f32; NUM_FEATURES] = [
    2.60, // 0: rime reciprocal rank (strong anchor for native Rime)
    0.22, // 1: lexicon / domain prior
    1.15, // 2: pinyin / jianpin exact match
    0.65, // 3: syllable completeness
    2.85, // 4: neural context LM log-prob (decisive Bayes evidence for homophone disambiguation!)
    0.95, // 5: word bigram / collocation PMI
    0.45, // 6: context-triggered domain boost
    1.80, // 7: local personalized decayed score
    0.50, // 8: recency bonus
    1.25, // 9: correction confidence
    4.80, // 10: mixed EN-ZH / protected entity confidence
    0.15, // 11: phrase length coherence
];

/// Scores and sorts `candidates` in descending order, deduplicating by `text`
/// while preserving `CandidateOrigin::NativeRime(idx)` whenever a candidate exists in Rime.
pub fn rerank_candidates(
    mut candidates: Vec<RankableCandidate>,
    neural_reranker: Option<&RerankerModel>,
    has_context: bool,
) -> Vec<(RankableCandidate, f32)> {
    // Deduplicate while keeping the richest feature set and preserving NativeRime index!
    let mut dedup: Vec<RankableCandidate> = Vec::with_capacity(candidates.len());
    for cand in candidates.drain(..) {
        if let Some(existing) = dedup.iter_mut().find(|e| e.text == cand.text) {
            if matches!(cand.origin, CandidateOrigin::NativeRime(_))
                && !matches!(existing.origin, CandidateOrigin::NativeRime(_))
            {
                existing.origin = cand.origin;
            }
            existing.rime_rank = match (existing.rime_rank, cand.rime_rank) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            existing.lexicon_prior = existing.lexicon_prior.max(cand.lexicon_prior);
            existing.pinyin_match = existing.pinyin_match.max(cand.pinyin_match);
            existing.completeness = existing.completeness.max(cand.completeness);
            if cand.context_lm_score != 0.0 {
                existing.context_lm_score = cand.context_lm_score;
            }
            existing.bigram_score = existing.bigram_score.max(cand.bigram_score);
            existing.domain_boost = existing.domain_boost.max(cand.domain_boost);
            existing.personal_score = existing.personal_score.max(cand.personal_score);
            existing.recency_score = existing.recency_score.max(cand.recency_score);
            existing.correction_confidence = existing
                .correction_confidence
                .max(cand.correction_confidence);
            existing.mixed_confidence = existing.mixed_confidence.max(cand.mixed_confidence);
        } else {
            dedup.push(cand);
        }
    }

    let mut scored: Vec<(RankableCandidate, f32)> = dedup
        .into_iter()
        .map(|cand| {
            let feats = cand.to_features();
            let linear_score = linear_score(&feats, has_context);
            let final_score = if let Some(model) = neural_reranker {
                if model.num_features == NUM_FEATURES {
                    // Residual blend: trained reranker refines calibrated linear baseline safely
                    let m_score = model.score(&feats);
                    if m_score.is_finite() {
                        linear_score + 0.65 * m_score
                    } else {
                        linear_score
                    }
                } else {
                    linear_score
                }
            } else {
                linear_score
            };
            // Manual user dictionary entries always take top priority
            let boosted = match cand.origin {
                CandidateOrigin::ManualUser => final_score + 100.0,
                CandidateOrigin::ProtectedEntity => final_score + 50.0,
                _ => final_score,
            };
            (cand, boosted)
        })
        .collect();

    scored.sort_by(|a, b| b.1.total_cmp(&a.1));
    scored
}

fn linear_score(feats: &[f32; NUM_FEATURES], has_context: bool) -> f32 {
    let mut sum = 0.0f32;
    for i in 0..NUM_FEATURES {
        let w = if !has_context && (i == 4 || i == 5) {
            // Slightly soften context LM weight when there is no preceding sentence context
            DEFAULT_WEIGHTS[i] * 0.25
        } else {
            DEFAULT_WEIGHTS[i]
        };
        sum += w * feats[i];
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_lm_disambiguates_homophone_above_default_rime_rank() {
        let c1 = RankableCandidate {
            text: "时间".into(),
            origin: CandidateOrigin::NativeRime(0),
            rime_rank: Some(0),
            lexicon_prior: 11.0,
            pinyin_match: 1.0,
            completeness: 1.0,
            context_lm_score: -5.2,
            bigram_score: 0.0,
            domain_boost: 0.0,
            personal_score: 0.0,
            recency_score: 0.0,
            correction_confidence: 1.0,
            mixed_confidence: 0.0,
            length_feature: 0.5,
        };
        let c2 = RankableCandidate {
            text: "事件".into(),
            origin: CandidateOrigin::NativeRime(1),
            rime_rank: Some(1),
            lexicon_prior: 10.8,
            pinyin_match: 1.0,
            completeness: 1.0,
            context_lm_score: -1.8, // Strongly preferred after "这次严重的安全"
            bigram_score: 1.2,
            domain_boost: 0.4,
            personal_score: 0.0,
            recency_score: 0.0,
            correction_confidence: 1.0,
            mixed_confidence: 0.0,
            length_feature: 0.5,
        };
        let ranked = rerank_candidates(vec![c1, c2], None, true);
        assert_eq!(ranked[0].0.text, "事件");
        assert_eq!(ranked[0].0.origin, CandidateOrigin::NativeRime(1));
    }
}
