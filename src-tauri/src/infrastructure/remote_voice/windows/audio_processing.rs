//! Mono 16 kHz speech, after ATVV smoothing and before the user's gain.
//! Keep filter state across packets and emit each sample immediately.
const PEAK: f32 = 26_000.0; // about -2 dBFS

pub(super) struct VoiceProcessor {
    high_pass: [f32; 2],
    low: f32,
    mid: f32,
    bands: [Band; 3],
    compression: f32,
}

impl Default for VoiceProcessor {
    fn default() -> Self {
        Self {
            high_pass: [0.0; 2],
            low: 0.0,
            mid: 0.0,
            // RMS in unamplified i16 units. Avoid assuming the first frame is silence.
            bands: [
                Band::new(7.0, 0.86),
                Band::new(6.0, 1.52),
                Band::new(5.0, 2.12),
            ],
            compression: 1.0,
        }
    }
}

impl VoiceProcessor {
    pub(super) fn process(&mut self, samples: &mut [i16], gain_db: f32) {
        let gain = 10_f32.powf(gain_db / 20.0);
        for sample in samples {
            let parts = self.split(f32::from(*sample));
            let speech: f32 = self
                .bands
                .iter_mut()
                .zip(parts)
                .map(|(band, part)| band.apply(part))
                .sum();
            *sample = self.limit(speech * gain);
        }
    }

    fn split(&mut self, input: f32) -> [f32; 3] {
        // 80 Hz Butterworth high-pass, transposed direct form II at 16 kHz.
        let x = 0.978_030_5 * input;
        let y = x + self.high_pass[0];
        self.high_pass[0] = self.high_pass[1] - 2.0 * x + 1.955_578_2 * y;
        self.high_pass[1] = x - 0.956_543_7 * y;

        // Complementary bands at ~300 and ~1700 Hz sum back to the high-passed signal.
        self.low += 0.114 * (y - self.low);
        self.mid += 0.49 * (y - self.mid);
        [self.low, self.mid - self.low, y - self.mid]
    }

    fn limit(&mut self, sample: f32) -> i16 {
        // Compress peaks above -10 dBFS and recover over ~80 ms. Never raise quiet gaps.
        let amplitude = sample.abs();
        self.compression += (1.0 - self.compression) * 0.000_78;
        if amplitude > 10_000.0 {
            let ceiling = (10_000.0 + 0.45 * (amplitude - 10_000.0)).min(PEAK);
            self.compression = self.compression.min(ceiling / amplitude);
        }
        (sample * self.compression).round() as i16
    }
}

// Independent noise estimates keep low-frequency rumble from masking softer consonants.
struct Band {
    noise: f32,
    emphasis: f32,
    power: f32,
    level: f32,
}

impl Band {
    fn new(noise: f32, emphasis: f32) -> Self {
        Self {
            noise,
            emphasis,
            power: 0.0,
            level: 1.0,
        }
    }

    fn apply(&mut self, input: f32) -> f32 {
        // Short RMS envelope (~3 ms). Let quiet passages update the noise floor,
        // but keep sustained speech from raising it and suppressing the next word.
        self.power += 0.021 * (input * input - self.power);
        let rms = self.power.sqrt();
        if rms < 3.0 * self.noise {
            let rate = if rms < self.noise { 0.0005 } else { 0.00015 };
            self.noise = (self.noise + rate * (rms - self.noise)).clamp(3.0, 28.0);
        }
        // Open in ~1 ms, close over ~18 ms. Never mute a quiet syllable outright.
        let presence = ((rms / self.noise - 1.3) / 3.0).clamp(0.0, 1.0);
        let target = (0.18 + 0.82 * presence) * self.emphasis;
        let rate = if target > self.level { 0.06 } else { 0.0035 };
        self.level += rate * (target - self.level);
        input * self.level
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, peak: f32) -> Vec<i16> {
        (0..8_000)
            .map(|n| {
                (peak * (std::f32::consts::TAU * hz * n as f32 / 16_000.0).sin()).round() as i16
            })
            .collect()
    }

    fn rms(samples: &[i16]) -> f32 {
        (samples.iter().map(|&x| f32::from(x).powi(2)).sum::<f32>() / samples.len() as f32).sqrt()
    }

    #[test]
    fn rejects_rumble_and_emphasizes_speech_detail() {
        for (hz, min, max) in [(30.0, 0.0, 0.2), (160.0, 0.7, 1.2), (2_500.0, 1.3, 2.0)] {
            let mut data = tone(hz, 500.0);
            let before = rms(&data[4000..]);
            VoiceProcessor::default().process(&mut data, 0.0);
            let ratio = rms(&data[4000..]) / before;
            assert!((min..max).contains(&ratio), "{hz} Hz ratio {ratio}");
        }
    }

    #[test]
    fn attenuates_background_without_gating_quiet_speech_or_cutting_the_tail() {
        let mut processor = VoiceProcessor::default();
        let mut background = tone(600.0, 8.0);
        let before = rms(&background[4000..]);
        processor.process(&mut background, 0.0);
        assert!(rms(&background[4000..]) < before * 0.5);
        let mut quiet = tone(1_600.0, 80.0);
        let before = rms(&quiet[..160]);
        processor.process(&mut quiet, 0.0);
        assert!(rms(&quiet[..160]) > before * 0.8);
        let mut tail = [10, -10, 10, -10, 10];
        processor.process(&mut tail, 0.0);
        assert_ne!(tail[4], 0);
    }

    #[test]
    fn gain_is_applied_once_and_peaks_stay_bounded() {
        let mut normal = tone(900.0, 300.0);
        let mut boosted = normal.clone();
        VoiceProcessor::default().process(&mut normal, 0.0);
        VoiceProcessor::default().process(&mut boosted, 6.0206);
        assert!((rms(&boosted) / rms(&normal) - 2.0).abs() < 0.01);
        let mut loud = [i16::MIN, i16::MAX].repeat(1_000);
        VoiceProcessor::default().process(&mut loud, 24.0);
        assert_eq!(
            loud.iter().map(|&x| x.unsigned_abs()).max(),
            Some(PEAK as u16)
        );
    }

    #[test]
    fn changing_packet_boundaries_does_not_change_output_or_delay_samples() {
        let mut whole = tone(150.0, 1_000.0);
        let mut split = whole.clone();
        VoiceProcessor::default().process(&mut whole, 24.0);
        let mut processor = VoiceProcessor::default();
        for packet in split.chunks_mut(73) {
            processor.process(&mut [], 24.0);
            processor.process(packet, 24.0);
        }
        assert_eq!(split, whole);
        let mut silence = [0; 240];
        VoiceProcessor::default().process(&mut silence, 24.0);
        assert_eq!(silence, [0; 240]);
    }
}
