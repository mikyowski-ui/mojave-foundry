//! Sounds of the source games as files the engine plays (contracts 14.198):
//! a WAV file read, brought to the mixer's format (mono, 22,050 Hz, 16 bit),
//! laid together with others and written as ACM. The ACM side follows
//! SPEC-010 sections 2 and 3 alone.
//!
//! The ACM written here has no transform (level count 0) and a step of 1, so
//! each sample comes back as it was: nothing is lost but what the change of
//! the sample rate takes away. Everything after the filter's table is whole
//! numbers: the same input gives the same bytes.

use std::borrow::Cow;
use std::f64::consts::PI;

/// The mixer's sample rate (SPEC-010 3.6).
pub const MIXER_RATE: u32 = 22_050;

/// A WAV file: 16-bit PCM of one or two channels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wav {
    pub channels: u16,
    pub rate: u32,
    /// The channels' samples in turn.
    pub samples: Vec<i16>,
}

impl Wav {
    /// Reads a RIFF file; why it is not one of this kind.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let part = |from: usize, len: usize| bytes.get(from..from.checked_add(len)?);
        let word = |at: usize| part(at, 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        let half = |at: usize| part(at, 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
        if part(0, 4) != Some(b"RIFF") || part(8, 4) != Some(b"WAVE") {
            return Err("no WAV file".to_owned());
        }
        let mut format = None;
        let mut at = 12;
        while let (Some(name), Some(size)) = (part(at, 4), word(at + 4)) {
            let size = size as usize;
            let body = at + 8;
            if name == b"fmt " {
                let fields = (half(body), half(body + 2), word(body + 4), half(body + 14));
                let (Some(tag), Some(channels), Some(rate), Some(bits)) = fields else {
                    return Err("the format chunk is cut short".to_owned());
                };
                if tag != 1 || bits != 16 {
                    return Err(format!("format {tag} with {bits} bits, not 16-bit PCM"));
                }
                if !(1..=2).contains(&channels) || !(8_000..=192_000).contains(&rate) {
                    return Err(format!("{channels} channels at {rate} Hz"));
                }
                format = Some((channels, rate));
            } else if name == b"data" {
                let Some((channels, rate)) = format else {
                    return Err("the data stand before the format".to_owned());
                };
                let data = part(body, size).ok_or("the data are cut short")?;
                let frame = 2 * usize::from(channels);
                let whole = data.len() / frame * frame;
                let samples = data[..whole]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| i16::from_le_bytes(*b))
                    .collect();
                return Ok(Self {
                    channels,
                    rate,
                    samples,
                });
            }
            at = body.saturating_add(size).saturating_add(size % 2);
        }
        Err("no data in it".to_owned())
    }

    /// Mono at [`MIXER_RATE`]. A file that is both already is returned as it
    /// is. Two channels become their mean. Another rate is changed by one
    /// low-pass filter (a sinc under a Kaiser window, [`PASS`] and [`STOP`]
    /// its edges), read at the new samples' times: what lies above half the
    /// new rate is taken away first and cannot fold back. As many samples as
    /// the sound's length gives, rounded up.
    pub fn mixed(&self) -> Vec<i16> {
        let mono: Vec<i64> = match self.channels {
            1 => self.samples.iter().map(|s| 2 * i64::from(*s)).collect(),
            _ => self
                .samples
                .as_chunks::<2>()
                .0
                .iter()
                .map(|f| i64::from(f[0]) + i64::from(f[1]))
                .collect(),
        };
        if self.rate == MIXER_RATE {
            return mono.iter().map(|s| rounded(*s, 1)).collect();
        }
        let common = gcd(self.rate, MIXER_RATE);
        let (step, phases) = (
            (self.rate / common) as usize,
            (MIXER_RATE / common) as usize,
        );
        let filter = Filter::new(self.rate, phases);
        let count = (mono.len() * phases).div_ceil(step);
        (0..count)
            .map(|n| {
                let (at, phase) = (n * step / phases, n * step % phases);
                let row = &filter.rows[phase];
                let sum = row
                    .iter()
                    .enumerate()
                    .map(|(k, weight)| {
                        // The row's middle stands at `at`.
                        let i = (at + k).checked_sub(filter.half);
                        weight * i.and_then(|i| mono.get(i)).copied().unwrap_or(0)
                    })
                    .sum();
                rounded(sum, WEIGHT_BITS + 1)
            })
            .collect()
    }
}

