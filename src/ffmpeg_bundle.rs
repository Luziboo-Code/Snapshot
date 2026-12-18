use anyhow::{Context, Result};
use flate2::read::GzDecoder;
use std::fs::{self, File};
use std::io::copy;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const BUNDLE_ID: &str = "ffmpeg-N-120361-20250724-gpl-v1";

const FILES: &[(&str, &[u8])] = &[
    (
        "ffmpeg.exe",
        include_bytes!("../vendor/ffmpeg/ffmpeg.exe.gz"),
    ),
    (
        "avcodec-62.dll",
        include_bytes!("../vendor/ffmpeg/avcodec-62.dll.gz"),
    ),
    (
        "avdevice-62.dll",
        include_bytes!("../vendor/ffmpeg/avdevice-62.dll.gz"),
    ),
    (
        "avfilter-11.dll",
        include_bytes!("../vendor/ffmpeg/avfilter-11.dll.gz"),
    ),
    (
        "avformat-62.dll",
        include_bytes!("../vendor/ffmpeg/avformat-62.dll.gz"),
    ),
    (
        "avutil-60.dll",
        include_bytes!("../vendor/ffmpeg/avutil-60.dll.gz"),
    ),
    (
        "swresample-6.dll",
        include_bytes!("../vendor/ffmpeg/swresample-6.dll.gz"),
    ),
    (
        "swscale-9.dll",
        include_bytes!("../vendor/ffmpeg/swscale-9.dll.gz"),
    ),
];

static EXTRACT_LOCK: Mutex<()> = Mutex::new(());

pub fn bundle_id() -> &'static str {
    BUNDLE_ID
}

fn cache_root() -> Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("AppData").join("Local"))
        })
        .unwrap_or_else(std::env::temp_dir);
    Ok(base.join("VideoShotAssistant").join("ffmpeg"))
}

fn is_complete(dir: &Path) -> bool {
    let marker_ok = fs::read_to_string(dir.join(".bundle"))
        .map(|text| text.trim() == BUNDLE_ID)
        .unwrap_or(false);
    marker_ok && FILES.iter().all(|(name, _)| dir.join(name).is_file())
}

pub fn ensure_extracted() -> Result<PathBuf> {
    let _guard = EXTRACT_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let root = cache_root()?;
    let dir = root.join(BUNDLE_ID);
    let exe = dir.join("ffmpeg.exe");
    if is_complete(&dir) {
        return Ok(exe);
    }

    fs::create_dir_all(&root).context("创建内置 FFmpeg 缓存目录失败")?;
    let tmp = root.join(format!(".{BUNDLE_ID}.tmp"));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).context("创建临时解压目录失败")?;
    for (name, packed) in FILES {
        let dest = tmp.join(name);
        let mut decoder = GzDecoder::new(*packed);
        let mut output = File::create(&dest)
            .with_context(|| format!("创建内置 FFmpeg 文件失败: {}", dest.display()))?;
        copy(&mut decoder, &mut output)
            .with_context(|| format!("解压内置 FFmpeg 组件失败: {name}"))?;
    }
    fs::write(tmp.join(".bundle"), BUNDLE_ID).context("写入内置 FFmpeg 标记失败")?;
    if dir.exists() {
        let _ = fs::remove_dir_all(&dir);
    }
    fs::rename(&tmp, &dir).with_context(|| format!("部署内置 FFmpeg 失败: {}", dir.display()))?;
    Ok(exe)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    #[ignore = "extracts ~154 MB of bundled FFmpeg into LOCALAPPDATA; run manually"]
    fn embedded_ffmpeg_extracts_and_runs() {
        let exe = ensure_extracted().expect("bundled ffmpeg should extract");
        assert!(
            exe.is_file(),
            "ffmpeg executable missing at {}",
            exe.display()
        );
        assert!(
            exe.to_string_lossy().contains("VideoShotAssistant"),
            "unexpected cache path: {}",
            exe.display()
        );
        let output = Command::new(&exe)
            .arg("-version")
            .output()
            .expect("run ffmpeg");
        assert!(output.status.success());
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            text.contains("ffmpeg version"),
            "unexpected version output: {text}"
        );
        for sibling in [
            "avcodec-62.dll",
            "avformat-62.dll",
            "avutil-60.dll",
            "swscale-9.dll",
        ] {
            assert!(
                exe.parent().unwrap().join(sibling).is_file(),
                "missing {sibling}"
            );
        }
        let again = ensure_extracted().expect("second call should reuse cache");
        assert_eq!(again, exe);
    }
}
