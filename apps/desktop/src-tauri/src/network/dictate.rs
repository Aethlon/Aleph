//! `POST /api/v1/dictate`: voice input for the remote console.
//!
//! The console records with `MediaRecorder`, decodes and resamples the take in
//! the browser (`AudioContext` + `OfflineAudioContext`) and posts 16 kHz mono
//! WAV. The daemon links no audio codec, so compressed containers
//! (`webm`, `ogg`, `mp4`) cannot be decoded here: they are part of the declared
//! contract but are refused with a clean 415 instead of being mis-decoded.
//! WAV (PCM 8/16/24/32-bit, float 32/64, any rate/channel count) is decoded,
//! downmixed, resampled to 16 kHz and handed to the existing dictation engine.
//!
//! Audio and transcript content are never logged.

use axum::http::StatusCode;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use serde::{Deserialize, Serialize};

use crate::dictation::{RemoteTranscribeError, RemoteTranscript};

/// Largest accepted recording, decoded (8 MB).
pub const MAX_AUDIO_BYTES: usize = 8 * 1024 * 1024;
/// Largest accepted recording length (120 s).
pub const MAX_AUDIO_MS: u64 = 120_000;
/// Base64 is 4/3 of the payload; leave room for the JSON envelope.
pub const MAX_BODY_BYTES: usize = (MAX_AUDIO_BYTES / 3) * 4 + 4096;

const TARGET_RATE: u32 = 16_000;
const PCM16_BYTES_PER_MS: usize = (TARGET_RATE as usize) * 2 / 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioFormat {
    Wav,
    Webm,
    Ogg,
    Mp4,
}

impl AudioFormat {
    fn parse(value: &str) -> Result<Self, DictateError> {
        // Clients send either the bare container (`webm`) or a full MIME type
        // (`audio/webm;codecs=opus`); only the container matters here.
        let value = value
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        match value.as_str() {
            "wav" | "wave" | "x-wav" => Ok(Self::Wav),
            "webm" => Ok(Self::Webm),
            "ogg" | "oga" | "opus" => Ok(Self::Ogg),
            "mp4" | "m4a" | "aac" => Ok(Self::Mp4),
            _ => Err(DictateError::BadRequest(
                "format must be one of webm, ogg, wav or mp4.",
            )),
        }
    }
}

