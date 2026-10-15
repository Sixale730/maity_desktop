//! Minimal C ABI from sherpa-onnx v1.13.8 sherpa-onnx/c-api/c-api.h.
//! Struct layouts and symbol names are pinned alongside the native archive.
use crate::{Request, Turn, ENGINE_VERSION};
use std::ffi::{c_char, c_void, CStr, CString};

#[repr(C)]
struct ModelConfig {
    model: *const c_char,
    num_threads: i32,
    debug: i32,
    provider: *const c_char,
}
#[repr(C)]
struct PyannoteConfig {
    model: *const c_char,
    window_shift_ratio: f32,
}
#[repr(C)]
struct SegmentationConfig {
    pyannote: PyannoteConfig,
    num_threads: i32,
    debug: i32,
    provider: *const c_char,
}
#[repr(C)]
struct ClusteringConfig {
    num_clusters: i32,
    threshold: f32,
    compute_confidence: i32,
}
#[repr(C)]
struct Config {
    segmentation: SegmentationConfig,
    embedding: ModelConfig,
    clustering: ClusteringConfig,
    min_duration_on: f32,
    min_duration_off: f32,
}
#[repr(C)]
struct Segment {
    start: f32,
    end: f32,
    speaker: i32,
    confidence: f32,
}

struct Owned<T> {
    pointer: *const T,
    destroy: unsafe extern "C" fn(*const T),
}
impl<T> Drop for Owned<T> {
    fn drop(&mut self) {
        unsafe { (self.destroy)(self.pointer) }
    }
}

#[cfg(windows)]
unsafe fn load_library() -> Result<libloading::Library, &'static str> {
    let exe = std::env::current_exe().map_err(|_| "native_unavailable")?;
    let path = exe
        .parent()
        .ok_or("native_unavailable")?
        .join("sherpa-onnx-c-api.dll");
    // Search only the library's directory plus OS default directories, never
    // recording/model folders or the process current directory.
    libloading::os::windows::Library::load_with_flags(path, 0x100 | 0x1000)
        .map(Into::into)
        .map_err(|_| "native_unavailable")
}

#[cfg(not(windows))]
unsafe fn load_library() -> Result<libloading::Library, &'static str> {
    Err("unsupported_platform")
}

