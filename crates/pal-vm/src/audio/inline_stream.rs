//! Zero-thread incremental Ogg Vorbis sound for single-threaded hosts (e.g. wasm32).
//! Avoids blocking the main thread with whole-track PCM decoding on BGM load while
//! preserving sample-accurate loop regions, volume, panning, and playback rate.
use std::io::Cursor;
use std::sync::atomic::{AtomicU32, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use kira::info::Info;
use kira::sound::{EndPosition, PlaybackPosition, PlaybackState, Region, Sound, SoundData};
use kira::{Decibels, Frame, Tween};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::Decoder as CodecDecoder;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;

use super::{PcmSourceFormat, decode, source_format};

const MAX_BUFFER_DROP_THRESHOLD: usize = 2048;

#[derive(Clone)]
pub(super) struct InlineOggAsset {
    encoded: Arc<[u8]>,
    pub(super) sample_rate: u32,
    pub(super) frame_count: usize,
    pub(super) source_format: PcmSourceFormat,
}

impl InlineOggAsset {
    pub(super) fn new(bytes: &[u8]) -> anyhow::Result<Option<Self>> {
        let Some((ogg, _)) = super::unwrap_ogg_bytes(bytes) else {
            return Ok(None);
        };
        let encoded: Arc<[u8]> = Arc::from(ogg);
        let Some((frame_count, sample_rate)) = decode::container_frame_count(encoded.clone())?
        else {
            return Ok(None);
        };
        let source_format =
            source_format::describe_decoded_source_arc(encoded.clone(), sample_rate, frame_count)?;
        Ok(Some(Self {
            encoded,
            sample_rate,
            frame_count,
            source_format,
        }))
    }

    pub(super) fn sound_data(&self) -> InlineOggData {
        InlineOggData {
            asset: self.clone(),
            start_frame: 0,
            end_frame: self.frame_count,
            loop_region: None,
            volume_db: 0.0,
            panning: 0.0,
            playback_rate: 1.0,
        }
    }
}

pub(super) struct InlineOggData {
    asset: InlineOggAsset,
    start_frame: usize,
    end_frame: usize,
    loop_region: Option<(usize, usize)>,
    volume_db: f32,
    panning: f32,
    playback_rate: f64,
}

impl InlineOggData {
    pub(super) fn volume(mut self, db: f32) -> Self {
        self.volume_db = db;
        self
    }

    pub(super) fn panning(mut self, pan: f32) -> Self {
        self.panning = pan;
        self
    }

    pub(super) fn playback_rate(mut self, rate: f64) -> Self {
        self.playback_rate = rate.max(0.0);
        self
    }

    pub(super) fn start_position(mut self, pos: PlaybackPosition) -> Self {
        self.start_frame = position_to_frames(pos, self.asset.sample_rate)
            .min(self.asset.frame_count);
        self
    }

    pub(super) fn slice_end(mut self, limit: usize) -> Self {
        self.end_frame = limit.min(self.asset.frame_count);
        self
    }

    pub(super) fn loop_region(mut self, region: Region) -> Self {
        self.loop_region = resolve_region(region, self.asset.sample_rate, self.end_frame);
        self
    }
}

struct InlineControl {
    volume_db: f32,
    panning: f32,
    playback_rate: f64,
    loop_region: Option<(usize, usize)>,
    end_frame: usize,
}

pub(super) struct InlineOggHandle {
    control: Arc<Mutex<InlineControl>>,
    sample_rate: u32,
    position_frames: Arc<AtomicU32>,
    finished: Arc<AtomicU8>,
}

impl InlineOggHandle {
    pub(super) fn state(&self) -> PlaybackState {
        if self.finished.load(Ordering::Acquire) != 0 {
            PlaybackState::Stopped
        } else {
            PlaybackState::Playing
        }
    }

    pub(super) fn position(&self) -> f64 {
        f64::from(self.position_frames.load(Ordering::Acquire)) / f64::from(self.sample_rate)
    }

    pub(super) fn set_loop_region(&mut self, region: Option<Region>) {
        if let Ok(mut ctrl) = self.control.lock() {
            let end_frame = ctrl.end_frame;
            ctrl.loop_region = region.and_then(|r| resolve_region(r, self.sample_rate, end_frame));
        }
    }

    pub(super) fn set_volume(&mut self, value: f32, _tween: Tween) {
        if let Ok(mut ctrl) = self.control.lock() {
            ctrl.volume_db = value;
        }
    }

    pub(super) fn set_panning(&mut self, value: f32, _tween: Tween) {
        if let Ok(mut ctrl) = self.control.lock() {
            ctrl.panning = value;
        }
    }

    pub(super) fn set_playback_rate(&mut self, value: f64, _tween: Tween) {
        if let Ok(mut ctrl) = self.control.lock() {
            ctrl.playback_rate = value.max(0.0);
        }
    }
}

struct InlineOggSound {
    encoded: Arc<[u8]>,
    format: Box<dyn FormatReader>,
    codec: Box<dyn CodecDecoder>,
    track_id: u32,
    sample_rate: u32,
    end_frame: usize,
    decoded_origin: usize,
    buf: Vec<Frame>,
    cursor: f64,
    eof: bool,
    volume_gain: f32,
    panning: f32,
    playback_rate: f64,
    loop_region: Option<(usize, usize)>,
    control: Arc<Mutex<InlineControl>>,
    position_frames: Arc<AtomicU32>,
    finished: Arc<AtomicU8>,
}

fn open_vorbis_decoder(
    encoded: Arc<[u8]>,
) -> anyhow::Result<(Box<dyn FormatReader>, Box<dyn CodecDecoder>, u32)> {
    let stream = MediaSourceStream::new(Box::new(Cursor::new(encoded)), Default::default());
    let format = symphonia::default::get_probe()
        .format(
            &Default::default(),
            stream,
            &Default::default(),
            &Default::default(),
        )?
        .format;
    let track = format
        .default_track()
        .ok_or_else(|| anyhow::anyhow!("streaming Ogg has no default track"))?;
    let track_id = track.id;
    let codec = symphonia::default::get_codecs().make(&track.codec_params, &Default::default())?;
    Ok((format, codec, track_id))
}

impl SoundData for InlineOggData {
    type Error = anyhow::Error;
    type Handle = InlineOggHandle;

    fn into_sound(self) -> Result<(Box<dyn Sound>, Self::Handle), Self::Error> {
        let (format, codec, track_id) = open_vorbis_decoder(self.asset.encoded.clone())?;
        let end_frame = self.end_frame.min(self.asset.frame_count);
        let start_frame = self.start_frame.min(end_frame);
        let control = Arc::new(Mutex::new(InlineControl {
            volume_db: self.volume_db,
            panning: self.panning,
            playback_rate: self.playback_rate,
            loop_region: self.loop_region,
            end_frame,
        }));
        let position_frames = Arc::new(AtomicU32::new(start_frame.min(u32::MAX as usize) as u32));
        let finished = Arc::new(AtomicU8::new(u8::from(start_frame >= end_frame)));
        let mut sound = InlineOggSound {
            encoded: self.asset.encoded,
            format,
            codec,
            track_id,
            sample_rate: self.asset.sample_rate,
            end_frame,
            decoded_origin: 0,
            buf: Vec::new(),
            cursor: start_frame as f64,
            eof: false,
            volume_gain: Decibels(self.volume_db).as_amplitude(),
            panning: self.panning,
            playback_rate: self.playback_rate,
            loop_region: self.loop_region,
            control: control.clone(),
            position_frames: position_frames.clone(),
            finished: finished.clone(),
        };
        if start_frame > 0 && start_frame < end_frame {
            sound.seek_to_frame(start_frame);
        }
        let handle = InlineOggHandle {
            control,
            sample_rate: self.asset.sample_rate,
            position_frames,
            finished,
        };
        Ok((Box::new(sound), handle))
    }
}

impl InlineOggSound {
    fn decode_next_packet(&mut self) -> bool {
        if self.eof {
            return false;
        }
        loop {
            let packet = match self.format.next_packet() {
                Ok(packet) => packet,
                Err(SymphoniaError::IoError(err))
                    if err.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    self.eof = true;
                    return false;
                }
                Err(err) => {
                    log::warn!("inline Ogg stream packet error: {err}");
                    self.eof = true;
                    return false;
                }
            };
            if packet.track_id() != self.track_id {
                continue;
            }
            let decoded = match self.codec.decode(&packet) {
                Ok(decoded) => decoded,
                Err(SymphoniaError::DecodeError(_)) => continue,
                Err(err) => {
                    log::warn!("inline Ogg stream decode error: {err}");
                    self.eof = true;
                    return false;
                }
            };
            let channels = decoded.spec().channels.count();
            if !matches!(channels, 1 | 2) {
                self.eof = true;
                return false;
            }
            let capacity = decoded.capacity() as u64;
            if capacity == 0 {
                continue;
            }
            let mut samples = SampleBuffer::<f32>::new(capacity, *decoded.spec());
            samples.copy_interleaved_ref(decoded);
            let slice = samples.samples();
            if slice.is_empty() {
                continue;
            }
            self.buf.extend(slice.chunks_exact(channels).map(|s| {
                Frame::new(s[0], if channels == 1 { s[0] } else { s[1] })
            }));
            return true;
        }
    }

    fn reset_to_start(&mut self) -> bool {
        match open_vorbis_decoder(self.encoded.clone()) {
            Ok((format, codec, track_id)) => {
                self.format = format;
                self.codec = codec;
                self.track_id = track_id;
                self.decoded_origin = 0;
                self.buf.clear();
                self.eof = false;
                true
            }
            Err(err) => {
                log::warn!("inline Ogg stream reopen failed: {err}");
                self.eof = true;
                false
            }
        }
    }

    fn seek_to_frame(&mut self, target: usize) {
        self.cursor = target as f64;
        if target == 0 {
            let _ = self.reset_to_start();
            return;
        }
        // If the target still lives in our decoded window, reuse it immediately.
        if target >= self.decoded_origin && target < self.decoded_origin + self.buf.len() {
            return;
        }
        // Try coarse container seek for deeper offsets so looping long tracks
        // stays sub-millisecond; short offsets reopen directly for exact framing.
        if target >= 8192 {
            let seek_ts = target.saturating_sub(2048) as u64;
            if let Ok(seeked) = self.format.seek(
                SeekMode::Coarse,
                SeekTo::TimeStamp {
                    ts: seek_ts,
                    track_id: self.track_id,
                },
            ) {
                let actual = seeked.actual_ts as usize;
                if actual <= target {
                    self.codec.reset();
                    self.buf.clear();
                    self.decoded_origin = actual;
                    self.eof = false;
                    while self.decoded_origin + self.buf.len() <= target {
                        if !self.decode_next_packet() {
                            break;
                        }
                        if target > self.decoded_origin + MAX_BUFFER_DROP_THRESHOLD {
                            let drop_n = (target - self.decoded_origin).min(self.buf.len());
                            self.buf.drain(..drop_n);
                            self.decoded_origin += drop_n;
                        }
                    }
                    if !self.eof && self.decoded_origin + self.buf.len() > target {
                        return;
                    }
                }
            }
        }
        // Fallback: reopen from 0 and step forward until `target`.
        if !self.reset_to_start() {
            return;
        }
        while self.decoded_origin + self.buf.len() <= target {
            if !self.decode_next_packet() {
                break;
            }
            if target > self.decoded_origin + MAX_BUFFER_DROP_THRESHOLD {
                let drop_n = (target - self.decoded_origin).min(self.buf.len());
                self.buf.drain(..drop_n);
                self.decoded_origin += drop_n;
            }
        }
    }

    fn sample_at(&mut self, index: usize) -> Option<Frame> {
        if index < self.decoded_origin {
            self.seek_to_frame(index);
        }
        while self.decoded_origin + self.buf.len() <= index {
            if !self.decode_next_packet() {
                return None;
            }
        }
        self.buf.get(index - self.decoded_origin).copied()
    }

    fn trim_consumed(&mut self, keep_from: usize) {
        if keep_from > self.decoded_origin + MAX_BUFFER_DROP_THRESHOLD {
            let drop_n = (keep_from - self.decoded_origin).min(self.buf.len());
            self.buf.drain(..drop_n);
            self.decoded_origin += drop_n;
        }
    }
}

