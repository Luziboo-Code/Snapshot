use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const APP_NAME: &str = "Snapshot";
pub const CONFIG_DIR_NAME: &str = "VideoShotAssistant";
pub const CONFIG_FILE_NAME: &str = "config.json";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceConfig {
    Window {
        id: u32,
        #[serde(default)]
        title: String,
    },
    Monitor {
        id: u32,
        #[serde(default)]
        name: String,
    },
    Region {
        monitor_id: u32,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    },
}

impl Default for SourceConfig {
    fn default() -> Self {
        Self::Monitor {
            id: 0,
            name: String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ExportMode {
    #[default]
    Image,
    Video,
}

impl ExportMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Image => "图片",
            Self::Video => "视频",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ImageFormatKind {
    #[default]
    Png,
    Jpeg,
    Webp,
    Bmp,
}

impl ImageFormatKind {
    pub const ALL: [Self; 4] = [Self::Png, Self::Jpeg, Self::Webp, Self::Bmp];

    pub fn label(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::Webp => "WebP",
            Self::Bmp => "BMP",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Bmp => "bmp",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum VideoFormatKind {
    #[default]
    Mp4H264,
    Mp4H265,
    WebmVp9,
    Gif,
}

impl VideoFormatKind {
    pub const ALL: [Self; 4] = [Self::Mp4H264, Self::Mp4H265, Self::WebmVp9, Self::Gif];

    pub fn label(self) -> &'static str {
        match self {
            Self::Mp4H264 => "MP4 · H.264",
            Self::Mp4H265 => "MP4 · H.265",
            Self::WebmVp9 => "WebM · VP9",
            Self::Gif => "GIF 动图",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Mp4H264 => "H.264",
            Self::Mp4H265 => "H.265",
            Self::WebmVp9 => "WebM",
            Self::Gif => "GIF",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp4H264 | Self::Mp4H265 => "mp4",
            Self::WebmVp9 => "webm",
            Self::Gif => "gif",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AppKind {
    WeChat,
    Feishu,
    QQ,
    #[default]
    Other,
}

impl AppKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::WeChat => "微信",
            Self::Feishu => "飞书",
            Self::QQ => "QQ",
            Self::Other => "通用窗口",
        }
    }

    pub fn from_window_names(app_name: &str, title: &str) -> Self {
        let haystack = format!("{app_name} {title}").to_lowercase();
        if haystack.contains("weixin") || haystack.contains("wechat") || haystack.contains("微信")
        {
            Self::WeChat
        } else if haystack.contains("feishu")
            || haystack.contains("lark")
            || haystack.contains("飞书")
        {
            Self::Feishu
        } else if haystack.contains("qq.exe")
            || haystack.contains("tim.exe")
            || haystack.starts_with("qq ")
            || haystack.contains(" qq ")
            || haystack.contains("\\qq")
            || lock_qq(&haystack)
        {
            Self::QQ
        } else {
            Self::Other
        }
    }

    pub fn is_communication(self) -> bool {
        !matches!(self, Self::Other)
    }
}

fn lock_qq(haystack: &str) -> bool {
    haystack
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| part == "qq" || part == "tim")
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SendTargetConfig {
    pub hwnd: i64,
    pub title: String,
    #[serde(default)]
    pub app_name: String,
    #[serde(default)]
    pub app_kind: AppKind,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppSettings {
    pub source: SourceConfig,
    pub export_mode: ExportMode,
    pub image_format: ImageFormatKind,
    pub video_format: VideoFormatKind,
    pub video_fps: u32,
    pub video_crf: u8,
    pub image_quality: u8,
    pub auto_capture: bool,
    pub check_interval_ms: u64,
    pub change_threshold_pct: f32,
    pub min_shot_interval_ms: u64,
    pub change_region_enabled: bool,
    pub change_region_x: u32,
    pub change_region_y: u32,
    pub change_region_width: u32,
    pub change_region_height: u32,
    pub merge_pdf: bool,
    pub send_delay_wechat_sec: u32,
    pub send_delay_qq_sec: u32,
    pub send_delay_feishu_sec: u32,
    pub output_dir: String,
    pub ffmpeg_path: String,
    pub always_on_top: bool,
    pub send_enabled: bool,
    pub send_target: Option<SendTargetConfig>,
    pub send_dialog: String,
    pub send_delay_ms: u64,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            source: SourceConfig::default(),
            export_mode: ExportMode::Image,
            image_format: ImageFormatKind::Png,
            video_format: VideoFormatKind::Mp4H264,
            video_fps: 15,
            video_crf: 23,
            image_quality: 92,
            auto_capture: false,
            check_interval_ms: 500,
            change_threshold_pct: 10.0,
            min_shot_interval_ms: 600,
            change_region_enabled: false,
            change_region_x: 0,
            change_region_y: 0,
            change_region_width: 0,
            change_region_height: 0,
            merge_pdf: false,
            send_delay_wechat_sec: 0,
            send_delay_qq_sec: 0,
            send_delay_feishu_sec: 0,
            output_dir: default_output_dir(),
            ffmpeg_path: String::new(),
            always_on_top: true,
            send_enabled: false,
            send_target: None,
            send_dialog: String::new(),
            send_delay_ms: 600,
        }
    }
}

impl AppSettings {
    pub fn normalize(&mut self) {
        self.video_fps = self.video_fps.clamp(1, 30);
        self.video_crf = self.video_crf.clamp(12, 35);
        self.image_quality = self.image_quality.clamp(50, 100);
        self.check_interval_ms = self.check_interval_ms.clamp(150, 10_000);
        self.change_threshold_pct = self.change_threshold_pct.clamp(0.0, 100.0);
        self.min_shot_interval_ms = self.min_shot_interval_ms.clamp(0, 30_000);
        self.send_delay_ms = self.send_delay_ms.clamp(200, 3_000);
        self.send_delay_wechat_sec = self.send_delay_wechat_sec.clamp(0, 120);
        self.send_delay_qq_sec = self.send_delay_qq_sec.clamp(0, 120);
        self.send_delay_feishu_sec = self.send_delay_feishu_sec.clamp(0, 120);
        if self.output_dir.trim().is_empty() {
            self.output_dir = default_output_dir();
        }
        self.output_dir = self.output_dir.trim().to_string();
        self.ffmpeg_path = self.ffmpeg_path.trim().to_string();
        self.send_dialog = self.send_dialog.trim().to_string();
    }

    pub fn change_image_region(&self) -> Option<crate::diff::ImageRegion> {
        if self.change_region_enabled
            && self.change_region_width > 0
            && self.change_region_height > 0
        {
            Some(crate::diff::ImageRegion {
                x: self.change_region_x,
                y: self.change_region_y,
                width: self.change_region_width,
                height: self.change_region_height,
            })
        } else {
            None
        }
    }
}

fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn default_output_dir() -> String {
    let home = home_dir();
    let videos = home.join("Videos");
    let base = if videos.is_dir() { videos } else { home };
    base.join("VideoShotAssistant")
        .to_string_lossy()
        .into_owned()
}

pub fn config_dir() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        PathBuf::from(appdata).join(CONFIG_DIR_NAME)
    } else {
        home_dir().join(".config").join(CONFIG_DIR_NAME)
    }
}

pub fn config_path() -> PathBuf {
    config_dir().join(CONFIG_FILE_NAME)
}

pub fn load_settings_from(path: &Path) -> AppSettings {
    match fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<AppSettings>(&text) {
            Ok(mut settings) => {
                settings.normalize();
                settings
            }
            Err(err) => {
                log::warn!("config parse failed, using defaults: {err}");
                let mut settings = AppSettings::default();
                settings.normalize();
                settings
            }
        },
        Err(_) => {
            let mut settings = AppSettings::default();
            settings.normalize();
            settings
        }
    }
}

