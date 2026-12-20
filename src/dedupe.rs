use crate::config::config_dir;
use crate::send::SendJob;
use crate::winutil::is_image_path;
use anyhow::{Context, Result};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;

const MAX_HISTORY_ENTRIES: usize = 1000;

#[derive(Serialize, Deserialize, Default)]
struct StoredHistory {
    keys: Vec<String>,
}

pub struct SentImageHistory {
    path: PathBuf,
    keys: VecDeque<String>,
}

impl SentImageHistory {
    pub fn history_path() -> PathBuf {
        config_dir().join("sent_images.json")
    }

    pub fn load_default() -> Self {
        Self::load_from(Self::history_path())
    }

    pub fn load_from(path: PathBuf) -> Self {
        let keys = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<StoredHistory>(&text).ok())
            .map(|stored| stored.keys.into_iter().collect())
            .unwrap_or_default();
        Self { path, keys }
    }

    pub fn save(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).context("创建已发送图片历史目录失败")?;
        }
        let stored = StoredHistory {
            keys: self.keys.iter().cloned().collect(),
        };
        let text = serde_json::to_string_pretty(&stored).context("序列化已发送图片历史失败")?;
        fs::write(&self.path, text).context("保存已发送图片历史失败")?;
        Ok(())
    }

    pub fn job_fingerprint(job: &SendJob) -> Option<String> {
        if !is_image_path(&job.path) || !job.path.is_file() {
            return None;
        }
        let image = image::open(&job.path).ok()?.to_rgba8();
        Some(image_fingerprint(&image))
    }

    fn history_key(job: &SendJob, fingerprint: &str) -> String {
        format!(
            "{}|{}|{}|{}",
            job.target.app_name.trim().to_ascii_lowercase(),
            job.target.title.trim().to_ascii_lowercase(),
            job.dialog.trim().to_ascii_lowercase(),
            fingerprint
        )
    }

    pub fn contains(&self, job: &SendJob, fingerprint: &str) -> bool {
        let key = Self::history_key(job, fingerprint);
        self.keys.iter().any(|existing| existing == &key)
    }

    pub fn record(&mut self, job: &SendJob, fingerprint: &str) {
        let key = Self::history_key(job, fingerprint);
        if self.keys.iter().any(|existing| existing == &key) {
            return;
        }
        self.keys.push_back(key);
        while self.keys.len() > MAX_HISTORY_ENTRIES {
            self.keys.pop_front();
        }
    }
}

pub fn image_fingerprint(image: &RgbaImage) -> String {
    let mut hasher = Sha256::new();
    hasher.update(image.width().to_le_bytes());
    hasher.update(image.height().to_le_bytes());
    hasher.update(image.as_raw());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AppKind, SendTargetConfig};
    use image::{Rgba, RgbaImage};
    use std::path::Path;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("vsa_dedupe_{name}_{}_{stamp}", std::process::id()))
    }

    fn job_for(path: &Path, dialog: &str) -> SendJob {
        SendJob {
            path: path.to_path_buf(),
            target: SendTargetConfig {
                hwnd: 1,
                title: "QQ".into(),
                app_name: "QQ.exe".into(),
                app_kind: AppKind::QQ,
            },
            dialog: dialog.into(),
            delay_ms: 600,
        }
    }

    #[test]
    fn skips_same_image_for_same_target_and_conversation_only() {
        let dir = temp_dir("same");
        fs::create_dir_all(&dir).unwrap();
        let image_path = dir.join("shot.png");
        RgbaImage::from_pixel(32, 24, Rgba([12, 34, 56, 255]))
            .save(&image_path)
            .unwrap();
        let job = job_for(&image_path, "我的手机");
        let fingerprint = SentImageHistory::job_fingerprint(&job).expect("fingerprint");
        let mut history = SentImageHistory {
            path: dir.join("history.json"),
            keys: VecDeque::new(),
        };
        assert!(!history.contains(&job, &fingerprint));
        history.record(&job, &fingerprint);
        assert!(history.contains(&job, &fingerprint));
        assert!(!history.contains(&job_for(&image_path, "其他会话"), &fingerprint));

        let other_target = SendJob {
            target: SendTargetConfig {
                hwnd: 2,
                title: "Weixin".into(),
                app_name: "Weixin.exe".into(),
                app_kind: AppKind::WeChat,
            },
            ..job.clone()
        };
        assert!(!history.contains(&other_target, &fingerprint));

        let changed_path = dir.join("shot_changed.png");
        RgbaImage::from_pixel(32, 24, Rgba([99, 34, 56, 255]))
            .save(&changed_path)
            .unwrap();
        let changed_job = job_for(&changed_path, "我的手机");
        let changed_fp = SentImageHistory::job_fingerprint(&changed_job).unwrap();
        assert!(!history.contains(&changed_job, &changed_fp));

        history.save().unwrap();
        let loaded = SentImageHistory::load_from(dir.join("history.json"));
        assert!(loaded.contains(&job, &fingerprint));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_image_jobs_have_no_fingerprint() {
        let dir = temp_dir("nonimage");
        fs::create_dir_all(&dir).unwrap();
        let video = dir.join("clip.mp4");
        fs::write(&video, b"fake mp4").unwrap();
        assert!(SentImageHistory::job_fingerprint(&job_for(&video, "")).is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