#[derive(Debug, Deserialize)]
struct DictateRequest {
    audio: String,
    format: String,
    #[serde(default)]
    sample_rate: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DictateResponse {
    pub text: String,
    pub engine: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DictateError {
    BadRequest(&'static str),
    UnsupportedFormat(&'static str),
    TooLarge(&'static str),
    TooLong,
    Unavailable(String),
    Busy,
    Failed(String),
}

impl DictateError {
    pub fn status(&self) -> StatusCode {
        match self {
            Self::BadRequest(_) => StatusCode::BAD_REQUEST,
            Self::UnsupportedFormat(_) => StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Self::TooLarge(_) | Self::TooLong => StatusCode::PAYLOAD_TOO_LARGE,
            Self::Unavailable(_) => StatusCode::NOT_IMPLEMENTED,
            Self::Busy => StatusCode::TOO_MANY_REQUESTS,
            Self::Failed(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::BadRequest(_) => "bad_request",
            Self::UnsupportedFormat(_) => "unsupported_format",
            Self::TooLarge(_) => "too_large",
            Self::TooLong => "too_long",
            Self::Unavailable(_) => "unavailable",
            Self::Busy => "busy",
            Self::Failed(_) => "failed",
        }
    }

    /// Short user-facing reason. Engine failures are already curated by the
    /// dictation layer; nothing here carries a path, token or stack trace.
    pub fn reason(&self) -> &str {
        match self {
            Self::BadRequest(reason) | Self::UnsupportedFormat(reason) | Self::TooLarge(reason) => {
                reason
            }
            Self::TooLong => "That recording is too long. The limit is 120 seconds.",
            Self::Unavailable(reason) => reason,
            Self::Busy => "Voice input is already transcribing another recording.",
            Self::Failed(reason) => reason,
        }
    }
}

/// Decode, bound and transcribe one request body.
///
/// `transcribe` is the engine call, injected so the route's contract can be
/// tested without a speech model: it receives 16 kHz mono PCM16 and returns
/// the engine's transcript.
pub async fn transcribe_audio<F, Fut>(
    body: &[u8],
    transcribe: F,
) -> Result<DictateResponse, DictateError>
where
    F: FnOnce(Vec<u8>) -> Fut,
    Fut: std::future::Future<Output = Result<RemoteTranscript, RemoteTranscribeError>>,
{
    if body.len() > MAX_BODY_BYTES {
        return Err(DictateError::TooLarge(
            "The recording is too large. The limit is 8 MB.",
        ));
    }
    let request: DictateRequest = serde_json::from_slice(body)
        .map_err(|_| DictateError::BadRequest("The request body is not valid JSON."))?;
    let format = AudioFormat::parse(&request.format)?;
    if let Some(rate) = request.sample_rate {
        if !(8_000..=192_000).contains(&rate) {
            return Err(DictateError::BadRequest(
                "sample_rate must be between 8000 and 192000.",
            ));
        }
    }
    if format != AudioFormat::Wav {
        return Err(DictateError::UnsupportedFormat(
            "This server can only decode WAV. Send the browser-decoded recording as WAV.",
        ));
    }
    let audio = decode_audio(&request.audio)?;
    if audio.len() > MAX_AUDIO_BYTES {
        return Err(DictateError::TooLarge(
            "The recording is too large. The limit is 8 MB.",
        ));
    }
    let pcm = decode_wav(&audio)?;
    if pcm.len() / PCM16_BYTES_PER_MS > MAX_AUDIO_MS as usize {
        return Err(DictateError::TooLong);
    }
    match transcribe(pcm).await {
        Ok(RemoteTranscript {
            text,
            engine,
            duration_ms,
        }) => Ok(DictateResponse {
            text,
            engine: engine.to_string(),
            duration_ms: Some(duration_ms),
        }),
        Err(RemoteTranscribeError::Unavailable(reason)) => {
            Err(DictateError::Unavailable(reason.to_string()))
        }
        Err(RemoteTranscribeError::Invalid(reason)) => Err(DictateError::BadRequest(reason)),
        Err(RemoteTranscribeError::Busy) => Err(DictateError::Busy),
        Err(RemoteTranscribeError::Failed(reason)) => Err(DictateError::Failed(reason)),
    }
}

/// Bounded base64 decode: check the encoded length first so a huge string is
/// never copied into a second buffer just to be rejected.
fn decode_audio(encoded: &str) -> Result<Vec<u8>, DictateError> {
    let max_encoded = MAX_AUDIO_BYTES.saturating_add(2) / 3 * 4 + 8;
    if encoded.len() > max_encoded {
        return Err(DictateError::TooLarge(
            "The recording is too large. The limit is 8 MB.",
        ));
    }
    BASE64
        .decode(encoded.as_bytes())
        .map_err(|_| DictateError::BadRequest("The recording could not be read."))
}

/// WAV -> 16 kHz mono PCM16. Supports the PCM and IEEE-float encodings a
/// browser or a native recorder can produce, including WAVE_FORMAT_EXTENSIBLE.
fn decode_wav(bytes: &[u8]) -> Result<Vec<u8>, DictateError> {
    const BAD: DictateError = DictateError::BadRequest("The recording is not a readable WAV file.");
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(BAD);
    }
    let mut format: Option<(u16, u16, u32)> = None; // encoding, channels, rate
    let mut bits: u16 = 0;
    let mut data: Option<&[u8]> = None;
    let mut offset = 12usize;
    while offset + 8 <= bytes.len() {
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]) as usize;
        let start = offset + 8;
        let end = start.saturating_add(size).min(bytes.len());
        if id == b"fmt " && end - start >= 16 {
            let encoding = u16::from_le_bytes([bytes[start], bytes[start + 1]]);
            let channels = u16::from_le_bytes([bytes[start + 2], bytes[start + 3]]);
            let rate = u32::from_le_bytes([
                bytes[start + 4],
                bytes[start + 5],
                bytes[start + 6],
                bytes[start + 7],
            ]);
            bits = u16::from_le_bytes([bytes[start + 14], bytes[start + 15]]);
            // WAVE_FORMAT_EXTENSIBLE stores the real encoding in the
            // sub-format GUID that follows the 16-byte base block.
            let encoding = if encoding == 0xFFFE && end - start >= 26 {
                u16::from_le_bytes([bytes[start + 24], bytes[start + 25]])
            } else {
                encoding
            };
            format = Some((encoding, channels, rate));
        } else if id == b"data" {
            data = Some(&bytes[start..end]);
        }
        // Chunks are word-aligned.
        offset = start.saturating_add(size).saturating_add(size & 1);
    }
    let (encoding, channels, rate) = format.ok_or(BAD)?;
    let data = data.ok_or(BAD)?;
    if channels == 0 || rate == 0 || !(8_000..=192_000).contains(&rate) {
        return Err(BAD);
    }

    let mut mono: Vec<f32> = Vec::new();
    let frames: usize = data.len() / ((bits as usize / 8).max(1) * channels as usize);
    mono.reserve(frames);
    for frame in 0..frames {
        let mut sum = 0f32;
        for channel in 0..channels as usize {
            let index = (frame * channels as usize + channel) * (bits as usize / 8).max(1);
            sum += sample_at(data, index, encoding, bits)?;
        }
        mono.push(sum / channels as f32);
    }

    let resampled = resample(&mono, rate, TARGET_RATE);
    Ok(to_pcm16(&resampled))
}

fn sample_at(data: &[u8], index: usize, encoding: u16, bits: u16) -> Result<f32, DictateError> {
    const BAD: DictateError =
        DictateError::BadRequest("The recording uses an unsupported WAV encoding.");
    let sample = match (encoding, bits) {
        (1, 8) => data.get(index).map(|value| (*value as f32 - 128.0) / 128.0),
        (1, 16) => data
            .get(index..index + 2)
            .map(|value| i16::from_le_bytes([value[0], value[1]]) as f32 / 32768.0),
        (1, 24) => data.get(index..index + 3).map(|value| {
            let raw = i32::from_le_bytes([0, value[0], value[1], value[2]]) >> 8;
            raw as f32 / 8_388_608.0
        }),
        (1, 32) => data.get(index..index + 4).map(|value| {
            i32::from_le_bytes([value[0], value[1], value[2], value[3]]) as f32 / 2_147_483_648.0
        }),
        (3, 32) => data
            .get(index..index + 4)
            .map(|value| f32::from_le_bytes([value[0], value[1], value[2], value[3]])),
        (3, 64) => data.get(index..index + 8).map(|value| {
            f64::from_le_bytes([
                value[0], value[1], value[2], value[3], value[4], value[5], value[6], value[7],
            ]) as f32
        }),
        _ => return Err(BAD),
    };
    sample.ok_or(BAD)
}

/// Linear resampling. Voice at 8-48 kHz to 16 kHz keeps enough quality for ASR
/// and costs one pass.
fn resample(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    if samples.is_empty() || from == to {
        return samples.to_vec();
    }
    let ratio = to as f64 / from as f64;
    let out_len = ((samples.len() as f64) * ratio).round() as usize;
    let mut out = Vec::with_capacity(out_len);
    for index in 0..out_len {
        let source = index as f64 / ratio;
        let base = source.floor() as usize;
        let fraction = (source - base as f64) as f32;
        let a = samples.get(base).copied().unwrap_or(0.0);
        let b = samples.get(base + 1).copied().unwrap_or(a);
        out.push(a + (b - a) * fraction);
    }
    out
}

fn to_pcm16(samples: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * 32_767.0).round() as i16;
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(sample_rate: u32, channels: u16, bits: u16, data: &[u8]) -> Vec<u8> {
        let block_align = channels * bits / 8;
        let byte_rate = sample_rate * block_align as u32;
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&block_align.to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    fn pcm16(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    fn body(audio: &[u8], format: &str) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "audio": BASE64.encode(audio),
            "format": format,
        }))
        .unwrap()
    }

