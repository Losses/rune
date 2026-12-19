//! The semantic prior: soft hints about a song that a model
//! outside the analyzer may give, and that the analysis fuses with its own evidence. Nothing here
//! knows how a hint was made: the crate has no model.
//!
//! A hint is *rejected*, never clamped: a value or a confidence outside its range, a non-finite
//! number or a confidence under `Params::prior_min_conf` makes that field `None`. A prior whose
//! fields are all rejected (or that holds only fields no stage reads) is the same as no prior:
//! the analysis takes the very code path it takes for `None`, so the result is bit for bit the
//! pure signal analysis.

use serde::{Deserialize, Serialize};

use crate::operators::KeyEstimate;
use crate::params::Params;

/// A hint and how sure the source is of it, 0 to 1.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct PriorValue {
    pub value: f64,
    pub confidence: f64,
}

impl PriorValue {
    /// `(value, confidence)` of a probability hint: both between 0 and 1 and finite, the
    /// confidence at least `min_conf`. Otherwise `None` (nothing is clamped).
    pub fn sanitized_prob(&self, min_conf: f64) -> Option<(f64, f64)> {
        let (v, c) = (self.value, self.confidence);
        if !v.is_finite()
            || !c.is_finite()
            || !(0.0..=1.0).contains(&v)
            || !(0.0..=1.0).contains(&c)
            || c < min_conf
        {
            return None;
        }
        Some((v, c))
    }

    /// `(bpm, confidence)` of a tempo hint: the tempo in `[min_bpm, max_bpm]`, the confidence as
    /// for [`PriorValue::sanitized_prob`].
    pub fn sanitized_bpm(&self, min_conf: f64, min_bpm: f64, max_bpm: f64) -> Option<(f64, f64)> {
        let (v, c) = (self.value, self.confidence);
        if !v.is_finite()
            || !c.is_finite()
            || !(min_bpm..=max_bpm).contains(&v)
            || !(0.0..=1.0).contains(&c)
            || c < min_conf
        {
            return None;
        }
        Some((v, c))
    }
}

/// `key` when it is a key: a tonic under 12 and a finite confidence of at least `min_conf` (and
/// at most 1).
pub fn sanitized_key(key: &KeyEstimate, min_conf: f64) -> Option<KeyEstimate> {
    let c = key.confidence;
    if key.tonic >= 12 || !c.is_finite() || !(0.0..=1.0).contains(&c) || c < min_conf {
        return None;
    }
    Some(*key)
}

/// What a model says about a song, all of it optional.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SemanticPrior {
    /// The probability that the song has drums.
    pub drum_presence: Option<PriorValue>,
    /// The probability that the song is acoustic solo (one instrument, no kit).
    pub acoustic_solo: Option<PriorValue>,
    /// The probability that the song is instrumental.
    pub instrumental: Option<PriorValue>,
    /// A tempo (bpm) the song is likely near, from something other than the song's own chart.
    pub tempo_hint_bpm: Option<PriorValue>,
    /// The probability that the song has no beat.
    pub beatless_hint: Option<PriorValue>,
    /// The probability that the meter is odd.
    pub odd_meter_hint: Option<PriorValue>,
    /// The key, from something other than the song's own chart.
    pub key_hint: Option<KeyEstimate>,
}

/// A [`SemanticPrior`] after rejecting every field out of range: `(value, confidence)` pairs.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SanitizedPrior {
    pub drum_presence: Option<(f64, f64)>,
    pub acoustic_solo: Option<(f64, f64)>,
    pub instrumental: Option<(f64, f64)>,
    pub tempo_hint_bpm: Option<(f64, f64)>,
    pub beatless_hint: Option<(f64, f64)>,
    pub odd_meter_hint: Option<(f64, f64)>,
    pub key_hint: Option<KeyEstimate>,
}

impl SemanticPrior {
    /// Every field checked against `p`'s limits; a field that fails is `None`.
    pub fn sanitize(&self, p: &Params) -> SanitizedPrior {
        let prob = |v: &Option<PriorValue>| v.and_then(|v| v.sanitized_prob(p.prior_min_conf));
        SanitizedPrior {
            drum_presence: prob(&self.drum_presence),
            acoustic_solo: prob(&self.acoustic_solo),
            instrumental: prob(&self.instrumental),
            tempo_hint_bpm: self
                .tempo_hint_bpm
                .and_then(|v| v.sanitized_bpm(p.prior_min_conf, p.min_bpm, p.max_bpm)),
            beatless_hint: prob(&self.beatless_hint),
            odd_meter_hint: prob(&self.odd_meter_hint),
            key_hint: self
                .key_hint
                .and_then(|k| sanitized_key(&k, p.prior_min_conf)),
        }
    }
}

