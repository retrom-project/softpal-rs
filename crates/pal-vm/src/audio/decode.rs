//! Decode into the final shared allocation without a growing whole-track Vec.
use super::*;
use symphonia::core::{
    audio::SampleBuffer,
    codecs::{
        CODEC_TYPE_PCM_F32LE, CODEC_TYPE_PCM_F64LE, CODEC_TYPE_PCM_S16LE, CODEC_TYPE_PCM_S24LE,
        CODEC_TYPE_PCM_S32LE, CODEC_TYPE_PCM_U8, CODEC_TYPE_VORBIS,
    },
    errors::Error,
    io::MediaSourceStream,
};

// Bound both container hints and measured output before allocating PCM. A
// malformed declaration cannot request an allocation near the WASM heap limit.
const MAX_DECODED_FRAMES: usize = 32 * 1024 * 1024;

#[cfg(test)]
std::thread_local! {
    static DECODE_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) fn decode_static(bytes: &[u8]) -> anyhow::Result<StaticSoundData> {
    let payload = super::unwrap_ogg_bytes(bytes).map_or(bytes, |(ogg, _)| ogg);
    let encoded: Arc<[u8]> = Arc::from(payload);
    if let Some((count, rate)) = container_frame_count(encoded.clone())? {
        if let Some(data) = decode_into_shared(encoded.clone(), count, rate)? {
            return Ok(data);
        }
    }
    decode_counted(encoded)
}

