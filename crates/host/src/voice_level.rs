//! Levels microphone audio for the live speech model.
//!
//! The live model hears quiet audio badly: at a laptop microphone's usual
//! level it swaps words, and quieter still it drops whole sentences. The
//! [`Leveler`] brings each dictation to the level the model is used to, a
//! piece at a time, so the words shown while you talk are from audio it can
//! hear.

/// What the loudest 20 ms of speech is brought to (RMS, full scale is 1).
const TARGET: f32 = 0.2;
/// Most the audio is turned up (40 dB) and down.
const MAX_GAIN: f32 = 100.0;
const MIN_GAIN: f32 = 0.25;
/// The loudest moment is forgotten by half in this long, so someone who
/// leans back from the microphone is turned up again.
const HALF_LIFE_SECONDS: f32 = 20.0;

pub struct Leveler {
    /// Samples in 20 ms.
    block: usize,
    /// Loudest recent block (RMS), slowly forgotten.
    loud: f32,
    decay: f32,
    gain: f32,
}

impl Leveler {
    pub fn new(rate: u32) -> Leveler {
        let block = (rate as usize / 50).max(1);
        Leveler {
            block,
            loud: 0.0,
            decay: 0.5f32.powf(0.02 / HALF_LIFE_SECONDS),
            gain: 1.0,
        }
    }

    /// Level the next audio of the dictation in place.
    pub fn level(&mut self, samples: &mut [f32]) {
        for b in samples.chunks_mut(self.block) {
            let rms = (b.iter().map(|s| s * s).sum::<f32>() / b.len() as f32).sqrt();
            self.loud = (self.loud * self.decay).max(rms);
            let want = if self.loud > 0.0 {
                (TARGET / self.loud).clamp(MIN_GAIN, MAX_GAIN)
            } else {
                self.gain
            };
            // Glide to the new gain across the block: no click where it changes.
            let (from, n) = (self.gain, b.len() as f32);
            for (i, s) in b.iter_mut().enumerate() {
                let g = from + (want - from) * (i as f32 + 1.0) / n;
                *s = (*s * g).clamp(-1.0, 1.0);
            }
            self.gain = want;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, seconds: f32, amp: f32) -> Vec<f32> {
        (0..(rate as f32 * seconds) as usize)
            .map(|i| amp * (i as f32 * 2.0 * std::f32::consts::PI * 220.0 / rate as f32).sin())
            .collect()
    }

    fn rms(s: &[f32]) -> f32 {
        (s.iter().map(|v| v * v).sum::<f32>() / s.len() as f32).sqrt()
    }

    #[test]
    fn quiet_and_loud_audio_come_out_at_the_same_level() {
        for amp in [0.004, 0.05, 0.9] {
            let mut l = Leveler::new(48_000);
            let mut s = tone(48_000, 1.0, amp);
            // In uneven pieces, as a microphone delivers them.
            for piece in s.chunks_mut(4_801) {
                l.level(piece);
            }
            let out = rms(&s[24_000..]);
            assert!((out - TARGET).abs() < 0.02, "{amp} came out at {out}");
        }
    }

    #[test]
    fn silence_stays_silent_and_nothing_leaves_full_scale() {
        let mut l = Leveler::new(16_000);
        let mut s = vec![0.0; 16_000];
        l.level(&mut s);
        assert!(s.iter().all(|v| *v == 0.0));
        // Near silence, then a loud start: turned down at once, never past full scale.
        let mut s = tone(16_000, 0.5, 0.0005);
        s.extend(tone(16_000, 0.5, 0.8));
        l.level(&mut s);
        assert!(s.iter().all(|v| v.abs() <= 1.0));
        assert!((rms(&s[12_000..]) - TARGET).abs() < 0.02);
    }

    #[test]
    fn a_pause_is_not_turned_up_to_speech_level() {
        let mut l = Leveler::new(16_000);
        let mut s = tone(16_000, 1.0, 0.02);
        s.extend(tone(16_000, 2.0, 0.0002));
        l.level(&mut s);
        // The pause keeps (nearly) the gain the speech had.
        assert!(rms(&s[40_000..]) < 0.004, "{}", rms(&s[40_000..]));
    }
}
