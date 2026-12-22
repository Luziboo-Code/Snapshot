use image::RgbaImage;
use std::sync::Arc;
use video_shot_assistant::{
    LogLevel, MonitorInfo, SendOutcome, SessionEvent, UpdateInfo, WindowInfo,
};

pub enum UiEvent {
    Windows(Vec<WindowInfo>),
    Monitors(Vec<MonitorInfo>),
    Session {
        generation: u64,
        event: SessionEvent,
    },
    Preview {
        generation: u64,
        frame: Arc<RgbaImage>,
        diff_pct: Option<f32>,
    },
    PreviewError {
        generation: u64,
        message: String,
    },
    Send(SendOutcome),
    SendSkipped {
        message: String,
    },
    Notice {
        level: LogLevel,
        message: String,
    },
    ChatTargets {
        hwnd: i64,
        result: Result<Vec<String>, String>,
    },
    UpdateCheck(Result<UpdateInfo, String>),
    ConsoleEnter,
}
