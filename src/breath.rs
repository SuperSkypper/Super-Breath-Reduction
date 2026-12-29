use crate::Result;

use serde::{Deserialize, Serialize};
use std::io::Read;


pub(crate) const FRAME_SAMPLES: usize = 320;
const FRAME_MS: u64 = 20;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Hash, Eq, PartialEq)]
pub struct Mark {
    pub start_ms: u64,
    pub end_ms: u64,
    pub accepted: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, Hash, Eq, PartialEq)]
pub struct BreathFx {


    pub reduction_db: u8,
    pub marks: Vec<Mark>,
}

impl Default for BreathFx {
    fn default() -> Self {
        Self { reduction_db: 30, marks: Vec::new() }
    }
}



#[derive(Clone, Copy)]
pub(crate) struct Features {
    db: f64,
    zero_crossing: f64,
    band_ratio: f64,
    periodicity: f64,
}

impl Features {
    pub(crate) const SILENCE: Self =
        Self { db: -120.0, zero_crossing: 0.0, band_ratio: 0.0, periodicity: 0.0 };
}

pub(crate) fn features(frame: &[f32; FRAME_SAMPLES]) -> Features {
    let mut slow = 0.;
    let mut lowpass = 0.;
    let mut previous = 0.;
    let mut square = 0.;
    let mut band_square = 0.;
    let mut crossings = 0;
    for &raw in frame {
        let sample = f64::from(raw);
        slow += 0.09 * (sample - slow);
        let highpass = sample - slow;
        lowpass += 0.6 * (highpass - lowpass);
        square += highpass * highpass;
        band_square += lowpass * lowpass;
        if (previous < 0. && highpass >= 0.) || (previous >= 0. && highpass < 0.) {
            crossings += 1;
        }
        previous = highpass;
    }
    let db = 10. * (square / FRAME_SAMPLES as f64).max(1e-12).log10();
    let mut periodicity: f64 = 0.;
    if db > -79. {
        // Downsample by two for the pitch check. The range covers roughly 80–400 Hz.
        let mut decimated = [0_f64; FRAME_SAMPLES / 2];
        let mut slow = 0.;
        for (output, pair) in decimated.iter_mut().zip(frame.chunks_exact(2)) {
            let value = f64::from((pair[0] + pair[1]) * 0.5);
            slow += 0.08 * (value - slow);
            *output = value - slow;
        }
        for lag in (20..=100).step_by(2) {
            let mut cross = 0.;
            let mut left = 0.;
            let mut right = 0.;
            for (&a, &b) in decimated.iter().zip(&decimated[lag..]) {
                cross += a * b;
                left += a * a;
                right += b * b;
            }
            if left * right > 1e-16 {
                periodicity = periodicity.max(cross / (left * right).sqrt());
            }
        }
    }
    Features { db, zero_crossing: crossings as f64 / FRAME_SAMPLES as f64,
        band_ratio: band_square / square.max(1e-12), periodicity }
}

pub(crate) struct Detector {
    distribution: Vec<f64>,
    vocal: Vec<bool>,
    candidates: Vec<bool>,
}