    async fn stub_engine(pcm: Vec<u8>) -> Result<RemoteTranscript, RemoteTranscribeError> {
        assert!(!pcm.is_empty());
        Ok(RemoteTranscript {
            text: " hello   world ".to_string(),
            engine: "parakeet",
            duration_ms: 1000,
        })
    }

    fn tone(seconds: u32) -> Vec<i16> {
        (0..seconds * TARGET_RATE)
            .map(|index| if index % 2 == 0 { 8_000 } else { -8_000 })
            .collect()
    }

    #[tokio::test]
    async fn wav_is_decoded_and_the_stubbed_engine_returns_text() {
        let audio = wav(16_000, 1, 16, &pcm16(&tone(1)));
        let response = transcribe_audio(&body(&audio, "wav"), stub_engine)
            .await
            .unwrap();
        assert_eq!(response.text, " hello   world ");
        assert_eq!(response.engine, "parakeet");
        assert_eq!(response.duration_ms, Some(1000));
    }

    #[test]
    fn stereo_44k_wav_is_downmixed_and_resampled_to_16k() {
        // 1 s of stereo 44.1 kHz; left 1000, right 3000 -> mono 2000.
        let mut data = Vec::new();
        for _ in 0..44_100 {
            data.extend_from_slice(&1000i16.to_le_bytes());
            data.extend_from_slice(&3000i16.to_le_bytes());
        }
        let pcm = decode_wav(&wav(44_100, 2, 16, &data)).unwrap();
        assert_eq!(pcm.len(), 16_000 * 2);
        let first = i16::from_le_bytes([pcm[0], pcm[1]]);
        assert!((first - 2000).abs() <= 1, "downmixed sample {first}");
    }

