//! In-process sherpa-onnx runtime for dictation.
//!
//! The pinned sherpa-onnx Windows package ships `sherpa-onnx-c-api.dll`, which
//! already contains the NeMo transducer frontend (log-mel), the encoder /
//! decoder / joiner sessions and the greedy RNN-T decode. Loading that C API
//! once keeps every session warm for the lifetime of the app: a 2 s window
//! decodes in ~0.2 s instead of paying ~4.8 s of process start + 654 MB model
//! load per window.
//!
//! The struct layouts below mirror `include/sherpa-onnx/c-api/c-api.h` from
//! that exact pinned package. Only the offline recognizer config and result
//! are declared. Every pointer the config borrows is owned by the caller for
//! the duration of `SherpaOnnxCreateOfflineRecognizer`; the C API copies what
//! it keeps. Nothing here reads audio from disk.

use std::ffi::{c_char, c_void, CStr, CString};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use parking_lot::Mutex;

#[repr(C)]
#[derive(Default)]
struct FeatureConfig {
    sample_rate: i32,
    feature_dim: i32,
}

#[repr(C)]
#[derive(Default)]
struct TransducerModelConfig {
    encoder: *const c_char,
    decoder: *const c_char,
    joiner: *const c_char,
}

#[repr(C)]
#[derive(Default)]
struct ParaformerModelConfig {
    model: *const c_char,
}

#[repr(C)]
#[derive(Default)]
struct NemoEncDecCtcModelConfig {
    model: *const c_char,
}

#[repr(C)]
#[derive(Default)]
struct WhisperModelConfig {
    encoder: *const c_char,
    decoder: *const c_char,
    language: *const c_char,
    task: *const c_char,
    tail_paddings: i32,
    enable_token_timestamps: i32,
    enable_segment_timestamps: i32,
}

#[repr(C)]
#[derive(Default)]
struct TdnnModelConfig {
    model: *const c_char,
}

#[repr(C)]
#[derive(Default)]
struct SenseVoiceModelConfig {
    model: *const c_char,
    language: *const c_char,
    use_itn: i32,
}

#[repr(C)]
#[derive(Default)]
struct MoonshineModelConfig {
    preprocessor: *const c_char,
    encoder: *const c_char,
    uncached_decoder: *const c_char,
    cached_decoder: *const c_char,
    merged_decoder: *const c_char,
}

#[repr(C)]
#[derive(Default)]
struct FireRedAsrModelConfig {
    encoder: *const c_char,
    decoder: *const c_char,
}

#[repr(C)]
#[derive(Default)]
struct DolphinModelConfig {
    model: *const c_char,
}

#[repr(C)]
#[derive(Default)]
struct ZipformerCtcModelConfig {
    model: *const c_char,
}

#[repr(C)]
#[derive(Default)]
struct CanaryModelConfig {
    encoder: *const c_char,
    decoder: *const c_char,
    src_lang: *const c_char,
    tgt_lang: *const c_char,
    use_pnc: i32,
}

#[repr(C)]
#[derive(Default)]
struct WenetCtcModelConfig {
    model: *const c_char,
}

#[repr(C)]
#[derive(Default)]
struct OmnilingualAsrCtcModelConfig {
    model: *const c_char,
}

#[repr(C)]
#[derive(Default)]
struct MedAsrCtcModelConfig {
    model: *const c_char,
}

#[repr(C)]
#[derive(Default)]
struct FunAsrNanoModelConfig {
    encoder_adaptor: *const c_char,
    llm: *const c_char,
    embedding: *const c_char,
    tokenizer: *const c_char,
    system_prompt: *const c_char,
    user_prompt: *const c_char,
    max_new_tokens: i32,
    temperature: f32,
    top_p: f32,
    seed: i32,
    language: *const c_char,
    itn: i32,
    hotwords: *const c_char,
}

#[repr(C)]
#[derive(Default)]
struct FireRedAsrCtcModelConfig {
    model: *const c_char,
}

#[repr(C)]
#[derive(Default)]
struct Qwen3AsrModelConfig {
    conv_frontend: *const c_char,
    encoder: *const c_char,
    decoder: *const c_char,
    tokenizer: *const c_char,
    max_total_len: i32,
    max_new_tokens: i32,
    temperature: f32,
    top_p: f32,
    seed: i32,
    hotwords: *const c_char,
}