impl SanitizedPrior {
    /// Whether every field was rejected or empty.
    pub fn is_empty(&self) -> bool {
        *self == SanitizedPrior::default()
    }

    /// The semantic drum probability `p_sem` and its confidence, 0 to 1, from the heads that
    /// have a weight (`prior_w_*`): each head's evidence of drums is its value (weight above 0) or
    /// one minus it (weight under 0), averaged with the weights' magnitudes. Monotone: more
    /// presence never lowers `p_sem`, more solo never raises it. `None` with no head to read.
    pub fn drum_evidence(&self, p: &Params) -> Option<(f64, f64)> {
        let heads = [
            (self.drum_presence, p.prior_w_drum_presence),
            (self.acoustic_solo, p.prior_w_acoustic_solo),
            (self.instrumental, p.prior_w_instrumental),
        ];
        let (mut norm, mut sem, mut conf) = (0.0, 0.0, 0.0);
        for (head, w) in heads {
            let Some((v, c)) = head else { continue };
            if w == 0.0 {
                continue;
            }
            let e = if w > 0.0 { v } else { 1.0 - v };
            norm += w.abs();
            sem += w.abs() * e;
            conf += w.abs() * c;
        }
        (norm > 0.0).then(|| ((sem / norm).clamp(0.0, 1.0), (conf / norm).clamp(0.0, 1.0)))
    }

    /// The prior the analysis reads, or `None` when nothing in it is read by any stage: then the
    /// analysis must take the same path as with no prior at all.
    pub fn effective(self, p: &Params) -> Option<SanitizedPrior> {
        let reads = self.drum_evidence(p).is_some()
            || self.tempo_hint_bpm.is_some()
            || self.beatless_hint.is_some();
        reads.then_some(self)
    }

    /// The weight, 0 to 1, that the beat-driven visuals keep: 1 minus the beatless attenuation
    /// times the confidence times the hint; 1 with no hint.
    pub fn beat_visual_weight(&self, p: &Params) -> f64 {
        match self.beatless_hint {
            Some((hint, conf)) => (1.0 - p.prior_beatless_atten * conf * hint).clamp(0.0, 1.0),
            None => 1.0,
        }
    }
}