    #[test]
    fn float32_wav_is_accepted() {
        let mut data = Vec::new();
        for _ in 0..1600 {
            data.extend_from_slice(&0.5f32.to_le_bytes());
        }
        let mut wav = wav(16_000, 1, 32, &data);
        // Patch the encoding field from PCM (1) to IEEE float (3).
        wav[20] = 3;
        let pcm = decode_wav(&wav).unwrap();
        assert_eq!(pcm.len(), 1600 * 2);
        assert_eq!(i16::from_le_bytes([pcm[0], pcm[1]]), 16384);
    }

    #[tokio::test]
    async fn oversized_audio_is_rejected() {
        let audio = vec![0u8; MAX_AUDIO_BYTES + 1];
        let error = transcribe_audio(&body(&audio, "wav"), stub_engine)
            .await
            .unwrap_err();
        assert_eq!(error.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(error.code(), "too_large");

        // The body bound rejects before any JSON parsing.
        let error = transcribe_audio(&vec![b' '; MAX_BODY_BYTES + 1], stub_engine)
            .await
            .unwrap_err();
        assert_eq!(error.code(), "too_large");
    }

    #[tokio::test]
    async fn recordings_over_120_seconds_are_rejected() {
        let audio = wav(16_000, 1, 16, &pcm16(&tone(121)));
        let error = transcribe_audio(&body(&audio, "wav"), stub_engine)
            .await
            .unwrap_err();
        assert_eq!(error.code(), "too_long");
        assert_eq!(error.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[tokio::test]
    async fn compressed_containers_get_a_clean_415() {
        let error = transcribe_audio(&body(b"not wav", "webm"), stub_engine)
            .await
            .unwrap_err();
        assert_eq!(error.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(error.code(), "unsupported_format");
        assert!(error.reason().contains("WAV"));
    }

    #[tokio::test]
    async fn malformed_requests_are_400() {
        let error = transcribe_audio(b"not json", stub_engine)
            .await
            .unwrap_err();
        assert_eq!(error.code(), "bad_request");

        let bad_audio = serde_json::to_vec(&serde_json::json!({
            "audio": "!!!not-base64!!!",
            "format": "wav",
        }))
        .unwrap();
        assert_eq!(
            transcribe_audio(&bad_audio, stub_engine)
                .await
                .unwrap_err()
                .code(),
            "bad_request"
        );

        let bad_format = serde_json::to_vec(&serde_json::json!({
            "audio": BASE64.encode(wav(16_000, 1, 16, &pcm16(&tone(1)))),
            "format": "midi",
        }))
        .unwrap();
        assert_eq!(
            transcribe_audio(&bad_format, stub_engine)
                .await
                .unwrap_err()
                .code(),
            "bad_request"
        );
    }

    #[tokio::test]
    async fn engine_errors_map_to_their_status() {
        let audio = body(&wav(16_000, 1, 16, &pcm16(&tone(1))), "wav");

        let unavailable = transcribe_audio(&audio, |_| async {
            Err(RemoteTranscribeError::Unavailable("No engine here."))
        })
        .await
        .unwrap_err();
        assert_eq!(unavailable.status(), StatusCode::NOT_IMPLEMENTED);
        assert_eq!(unavailable.code(), "unavailable");

        let busy = transcribe_audio(&audio, |_| async { Err(RemoteTranscribeError::Busy) })
            .await
            .unwrap_err();
        assert_eq!(busy.status(), StatusCode::TOO_MANY_REQUESTS);

        let invalid = transcribe_audio(&audio, |_| async {
            Err(RemoteTranscribeError::Invalid("Nothing was recorded."))
        })
        .await
        .unwrap_err();
        assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
        assert_eq!(invalid.reason(), "Nothing was recorded.");

        let failed = transcribe_audio(&audio, |_| async {
            Err(RemoteTranscribeError::Failed(
                "The local speech engine could not transcribe this recording.".to_string(),
            ))
        })
        .await
        .unwrap_err();
        assert_eq!(failed.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert!(
            !failed.reason().contains('\\'),
            "no paths leak into the reason"
        );
    }

    #[test]
    fn full_mime_types_parse_to_their_container() {
        assert_eq!(
            AudioFormat::parse("audio/webm;codecs=opus"),
            Ok(AudioFormat::Webm)
        );
        assert_eq!(AudioFormat::parse("audio/ogg"), Ok(AudioFormat::Ogg));
        assert_eq!(AudioFormat::parse("audio/wav"), Ok(AudioFormat::Wav));
        assert_eq!(AudioFormat::parse("audio/mp4"), Ok(AudioFormat::Mp4));
        assert!(AudioFormat::parse("text/plain").is_err());
    }
}