pub fn diarize(request: &Request, samples: &[f32]) -> Result<Vec<Turn>, &'static str> {
    let segmentation = CString::new(
        request
            .model_dir
            .join("segmentation.onnx")
            .to_str()
            .ok_or("invalid_model_path")?,
    )
    .map_err(|_| "invalid_model_path")?;
    let embedding = CString::new(
        request
            .model_dir
            .join("embedding.onnx")
            .to_str()
            .ok_or("invalid_model_path")?,
    )
    .map_err(|_| "invalid_model_path")?;
    let cpu = CString::new("cpu").unwrap();
    let config = Config {
        segmentation: SegmentationConfig {
            pyannote: PyannoteConfig {
                model: segmentation.as_ptr(),
                window_shift_ratio: 0.1,
            },
            num_threads: request.settings.num_threads as i32,
            debug: 0,
            provider: cpu.as_ptr(),
        },
        embedding: ModelConfig {
            model: embedding.as_ptr(),
            num_threads: request.settings.num_threads as i32,
            debug: 0,
            provider: cpu.as_ptr(),
        },
        clustering: ClusteringConfig {
            num_clusters: -1,
            threshold: request.settings.clustering_threshold,
            compute_confidence: 0,
        },
        min_duration_on: request.settings.min_duration_on,
        min_duration_off: request.settings.min_duration_off,
    };
    // All function pointers are resolved from the verified, version-checked DLL.
    // Library outlives every pointer and RAII guard. Samples remain allocated and
    // immutable throughout inference. Native result ownership follows the C API.
    unsafe {
        let library = load_library()?;
        macro_rules! symbol {
            ($name:literal, $ty:ty) => {
                *library
                    .get::<$ty>(concat!($name, "\0").as_bytes())
                    .map_err(|_| "native_abi_mismatch")?
            };
        }
        let version = symbol!(
            "SherpaOnnxGetVersionStr",
            unsafe extern "C" fn() -> *const c_char
        );
        let v = version();
        if v.is_null()
            || CStr::from_ptr(v)
                .to_str()
                .map_err(|_| "native_abi_mismatch")?
                .trim_start_matches('v')
                != ENGINE_VERSION
        {
            return Err("native_abi_mismatch");
        }
        let create = symbol!(
            "SherpaOnnxCreateOfflineSpeakerDiarization",
            unsafe extern "C" fn(*const Config) -> *const c_void
        );
        let destroy = symbol!(
            "SherpaOnnxDestroyOfflineSpeakerDiarization",
            unsafe extern "C" fn(*const c_void)
        );
        let process = symbol!(
            "SherpaOnnxOfflineSpeakerDiarizationProcess",
            unsafe extern "C" fn(*const c_void, *const f32, i32) -> *const c_void
        );
        let destroy_result = symbol!(
            "SherpaOnnxOfflineSpeakerDiarizationDestroyResult",
            unsafe extern "C" fn(*const c_void)
        );
        let count = symbol!(
            "SherpaOnnxOfflineSpeakerDiarizationResultGetNumSegments",
            unsafe extern "C" fn(*const c_void) -> i32
        );
        let sort = symbol!(
            "SherpaOnnxOfflineSpeakerDiarizationResultSortByStartTime",
            unsafe extern "C" fn(*const c_void) -> *const Segment
        );
        let destroy_segments = symbol!(
            "SherpaOnnxOfflineSpeakerDiarizationDestroySegment",
            unsafe extern "C" fn(*const Segment)
        );
        let pointer = create(&config);
        if pointer.is_null() {
            return Err("model_load_failed");
        }
        let engine = Owned { pointer, destroy };
        eprintln!("{{\"stage\":\"inference\"}}");
        let pointer = process(engine.pointer, samples.as_ptr(), samples.len() as i32);
        if pointer.is_null() {
            return Err("inference_failed");
        }
        let result = Owned {
            pointer,
            destroy: destroy_result,
        };
        let n = count(result.pointer);
        if !(0..=100_000).contains(&n) {
            return Err("invalid_output");
        }
        if n == 0 {
            return Ok(Vec::new());
        }
        let pointer = sort(result.pointer);
        if pointer.is_null() {
            return Err("invalid_output");
        }
        let segments = Owned {
            pointer,
            destroy: destroy_segments,
        };
        let duration = samples.len() as f64 / 16000.0;
        let mut turns = Vec::with_capacity(n as usize);
        for s in std::slice::from_raw_parts(segments.pointer, n as usize) {
            let start = s.start as f64;
            let end = s.end as f64;
            if !start.is_finite()
                || !end.is_finite()
                || start < 0.0
                || end <= start
                || end > duration + 1.0 / 16000.0
                || s.speaker < 0
            {
                return Err("invalid_output");
            }
            turns.push(Turn {
                start_secs: start,
                end_secs: end,
                cluster_id: s.speaker,
            });
        }
        Ok(turns)
    }
}

#[cfg(all(test, target_pointer_width = "64"))]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn pinned_windows_x64_c_abi_layout() {
        // Verified against the header shipped in the hash-pinned native archive.
        assert_eq!(size_of::<PyannoteConfig>(), 16);
        assert_eq!(size_of::<SegmentationConfig>(), 32);
        assert_eq!(size_of::<ModelConfig>(), 24);
        assert_eq!(size_of::<ClusteringConfig>(), 12);
        assert_eq!(size_of::<Config>(), 80);
        assert_eq!(offset_of!(Config, embedding), 32);
        assert_eq!(offset_of!(Config, clustering), 56);
        assert_eq!(offset_of!(Config, min_duration_on), 68);
        assert_eq!(size_of::<Segment>(), 16);
        assert_eq!(offset_of!(Segment, confidence), 12);
    }
}
