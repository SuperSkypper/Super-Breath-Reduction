#[allow(dead_code)]
#[path = "../../src/breath.rs"]
mod breath;
mod realtime;

use nih_plug::prelude::*;
use realtime::Realtime;
use std::{num::NonZeroU32, sync::Arc};

type Result<T> = std::io::Result<T>;

struct SuperBreathReduction {
    params: Arc<Controls>,
    engine: Realtime,
}

#[derive(Params)]
struct Controls {
    #[id = "reduction"]
    reduction: FloatParam,
}

impl Default for SuperBreathReduction {
    fn default() -> Self {
        Self {
            params: Arc::new(Controls {
                reduction: FloatParam::new(
                    "Gain",
                    -30.0,
                    FloatRange::Linear { min: -48.0, max: 0.0 },
                )
                .with_unit(" dB")
                .with_step_size(1.0)
                .with_smoother(SmoothingStyle::Linear(20.0)),
            }),
            engine: Realtime::new(48000),
        }
    }
}

impl Plugin for SuperBreathReduction {
    const NAME: &'static str = "Super Breath Reduction";
    const VENDOR: &'static str = "SuperSkypper";
    const URL: &'static str = "";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(2),
            main_output_channels: NonZeroU32::new(2),
            ..AudioIOLayout::const_default()
        },
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(1),
            main_output_channels: NonZeroU32::new(1),
            ..AudioIOLayout::const_default()
        },
    ];

    const SAMPLE_ACCURATE_AUTOMATION: bool = true;

    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn initialize(
        &mut self,
        _: &AudioIOLayout,
        config: &BufferConfig,
        context: &mut impl InitContext<Self>,
    ) -> bool {
        let rate = config.sample_rate as usize;
        if !(16000..=384000).contains(&rate) || rate % 50 != 0 {
            return false;
        }
        self.engine = Realtime::new(rate);
        context.set_latency_samples(self.engine.latency() as u32);
        true
    }

    fn reset(&mut self) {
        self.engine.reset();
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        _: &mut AuxiliaryBuffers,
        _: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        let channels = buffer.channels();
        for mut samples in buffer.iter_samples() {
            let mut stereo = [0.0; 2];
            for (channel, sample) in samples.iter_mut().enumerate() {
                stereo[channel] = *sample;
            }
            let gain = util::db_to_gain(self.params.reduction.smoothed.next());
            let output = self.engine.tick(stereo, channels, gain);
            for (sample, value) in samples.iter_mut().zip(output) {
                *sample = value;
            }
        }
        ProcessStatus::Tail(self.engine.latency() as u32)
    }
}

impl Vst3Plugin for SuperBreathReduction {
    const VST3_CLASS_ID: [u8; 16] = *b"SuperBreathRed01";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] =
        &[Vst3SubCategory::Fx, Vst3SubCategory::Dynamics];
}

nih_export_vst3!(SuperBreathReduction);