impl Sound for InlineOggSound {
    fn on_start_processing(&mut self) {
        if let Ok(ctrl) = self.control.lock() {
            self.volume_gain = Decibels(ctrl.volume_db).as_amplitude();
            self.panning = ctrl.panning;
            self.playback_rate = ctrl.playback_rate;
            self.loop_region = ctrl.loop_region;
        }
    }

    fn process(&mut self, out: &mut [Frame], dt: f64, _info: &Info) {
        if self.finished.load(Ordering::Acquire) != 0 {
            out.fill(Frame::ZERO);
            return;
        }
        let step = dt * f64::from(self.sample_rate) * self.playback_rate;
        let pan = self.panning.into();
        for slot in out.iter_mut() {
            if let Some((loop_start, loop_end)) = self.loop_region {
                if loop_end > loop_start && self.cursor >= loop_end as f64 {
                    let overshoot = self.cursor - loop_end as f64;
                    let span = (loop_end - loop_start) as f64;
                    let wrapped = loop_start as f64 + overshoot.rem_euclid(span);
                    self.seek_to_frame(wrapped.floor() as usize);
                    self.cursor = wrapped;
                }
            }
            if self.cursor >= self.end_frame as f64 {
                self.finished.store(1, Ordering::Release);
                *slot = Frame::ZERO;
                continue;
            }
            let idx = self.cursor.floor() as usize;
            let frac = (self.cursor - idx as f64) as f32;
            let Some(f0) = self.sample_at(idx) else {
                if let Some((loop_start, loop_end)) = self.loop_region {
                    if loop_end > loop_start && idx > loop_start {
                        self.seek_to_frame(loop_start);
                        if let Some(restarted) = self.sample_at(loop_start) {
                            *slot = (restarted * self.volume_gain).panned(pan);
                            self.cursor = loop_start as f64 + step;
                            continue;
                        }
                    }
                }
                self.finished.store(1, Ordering::Release);
                *slot = Frame::ZERO;
                continue;
            };
            let next_idx = idx + 1;
            let f1 = if next_idx < self.end_frame {
                self.sample_at(next_idx).unwrap_or(f0)
            } else {
                f0
            };
            let sample = f0 * (1.0 - frac) + f1 * frac;
            *slot = (sample * self.volume_gain).panned(pan);
            self.cursor += step;
        }
        let keep = self.cursor.floor() as usize;
        self.trim_consumed(keep);
        self.position_frames
            .store(keep.min(u32::MAX as usize) as u32, Ordering::Release);
    }