impl Detector {
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            distribution: Vec::with_capacity(capacity),
            vocal: Vec::with_capacity(capacity),
            candidates: Vec::with_capacity(capacity),
        }
    }

    pub(crate) fn scan(&mut self, features: &[Features], mut mark: impl FnMut(usize, usize)) {
        if features.len() < 18 { return; }
        self.distribution.clear();
        self.distribution.extend(features.iter().map(|frame| frame.db));
        let floor_index = features.len() / 5;
        let (_, floor, _) = self.distribution.select_nth_unstable_by(floor_index, f64::total_cmp);
        let threshold = (*floor + 6.).clamp(-76., -39.);
        self.vocal.clear();
        self.vocal.extend(features.iter().map(|frame| {
            frame.periodicity >= 0.63 && frame.db >= (threshold + 7.).max(-52.)
        }));
        self.candidates.clear();
        self.candidates.extend(features.iter().map(|frame| {
            frame.db >= threshold && frame.periodicity < 0.49
                && (0.075..=0.47).contains(&frame.zero_crossing) && frame.band_ratio >= 0.28
        }));

        let mut index = 0;
        while index < features.len() {
            if !self.candidates[index] { index += 1; continue; }
            let first = index;
            let mut last = index;
            index += 1;
            while index < features.len() && !self.vocal[index] && index - last <= 2 {
                if self.candidates[index] { last = index; }
                index += 1;
            }
            let length = last - first + 1;
            if !(7..=40).contains(&length) { continue; }
            let previous = &self.vocal[first.saturating_sub(60)..first];
            let following = &self.vocal[last + 1..(last + 61).min(features.len())];
            // Reject sounds abutting pitch or isolated far away from spoken phrases.
            if previous.iter().rev().take(2).any(|active| *active)
                || following.iter().take(2).any(|active| *active) {
                continue;
            }
            let voice_total = previous.iter().filter(|value| **value).count()
                + following.iter().filter(|value| **value).count();
            if voice_total < 6 { continue; }
            let voiced_max = (first.saturating_sub(60)..(last + 61).min(features.len()))
                .filter(|&i| self.vocal[i]).map(|i| features[i].db).fold(-120., f64::max);
            let average = features[first..=last].iter().map(|feature| feature.db).sum::<f64>() / length as f64;
            let peak = features[first..=last].iter().map(|feature| feature.db).fold(-120., f64::max);
            if voiced_max - average < 6. || peak - average > 12. { continue; }
            mark(first, last + 1);
        }
    }
}

fn detect(features: &[Features], start_ms: u64) -> Vec<Mark> {
    let mut output = Vec::new();
    Detector::with_capacity(features.len()).scan(features, |first, end| {
        output.push(Mark {
            start_ms: start_ms + first as u64 * FRAME_MS,
            end_ms: start_ms + end as u64 * FRAME_MS,
            accepted: true,
        });
    });
    output
}

pub fn analyze(mut pcm: impl Read, start_ms: u64) -> Result<Vec<Mark>> {
    let mut frames = Vec::new();
    let mut bytes = [0; FRAME_SAMPLES * 4];
    loop {
        let mut count = 0;
        while count < bytes.len() {
            let n = pcm.read(&mut bytes[count..])?;
            if n == 0 { break; }
            count += n;
        }
        if count != bytes.len() { break; }
        let mut frame = [0.; FRAME_SAMPLES];
        for (sample, data) in frame.iter_mut().zip(bytes.chunks_exact(4)) {
            let value = f32::from_le_bytes([data[0], data[1], data[2], data[3]]);
            *sample = if value.is_finite() { value } else { 0. };
        }
        frames.push(features(&frame));
    }
    Ok(detect(&frames, start_ms))
}

pub struct Envelope {
    ranges: Vec<(u64, u64)>,
    current: usize,
    rate: u64,
    gain: f32,
}

impl Envelope {
    pub fn new(settings: &BreathFx, rate: u64) -> Self {
        let gain = 10_f32.powf(-f32::from(settings.reduction_db.clamp(6, 48)) / 20.);
        let mut ranges: Vec<_> = settings.marks.iter().filter(|mark| mark.accepted && mark.end_ms > mark.start_ms)
            .map(|mark| (mark.start_ms.saturating_mul(rate) / 1000, mark.end_ms.saturating_mul(rate) / 1000))
            .filter(|(start, end)| end > start).collect();
        ranges.sort_unstable();
        let mut merged: Vec<(u64, u64)> = Vec::new();
        for (start, end) in ranges {
            match merged.last_mut() {
                Some(last) if start <= last.1 => last.1 = last.1.max(end),
                _ => merged.push((start, end)),
            }
        }
        Self { ranges: merged, current: 0, rate, gain }
    }

    pub fn gain_at(&mut self, frame: u64) -> f32 {
        while self.ranges.get(self.current).is_some_and(|range| frame >= range.1) {
            self.current += 1;
        }
        let Some(&(start, end)) = self.ranges.get(self.current) else { return 1.; };
        if frame < start { return 1.; }
        ramp_gain(frame - start, end - start, self.rate, self.gain)
    }
}

pub(crate) fn ramp_gain(offset: u64, length: u64, rate: u64, gain: f32) -> f32 {
    let fade = (rate * 15 / 1000).min(length / 3).max(1);
    let phase = ((offset.min(length - offset)) as f32 / fade as f32).min(1.);
    let mix = 0.5 - 0.5 * (std::f32::consts::PI * phase).cos();
    1. - (1. - gain) * mix
}