/// The filter lets pass up to here and nothing from there on, in Hz.
pub const PASS: f64 = 8_975.0;
pub const STOP: f64 = 11_025.0;
/// The Kaiser window's shape: what the filter stops is 80 dB down.
const SHAPE: f64 = 7.857;
/// A filter weight is a whole number of `2^-20`.
const WEIGHT_BITS: u32 = 20;

/// The filter's weights at each place a new sample can have between two old
/// ones.
struct Filter {
    half: usize,
    rows: Vec<Vec<i64>>,
}

impl Filter {
    fn new(rate: u32, phases: usize) -> Self {
        let rate = f64::from(rate);
        let cut = (PASS + STOP) / rate;
        // Kaiser's length for 80 dB over the band between the two edges.
        let half = ((80.0 - 7.95) / (2.285 * 2.0 * PI * (STOP - PASS) / rate) / 2.0).ceil();
        let taps = 2 * half as usize + 1;
        let one = 1i64 << WEIGHT_BITS;
        let rows = (0..phases)
            .map(|phase| {
                let shift = phase as f64 / phases as f64;
                let mut row: Vec<i64> = (0..taps)
                    .map(|k| {
                        let x = k as f64 - half - shift;
                        let sinc = if x.abs() < 1e-9 {
                            1.0
                        } else {
                            (PI * cut * x).sin() / (PI * cut * x)
                        };
                        let edge = 1.0 - (x / (half + 1.0)).powi(2);
                        let window = bessel(SHAPE * edge.max(0.0).sqrt()) / bessel(SHAPE);
                        (cut * sinc * window * one as f64).round() as i64
                    })
                    .collect();
                // A constant stays what it is, to the bit.
                row[half as usize] += one - row.iter().sum::<i64>();
                row
            })
            .collect();
        Self {
            half: half as usize,
            rows,
        }
    }
}