    fn finished(&self) -> bool {
        self.finished.load(Ordering::Acquire) != 0
    }
}

fn position_to_frames(pos: PlaybackPosition, sample_rate: u32) -> usize {
    match pos {
        PlaybackPosition::Samples(samples) => samples,
        PlaybackPosition::Seconds(seconds) => (seconds.max(0.0) * f64::from(sample_rate)).round() as usize,
    }
}

fn resolve_region(region: Region, sample_rate: u32, end_frame: usize) -> Option<(usize, usize)> {
    let start = position_to_frames(region.start, sample_rate).min(end_frame);
    let end = match region.end {
        EndPosition::EndOfAudio => end_frame,
        EndPosition::Custom(pos) => position_to_frames(pos, sample_rate).min(end_frame),
    };
    (end > start).then_some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_ogg_stream_matches_static_pcm_and_loops_cleanly() {
        let bytes = include_bytes!("../../tests/fixtures/stereo-tones.ogg");
        let static_data = decode::decode_static(bytes).expect("static decode");
        let asset = InlineOggAsset::new(bytes)
            .expect("inline asset")
            .expect("vorbis ogg supported");
        assert_eq!(asset.sample_rate, static_data.sample_rate);
        assert_eq!(asset.frame_count, static_data.frames.len());

        let (mut sound, handle) = asset.sound_data().into_sound().expect("into sound");
        let info = kira::info::MockInfoBuilder::new().build();
        sound.on_start_processing();
        let dt = 1.0 / f64::from(asset.sample_rate);
        let mut rendered = vec![Frame::ZERO; 512];
        sound.process(&mut rendered, dt, &info);
        for (idx, (actual, expected)) in rendered.iter().zip(static_data.frames.iter()).enumerate() {
            assert!(
                (actual.left - expected.left).abs() < 1e-4
                    && (actual.right - expected.right).abs() < 1e-4,
                "sample mismatch at {idx}: actual={actual:?} expected={expected:?}"
            );
        }
        assert_eq!(handle.state(), PlaybackState::Playing);
        assert!(handle.position() > 0.0);

        // Verify loop wraparound across a custom loop region without finishing.
        let loop_start = 100;
        let loop_end = 400.min(asset.frame_count);
        let (mut looped, loop_handle) = asset
            .sound_data()
            .loop_region(Region {
                start: PlaybackPosition::Samples(loop_start),
                end: EndPosition::Custom(PlaybackPosition::Samples(loop_end)),
            })
            .into_sound()
            .expect("looped sound");
        looped.on_start_processing();
        let mut out = vec![Frame::ZERO; 1024];
        looped.process(&mut out, dt, &info);
        assert!(!looped.finished());
        assert_eq!(loop_handle.state(), PlaybackState::Playing);
        assert!(out[500..].iter().any(|f| f.left.abs() > 1e-4 || f.right.abs() > 1e-4));
    }

    #[test]
    fn inline_ogg_stream_finishes_at_slice_end() {
        let bytes = include_bytes!("../../tests/fixtures/stereo-tones.ogg");
        let asset = InlineOggAsset::new(bytes)
            .expect("inline asset")
            .expect("vorbis ogg supported");
        let limit = 256.min(asset.frame_count);
        let (mut sound, handle) = asset
            .sound_data()
            .slice_end(limit)
            .into_sound()
            .expect("sliced sound");
        let info = kira::info::MockInfoBuilder::new().build();
        sound.on_start_processing();
        let dt = 1.0 / f64::from(asset.sample_rate);
        let mut out = vec![Frame::ZERO; limit + 64];
        sound.process(&mut out, dt, &info);
        assert!(sound.finished());
        assert_eq!(handle.state(), PlaybackState::Stopped);
        assert!(out[limit + 1..].iter().all(|f| *f == Frame::ZERO));
    }

    #[test]
    fn inline_ogg_stream_unwraps_softpal_bgm_header() {
        let raw = include_bytes!("../../tests/fixtures/stereo-tones.ogg");
        let static_data = decode::decode_static(raw).expect("static decode");
        let mut wrapped = Vec::with_capacity(12 + raw.len());
        wrapped.extend_from_slice(b"BGM ");
        wrapped.extend_from_slice(&400u32.to_le_bytes());
        wrapped.extend_from_slice(&1600u32.to_le_bytes());
        wrapped.extend_from_slice(raw);

        let (unwrapped, loop_bytes) = super::super::unwrap_ogg_bytes(&wrapped).expect("BGM wrapper");
        assert_eq!(unwrapped, raw.as_slice());
        assert_eq!(loop_bytes, Some((400, 1600)));

        let asset = InlineOggAsset::new(&wrapped)
            .expect("inline asset")
            .expect("BGM-wrapped vorbis supported");
        assert_eq!(asset.sample_rate, static_data.sample_rate);
        assert_eq!(asset.frame_count, static_data.frames.len());
        assert_eq!(asset.source_format.kind, super::super::PcmSourceKind::Ogg);
        assert_eq!(asset.source_format.seek_bytes_per_frame, 4);

        let (mut sound, _) = asset.sound_data().into_sound().expect("into sound");
        let info = kira::info::MockInfoBuilder::new().build();
        sound.on_start_processing();
        let mut rendered = vec![Frame::ZERO; 128];
        sound.process(&mut rendered, 1.0 / f64::from(asset.sample_rate), &info);
        for (actual, expected) in rendered.iter().zip(static_data.frames.iter()) {
            assert!((actual.left - expected.left).abs() < 1e-4);
            assert!((actual.right - expected.right).abs() < 1e-4);
        }
    }
}
