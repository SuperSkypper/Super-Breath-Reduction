use crate::{breath::{BreathFx, Envelope}, Result};
use std::{fs::File, io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write}, path::Path};

struct Format {
    channels: u16,
    rate: u32,
    bits: u16,
    float: bool,
}

fn inspect(reader: &mut (impl Read + Seek)) -> Result<(Format, u64, u64)> {
    let mut header = [0; 12];
    reader.read_exact(&mut header)?;
    if &header[..4] != b"RIFF" || &header[8..] != b"WAVE" {
        return Err("Expected a RIFF WAV working file from Fairlight.".into());
    }
    let end = u64::from(u32::from_le_bytes(header[4..8].try_into()?)) + 8;
    if end > reader.seek(SeekFrom::End(0))? {
        return Err("The WAV file is incomplete.".into());
    }
    reader.seek(SeekFrom::Start(12))?;
    let mut format = None;
    let mut data = None;
    while reader.stream_position()? + 8 <= end {
        let mut chunk = [0; 8];
        reader.read_exact(&mut chunk)?;
        let size = u64::from(u32::from_le_bytes(chunk[4..].try_into()?));
        let start = reader.stream_position()?;
        if start + size + size % 2 > end {
            return Err("Invalid WAV chunk length.".into());
        }
        match &chunk[..4] {
            b"fmt " if size >= 16 => {
                let mut raw = [0; 40];
                reader.read_exact(&mut raw[..size.min(40) as usize])?;
                let mut tag = u16::from_le_bytes(raw[..2].try_into()?);
                if tag == 0xfffe && size >= 40 &&
                    raw[26..40] == [0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113] {
                    tag = u16::from_le_bytes(raw[24..26].try_into()?);
                    if raw[18..20] != raw[14..16] {
                        return Err("Unsupported WAV valid bit depth.".into());
                    }
                }
                let channels = u16::from_le_bytes(raw[2..4].try_into()?);
                let rate = u32::from_le_bytes(raw[4..8].try_into()?);
                let bits = u16::from_le_bytes(raw[14..16].try_into()?);
                let alignment = u16::from_le_bytes(raw[12..14].try_into()?);
                if !matches!((tag, bits), (1, 16 | 24 | 32) | (3, 32))
                    || rate == 0 || channels == 0
                    || u32::from(alignment) != u32::from(channels) * u32::from(bits / 8) {
                    return Err("Expected 16-, 24- or 32-bit PCM, or 32-bit float WAV.".into());
                }
                format = Some(Format { channels, rate, bits, float: tag == 3 });
            }
            b"data" if data.is_none() => data = Some((start, size)),
            _ => {}
        }
        if let (Some(format), Some((start, size))) = (format.as_ref(), data) {
            let frame_size = u64::from(format.channels) * u64::from(format.bits / 8);
            if size % frame_size != 0 {
                return Err("The WAV data ends inside a sample frame.".into());
            }
            return Ok((self::Format { ..*format }, start, size / frame_size));
        }
        reader.seek(SeekFrom::Start(start + size + size % 2))?;
    }
    Err("The WAV file is missing its format or audio data.".into())
}

pub fn validate(path: &Path) -> Result<()> {
    inspect(&mut BufReader::new(File::open(path)?))?;
    Ok(())
}

fn attenuate(sample: &mut [u8], float: bool, gain: f32) {
    if float {
        let value = f32::from_le_bytes(sample.try_into().unwrap()) * gain;
        sample.copy_from_slice(&value.to_le_bytes());
        return;
    }
    let mut bytes = [if sample[sample.len() - 1] & 0x80 == 0 { 0 } else { 0xff }; 4];
    bytes[..sample.len()].copy_from_slice(sample);
    let value = (f64::from(i32::from_le_bytes(bytes)) * f64::from(gain)).round() as i32;
    sample.copy_from_slice(&value.to_le_bytes()[..sample.len()]);
}

pub fn fingerprint(path: &Path) -> Result<[u8; 32]> {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    std::io::copy(&mut File::open(path)?, &mut digest)?;
    Ok(digest.finalize().into())
}

pub fn verify(path: &Path, expected: [u8; 32]) -> Result<()> {
    if fingerprint(path)? != expected {
        return Err("The audio changed. Analyze the clip again before applying.".into());
    }
    Ok(())
}

pub fn apply(path: &Path, settings: &BreathFx, expected: [u8; 32], progress: impl Fn(u8)) -> Result<()> {
    verify(path, expected)?;
    let mut input = BufReader::new(File::open(path)?);
    let (format, data, frames) = inspect(&mut input)?;
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new(".")))?;
    {
        let mut output = BufWriter::new(temp.as_file_mut());
        input.rewind()?;
        std::io::copy(&mut (&mut input).take(data), &mut output)?;
        let sample_size = usize::from(format.bits / 8);
        let mut frame = vec![0; sample_size * usize::from(format.channels)];
        let mut envelope = Envelope::new(settings, u64::from(format.rate));
        for index in 0..frames {
            if index % (frames / 100).max(1) == 0 { progress((index * 100 / frames) as u8); }
            input.read_exact(&mut frame)?;
            let gain = envelope.gain_at(index);
            if gain != 1.0 {
                for sample in frame.chunks_exact_mut(sample_size) {
                    attenuate(sample, format.float, gain);
                }
            }
            output.write_all(&frame)?;
        }
        std::io::copy(&mut input, &mut output)?;
        output.flush()?;
    }
    drop(input);
    temp.as_file().sync_all()?;
    verify(path, expected)?;
    temp.persist(path)?;
    Ok(())
}
