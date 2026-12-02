//! Темп и тональность по звуку: только FFT и автокорреляция.
//!
//! Библиотек анализа и моделей нет намеренно: инструмент работает офлайн,
//! сразу после автообновления, и не требует новых файлов в установке.
//! Алгоритмы стандартные: огибающая онсетов + автокорреляция для BPM и
//! хрома + профили Крамханса-Шмуклера для тональности.

use std::f32::consts::PI;

use rustfft::num_complex::Complex;
use rustfft::FftPlanner;

/// Частота дискретизации после декодирования моно (Гц).
pub const SAMPLE_RATE: u32 = 11_025;

const MIN_BPM: f32 = 60.0;
const MAX_BPM: f32 = 200.0;

/// Профили Крамханса-Шмуклера, начиная с тоники.
const MAJOR: [f32; 12] =
    [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
const MINOR: [f32; 12] =
    [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];

const NOTES: [&str; 12] =
    ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

/// Camelot по классу высоты: C, C#, D, … B.
const CAMELOT_MAJOR: [&str; 12] =
    ["8B", "3B", "10B", "5B", "12B", "7B", "2B", "9B", "4B", "11B", "6B", "1B"];
const CAMELOT_MINOR: [&str; 12] =
    ["5A", "12A", "7A", "2A", "9A", "4A", "11A", "6A", "1A", "8A", "3A", "10A"];

/// Найденная тональность.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub name: String,
    pub camelot: String,
}

/// Темп по огибающей онсетов. `None` — сигнал слишком короткий или тихий.
pub fn detect_bpm(samples: &[f32]) -> Option<f32> {
    const FRAME: usize = 1024;
    const HOP: usize = 256;

    if samples.len() < FRAME * 4 {
        return None;
    }

    let frames = (samples.len() - FRAME) / HOP + 1;
    let mut energy = Vec::with_capacity(frames);
    for index in 0..frames {
        let start = index * HOP;
        let sum: f32 = samples[start..start + FRAME].iter().map(|v| v * v).sum();
        energy.push(sum);
    }
    if energy.iter().copied().fold(0.0, f32::max) < 1e-6 {
        return None;
    }

    // Положительный прирост логарифма энергии: всплеск на ударе, а не громкость.
    let mut onset: Vec<f32> = Vec::with_capacity(frames.saturating_sub(1));
    for index in 1..energy.len() {
        let previous = energy[index - 1].max(1e-9);
        let current = energy[index].max(1e-9);
        onset.push((current / previous).ln().max(0.0));
    }
    // Мягкое сглаживание убирает одиночные щелчки.
    for index in 1..onset.len().saturating_sub(1) {
        onset[index] = 0.25 * onset[index - 1] + 0.5 * onset[index] + 0.25 * onset[index + 1];
    }

    let mean = onset.iter().sum::<f32>() / onset.len() as f32;
    let centered: Vec<f32> = onset.iter().map(|value| value - mean).collect();
    if centered.iter().map(|v| v * v).sum::<f32>() < 1e-6 {
        return None;
    }

    let fps = SAMPLE_RATE as f32 / HOP as f32;
    let min_lag = (60.0 * fps / MAX_BPM).floor().max(1.0) as usize;
    let max_lag = (60.0 * fps / MIN_BPM).ceil() as usize;
    if centered.len() <= max_lag * 3 {
        return None;
    }

    let score = |lag: usize| -> f32 {
        let count = centered.len() - lag;
        centered[..count].iter().zip(&centered[lag..]).map(|(a, b)| a * b).sum::<f32>()
            / count as f32
    };
    let scores: Vec<f32> = (0..=max_lag + 1)
        .map(|lag| if lag >= min_lag { score(lag) } else { f32::MIN })
        .collect();
    let best = (min_lag..=max_lag).map(|lag| scores[lag]).fold(f32::MIN, f32::max);
    if best <= 0.0 {
        return None;
    }

    // Кратные периоды дают почти такой же пик: берём самый короткий из
    // сильных, иначе трек 128 BPM определится как 64.
    let threshold = best * 0.9;
    let chosen = (min_lag + 1..max_lag)
        .find(|&lag| {
            scores[lag] >= threshold
                && scores[lag] >= scores[lag - 1]
                && scores[lag] >= scores[lag + 1]
        })
        .or_else(|| (min_lag..=max_lag).max_by(|a, b| {
            scores[*a].partial_cmp(&scores[*b]).unwrap_or(std::cmp::Ordering::Equal)
        }))?;

    // Параболическая поправка на дробный период.
    let (left, middle, right) = (scores[chosen - 1], scores[chosen], scores[chosen + 1]);
    let denominator = left - 2.0 * middle + right;
    let delta = if denominator.abs() > 1e-9 {
        (0.5 * (left - right) / denominator).clamp(-0.5, 0.5)
    } else {
        0.0
    };
    let bpm = 60.0 * fps / (chosen as f32 + delta);
    if bpm.is_finite() {
        Some(bpm)
    } else {
        None
    }
}