#[repr(C)]
#[derive(Default)]
struct CohereTranscribeModelConfig {
    encoder: *const c_char,
    decoder: *const c_char,
    language: *const c_char,
    use_punct: i32,
    use_itn: i32,
}

#[repr(C)]
#[derive(Default)]
struct OfflineModelConfig {
    transducer: TransducerModelConfig,
    paraformer: ParaformerModelConfig,
    nemo_ctc: NemoEncDecCtcModelConfig,
    whisper: WhisperModelConfig,
    tdnn: TdnnModelConfig,
    tokens: *const c_char,
    num_threads: i32,
    debug: i32,
    provider: *const c_char,
    model_type: *const c_char,
    modeling_unit: *const c_char,
    bpe_vocab: *const c_char,
    telespeech_ctc: *const c_char,
    sense_voice: SenseVoiceModelConfig,
    moonshine: MoonshineModelConfig,
    fire_red_asr: FireRedAsrModelConfig,
    dolphin: DolphinModelConfig,
    zipformer_ctc: ZipformerCtcModelConfig,
    canary: CanaryModelConfig,
    wenet_ctc: WenetCtcModelConfig,
    omnilingual: OmnilingualAsrCtcModelConfig,
    medasr: MedAsrCtcModelConfig,
    funasr_nano: FunAsrNanoModelConfig,
    fire_red_asr_ctc: FireRedAsrCtcModelConfig,
    qwen3_asr: Qwen3AsrModelConfig,
    cohere_transcribe: CohereTranscribeModelConfig,
}

#[repr(C)]
#[derive(Default)]
struct OfflineLmConfig {
    model: *const c_char,
    scale: f32,
}

#[repr(C)]
#[derive(Default)]
struct HomophoneReplacerConfig {
    dict_dir: *const c_char,
    lexicon: *const c_char,
    rule_fsts: *const c_char,
}

#[repr(C)]
#[derive(Default)]
struct OfflineCtcFstDecoderConfig {
    graph: *const c_char,
    max_active: i32,
}

#[repr(C)]
#[derive(Default)]
struct OfflineRecognizerConfig {
    feat_config: FeatureConfig,
    model_config: OfflineModelConfig,
    lm_config: OfflineLmConfig,
    decoding_method: *const c_char,
    max_active_paths: i32,
    hotwords_file: *const c_char,
    hotwords_score: f32,
    rule_fsts: *const c_char,
    rule_fars: *const c_char,
    blank_penalty: f32,
    hr: HomophoneReplacerConfig,
    ctc_fst_decoder_config: OfflineCtcFstDecoderConfig,
}

#[repr(C)]
struct RecognizerResult {
    text: *const c_char,
    timestamps: *mut f32,
    count: i32,
    tokens: *const c_char,
    tokens_arr: *const *const c_char,
    json: *const c_char,
    lang: *const c_char,
    emotion: *const c_char,
    event: *const c_char,
    durations: *mut f32,
    ys_log_probs: *mut f32,
    segment_timestamps: *const f32,
    segment_durations: *const f32,
    segment_texts: *const c_char,
    segment_texts_arr: *const *const c_char,
    segment_count: i32,
}

const _: () = ();

type CreateRecognizer = unsafe extern "C" fn(*const OfflineRecognizerConfig) -> *const c_void;
type DestroyRecognizer = unsafe extern "C" fn(*const c_void);
type CreateStream = unsafe extern "C" fn(*const c_void) -> *const c_void;
type DestroyStream = unsafe extern "C" fn(*const c_void);
type AcceptWaveform = unsafe extern "C" fn(*const c_void, i32, *const f32, i32);
type DecodeStream = unsafe extern "C" fn(*const c_void, *const c_void);
type GetResult = unsafe extern "C" fn(*const c_void) -> *const RecognizerResult;
type DestroyResult = unsafe extern "C" fn(*const RecognizerResult);

struct Api {
    _library: libloading::Library,
    create_recognizer: CreateRecognizer,
    destroy_recognizer: DestroyRecognizer,
    create_stream: CreateStream,
    destroy_stream: DestroyStream,
    accept_waveform: AcceptWaveform,
    decode_stream: DecodeStream,
    get_result: GetResult,
    destroy_result: DestroyResult,
}

