use crate::breath::{self, Detector, Features, FRAME_SAMPLES};
use std::collections::VecDeque;

// The detector needs up to 800 ms for a candidate and 1.2 s of speech context.
// Analyze 500 ms of possible onsets at a time, with 2 s on either side.
const CONTEXT: usize = 100;
const HOP: usize = 25;
const WINDOW: usize = 2 * CONTEXT + HOP;
const LOOKAHEAD: usize = CONTEXT + HOP;
const ANALYSIS_RATE: usize = 16000;

pub struct Realtime {
    rate: usize,
    frame_size: usize,
    delay: Vec<[f32; 2]>,
    seen: usize,
    phase: usize,
    sum: f64,
    pcm: [f32; FRAME_SAMPLES],
    pcm_len: usize,
    history: VecDeque<Features>,
    detector: Detector,
    ranges: VecDeque<(usize, usize)>,
}

impl Realtime {
    pub fn new(rate: usize) -> Self {
        let frame_size = rate / 50;
        Self {
            rate,
            frame_size,
            delay: vec![[0.0; 2]; frame_size * LOOKAHEAD],
            seen: 0,
            phase: 0,
            sum: 0.0,
            pcm: [0.0; FRAME_SAMPLES],
            pcm_len: 0,
            history: VecDeque::from(vec![Features::SILENCE; CONTEXT]),
            detector: Detector::with_capacity(WINDOW),
            ranges: VecDeque::with_capacity(LOOKAHEAD),
        }
        .with_history_capacity()
    }

    fn with_history_capacity(mut self) -> Self {
        self.history.reserve(WINDOW - CONTEXT);
        self
    }

    pub fn latency(&self) -> usize {
        self.delay.len()
    }

    pub fn reset(&mut self) {
        self.delay.fill([0.0; 2]);
        self.seen = 0;
        self.phase = 0;
        self.sum = 0.0;
        self.pcm_len = 0;
        self.history.clear();
        self.history.resize(CONTEXT, Features::SILENCE);
        self.ranges.clear();
    }

    pub fn tick(&mut self, input: [f32; 2], channels: usize, target_gain: f32) -> [f32; 2] {
        let latency = self.latency();
        let slot = self.seen % latency;
        let mut output = std::mem::replace(&mut self.delay[slot], input);

        if let Some(sample) = self.seen.checked_sub(latency) {
            while self.ranges.front().is_some_and(|range| sample >= range.1) {
                self.ranges.pop_front();
            }
            if let Some(&(start, end)) = self.ranges.front() {
                if sample >= start {
                    let gain = breath::ramp_gain(
                        (sample - start) as u64, (end - start) as u64, self.rate as u64, target_gain,
                    );
                    output = output.map(|value| value * gain);
                }
            }
        }

        self.seen += 1;
        let mono = if channels == 1 { input[0] } else { input[0] * 0.5 + input[1] * 0.5 };
        self.resample(if mono.is_finite() { mono } else { 0.0 });
        output
    }

    fn resample(&mut self, mono: f32) {
        // Box-average the exact source interval for each 16 kHz sample.
        let first = ANALYSIS_RATE.min(self.rate - self.phase);
        self.sum += f64::from(mono) * first as f64;
        self.phase += first;
        if self.phase != self.rate {
            return;
        }
        self.pcm[self.pcm_len] = (self.sum / self.rate as f64) as f32;
        self.pcm_len += 1;
        self.phase = ANALYSIS_RATE - first;
        self.sum = f64::from(mono) * self.phase as f64;
        if self.pcm_len == FRAME_SAMPLES {
            self.pcm_len = 0;
            self.history.push_back(breath::features(&self.pcm));
            if self.history.len() == WINDOW {
                self.schedule();
                self.history.drain(..HOP);
            }
        }
    }

    fn schedule(&mut self) {
        let first_output_frame = self.seen / self.frame_size - LOOKAHEAD;
        self.detector.scan(self.history.make_contiguous(), |start, end| {
            if (CONTEXT..CONTEXT + HOP).contains(&start) {
                let first = (first_output_frame + start - CONTEXT) * self.frame_size;
                let last = (first_output_frame + end - CONTEXT) * self.frame_size;
                if !self.ranges.back().is_some_and(|range| first < range.1) {
                    self.ranges.push_back((first, last));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_reset_and_tail_at_rate_limits() {
        for rate in [16_000, 384_000] {
            let mut engine = Realtime::new(rate);
            engine.tick([0.75, 0.0], 1, 1.0);
            engine.reset();
            assert_eq!(engine.tick([0.25, 0.0], 1, 1.0), [0.0; 2]);
            for _ in 1..engine.latency() {
                assert_eq!(engine.tick([0.0; 2], 1, 1.0), [0.0; 2]);
            }
            assert_eq!(engine.tick([0.0; 2], 1, 1.0), [0.25, 0.0]);
        }
    }

    #[test]
    fn attenuates_a_breath_and_preserves_stereo_speech_after_latency() {
        for rate in [44100, 48000, 96000] {
            let mut effect = Realtime::new(rate);
            assert_eq!(effect.latency(), rate * 5 / 2);
            let gain = 10_f32.powf(-30.0 / 20.0);
            let mut seed = 0x7358_41ab_u32;
            let mut noise = 0.0;
            let mut dry = Vec::new();
            let mut wet = Vec::new();
            for index in 0..rate * 5 {
                let t = index as f64 / rate as f64;
                if index % (rate / 16000).max(1) == 0 {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let random = f64::from(seed >> 8) / 8_388_608.0 - 1.0;
                    noise = 0.55 * noise + 0.45 * random;
                }
                let value = if (1.0..1.5).contains(&t) || (2.2..2.8).contains(&t) {
                    0.15 * (t * 165.0 * std::f64::consts::TAU).sin()
                        + 0.04 * (t * 330.0 * std::f64::consts::TAU).sin()
                } else if (1.65..2.0).contains(&t) { 0.045 * noise } else { 0.0 } as f32;
                let input = [value, value * 0.5];
                dry.push(input);
                wet.push(effect.tick(input, 2, gain));
            }
            for _ in 0..effect.latency() {
                wet.push(effect.tick([0.0; 2], 2, gain));
            }
            assert!(wet[..effect.latency()].iter().all(|frame| *frame == [0.0; 2]));
            let aligned = &wet[effect.latency()..];
            assert_eq!(aligned[..rate * 8 / 5], dry[..rate * 8 / 5]);
            assert_eq!(aligned[rate * 21 / 10..], dry[rate * 21 / 10..]);
            let center = rate * 18 / 10;
            assert!(dry[center][0].abs() > 0.00001);
            for channel in 0..2 {
                let ratio = aligned[center][channel] / dry[center][channel];
                assert!((ratio - gain).abs() < 0.00001, "rate={rate}, ratio={ratio}");
            }
            effect.reset();
            assert_eq!(effect.tick([1.0, -1.0], 2, gain), [0.0; 2]);
        }
    }
}