pub(super) fn container_frame_count(encoded: Arc<[u8]>) -> anyhow::Result<Option<(usize, u32)>> {
    let ogg = encoded.starts_with(b"OggS");
    let wave = encoded.starts_with(b"RIFF") && encoded.get(8..12) == Some(b"WAVE");
    if !ogg && !wave {
        return Ok(None);
    }
    let stream = MediaSourceStream::new(Box::new(Cursor::new(encoded)), Default::default());
    let mut format = symphonia::default::get_probe()
        .format(
            &Default::default(),
            stream,
            &Default::default(),
            &Default::default(),
        )?
        .format;
    let Some(track) = format.default_track() else {
        return Ok(None);
    };
    let params = &track.codec_params;
    let exact_codec = (ogg && params.codec == CODEC_TYPE_VORBIS)
        || (wave
            && matches!(
                params.codec,
                CODEC_TYPE_PCM_U8
                    | CODEC_TYPE_PCM_S16LE
                    | CODEC_TYPE_PCM_S24LE
                    | CODEC_TYPE_PCM_S32LE
                    | CODEC_TYPE_PCM_F32LE
                    | CODEC_TYPE_PCM_F64LE
            ));
    if !exact_codec
        || !params
            .channels
            .is_some_and(|channels| matches!(channels.count(), 1 | 2))
    {
        return Ok(None);
    }
    let Some(rate) = params.sample_rate.filter(|rate| *rate != 0) else {
        return Ok(None);
    };
    let declared = params.n_frames;
    let track_id = track.id;
    let count = if ogg {
        // The final granule describes the encoded timeline, including offsets
        // and padding. It can differ from non-gapless decoder output. The Ogg
        // reader obtains Vorbis packet durations from mode/block-size headers,
        // without decoding PCM; sum those same blocks before allocating.
        let mut count = 0usize;
        loop {
            let packet = match format.next_packet() {
                Ok(packet) => packet,
                Err(Error::IoError(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                    break
                }
                Err(error) => return Err(error.into()),
            };
            if packet.track_id() != track_id {
                continue;
            }
            let duration = usize::try_from(packet.block_dur())
                .map_err(|_| anyhow::anyhow!("audio packet duration overflow"))?;
            count = count
                .checked_add(duration)
                .ok_or_else(|| anyhow::anyhow!("decoded audio length overflow"))?;
            anyhow::ensure!(
                count <= MAX_DECODED_FRAMES,
                "decoded audio frame count exceeds capacity"
            );
        }
        count
    } else {
        let Some(count) = declared.and_then(|count| usize::try_from(count).ok()) else {
            return Ok(None);
        };
        count
    };
    if checked_frame_count(count).is_err() {
        return Ok(None);
    }
    Ok(Some((count, rate)))
}

fn checked_frame_count(count: usize) -> anyhow::Result<()> {
    anyhow::ensure!(
        count != 0 && count <= MAX_DECODED_FRAMES,
        "decoded audio frame count exceeds capacity"
    );
    count
        .checked_mul(std::mem::size_of::<Frame>())
        .ok_or_else(|| anyhow::anyhow!("decoded audio allocation overflow"))?;
    Ok(())
}

fn decode_counted(encoded: Arc<[u8]>) -> anyhow::Result<StaticSoundData> {
    let mut count = 0usize;
    let sample_rate = visit_frames(encoded.clone(), |frames| {
        count = count
            .checked_add(frames.len())
            .ok_or_else(|| anyhow::anyhow!("decoded audio length overflow"))?;
        anyhow::ensure!(
            count <= MAX_DECODED_FRAMES,
            "decoded audio frame count exceeds capacity"
        );
        Ok(())
    })?;
    decode_into_shared(encoded, count, sample_rate)?
        .ok_or_else(|| anyhow::anyhow!("audio format changed between decode passes"))
}

/// A metadata mismatch drops the partially initialized buffer and lets the
/// caller count the immutable stream. It never exposes uninitialized frames.
fn decode_into_shared(
    encoded: Arc<[u8]>,
    count: usize,
    sample_rate: u32,
) -> anyhow::Result<Option<StaticSoundData>> {
    checked_frame_count(count)?;
    let mut output = Arc::<[Frame]>::new_uninit_slice(count);
    let storage = Arc::get_mut(&mut output).expect("new audio allocation is unique");
    let mut written = 0usize;
    let mut mismatch = false;
    let decoded_rate = visit_frames(encoded, |frames| {
        let end = written
            .checked_add(frames.len())
            .ok_or_else(|| anyhow::anyhow!("decoded audio length overflow"))?;
        if end > storage.len() {
            mismatch = true;
            anyhow::bail!("decoded audio exceeds its declared frame count");
        }
        for (dst, frame) in storage[written..end].iter_mut().zip(frames) {
            dst.write(*frame);
        }
        written = end;
        Ok(())
    });
    if mismatch {
        return Ok(None);
    }
    let decoded_rate = decoded_rate?;
    if written != count || sample_rate != decoded_rate {
        return Ok(None);
    }
    // Every Frame was initialized above. A failed or inconsistent decode drops
    // only MaybeUninit values, including when container metadata was incorrect.
    let frames = unsafe { output.assume_init() };
    Ok(Some(StaticSoundData {
        sample_rate,
        frames,
        settings: StaticSoundSettings::new(),
        slice: None,
    }))
}

pub(super) fn visit_frames(
    encoded: Arc<[u8]>,
    mut visit: impl FnMut(&[Frame]) -> anyhow::Result<()>,
) -> anyhow::Result<u32> {
    #[cfg(test)]
    DECODE_PASSES.with(|passes| passes.set(passes.get() + 1));
    let stream = MediaSourceStream::new(Box::new(Cursor::new(encoded)), Default::default());
    let mut format = symphonia::default::get_probe()
        .format(
            &Default::default(),
            stream,
            &Default::default(),
            &Default::default(),
        )?
        .format;
    let track = format
        .default_track()
        .ok_or_else(|| anyhow::anyhow!("no default audio track"))?;
    let track_id = track.id;
    let rate = track
        .codec_params
        .sample_rate
        .ok_or_else(|| anyhow::anyhow!("unknown sample rate"))?;
    let mut decoder =
        symphonia::default::get_codecs().make(&track.codec_params, &Default::default())?;
    let mut frames = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(Error::IoError(err)) if err.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(err) => return Err(err.into()),
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = decoder.decode(&packet)?;
        let channels = decoded.spec().channels.count();
        anyhow::ensure!(
            matches!(channels, 1 | 2),
            "unsupported audio channel configuration"
        );
        let mut samples = SampleBuffer::<f32>::new(decoded.capacity() as u64, *decoded.spec());
        samples.copy_interleaved_ref(decoded);
        frames.clear();
        frames.extend(samples.samples().chunks_exact(channels).map(|sample| {
            Frame::new(sample[0], if channels == 1 { sample[0] } else { sample[1] })
        }));
        visit(&frames)?;
    }
    Ok(rate)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pcm16_wave(samples: &[i16]) -> Vec<u8> {
        let data_bytes = (samples.len() * 2) as u32;
        let mut bytes = b"RIFF".to_vec();
        bytes.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        bytes.extend_from_slice(&8000u32.to_le_bytes());
        bytes.extend_from_slice(&16000u32.to_le_bytes());
        bytes.extend_from_slice(b"\x02\0\x10\0data");
        bytes.extend_from_slice(&data_bytes.to_le_bytes());
        for sample in samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn known_pcm_wave_decodes_once_with_the_same_sample_timeline() {
        let samples = [0, 1000, i16::MIN, i16::MAX];
        let bytes = pcm16_wave(&samples);
        DECODE_PASSES.with(|passes| passes.set(0));
        let actual = decode_static(&bytes).unwrap();
        assert_eq!(DECODE_PASSES.with(|passes| passes.get()), 1);
        assert_eq!(actual.sample_rate, 8000);
        assert_eq!(actual.frames.len(), samples.len());
        for (frame, sample) in actual.frames.iter().zip(samples) {
            assert_eq!(*frame, Frame::from_mono(f32::from(sample) / 32768.0));
        }
    }

    #[test]
    fn known_vorbis_frame_count_decodes_only_once_and_preserves_pcm() {
        let bytes = include_bytes!("../../tests/fixtures/stereo-tones.ogg");
        let mut expected = Vec::new();
        let rate = visit_frames(Arc::from(bytes.as_slice()), |frames| {
            expected.extend_from_slice(frames);
            Ok(())
        })
        .unwrap();
        DECODE_PASSES.with(|passes| passes.set(0));
        let actual = decode_static(bytes).unwrap();
        assert_eq!(actual.sample_rate, rate);
        assert_eq!(actual.frames.as_ref(), expected.as_slice());
        assert_eq!(
            DECODE_PASSES.with(|passes| passes.get()),
            1,
            "loading a known-length track must not decode the whole clip just to count it"
        );
    }

    #[test]
    fn ogg_granule_disagreement_does_not_decode_the_whole_track_three_times() {
        let mut bytes = include_bytes!("../../tests/fixtures/stereo-tones.ogg").to_vec();
        let mut page = 0;
        let last = loop {
            assert_eq!(&bytes[page..page + 4], b"OggS");
            let segments = bytes[page + 26] as usize;
            let length = 27
                + segments
                + bytes[page + 27..page + 27 + segments]
                    .iter()
                    .map(|size| *size as usize)
                    .sum::<usize>();
            if page + length == bytes.len() {
                break page;
            }
            page += length;
        };
        let granule = u64::from_le_bytes(bytes[last + 6..last + 14].try_into().unwrap());
        // Keep the initial audio page unchanged, and move the final granule
        // beyond codec padding. Packet PCM remains unchanged, while the
        // container's declared duration now overstates its actual frame count.
        bytes[last + 6..last + 14].copy_from_slice(&(granule + 16384).to_le_bytes());
        bytes[last + 22..last + 26].fill(0);
        let mut crc = 0u32;
        for byte in &bytes[last..] {
            crc ^= u32::from(*byte) << 24;
            for _ in 0..8 {
                crc = (crc << 1)
                    ^ if crc & 0x8000_0000 != 0 {
                        0x04c1_1db7
                    } else {
                        0
                    };
            }
        }
        bytes[last + 22..last + 26].copy_from_slice(&crc.to_le_bytes());
        let mut expected = Vec::new();
        visit_frames(Arc::from(bytes.as_slice()), |frames| {
            expected.extend_from_slice(frames);
            Ok(())
        })
        .unwrap();
        DECODE_PASSES.with(|passes| passes.set(0));
        let actual = decode_static(&bytes).unwrap();
        assert_eq!(actual.frames.as_ref(), expected.as_slice());
        assert_eq!(
            DECODE_PASSES.with(|passes| passes.get()),
            1,
            "a container granule discrepancy must not add a speculative whole-track decode"
        );
    }

    #[test]
    fn incorrect_audio_hints_are_discarded_and_fallback_preserves_pcm() {
        let encoded: Arc<[u8]> =
            Arc::from(include_bytes!("../../tests/fixtures/stereo-tones.ogg").as_slice());
        let (count, rate) = container_frame_count(encoded.clone()).unwrap().unwrap();
        for (frames, sample_rate) in [(count - 1, rate), (count + 1, rate), (count, rate + 1)] {
            assert!(decode_into_shared(encoded.clone(), frames, sample_rate)
                .unwrap()
                .is_none());
        }
        let counted = decode_counted(encoded).unwrap();
        let hinted =
            decode_static(include_bytes!("../../tests/fixtures/stereo-tones.ogg")).unwrap();
        assert_eq!(counted.frames, hinted.frames);
        assert_eq!(counted.sample_rate, hinted.sample_rate);
    }

    #[test]
    fn audio_capacity_is_checked_before_allocating_a_declared_track() {
        assert!(checked_frame_count(0).is_err());
        assert!(checked_frame_count(MAX_DECODED_FRAMES).is_ok());
        assert!(checked_frame_count(MAX_DECODED_FRAMES + 1).is_err());
        assert!(checked_frame_count(usize::MAX).is_err());
        assert!(decode_into_shared(Arc::from([]), MAX_DECODED_FRAMES + 1, 48_000).is_err());
    }
}
