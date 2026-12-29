#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod breath;
mod wave;

use breath::{BreathFx, Mark};
use eframe::egui;
use std::{path::{Path, PathBuf}, process::{Command, Stdio}, sync::mpsc};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn analyze(path: &Path) -> Result<Vec<Mark>> {
    let diagnostics = tempfile::tempfile()?;
    let mut command = Command::new("ffmpeg");
    command.args(["-nostdin", "-v", "error", "-i"]).arg(path)
        .args(["-map", "0:a:0", "-ac", "1", "-ar", "16000", "-f", "f32le", "pipe:1"])
        .stdout(Stdio::piped()).stderr(diagnostics.try_clone()?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut decoder = command.spawn().map_err(|error|
        format!("Could not start FFmpeg. Check that ffmpeg.exe is on PATH. {error}"))?;
    let marks = breath::analyze(decoder.stdout.take().unwrap(), 0);
    let status = decoder.wait()?;
    if !status.success() {
        use std::io::{Read, Seek};
        let mut diagnostics = diagnostics;
        diagnostics.rewind()?;
        let mut stderr = Vec::new();
        diagnostics.take(8192).read_to_end(&mut stderr)?;
        return Err(format!("FFmpeg failed: {}", String::from_utf8_lossy(&stderr)).into());
    }
    marks
}

struct Review {
    path: PathBuf,
    settings: BreathFx,
    pending: Option<mpsc::Receiver<std::result::Result<(Vec<Mark>, [u8; 32]), String>>>,
    reviewed: Option<[u8; 32]>,
    applying: Option<mpsc::Receiver<std::result::Result<u8, String>>>,
    status: String,
}

impl eframe::App for Review {
    fn update(&mut self, context: &egui::Context, _: &mut eframe::Frame) {
        if let Some(result) = self.pending.as_ref().and_then(|pending| pending.try_recv().ok()) {
            self.pending = None;
            match result {
                Ok((marks, fingerprint)) => {
                    self.reviewed = Some(fingerprint);
                    self.status = if marks.is_empty() { "No breaths detected.".into() }
                        else { format!("{} candidate breaths detected.", marks.len()) };
                    self.settings.marks = marks;
                }
                Err(error) => self.status = error,
            }
        }
        if let Some(receiver) = &self.applying {
            if context.input(|i| i.viewport().close_requested()) {
                context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
            let result = receiver.try_iter().last();
            match result {
                Some(Ok(100)) => {
                    self.applying = None;
                    context.send_viewport_cmd(egui::ViewportCommand::Close);
                    return;
                }
                Some(Ok(percent)) => self.status = format!("Applying reduction… {percent}%"),
                Some(Err(error)) => { self.status = error; self.applying = None; }
                None => {}
            }
        }
        egui::CentralPanel::default().show(context, |ui| {
            ui.heading("Super Breath Reduction");
            ui.label(self.path.file_name().unwrap_or_default().to_string_lossy());
            ui.add_space(8.0);
            ui.label(&self.status);
            if self.applying.is_some() { ui.spinner(); return; }
            ui.add(egui::Slider::new(&mut self.settings.reduction_db, 6..=48)
                .text("Reduction").suffix(" dB"));
            ui.horizontal(|ui| {
                for (label, accepted) in [("Select all", true), ("Clear selection", false)] {
                    if ui.add_enabled(!self.settings.marks.is_empty(), egui::Button::new(label)).clicked() {
                        for mark in &mut self.settings.marks {
                            mark.accepted = accepted;
                        }
                    }
                }
            });
            egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                for mark in &mut self.settings.marks {
                    ui.checkbox(&mut mark.accepted, format!("{:.3} – {:.3} s",
                        mark.start_ms as f64 / 1000.0, mark.end_ms as f64 / 1000.0));
                }
            });
            ui.horizontal(|ui| {
                let count = self.settings.marks.iter().filter(|mark| mark.accepted).count();
                if ui.add_enabled(count > 0, egui::Button::new(format!("Apply to clip ({count})"))).clicked() {
                    if let Some(expected) = self.reviewed {
                        let path = self.path.clone();
                        let settings = self.settings.clone();
                        let ctx = context.clone();
                        let (tx, rx) = mpsc::channel();
                        self.applying = Some(rx);
                        self.status = "Checking the reviewed audio…".into();
                        std::thread::spawn(move || {
                            let outcome = wave::apply(&path, &settings, expected, |percent| {
                                let _ = tx.send(Ok(percent));
                                ctx.request_repaint();
                            });
                            let _ = tx.send(outcome.map(|()| 100).map_err(|e| e.to_string()));
                            ctx.request_repaint();
                        });
                    }
                    return;
                }
                if ui.button("Cancel").clicked() {
                    context.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
        });
    }
}

fn main() -> eframe::Result {
    let path = std::env::args_os().nth(1).map(PathBuf::from).unwrap_or_default();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([500.0, 460.0]),
        ..Default::default()
    };
    eframe::run_native("Super Breath Reduction", options, Box::new(move |creation| {
        let mut review = Review {
            path: path.clone(),
            settings: BreathFx::default(),
            pending: None,
            reviewed: None,
            applying: None,
            status: "Launch this tool from a Fairlight clip's External Audio Process menu.".into(),
        };
        if !path.as_os_str().is_empty() {
            review.status = "Analyzing audio…".into();
            let (sender, receiver) = mpsc::channel();
            let context = creation.egui_ctx.clone();
            std::thread::spawn(move || {
                let result = wave::validate(&path).and_then(|()| {
                    let expected = wave::fingerprint(&path)?;
                    let marks = analyze(&path)?;
                    wave::verify(&path, expected)?;
                    Ok((marks, expected))
                });
                let _ = sender.send(result.map_err(|error| error.to_string()));
                context.request_repaint();
            });
            review.pending = Some(receiver);
        }
        Ok(Box::new(review))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_and_reduces_a_breath_without_changing_speech_or_alignment() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("Clip working copy.wav");
        let rate = 48000;
        let mut writer = hound::WavWriter::create(&path, hound::WavSpec {
            channels: 2, sample_rate: rate, bits_per_sample: 24,
            sample_format: hound::SampleFormat::Int,
        }).unwrap();
        let mut seed = 0x7358_41ab_u32;
        let mut noise = 0.0;
        let mut dry = Vec::new();
        for sample in 0..rate * 4 {
            let t = f64::from(sample / 3) / 16000.0;
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let random = f64::from(seed >> 8) / 8_388_608.0 - 1.0;
            noise = 0.55 * noise + 0.45 * random;
            let value = if (1.0..1.5).contains(&t) || (2.2..2.8).contains(&t) {
                0.15 * (t * 165.0 * std::f64::consts::TAU).sin()
                    + 0.04 * (t * 330.0 * std::f64::consts::TAU).sin()
            } else if (1.65..2.0).contains(&t) {
                0.045 * noise
            } else {
                0.0001 * random
            };
            let value = (value * 4_000_000.0) as i32;
            writer.write_sample(value).unwrap();
            writer.write_sample(value * 2).unwrap();
            dry.extend([value, value * 2]);
        }
        writer.finalize().unwrap();

        let marks = analyze(&path).unwrap();
        assert_eq!(marks.len(), 1, "{marks:?}");
        assert!(marks[0].start_ms >= 1600 && marks[0].end_ms <= 2040);
        let settings = BreathFx { marks, ..Default::default() };
        let expected = wave::fingerprint(&path).unwrap();
        assert!(wave::apply(&path, &settings, [0; 32], |_| {}).is_err());
        assert_eq!(wave::fingerprint(&path).unwrap(), expected);
        wave::apply(&path, &settings, expected, |_| {}).unwrap();
        let mut reader = hound::WavReader::open(&path).unwrap();
        assert_eq!(reader.spec().sample_rate, rate);
        assert_eq!(reader.spec().channels, 2);
        let wet: Vec<_> = reader.samples::<i32>().map(|value| value.unwrap()).collect();
        assert_eq!(wet.len(), dry.len());
        let first = settings.marks[0].start_ms as usize * rate as usize / 1000 * 2;
        let end = settings.marks[0].end_ms as usize * rate as usize / 1000 * 2;
        assert_eq!(wet[..first], dry[..first]);
        assert_eq!(wet[end..], dry[end..]);
        let middle = ((first + end) / 4) * 2;
        let expected = f64::from(dry[middle]) * 10_f64.powf(-30.0 / 20.0);
        assert!((f64::from(wet[middle]) - expected).abs() <= 1.0);
        assert!((wet[middle + 1] - 2 * wet[middle]).abs() <= 1);
    }
}
