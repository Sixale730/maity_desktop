//! Versioned, hash-verified model installation. Downloads never replace a valid pack in place.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::Duration,
};
use tauri::{AppHandle, Manager, Runtime};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Debug, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub engine_version: String,
    pub settings: InferenceSettings,
    pub files: Vec<ModelFile>,
}
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct InferenceSettings {
    pub provider: String,
    pub num_threads: i32,
    pub clustering_threshold: f32,
    pub min_duration_on: f32,
    pub min_duration_off: f32,
}
impl InferenceSettings {
    fn valid(&self) -> bool {
        self.provider == "cpu"
            && (1..=8).contains(&self.num_threads)
            && self.clustering_threshold.is_finite()
            && (0.0..=1.0).contains(&self.clustering_threshold)
            && [self.min_duration_on, self.min_duration_off]
                .iter()
                .all(|value| value.is_finite() && *value >= 0.0)
    }
}
#[derive(Debug, Deserialize)]
pub struct ModelFile {
    pub filename: String,
    pub url: String,
    pub sha256: String,
    pub size_bytes: u64,
}
#[derive(Debug, Clone, Serialize)]
pub struct ModelStatus {
    pub state: String,
    pub download_bytes: u64,
    pub downloaded_bytes: u64,
    pub error: Option<String>,
}
static STATE: OnceLock<Mutex<ModelStatus>> = OnceLock::new();
static INSTALL_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub fn manifest() -> Result<Manifest, String> {
    let pack: Manifest = serde_json::from_str(include_str!(
        "../../../../../diarization-helper/model-pack.json"
    ))
    .map_err(|_| "invalid_model_manifest")?;
    if !safe_filename(&pack.id)
        || !pack.settings.valid()
        || pack.files.is_empty()
        || pack.files.iter().any(|f| {
            !safe_filename(&f.filename)
                || f.size_bytes == 0
                || f.sha256.len() != 64
                || !f.sha256.bytes().all(|b| b.is_ascii_hexdigit())
                || !f.url.starts_with("https://")
        })
    {
        return Err("invalid_model_manifest".into());
    }
    Ok(pack)
}
pub fn config_fingerprint() -> String {
    format!(
        "{:x}",
        Sha256::digest(
            concat!(
                include_str!("../../../../../diarization-helper/model-pack.json"),
                "temporal-union-v1"
            )
            .as_bytes()
        )
    )
}
/// Installation identity excludes engine/settings: identical weights remain
/// installed when a new inference configuration ships in an application update.
fn weights_fingerprint(pack: &Manifest) -> String {
    let files: Vec<_> = pack
        .files
        .iter()
        .map(|file| (&file.filename, file.size_bytes, &file.sha256))
        .collect();
    format!("{:x}", Sha256::digest(serde_json::to_vec(&files).unwrap()))
}

pub fn require_current_config(fingerprint: &str) -> Result<(), String> {
    if fingerprint != config_fingerprint() {
        return Err("stale_config".into());
    }
    Ok(())
}
fn safe_filename(value: &str) -> bool {
    !value.is_empty()
        && !value.contains(['/', '\\', ':'])
        && value != "."
        && value != ".."
        && matches!(
            Path::new(value).components().next(),
            Some(std::path::Component::Normal(_))
        )
}
pub fn root<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    Ok(app
        .path()
        .app_local_data_dir()
        .map_err(|_| "model_directory_unavailable")?
        .join("models")
        .join("diarization"))
}
pub fn pack_dir<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    Ok(root(app)?.join(manifest()?.id))
}
fn state() -> &'static Mutex<ModelStatus> {
    STATE.get_or_init(|| {
        Mutex::new(ModelStatus {
            state: "missing".into(),
            download_bytes: 0,
            downloaded_bytes: 0,
            error: None,
        })
    })
}
fn update(f: impl FnOnce(&mut ModelStatus)) {
    if let Ok(mut s) = state().lock() {
        f(&mut s)
    }
}