// The library handle and function pointers are immutable for the process
// lifetime; access to the recognizer itself is serialized by WARM.
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

struct Warm {
    api: &'static Api,
    recognizer: *const c_void,
}

// The C API recognizer is used only while holding the WARM mutex.
unsafe impl Send for Warm {}

static API: OnceLock<Option<Api>> = OnceLock::new();
static WARM: OnceLock<Mutex<Option<Warm>>> = OnceLock::new();
static WARM_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static WARMED: AtomicBool = AtomicBool::new(false);

fn warm_slot() -> &'static Mutex<Option<Warm>> {
    WARM.get_or_init(|| Mutex::new(None))
}

fn load_api(runtime_dir: &Path) -> Result<&'static Api, String> {
    match API.get_or_init(|| {
        let path = runtime_dir.join("sherpa-onnx-c-api.dll");
        match load_library(&path) {
            Ok(library) => match unsafe { Api::from_library(library) } {
                Ok(api) => Some(api),
                Err(error) => {
                    tracing::warn!("dictation: could not bind sherpa-onnx C API: {error}");
                    None
                }
            },
            Err(error) => {
                tracing::warn!("dictation: could not load the sherpa-onnx runtime: {error}");
                None
            }
        }
    }) {
        Some(api) => Ok(api),
        None => Err("The local Parakeet runtime could not be loaded.".to_string()),
    }
}

#[cfg(windows)]
fn load_library(path: &Path) -> Result<libloading::Library, String> {
    use libloading::os::windows::{
        Library as WindowsLibrary, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
    };
    let library = unsafe {
        WindowsLibrary::load_with_flags(
            path.as_os_str(),
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
        )
    }
    .map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(library.into())
}

#[cfg(not(windows))]
fn load_library(path: &Path) -> Result<libloading::Library, String> {
    unsafe { libloading::Library::new(path) }
        .map_err(|error| format!("{}: {error}", path.display()))
}

impl Api {
    unsafe fn from_library(library: libloading::Library) -> Result<Self, String> {
        macro_rules! bind {
            ($name:literal, $ty:ty) => {
                *library
                    .get::<$ty>(concat!($name, "\0").as_bytes())
                    .map_err(|error| format!("{}: {error}", $name))?
            };
        }
        Ok(Self {
            create_recognizer: bind!("SherpaOnnxCreateOfflineRecognizer", CreateRecognizer),
            destroy_recognizer: bind!("SherpaOnnxDestroyOfflineRecognizer", DestroyRecognizer),
            create_stream: bind!("SherpaOnnxCreateOfflineStream", CreateStream),
            destroy_stream: bind!("SherpaOnnxDestroyOfflineStream", DestroyStream),
            accept_waveform: bind!("SherpaOnnxAcceptWaveformOffline", AcceptWaveform),
            decode_stream: bind!("SherpaOnnxDecodeOfflineStream", DecodeStream),
            get_result: bind!("SherpaOnnxGetOfflineStreamResult", GetResult),
            destroy_result: bind!("SherpaOnnxDestroyOfflineRecognizerResult", DestroyResult),
            _library: library,
        })
    }
}

pub fn is_warm() -> bool {
    WARMED.load(Ordering::SeqCst)
}

pub fn threads() -> usize {
    std::thread::available_parallelism()
        .map(|count| count.get().clamp(1, 4))
        .unwrap_or(4)
}

