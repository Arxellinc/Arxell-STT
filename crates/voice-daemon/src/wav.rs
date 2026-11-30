//! Bounded WAV decoding through the exact desktop resampler, without capture.
use std::path::Path;
use voice_core::{audio::AudioProcessor, scheduler::Limits};

pub fn read(path: &Path, limits: Limits) -> Result<Vec<f32>, String> {
    limits.validate()?;
    // Reject accidental devices/FIFOs before open (which can otherwise block).
    // The pipe API is trusted local input, not a hostile-filesystem sandbox.
    if !std::fs::metadata(path)
        .map_err(|e| e.to_string())?
        .is_file()
    {
        return Err("WAV must be a regular file".into());
    }
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() > 128 * 1024 * 1024 {
        return Err("WAV must be a regular file no larger than 128 MiB".into());
    }
    decode_reader(std::io::BufReader::new(file), limits)
}

pub fn decode(bytes: &[u8], limits: Limits) -> Result<Vec<f32>, String> {
    if bytes.len() > 25 * 1024 * 1024 {
        return Err("WAV exceeds 25 MiB upload limit".into());
    }
    decode_reader(std::io::Cursor::new(bytes), limits)
}

fn decode_reader(reader: impl std::io::Read, limits: Limits) -> Result<Vec<f32>, String> {
    limits.validate()?;
    let mut reader = hound::WavReader::new(reader).map_err(|e| e.to_string())?;
    let spec = reader.spec();
    if !(8000..=192000).contains(&spec.sample_rate)
        || !(1..=8).contains(&spec.channels)
        || spec.bits_per_sample == 0
        || spec.bits_per_sample > 32
        || reader.duration() == 0
        || reader.duration() as u64 > limits.audio_seconds * spec.sample_rate as u64
    {
        return Err("unsupported or oversized WAV (8–192 kHz, 1–8 channels)".into());
    }
    let expected_samples =
        (reader.duration() as u64 * 16000).div_ceil(spec.sample_rate as u64) as usize;
    let mut audio = AudioProcessor::new(spec.sample_rate, 0.5, 0)?;
    let mut result = Vec::with_capacity(expected_samples);
    let scale = (1u64 << (spec.bits_per_sample - 1)) as f32;
    let mut samples: Box<dyn Iterator<Item = Result<f32, String>> + '_> = match spec.sample_format {
        hound::SampleFormat::Float => Box::new(
            reader
                .samples::<f32>()
                .map(|s| s.map_err(|e| e.to_string())),
        ),
        hound::SampleFormat::Int => Box::new(
            reader
                .samples::<i32>()
                .map(move |s| s.map(|s| s as f32 / scale).map_err(|e| e.to_string())),
        ),
    };
    let mut mono = Vec::with_capacity(512);
    while let Some(first) = samples.next() {
        let mut sum = first?;
        if !sum.is_finite() || sum.abs() > 1.0 {
            return Err("invalid WAV sample".into());
        }
        for _ in 1..spec.channels {
            let sample = samples.next().ok_or("incomplete WAV channel frame")??;
            if !sample.is_finite() || sample.abs() > 1.0 {
                return Err("invalid WAV sample".into());
            }
            sum += sample;
        }
        mono.push(sum / spec.channels as f32);
        if mono.len() == 512 {
            audio.push(&mono)?;
            mono.clear();
            while let Some(frame) = audio.next_frame() {
                result.extend(frame.pcm);
            }
            if result.len() > expected_samples + 256 {
                return Err("WAV length mismatch".into());
            }
        }
    }
    audio.push(&mono)?;
    audio.finish()?;
    while let Some(frame) = audio.next_frame() {
        result.extend(frame.pcm);
    }
    if result.len() < expected_samples {
        return Err("truncated WAV".into());
    }
    result.truncate(expected_samples);
    // Sinc interpolation can overshoot full scale; normalize at the provider boundary.
    for sample in &mut result {
        *sample = sample.clamp(-1.0, 1.0);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixture_resamples_and_downmixes_without_a_device() {
        let path = std::env::temp_dir().join(format!("voiced-wav-{}.wav", std::process::id()));
        let mut writer = hound::WavWriter::create(
            &path,
            hound::WavSpec {
                channels: 2,
                sample_rate: 48000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for _ in 0..48000 {
            writer.write_sample(16384i16).unwrap();
            writer.write_sample(-16384i16).unwrap();
        }
        writer.finalize().unwrap();
        let result = read(&path, Limits::default()).unwrap();
        assert_eq!(result.len(), 16000);
        assert!(result.iter().all(|s| s.abs() < 0.0001));
        assert!(
            read(
                &path,
                Limits {
                    audio_seconds: 0,
                    ..Limits::default()
                }
            )
            .is_err()
        );
        std::fs::remove_file(path).unwrap();
    }
}