/// [`SemanticPrior::sanitize`] then [`SanitizedPrior::effective`]: what the analysis reads.
pub fn effective(prior: Option<&SemanticPrior>, p: &Params) -> Option<SanitizedPrior> {
    prior.and_then(|pr| pr.sanitize(p).effective(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(value: f64, confidence: f64) -> Option<PriorValue> {
        Some(PriorValue { value, confidence })
    }

    #[test]
    fn out_of_range_is_rejected_not_clamped() {
        let p = Params::default();
        let bad = [
            (-1.0, 0.9),
            (1.5, 0.9),
            (0.5, -0.1),
            (0.5, 2.0),
            (f64::NAN, 0.9),
            (0.5, f64::NAN),
            (f64::INFINITY, 0.9),
            (0.5, f64::INFINITY),
            (0.5, p.prior_min_conf - 0.01),
        ];
        for (value, confidence) in bad {
            let pv = PriorValue { value, confidence };
            assert_eq!(pv.sanitized_prob(p.prior_min_conf), None, "{pv:?}");
        }
        let ok = PriorValue {
            value: 0.0,
            confidence: p.prior_min_conf,
        };
        assert_eq!(
            ok.sanitized_prob(p.prior_min_conf),
            Some((0.0, p.prior_min_conf))
        );
        let one = PriorValue {
            value: 1.0,
            confidence: 1.0,
        };
        assert_eq!(one.sanitized_prob(p.prior_min_conf), Some((1.0, 1.0)));
    }

    #[test]
    fn a_tempo_hint_has_to_be_in_the_tempo_range() {
        let p = Params::default();
        let f = |b: f64| {
            PriorValue {
                value: b,
                confidence: 1.0,
            }
            .sanitized_bpm(p.prior_min_conf, p.min_bpm, p.max_bpm)
        };
        assert!(f(p.min_bpm).is_some() && f(p.max_bpm).is_some());
        assert!(f(p.min_bpm - 0.01).is_none() && f(p.max_bpm + 0.01).is_none());
        assert!(f(f64::NAN).is_none() && f(f64::INFINITY).is_none() && f(0.0).is_none());
    }

    #[test]
    fn a_key_hint_needs_a_tonic_under_12() {
        let key = |tonic, confidence| KeyEstimate {
            tonic,
            is_minor: false,
            confidence,
            from_prior: true,
        };
        assert!(sanitized_key(&key(11, 0.9), 0.5).is_some());
        assert!(sanitized_key(&key(12, 0.9), 0.5).is_none());
        assert!(sanitized_key(&key(3, f64::NAN), 0.5).is_none());
        assert!(sanitized_key(&key(3, 1.1), 0.5).is_none());
        assert!(sanitized_key(&key(3, 0.4), 0.5).is_none());
    }

    #[test]
    fn an_all_rejected_prior_is_the_empty_one() {
        let p = Params::default();
        let bad = SemanticPrior {
            drum_presence: v(-1.0, 0.9),
            acoustic_solo: v(0.5, 2.0),
            instrumental: v(f64::NAN, 1.0),
            tempo_hint_bpm: v(10_000.0, 1.0),
            beatless_hint: v(0.5, -0.1),
            odd_meter_hint: v(1.5, 1.0),
            key_hint: Some(KeyEstimate {
                tonic: 40,
                is_minor: true,
                confidence: 1.0,
                from_prior: true,
            }),
        };
        assert!(bad.sanitize(&p).is_empty());
        assert!(effective(Some(&bad), &p).is_none());
        assert!(effective(Some(&SemanticPrior::default()), &p).is_none());
        assert!(effective(None, &p).is_none());
    }

    #[test]
    fn a_prior_no_stage_reads_is_no_prior() {
        let p = Params::default();
        let only = SemanticPrior {
            odd_meter_hint: v(0.9, 0.9),
            key_hint: Some(KeyEstimate {
                tonic: 2,
                is_minor: true,
                confidence: 0.9,
                from_prior: true,
            }),
            // The instrumental head has no weight by default.
            instrumental: v(0.9, 0.9),
            ..SemanticPrior::default()
        };
        assert!(!only.sanitize(&p).is_empty());
        assert!(effective(Some(&only), &p).is_none());
    }

    #[test]
    fn a_mixed_prior_keeps_the_valid_fields_only() {
        let p = Params::default();
        let mixed = SemanticPrior {
            drum_presence: v(0.1, 0.9),
            acoustic_solo: v(5.0, 0.9),
            ..SemanticPrior::default()
        };
        let s = mixed.sanitize(&p);
        assert_eq!(s.drum_presence, Some((0.1, 0.9)));
        assert_eq!(s.acoustic_solo, None);
        assert!(effective(Some(&mixed), &p).is_some());
    }

    #[test]
    fn drum_evidence_is_monotone_in_each_head() {
        let p = Params::default();
        let ev = |d: f64, s: f64| {
            SanitizedPrior {
                drum_presence: Some((d, 0.9)),
                acoustic_solo: Some((s, 0.9)),
                ..Default::default()
            }
            .drum_evidence(&p)
            .unwrap()
            .0
        };
        let grid = [0.0, 0.25, 0.5, 0.75, 1.0];
        for &s in &grid {
            for w in grid.windows(2) {
                assert!(ev(w[1], s) >= ev(w[0], s));
            }
        }
        for &d in &grid {
            for w in grid.windows(2) {
                assert!(ev(d, w[1]) <= ev(d, w[0]));
            }
        }
        assert_eq!(ev(1.0, 0.0), 1.0);
        assert_eq!(ev(0.0, 1.0), 0.0);
    }

    #[test]
    fn the_beat_visual_weight_goes_down_with_the_hint() {
        let p = Params::default();
        let w = |h: f64| {
            SanitizedPrior {
                beatless_hint: Some((h, 1.0)),
                ..Default::default()
            }
            .beat_visual_weight(&p)
        };
        assert_eq!(SanitizedPrior::default().beat_visual_weight(&p), 1.0);
        assert_eq!(w(0.0), 1.0);
        let mut prev = 1.0;
        for i in 1..=10 {
            let x = w(i as f64 / 10.0);
            assert!(x <= prev && (0.0..=1.0).contains(&x));
            prev = x;
        }
        assert!(prev < 1.0);
    }
}