/// Load the sessions once and run one tiny silent decode so buffers, kernels
/// and intra-op threads are allocated before the first real partial.
/// Single-flight: a second caller returns immediately instead of queueing.
pub fn warm(runtime_dir: &Path, model_dir: &Path) -> Result<u64, String> {
    if WARMED.load(Ordering::SeqCst) {
        return Ok(0);
    }
    let lock = WARM_LOCK.get_or_init(|| Mutex::new(()));
    let Some(_guard) = lock.try_lock() else {
        return Ok(0);
    };
    if WARMED.load(Ordering::SeqCst) {
        return Ok(0);
    }

    let started = std::time::Instant::now();
    let api = load_api(runtime_dir)?;
    let encoder = model_dir.join("encoder.int8.onnx");
    let decoder = model_dir.join("decoder.int8.onnx");
    let joiner = model_dir.join("joiner.int8.onnx");
    let tokens = model_dir.join("tokens.txt");
    let owned = [
        CString::new(encoder.to_string_lossy().as_bytes()).map_err(|_| "bad encoder path")?,
        CString::new(decoder.to_string_lossy().as_bytes()).map_err(|_| "bad decoder path")?,
        CString::new(joiner.to_string_lossy().as_bytes()).map_err(|_| "bad joiner path")?,
        CString::new(tokens.to_string_lossy().as_bytes()).map_err(|_| "bad tokens path")?,
        CString::new("cpu").unwrap(),
        CString::new("nemo_transducer").unwrap(),
        CString::new("greedy_search").unwrap(),
    ];

    let mut config = Box::new(OfflineRecognizerConfig::default());
    config.feat_config.sample_rate = 16_000;
    // The pinned export was converted and tested with sherpa's 80-bin frontend.
    config.feat_config.feature_dim = 80;
    config.model_config.transducer.encoder = owned[0].as_ptr();
    config.model_config.transducer.decoder = owned[1].as_ptr();
    config.model_config.transducer.joiner = owned[2].as_ptr();
    config.model_config.tokens = owned[3].as_ptr();
    config.model_config.num_threads = threads() as i32;
    config.model_config.provider = owned[4].as_ptr();
    config.model_config.model_type = owned[5].as_ptr();
    config.decoding_method = owned[6].as_ptr();
    config.max_active_paths = 4;

    let recognizer = unsafe { (api.create_recognizer)(&*config) };
    drop(owned);
    if recognizer.is_null() {
        return Err("The local Parakeet engine could not be created.".to_string());
    }

    {
        let mut slot = warm_slot().lock();
        if let Some(previous) = slot.take() {
            unsafe { (previous.api.destroy_recognizer)(previous.recognizer) };
        }
        *slot = Some(Warm { api, recognizer });
    }

    // 1 s of silence: allocate the encoder working set and spin up threads.
    let silence = vec![0f32; 16_000];
    if transcribe(&silence).is_ok() {
        WARMED.store(true, Ordering::SeqCst);
    }
    Ok(started.elapsed().as_millis() as u64)
}

/// Drop the recognizer (used after an explicit model remove).
pub fn reset() {
    WARMED.store(false, Ordering::SeqCst);
    let mut slot = warm_slot().lock();
    if let Some(warm) = slot.take() {
        unsafe { (warm.api.destroy_recognizer)(warm.recognizer) };
    }
}

/// Decode one utterance or window. Callers serialize through this mutex; the
/// C API keeps RNN-T decoder state inside each fresh stream, so a window can
/// never inherit state from the previous one.
pub fn transcribe(samples: &[f32]) -> Result<String, String> {
    if samples.is_empty() {
        return Ok(String::new());
    }
    let mut slot = warm_slot().lock();
    let Some(warm) = slot.as_mut() else {
        return Err("The local Parakeet engine is not loaded yet.".to_string());
    };
    let api = warm.api;
    unsafe {
        let stream = (api.create_stream)(warm.recognizer);
        if stream.is_null() {
            return Err("The local Parakeet engine could not open a stream.".to_string());
        }
        (api.accept_waveform)(stream, 16_000, samples.as_ptr(), samples.len() as i32);
        (api.decode_stream)(warm.recognizer, stream);
        let result = (api.get_result)(stream);
        let text = if result.is_null() {
            String::new()
        } else {
            let text = if (*result).text.is_null() {
                String::new()
            } else {
                CStr::from_ptr((*result).text)
                    .to_string_lossy()
                    .into_owned()
            };
            (api.destroy_result)(result);
            text
        };
        (api.destroy_stream)(stream);
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zeroed_config_is_the_c_default() {
        let config = OfflineRecognizerConfig::default();
        assert_eq!(config.feat_config.sample_rate, 0);
        assert!(config.model_config.transducer.encoder.is_null());
        assert_eq!(config.model_config.num_threads, 0);
    }

    #[test]
    fn thread_count_is_bounded() {
        assert!((1..=4).contains(&threads()));
    }

    #[test]
    fn warm_is_a_noop_before_any_model_is_loaded() {
        assert!(!is_warm());
    }
}