pub fn load_settings() -> AppSettings {
    load_settings_from(&config_path())
}

pub fn save_settings_to(path: &Path, settings: &AppSettings) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(settings)?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text)?;
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

pub fn save_settings(settings: &AppSettings) -> anyhow::Result<()> {
    save_settings_to(&config_path(), settings)
}

pub fn timestamp_compact() -> String {
    chrono::Local::now().format("%Y%m%d_%H%M%S").to_string()
}

pub fn timestamp_log() -> String {
    chrono::Local::now().format("%H:%M:%S").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip() {
        let mut s = AppSettings::default();
        s.export_mode = ExportMode::Video;
        s.video_format = VideoFormatKind::WebmVp9;
        s.auto_capture = true;
        s.change_threshold_pct = 1.5;
        s.send_target = Some(SendTargetConfig {
            hwnd: 12345,
            title: "文件传输助手".into(),
            app_name: "Weixin.exe".into(),
            app_kind: AppKind::WeChat,
        });
        let dir = std::env::temp_dir().join("video_shot_assistant_test_cfg");
        let path = dir.join("config.json");
        let _ = fs::remove_dir_all(&dir);
        save_settings_to(&path, &s).unwrap();
        let loaded = load_settings_from(&path);
        assert_eq!(loaded, s);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_communication_apps() {
        assert_eq!(
            AppKind::from_window_names("Weixin.exe", "微信"),
            AppKind::WeChat
        );
        assert_eq!(
            AppKind::from_window_names("Feishu.exe", "飞书"),
            AppKind::Feishu
        );
        assert_eq!(AppKind::from_window_names("QQ.exe", "QQ"), AppKind::QQ);
        assert_eq!(
            AppKind::from_window_names("notepad.exe", "无标题 - 记事本"),
            AppKind::Other
        );
        assert_eq!(AppKind::from_window_names("TIM.exe", "TIM"), AppKind::QQ);
    }

    #[test]
    fn change_region_defaults_disabled_and_roundtrips() {
        let settings = AppSettings::default();
        assert!(!settings.change_region_enabled);
        assert_eq!(settings.change_image_region(), None);
        assert!(!settings.merge_pdf);
        assert_eq!(settings.send_delay_wechat_sec, 0);
        assert_eq!(settings.send_delay_qq_sec, 0);
        assert_eq!(settings.send_delay_feishu_sec, 0);

        let legacy: AppSettings =
            serde_json::from_str(r#"{"change_threshold_pct": 12.5}"#).unwrap();
        assert!(!legacy.change_region_enabled);
        assert_eq!(legacy.change_region_width, 0);
        assert!(!legacy.merge_pdf);
        assert_eq!(legacy.send_delay_wechat_sec, 0);
        assert_eq!(legacy.send_delay_qq_sec, 0);
        assert_eq!(legacy.send_delay_feishu_sec, 0);
        assert!((legacy.change_threshold_pct - 12.5).abs() < 0.001);

        let mut enabled = settings;
        enabled.change_region_enabled = true;
        enabled.change_region_x = 100;
        enabled.change_region_y = 40;
        enabled.change_region_width = 640;
        enabled.change_region_height = 360;
        assert_eq!(
            enabled.change_image_region(),
            Some(crate::diff::ImageRegion {
                x: 100,
                y: 40,
                width: 640,
                height: 360,
            })
        );
        enabled.change_region_height = 0;
        assert_eq!(enabled.change_image_region(), None);
    }
}