/// The modified Bessel function of order 0.
fn bessel(x: f64) -> f64 {
    let (mut sum, mut term) = (1.0, 1.0);
    for k in 1..40 {
        term *= (x / (2.0 * f64::from(k))).powi(2);
        sum += term;
    }
    sum
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// `value` over `2^bits`, to the nearest whole number and into 16 bits.
fn rounded(value: i64, bits: u32) -> i16 {
    let near = (value + (1 << (bits - 1))) >> bits;
    near.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16
}

/// The first `length` samples of a sound; where that cuts it, it fades out
/// over the last twentieth of a second.
pub fn cut(sound: &[i16], length: usize) -> Vec<i16> {
    const FADE: usize = MIXER_RATE as usize / 20;
    if sound.len() <= length {
        return sound.to_vec();
    }
    let samples = sound[..length].iter().enumerate();
    samples
        .map(|(n, sample)| {
            let left = (length - n).min(FADE) as i64;
            (i64::from(*sample) * left / FADE as i64) as i16
        })
        .collect()
}

/// Sounds laid together, each from its place on, and all of them made
/// quieter by `gain` over 65,536. Where several sound at once the whole is
/// brought down so far that its peak is that of the loudest of them alone: a
/// burst is no louder than its shot, and nothing is cut off.
pub fn lay(parts: &[(usize, Cow<'_, [i16]>)], gain: i64) -> Vec<i16> {
    let length = parts.iter().map(|(at, sound)| at + sound.len()).max();
    let mut sum = vec![0i64; length.unwrap_or(0)];
    for (at, sound) in parts {
        for (into, sample) in sum[*at..].iter_mut().zip(sound.iter()) {
            *into += i64::from(*sample);
        }
    }
    let peak = |samples: &mut dyn Iterator<Item = i64>| samples.map(i64::abs).max().unwrap_or(0);
    let alone = peak(
        &mut parts
            .iter()
            .flat_map(|(_, s)| s.iter().map(|s| i64::from(*s))),
    );
    let together = peak(&mut sum.iter().copied()).max(1);
    let gain = gain.min(gain * alone / together);
    sum.into_iter().map(|s| rounded(s * gain, 16)).collect()
}

/// The samples of one block: a loud one does not make a quiet one long.
const BLOCK: usize = 128;

/// An ACM file of mono samples at [`MIXER_RATE`] that decodes to just these
/// samples (SPEC-010 2.2 to 2.4). One column without a transform; a block's
/// step is 1 and its format the narrowest field that holds all its samples.
pub fn acm(samples: &[i16]) -> Result<Vec<u8>, String> {
    let count = u32::try_from(samples.len()).map_err(|_| "too many samples".to_owned())?;
    let mut out = vec![0x97, 0x28, 0x03, 0x01];
    out.extend(count.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend((MIXER_RATE as u16).to_le_bytes());
    out.extend(((BLOCK as u16) << 4).to_le_bytes());
    let (mut held, mut bits) = (0u64, 0);
    let mut put = |value: u32, width: u32| {
        held |= u64::from(value) << bits;
        bits += width;
        while bits >= 8 {
            out.push(held as u8);
            held >>= 8;
            bits -= 8;
        }
    };
    for block in samples.chunks(BLOCK) {
        // The narrowest signed field of 3 to 16 bits that holds them all.
        let width = block
            .iter()
            .map(|s| 17 - (if *s < 0 { !*s } else { *s }).leading_zeros())
            .max()
            .unwrap_or(1)
            .max(3);
        if block.iter().all(|s| *s == 0) {
            put(0, 4 + 16 + 5);
            continue;
        }
        put(width - 1, 4);
        put(1, 16);
        put(width, 5);
        for i in 0..BLOCK {
            let sample = i32::from(block.get(i).copied().unwrap_or(0));
            put((sample + (1 << (width - 1))) as u32, width);
        }
    }
    put(0, 7);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(channels: u16, rate: u32, samples: &[i16]) -> Vec<u8> {
        let mut b = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0".to_vec();
        b.extend(channels.to_le_bytes());
        b.extend(rate.to_le_bytes());
        b.extend((rate * 2 * u32::from(channels)).to_le_bytes());
        b.extend((2 * channels).to_le_bytes());
        b.extend(16u16.to_le_bytes());
        // A chunk of odd length before the data.
        b.extend(b"note\x03\0\0\0abc\0data");
        b.extend((2 * samples.len() as u32).to_le_bytes());
        b.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
        b
    }
    fn tone(rate: u32, hertz: f64, loud: f64, count: usize) -> Vec<i16> {
        let at = |n: usize| (2.0 * PI * hertz * n as f64 / f64::from(rate)).sin();
        (0..count).map(|n| (loud * at(n)).round() as i16).collect()
    }
    fn heard(file: &[u8]) -> Vec<i16> {
        let decoded = vault_formats::acm::decode(file).expect("the engine reads it");
        let pcm = decoded.pcm();
        pcm.as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect()
    }

    #[test]
    fn the_engine_hears_just_the_samples_written() {
        // Made-up noise of every loudness, silence and the two ends.
        let mut state = 1u32;
        let mut noise = |bits: u32| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((state >> 16) as u16 as i16) >> (16 - bits)
        };
        for count in [0, 1, 127, 128, 129, 5_000] {
            let mut samples: Vec<i16> = (0..count).map(|n| noise(1 + n as u32 / 400)).collect();
            samples.extend([0; 300]);
            samples.extend([i16::MIN, i16::MAX, -1, 0, 1]);
            for samples in [&samples[..], &samples[..count]] {
                let file = acm(samples).expect("written");
                assert_eq!(heard(&file), samples, "{count}");
                assert_eq!(acm(samples).expect("again"), file);
            }
        }
        // A quiet sound is a small file.
        let quiet = acm(&tone(MIXER_RATE, 440.0, 100.0, 22_050)).expect("written");
        assert!(quiet.len() < 22_050 * 9 / 8, "{}", quiet.len());
    }

    #[test]
    fn a_tone_keeps_its_height_and_loudness_at_the_new_rate() {
        for rate in [32_000, 44_100, 48_000] {
            for hertz in [100.0, 1_000.0, 8_900.0] {
                let sound = Wav::parse(&wav(1, rate, &tone(rate, hertz, 20_000.0, 24_001)));
                let new = sound.expect("a tone").mixed();
                let length = 24_001 * MIXER_RATE as usize;
                assert_eq!(new.len(), length.div_ceil(rate as usize));
                let want = tone(MIXER_RATE, hertz, 20_000.0, new.len());
                let middle = 200..new.len() - 200;
                let off = middle.map(|n| (i32::from(new[n]) - i32::from(want[n])).abs());
                // 80 dB under it.
                assert!(off.max().is_some_and(|o| o <= 4), "{rate} {hertz}");
            }
        }
    }

    #[test]
    fn what_is_too_high_for_the_new_rate_is_gone_and_does_not_fold_back() {
        for (rate, hertz) in [(32_000, 11_100.0), (44_100, 15_000.0), (48_000, 21_000.0)] {
            let sound = Wav::parse(&wav(1, rate, &tone(rate, hertz, 20_000.0, 24_000)));
            let new = sound.expect("a tone").mixed();
            let loudest = new[200..new.len() - 200].iter().map(|s| s.abs()).max();
            assert!(
                loudest.is_some_and(|l| l <= 4),
                "{rate} {hertz}: {loudest:?}"
            );
        }
    }

    #[test]
    fn a_file_that_is_right_already_is_left_alone_and_two_channels_become_their_mean() {
        let samples = [5, -7, i16::MIN, i16::MAX, 0, 1];
        let one = Wav::parse(&wav(1, MIXER_RATE, &samples)).expect("mono");
        assert_eq!(one.mixed(), samples);
        let two = Wav::parse(&wav(2, MIXER_RATE, &samples)).expect("stereo");
        assert_eq!(two.mixed(), [-1, 0, 1]);
        // A constant stays one, to the bit, at another rate.
        let flat = Wav::parse(&wav(2, 48_000, &[1_234; 2_000])).expect("flat");
        let new = flat.mixed();
        assert!(new[60..new.len() - 60].iter().all(|s| *s == 1_234));
    }

    #[test]
    fn another_kind_of_file_is_refused_with_the_reason() {
        let good = wav(1, 48_000, &[1, 2, 3]);
        assert!(Wav::parse(&good).is_ok());
        let with = |at: usize, value: u8| {
            let mut b = good.clone();
            b[at] = value;
            Wav::parse(&b).expect_err("refused")
        };
        assert!(with(0, b'O').contains("no WAV"));
        assert!(with(20, 2).contains("format 2"));
        assert!(with(34, 8).contains("8 bits"));
        assert!(with(22, 6).contains("6 channels"));
        let cut = Wav::parse(&good[..good.len() - 1]).expect_err("cut");
        assert!(cut.contains("cut short"), "{cut}");
        assert!(Wav::parse(&good[..40]).is_err());
    }

    #[test]
    fn sounds_laid_together_are_no_louder_than_the_loudest_alone() {
        let shot = tone(MIXER_RATE, 500.0, 20_000.0, 3_000);
        let half = 1 << 15;
        let alone = lay(&[(0, Cow::Borrowed(&shot))], half);
        assert!(
            alone
                .iter()
                .zip(&shot)
                .all(|(a, s)| (2 * i32::from(*a) - i32::from(*s)).abs() <= 1)
        );
        // Three shots a whole wave apart: they add up, and are brought down.
        let wave = MIXER_RATE as usize / 50;
        let parts: Vec<_> = (0..3)
            .map(|n| (n * wave, Cow::Borrowed(&shot[..])))
            .collect();
        let burst = lay(&parts, half);
        assert_eq!(burst.len(), shot.len() + 2 * wave);
        let peak = |s: &[i16]| s.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
        assert!((peak(&alone) - 2..=peak(&alone)).contains(&peak(&burst)));
        assert!(lay(&[], half).is_empty());
    }

    #[test]
    fn a_sound_that_is_cut_fades_out() {
        let sound = [1_000i16; 5_000];
        assert_eq!(cut(&sound, 6_000), sound);
        let short = cut(&sound, 3_000);
        assert_eq!(short.len(), 3_000);
        assert_eq!((short[0], short[1_800], short[2_999]), (1_000, 1_000, 0));
        assert!(short[1_890..].is_sorted_by(|a, b| a >= b));
    }
}
