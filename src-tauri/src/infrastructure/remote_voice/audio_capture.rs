use std::fs::{self, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;

const SAMPLE_RATE: u32 = 16_000;
const MAX_SECONDS: u32 = 60;
const MAX_SAMPLES: usize = (SAMPLE_RATE * MAX_SECONDS) as usize;
static SAVE_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioCaptureSnapshot {
    pub state: &'static str,
    pub sample_count: u64,
    pub sample_rate: u32,
    pub max_seconds: u32,
    pub end_reason: Option<&'static str>,
    pub saved_path: Option<String>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum CaptureState {
    #[default]
    Idle,
    Armed,
    Recording(u64),
    Ready,
}

#[derive(Default)]
pub(super) struct AudioCapture {
    state: CaptureState,
    samples: Vec<i16>,
    end_reason: Option<&'static str>,
    saved_path: Option<String>,
}

impl AudioCapture {
    pub(super) fn snapshot(&self) -> AudioCaptureSnapshot {
        AudioCaptureSnapshot {
            state: match self.state {
                CaptureState::Idle => "idle",
                CaptureState::Armed => "armed",
                CaptureState::Recording(_) => "recording",
                CaptureState::Ready => "ready",
            },
            sample_count: self.samples.len() as u64,
            sample_rate: SAMPLE_RATE,
            max_seconds: MAX_SECONDS,
            end_reason: self.end_reason,
            saved_path: self.saved_path.clone(),
        }
    }

    pub(super) fn arm(&mut self) -> Result<(), String> {
        if self.is_recording() {
            return Err("正在录制本次语音，请先结束当前语音或取消录音。".to_owned());
        }
        self.cancel();
        self.state = CaptureState::Armed;
        Ok(())
    }

    pub(super) fn is_recording(&self) -> bool {
        matches!(self.state, CaptureState::Recording(_))
    }

    pub(super) fn start(&mut self, generation: u64) {
        match self.state {
            CaptureState::Armed => self.state = CaptureState::Recording(generation),
            CaptureState::Recording(previous) if previous != generation => self.interrupt(),
            _ => {}
        }
    }

    pub(super) fn push(&mut self, generation: u64, samples: &[i16]) -> bool {
        if self.state != CaptureState::Recording(generation) {
            return false;
        }
        let count = samples.len().min(MAX_SAMPLES - self.samples.len());
        self.samples.extend_from_slice(&samples[..count]);
        if self.samples.len() == MAX_SAMPLES {
            self.state = CaptureState::Ready;
            self.end_reason = Some("limit");
            return true;
        }
        false
    }

    pub(super) fn finish(&mut self, generation: u64) {
        if self.state == CaptureState::Recording(generation) {
            self.complete("released");
        }
    }

    pub(super) fn interrupt(&mut self) {
        match self.state {
            CaptureState::Armed => self.cancel(),
            CaptureState::Recording(_) => self.complete("interrupted"),
            _ => {}
        }
    }

    fn complete(&mut self, reason: &'static str) {
        if self.samples.is_empty() {
            self.cancel();
        } else {
            self.state = CaptureState::Ready;
            self.end_reason = Some(reason);
        }
    }

    pub(super) fn cancel(&mut self) {
        *self = Self::default();
    }

    pub(super) fn samples_to_save(&self) -> Result<Vec<i16>, String> {
        if self.state != CaptureState::Ready || self.samples.is_empty() {
            return Err("尚无可保存的遥控器音频，请先录制一段语音。".to_owned());
        }
        Ok(self.samples.clone())
    }

    pub(super) fn mark_saved(&mut self, path: &Path) {
        self.saved_path = Some(path.to_string_lossy().into_owned());
    }
}

#[cfg(windows)]
pub(super) fn save_with_dialog(samples: &[i16]) -> Result<Option<PathBuf>, String> {
    use std::time::{SystemTime, UNIX_EPOCH};

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let Some(path) = rfd::FileDialog::new()
        .add_filter("WAV 音频", &["wav"])
        .set_file_name(format!("OpenDeskTools-遥控器音频-{timestamp}.wav"))
        .save_file()
    else {
        return Ok(None);
    };
    save_wav_to_path(&path, samples)
        .map_err(|error| format!("音频保存失败，请检查目标位置后重试：{error}"))?;
    Ok(Some(path))
}

#[cfg(not(windows))]
pub(super) fn save_with_dialog(_samples: &[i16]) -> Result<Option<PathBuf>, String> {
    Err("当前平台不支持原生音频保存对话框。".to_owned())
}

fn write_wav(writer: &mut impl Write, samples: &[i16]) -> std::io::Result<()> {
    let data_length = (samples.len() * 2) as u32;
    writer.write_all(b"RIFF")?;
    writer.write_all(&(36 + data_length).to_le_bytes())?;
    writer.write_all(b"WAVEfmt ")?;
    writer.write_all(&16_u32.to_le_bytes())?;
    writer.write_all(&1_u16.to_le_bytes())?;
    writer.write_all(&1_u16.to_le_bytes())?;
    writer.write_all(&SAMPLE_RATE.to_le_bytes())?;
    writer.write_all(&(SAMPLE_RATE * 2).to_le_bytes())?;
    writer.write_all(&2_u16.to_le_bytes())?;
    writer.write_all(&16_u16.to_le_bytes())?;
    writer.write_all(b"data")?;
    writer.write_all(&data_length.to_le_bytes())?;

    let mut buffer = [[0_u8; 2]; 4096];
    for chunk in samples.chunks(buffer.len()) {
        let bytes = &mut buffer[..chunk.len()];
        for (encoded, sample) in bytes.iter_mut().zip(chunk) {
            *encoded = sample.to_le_bytes();
        }
        writer.write_all(bytes.as_flattened())?;
    }
    Ok(())
}

pub(super) fn save_wav_to_path(path: &Path, samples: &[i16]) -> Result<(), std::io::Error> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("remote-audio.wav");
    let nonce = SAVE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(".{file_name}.{}.{}.tmp", std::process::id(), nonce));
    let result = (|| {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        let mut writer = BufWriter::new(file);
        write_wav(&mut writer, samples)?;
        writer.flush()?;
        writer.get_ref().sync_all()?;
        drop(writer);
        replace_file(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(windows)]
fn replace_file(source: &Path, destination: &Path) -> Result<(), std::io::Error> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    let source: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination: Vec<u16> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    if unsafe {
        MoveFileExW(
            source.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn replace_file(source: &Path, destination: &Path) -> Result<(), std::io::Error> {
    fs::rename(source, destination)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicitly_armed_generation_is_recorded_in_pcm_order() {
        let mut capture = AudioCapture::default();
        capture.start(1);
        capture.push(1, &[99]);
        assert_eq!(capture.snapshot().state, "idle");
        capture.arm().unwrap();
        capture.start(2);
        capture.push(1, &[99]);
        capture.push(2, &[1, -2]);
        assert!(capture.arm().is_err());
        capture.finish(1);
        assert_eq!(capture.snapshot().state, "recording");
        capture.push(2, &[3, -4]);
        capture.finish(2);
        assert_eq!(capture.samples_to_save().unwrap(), vec![1, -2, 3, -4]);
        assert_eq!(capture.snapshot().end_reason, Some("released"));
        capture.start(3);
        capture.push(3, &[99]);
        assert_eq!(capture.samples_to_save().unwrap(), vec![1, -2, 3, -4]);
    }

    #[test]
    fn capture_stops_exactly_at_sixty_seconds_and_does_not_collect_later_audio() {
        let mut capture = AudioCapture::default();
        capture.arm().unwrap();
        capture.start(1);
        assert!(!capture.push(1, &vec![7; MAX_SAMPLES - 2]));
        assert!(capture.push(1, &[1, 2, 3, 4]));
        capture.push(1, &[99]);
        capture.finish(1);
        capture.interrupt();
        let snapshot = capture.snapshot();
        assert_eq!(snapshot.state, "ready");
        assert_eq!(snapshot.sample_count, 960_000);
        assert_eq!(snapshot.sample_rate, 16_000);
        assert_eq!(snapshot.max_seconds, 60);
        assert_eq!(snapshot.end_reason, Some("limit"));
        assert_eq!(
            &capture.samples_to_save().unwrap()[MAX_SAMPLES - 2..],
            &[1, 2]
        );
    }

    #[test]
    fn interruptions_retain_partial_audio_and_clear_unstarted_or_empty_capture() {
        let mut capture = AudioCapture::default();
        capture.arm().unwrap();
        capture.interrupt();
        assert_eq!(capture.snapshot().state, "idle");
        capture.arm().unwrap();
        capture.start(1);
        capture.interrupt();
        assert_eq!(capture.snapshot().state, "idle");
        capture.arm().unwrap();
        capture.start(2);
        capture.push(2, &[1]);
        capture.start(3);
        assert_eq!(capture.snapshot().end_reason, Some("interrupted"));
        assert_eq!(capture.samples_to_save().unwrap(), vec![1]);
        capture.mark_saved(Path::new("sample.wav"));
        capture.arm().unwrap();
        assert!(capture.snapshot().saved_path.is_none());
        assert_eq!(capture.snapshot().sample_count, 0);
        capture.cancel();
        assert_eq!(capture.snapshot().state, "idle");
        assert!(capture.samples_to_save().is_err());
    }

    #[test]
    fn wav_header_and_samples_are_little_endian_pcm16_mono_at_sixteen_khz() {
        let mut bytes = Vec::new();
        write_wav(&mut bytes, &[i16::MIN, 0, i16::MAX]).unwrap();
        assert_eq!(bytes.len(), 50);
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), 42);
        assert_eq!(&bytes[8..16], b"WAVEfmt ");
        assert_eq!(u32::from_le_bytes(bytes[16..20].try_into().unwrap()), 16);
        assert_eq!(&bytes[20..24], &[1, 0, 1, 0]);
        assert_eq!(
            u32::from_le_bytes(bytes[24..28].try_into().unwrap()),
            16_000
        );
        assert_eq!(
            u32::from_le_bytes(bytes[28..32].try_into().unwrap()),
            32_000
        );
        assert_eq!(&bytes[32..40], &[2, 0, 16, 0, b'd', b'a', b't', b'a']);
        assert_eq!(u32::from_le_bytes(bytes[40..44].try_into().unwrap()), 6);
        assert_eq!(&bytes[44..], &[0, 128, 0, 0, 255, 127]);
    }

    #[test]
    fn wav_samples_keep_their_order_across_blocks_and_a_partial_tail() {
        let samples: Vec<i16> = (-4096..4097).collect();
        let mut bytes = Vec::new();
        write_wav(&mut bytes, &samples).unwrap();
        let payload = &bytes[44..];
        assert_eq!(payload.len(), samples.len() * 2);
        assert_eq!(
            payload.len(),
            u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize
        );
        assert!(payload
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(i16::from_le_bytes)
            .eq(samples));
    }

    #[test]
    fn atomic_wav_save_replaces_successfully_and_cleans_failed_temporary_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("sample.wav");
        fs::write(&path, b"previous").unwrap();
        save_wav_to_path(&path, &[1, -2]).unwrap();
        let saved = fs::read(&path).unwrap();
        assert_eq!(&saved[..4], b"RIFF");
        assert_eq!(&saved[44..], &[1, 0, 254, 255]);
        let invalid_destination = directory.path().join("directory.wav");
        fs::create_dir(&invalid_destination).unwrap();
        assert!(save_wav_to_path(&invalid_destination, &[3]).is_err());
        assert!(invalid_destination.is_dir());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);
    }
}