pub async fn hash_file(path: &Path) -> Result<String, String> {
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|_| "audio_unavailable")?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 128 * 1024];
    loop {
        let n = file
            .read(&mut buffer)
            .await
            .map_err(|_| "file_read_failed")?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hash.finalize()))
}
async fn valid(dir: &Path, pack: &Manifest) -> bool {
    for f in &pack.files {
        let p = dir.join(&f.filename);
        if !valid_size(&p, f.size_bytes).await {
            return false;
        }
        if hash_file(&p).await.ok().as_deref() != Some(f.sha256.as_str()) {
            return false;
        }
    }
    true
}
async fn valid_size(path: &Path, size: u64) -> bool {
    tokio::fs::symlink_metadata(path)
        .await
        .map(|m| m.is_file() && !m.file_type().is_symlink() && m.len() == size)
        .unwrap_or(false)
}
async fn ready_marker(dir: &Path, pack: &Manifest, fingerprint: &str) -> bool {
    let marker = dir.join("verified.json");
    if !valid_size(&marker, fingerprint.len() as u64).await
        || tokio::fs::read_to_string(marker).await.ok().as_deref() != Some(fingerprint)
    {
        return false;
    }
    for file in &pack.files {
        if !valid_size(&dir.join(&file.filename), file.size_bytes).await {
            return false;
        }
    }
    true
}
async fn refresh_ready_marker(dir: &Path, pack: &Manifest) -> Result<bool, String> {
    let fingerprint = weights_fingerprint(pack);
    if ready_marker(dir, pack, &fingerprint).await {
        return Ok(true);
    }
    // Migrate the previous full-config marker only after verifying every weight.
    // A stale/missing marker must never make unchanged weights require download.
    if !valid(dir, pack).await {
        return Ok(false);
    }
    tokio::fs::write(dir.join("verified.json"), fingerprint)
        .await
        .map_err(|_| "model_write_failed".to_string())?;
    Ok(true)
}
pub async fn verify<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    let pack = manifest()?;
    let dir = pack_dir(app)?;
    if valid(&dir, &pack).await {
        tokio::fs::write(dir.join("verified.json"), weights_fingerprint(&pack))
            .await
            .map_err(|_| "model_write_failed")?;
        update(|s| {
            if s.state != "downloading" {
                s.state = "ready".into();
                s.error = None;
            }
        });
        Ok(dir)
    } else {
        // A marker must not advertise known-corrupt files after verification fails.
        let _ = tokio::fs::remove_file(dir.join("verified.json")).await;
        update(|s| {
            if s.state != "downloading" {
                s.state = "missing".into();
                s.error = Some("models_missing_or_corrupt".into());
            }
        });
        Err("models_missing_or_corrupt".into())
    }
}
pub async fn status<R: Runtime>(app: &AppHandle<R>) -> Result<ModelStatus, String> {
    let mut snapshot = state().lock().map_err(|_| "model_state_failed")?.clone();
    let pack = manifest()?;
    snapshot.download_bytes = pack.files.iter().map(|f| f.size_bytes).sum();
    if snapshot.state == "downloading" {
        return Ok(snapshot);
    }
    // A completed marker is only a UI hint. Inference and installation always rehash weights.
    if refresh_ready_marker(&pack_dir(app)?, &pack).await? {
        snapshot.state = "ready".into();
        snapshot.downloaded_bytes = snapshot.download_bytes;
        snapshot.error = None;
    } else if snapshot.state == "ready" {
        snapshot.state = "missing".into();
        snapshot.downloaded_bytes = 0;
    }
    Ok(snapshot)
}
pub fn start_install<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
    if !cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        return Err("unsupported_platform".into());
    }
    let permit = INSTALL_LOCK
        .try_lock()
        .map_err(|_| "model_download_in_progress")?;
    update(|s| {
        s.state = "downloading".into();
        s.downloaded_bytes = 0;
        s.error = None;
    });
    tauri::async_runtime::spawn(async move {
        let _permit = permit;
        if let Err(error) = install(&app).await {
            update(|s| {
                s.state = "failed".into();
                s.error = Some(error);
            });
        } else {
            update(|s| {
                s.state = "ready".into();
                s.error = None;
            });
        }
    });
    Ok(())
}
async fn install<R: Runtime>(app: &AppHandle<R>) -> Result<(), String> {
    let pack = manifest()?;
    let base = root(app)?;
    let final_dir = base.join(&pack.id);
    tokio::fs::create_dir_all(&base)
        .await
        .map_err(|_| "model_directory_unavailable")?;
    if valid(&final_dir, &pack).await {
        tokio::fs::write(final_dir.join("verified.json"), weights_fingerprint(&pack))
            .await
            .map_err(|_| "model_write_failed")?;
        return Ok(());
    }
    let staging = base.join(format!(".install-{}", uuid::Uuid::new_v4()));
    tokio::fs::create_dir(&staging)
        .await
        .map_err(|_| "model_directory_unavailable")?;
    let result = async {
        download_into(&pack, &staging).await?;
        tokio::fs::write(staging.join("verified.json"), weights_fingerprint(&pack))
            .await
            .map_err(|_| "model_write_failed".to_string())
    }
    .await;
    if let Err(e) = result {
        let _ = tokio::fs::remove_dir_all(&staging).await;
        return Err(e);
    }
    // The old directory has failed verification. Keep it until the replacement is ready.
    let previous = base.join(format!(".replaced-{}", uuid::Uuid::new_v4()));
    let moved = if final_dir.exists() {
        tokio::fs::rename(&final_dir, &previous)
            .await
            .map_err(|_| "model_install_failed")?;
        true
    } else {
        false
    };
    if tokio::fs::rename(&staging, &final_dir).await.is_err() {
        if moved {
            let _ = tokio::fs::rename(&previous, &final_dir).await;
        }
        let _ = tokio::fs::remove_dir_all(&staging).await;
        return Err("model_install_failed".into());
    }
    if moved {
        let _ = tokio::fs::remove_dir_all(previous).await;
    }
    Ok(())
}
async fn download_into(pack: &Manifest, dir: &Path) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(1800))
        .https_only(true)
        .build()
        .map_err(|_| "download_failed")?;
    for f in &pack.files {
        if !safe_filename(&f.filename) || !f.url.starts_with("https://") {
            return Err("invalid_model_manifest".into());
        }
        let mut response = client
            .get(&f.url)
            .send()
            .await
            .map_err(|_| "download_failed")?
            .error_for_status()
            .map_err(|_| "download_failed")?;
        let mut out = tokio::fs::File::create(dir.join(&f.filename))
            .await
            .map_err(|_| "model_write_failed")?;
        let mut count = 0u64;
        let mut hash = Sha256::new();
        while let Some(bytes) = response.chunk().await.map_err(|_| "download_failed")? {
            count += bytes.len() as u64;
            if count > f.size_bytes {
                return Err("model_size_mismatch".into());
            }
            hash.update(&bytes);
            out.write_all(&bytes)
                .await
                .map_err(|_| "model_write_failed")?;
            update(|s| s.downloaded_bytes += bytes.len() as u64);
        }
        out.sync_all().await.map_err(|_| "model_write_failed")?;
        if count != f.size_bytes || format!("{:x}", hash.finalize()) != f.sha256 {
            return Err("model_integrity_failed".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manifest_is_pinned_and_rejects_path_components() {
        let pack = manifest().unwrap();
        assert_eq!(pack.files.len(), 2);
        for bad in [
            "",
            ".",
            "..",
            "../weights",
            "weights/model.onnx",
            "C:\\model.onnx",
            "stream:alternate",
        ] {
            assert!(!safe_filename(bad), "{bad}");
        }
        assert!(safe_filename("embedding.onnx"));
        assert_eq!(config_fingerprint().len(), 64);
    }
    #[test]
    fn settings_round_trip_and_reject_invalid_runtime_values() {
        let mut settings = manifest().unwrap().settings;
        let serialized = serde_json::to_value(&settings).unwrap();
        let source: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../diarization-helper/model-pack.json"
        ))
        .unwrap();
        assert_eq!(
            serde_json::from_value::<InferenceSettings>(serialized).unwrap(),
            serde_json::from_value::<InferenceSettings>(source["settings"].clone()).unwrap()
        );
        assert!(settings.valid());
        settings.num_threads = 0;
        assert!(!settings.valid());
        settings.num_threads = 2;
        settings.clustering_threshold = f32::NAN;
        assert!(!settings.valid());
        settings.clustering_threshold = 0.5;
        settings.provider = "cuda".into();
        assert!(!settings.valid());
    }
    #[test]
    fn weights_identity_survives_engine_settings_updates_but_jobs_do_not() {
        let mut pack = manifest().unwrap();
        let identity = weights_fingerprint(&pack);
        pack.engine_version = "next-version".into();
        pack.settings.num_threads += 1;
        pack.settings.clustering_threshold = 0.75;
        assert_eq!(weights_fingerprint(&pack), identity);
        pack.files[0].size_bytes += 1;
        assert_ne!(weights_fingerprint(&pack), identity);
        assert!(require_current_config(&config_fingerprint()).is_ok());
        assert_eq!(
            require_current_config("old-config").unwrap_err(),
            "stale_config"
        );
    }
    #[tokio::test]
    async fn ready_requires_matching_marker_and_sizes_and_inference_rehashes() {
        let dir = std::env::temp_dir().join(format!(
            "maity-diarization-model-test-{}",
            uuid::Uuid::new_v4()
        ));
        tokio::fs::create_dir(&dir).await.unwrap();
        let bytes = b"correct weights";
        let pack = Manifest {
            id: "test".into(),
            engine_version: "test".into(),
            settings: manifest().unwrap().settings,
            files: vec![ModelFile {
                filename: "model.onnx".into(),
                url: "https://example.invalid/model".into(),
                size_bytes: bytes.len() as u64,
                sha256: format!("{:x}", Sha256::digest(bytes)),
            }],
        };
        tokio::fs::write(dir.join("model.onnx"), bytes)
            .await
            .unwrap();
        assert!(!ready_marker(&dir, &pack, "config").await);
        tokio::fs::write(dir.join("verified.json"), "wrong!")
            .await
            .unwrap();
        assert!(!ready_marker(&dir, &pack, "config").await);
        tokio::fs::write(dir.join("verified.json"), "config")
            .await
            .unwrap();
        assert!(ready_marker(&dir, &pack, "config").await);
        assert!(valid(&dir, &pack).await);
        tokio::fs::write(dir.join("model.onnx"), b"changed weights")
            .await
            .unwrap();
        assert!(ready_marker(&dir, &pack, "config").await);
        assert!(!valid(&dir, &pack).await);
        tokio::fs::write(dir.join("model.onnx"), b"short")
            .await
            .unwrap();
        assert!(!ready_marker(&dir, &pack, "config").await);
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }
    #[tokio::test]
    async fn previous_marker_migrates_only_after_verifying_existing_weights() {
        let dir = std::env::temp_dir().join(format!(
            "maity-diarization-marker-test-{}",
            uuid::Uuid::new_v4()
        ));
        tokio::fs::create_dir(&dir).await.unwrap();
        let bytes = b"valid weights";
        let pack = Manifest {
            id: "test".into(),
            engine_version: "new-engine".into(),
            settings: manifest().unwrap().settings,
            files: vec![ModelFile {
                filename: "model.onnx".into(),
                url: "https://example.invalid/no-download-needed".into(),
                sha256: format!("{:x}", Sha256::digest(bytes)),
                size_bytes: bytes.len() as u64,
            }],
        };
        tokio::fs::write(dir.join("verified.json"), "previous-config")
            .await
            .unwrap();
        tokio::fs::write(dir.join("model.onnx"), b"wrong weights")
            .await
            .unwrap();
        assert!(!refresh_ready_marker(&dir, &pack).await.unwrap());
        assert_eq!(
            tokio::fs::read_to_string(dir.join("verified.json"))
                .await
                .unwrap(),
            "previous-config"
        );
        tokio::fs::write(dir.join("model.onnx"), bytes)
            .await
            .unwrap();
        assert!(refresh_ready_marker(&dir, &pack).await.unwrap());
        assert!(ready_marker(&dir, &pack, &weights_fingerprint(&pack)).await);
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }
}