/// Тональность по средней хроме всего трека.
pub fn detect_key(samples: &[f32]) -> Option<Key> {
    const FFT_SIZE: usize = 4096;
    const HOP: usize = 2048;
    const MIN_HZ: f32 = 55.0;
    const MAX_HZ: f32 = 2000.0;

    if samples.len() < FFT_SIZE * 2 {
        return None;
    }

    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(FFT_SIZE);
    let window: Vec<f32> = (0..FFT_SIZE)
        .map(|index| 0.5 - 0.5 * (2.0 * PI * index as f32 / (FFT_SIZE - 1) as f32).cos())
        .collect();

    let mut chroma = [0.0f64; 12];
    let mut buffer = vec![Complex::new(0.0f32, 0.0); FFT_SIZE];
    let mut frames = 0usize;
    let mut offset = 0usize;
    while offset + FFT_SIZE <= samples.len() {
        let frame = &samples[offset..offset + FFT_SIZE];
        let rms = (frame.iter().map(|v| v * v).sum::<f32>() / FFT_SIZE as f32).sqrt();
        if rms > 1e-4 {
            for (slot, (value, window)) in buffer.iter_mut().zip(frame.iter().zip(&window)) {
                *slot = Complex::new(value * window, 0.0);
            }
            fft.process(&mut buffer);
            for bin in 1..FFT_SIZE / 2 {
                let frequency = bin as f32 * SAMPLE_RATE as f32 / FFT_SIZE as f32;
                if !(MIN_HZ..=MAX_HZ).contains(&frequency) {
                    continue;
                }
                let magnitude = buffer[bin].norm() as f64;
                let midi = 69.0 + 12.0 * (frequency / 440.0).ln() / 2.0f32.ln();
                let pitch_class = (midi.round() as i32).rem_euclid(12) as usize;
                chroma[pitch_class] += magnitude;
            }
            frames += 1;
        }
        offset += HOP;
    }
    if frames == 0 || chroma.iter().sum::<f64>() < 1e-6 {
        return None;
    }

    let mut best: Option<(f64, usize, bool)> = None;
    for root in 0..12 {
        for (profile, minor) in [(&MAJOR, false), (&MINOR, true)] {
            let rotated: [f64; 12] = std::array::from_fn(|pc| profile[(pc + 12 - root) % 12] as f64);
            let value = correlation(&chroma, &rotated);
            if best.map_or(true, |(score, _, _)| value > score) {
                best = Some((value, root, minor));
            }
        }
    }

    let (_, root, minor) = best?;
    Some(Key {
        name: format!("{} {}", NOTES[root], if minor { "minor" } else { "major" }),
        camelot: (if minor { CAMELOT_MINOR[root] } else { CAMELOT_MAJOR[root] }).to_owned(),
    })
}

fn correlation(a: &[f64; 12], b: &[f64; 12]) -> f64 {
    let mean_a = a.iter().sum::<f64>() / 12.0;
    let mean_b = b.iter().sum::<f64>() / 12.0;
    let mut covariance = 0.0;
    let mut var_a = 0.0;
    let mut var_b = 0.0;
    for index in 0..12 {
        let da = a[index] - mean_a;
        let db = b[index] - mean_b;
        covariance += da * db;
        var_a += da * da;
        var_b += db * db;
    }
    if var_a <= 1e-12 || var_b <= 1e-12 {
        return 0.0;
    }
    covariance / (var_a * var_b).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click_track(bpm: f32, seconds: f32) -> Vec<f32> {
        let rate = SAMPLE_RATE as f32;
        let mut samples = vec![0.0f32; (rate * seconds) as usize];
        let period = 60.0 / bpm * rate;
        let mut beat = 0.0;
        while (beat as usize) < samples.len() {
            let start = beat as usize;
            for offset in 0..400 {
                if start + offset >= samples.len() {
                    break;
                }
                samples[start + offset] += 0.6 * (-(offset as f32) / 60.0).exp();
            }
            beat += period;
        }
        samples
    }

    fn chord(frequencies: &[f32], seconds: f32) -> Vec<f32> {
        let rate = SAMPLE_RATE as f32;
        let count = (rate * seconds) as usize;
        let mut samples = vec![0.0f32; count];
        for (index, sample) in samples.iter_mut().enumerate() {
            let t = index as f32 / rate;
            for frequency in frequencies {
                *sample += 0.2 * (2.0 * PI * frequency * t).sin();
            }
        }
        samples
    }

    #[test]
    fn detects_steady_tempo() {
        for expected in [100.0f32, 128.0, 174.0] {
            let bpm = detect_bpm(&click_track(expected, 20.0)).expect("темп найден");
            assert!((bpm - expected).abs() < 2.0, "ожидали {expected}, получили {bpm}");
        }
    }

    #[test]
    fn detects_major_and_minor_keys() {
        let c_major = chord(&[261.63, 329.63, 392.0], 4.0);
        let key = detect_key(&c_major).expect("тональность найдена");
        assert_eq!(key.name, "C major");
        assert_eq!(key.camelot, "8B");

        let a_minor = chord(&[220.0, 261.63, 329.63], 4.0);
        let key = detect_key(&a_minor).expect("тональность найдена");
        assert_eq!(key.name, "A minor");
        assert_eq!(key.camelot, "8A");
    }

    #[test]
    fn silence_has_no_tempo_or_key() {
        let silence = vec![0.0f32; SAMPLE_RATE as usize * 5];
        assert!(detect_bpm(&silence).is_none());
        assert!(detect_key(&silence).is_none());
    }
}
