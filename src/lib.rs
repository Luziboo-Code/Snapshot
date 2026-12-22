pub mod capture;
pub mod config;
pub mod dedupe;
pub mod diff;
pub mod export;
pub mod ffmpeg_bundle;
pub mod pdf;
pub mod send;
pub mod session;
#[cfg(target_os = "windows")]
pub mod uia;
pub mod update;
#[cfg(target_os = "windows")]
pub mod winutil;

pub use capture::{MonitorInfo, WindowInfo};
pub use config::{
    AppKind, AppSettings, ExportMode, ImageFormatKind, SendTargetConfig, SourceConfig,
    VideoFormatKind,
};
pub use diff::FrameSignature;
pub use export::{export_image, resolve_ffmpeg};
pub use send::{SendJob, SendOutcome};
pub use session::{LogLevel, SessionEvent, ShotTrigger};
pub use update::UpdateInfo;
