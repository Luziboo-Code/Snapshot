use crate::events::UiEvent;
use crate::icons::{Icon, icon};
use crate::input::TextInput;
use crate::theme;
use crate::widgets;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Entity, Focusable, FontWeight, IntoElement,
    ParentElement, Render, RenderImage, ScrollHandle, SharedString, Styled, Window,
    WindowControlArea, div, img, prelude::*, px, rgba,
};
use image::RgbaImage;
use smallvec::SmallVec;
use std::cell::Cell;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::{Duration, Instant};
use video_shot_assistant::{
    AppKind, AppSettings, ExportMode, ImageFormatKind, LogLevel, MonitorInfo, SendJob,
    SendTargetConfig, SessionEvent, ShotTrigger, SourceConfig, VideoFormatKind, WindowInfo,
    config as core_config, export, send as core_send, session as core_session,
    update as core_update, winutil,
};

const APP_TITLE: &str = "Snapshot";
const WINDOW_TITLE_HINT: &str = "Snapshot";
const TITLEBAR_HEIGHT: f32 = 48.0;
const SIDEBAR_WIDTH: f32 = 398.0;

fn format_threshold_value(value: f32) -> String {
    let value = value.clamp(0.0, 100.0);
    if (value.fract()).abs() < 0.0005 {
        format!("{value:.0}")
    } else if (value * 10.0).fract().abs() < 0.0005 {
        format!("{value:.1}")
    } else {
        format!("{value:.2}")
    }
}

fn parse_delay_sec(text: &str) -> u32 {
    text.trim().parse::<u32>().unwrap_or(0).min(120)
}

fn monitor_source_name(info: &MonitorInfo) -> String {
    if !info.friendly_name.trim().is_empty() {
        info.friendly_name.trim().to_string()
    } else {
        info.name.clone()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SourceMode {
    Window,
    Desktop,
    Region,
}

impl SourceMode {
    fn from_source(source: &SourceConfig) -> Self {
        match source {
            SourceConfig::Window { .. } => Self::Window,
            SourceConfig::Monitor { .. } => Self::Desktop,
            SourceConfig::Region { .. } => Self::Region,
        }
    }

    fn index(self) -> &'static str {
        match self {
            Self::Window => "A",
            Self::Desktop => "B",
            Self::Region => "C",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Window => "窗口",
            Self::Desktop => "桌面",
            Self::Region => "区域",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Window => Icon::Window,
            Self::Desktop => Icon::Desktop,
            Self::Region => Icon::Region,
        }
    }
}

#[derive(Default)]
struct ScrollDrags {
    sidebar: widgets::ScrollbarDrag,
    window_list: widgets::ScrollbarDrag,
    desktop_list: widgets::ScrollbarDrag,
    region_list: widgets::ScrollbarDrag,
    send_list: widgets::ScrollbarDrag,
    chat_list: widgets::ScrollbarDrag,
    log: widgets::ScrollbarDrag,
    console: widgets::ScrollbarDrag,
}

#[derive(Clone)]
struct LogEntry {
    level: LogLevel,
    time: String,
    message: String,
}

impl LogEntry {
    fn new(level: LogLevel, message: impl Into<String>) -> Self {
        Self {
            level,
            time: core_config::timestamp_log(),
            message: message.into(),
        }
    }
}

pub struct CaptureApp {
    settings: AppSettings,
    window_filter_input: Entity<TextInput>,
    region_x_input: Entity<TextInput>,
    region_y_input: Entity<TextInput>,
    region_w_input: Entity<TextInput>,
    region_h_input: Entity<TextInput>,
    change_region_x_input: Entity<TextInput>,
    change_region_y_input: Entity<TextInput>,
    change_region_w_input: Entity<TextInput>,
    change_region_h_input: Entity<TextInput>,
    output_dir_input: Entity<TextInput>,
    ffmpeg_input: Entity<TextInput>,
    dialog_input: Entity<TextInput>,
    threshold_input: Entity<TextInput>,
    wechat_delay_input: Entity<TextInput>,
    qq_delay_input: Entity<TextInput>,
    feishu_delay_input: Entity<TextInput>,
    console_input: Entity<TextInput>,
    console_open: bool,
    console_log: VecDeque<LogEntry>,
    chat_targets: Vec<String>,
    chat_targets_hwnd: Option<i64>,
    chat_targets_loading: bool,
    sidebar_scroll: ScrollHandle,
    window_list_scroll: ScrollHandle,
    desktop_list_scroll: ScrollHandle,
    region_list_scroll: ScrollHandle,
    send_list_scroll: ScrollHandle,
    chat_list_scroll: ScrollHandle,
    log_scroll: ScrollHandle,
    console_scroll: ScrollHandle,
    slider_drag: widgets::SliderDrag,
    scroll_drags: ScrollDrags,
    roi_drag: Rc<Cell<Option<widgets::RoiDrag>>>,
    app_icon: Arc<RenderImage>,
    windows: Vec<WindowInfo>,
    windows_loaded: bool,
    monitors: Vec<MonitorInfo>,
    preview: Option<Arc<RenderImage>>,
    preview_size: Option<(u32, u32)>,
    preview_error: Option<String>,
    running: bool,
    stopping: bool,
    recording_mode: Option<ExportMode>,
    status_title: String,
    status_level: LogLevel,
    logs: VecDeque<LogEntry>,
    shots_this_session: u32,
    send_ok_count: u32,
    send_fail_count: u32,
    elapsed_ms: u64,
    last_diff_pct: Option<f32>,
    latest_output: Option<PathBuf>,
    tx: Sender<UiEvent>,
    send_tx: Sender<SendJob>,
    preview_stop: Arc<AtomicBool>,
    preview_generation: u64,
    session_generation: u64,
    session_stop: Option<Arc<AtomicBool>>,
    session_started_at: Option<Instant>,
    last_elapsed_bucket: u64,
    own_hwnd: Option<isize>,
    hotkey_guard: Option<winutil::StopHotkey>,
    minimized_for_session: bool,
    last_window_id: Option<u32>,
    last_monitor_id: u32,
    send_show_all: bool,
    update_checking: bool,
    update_status: Option<String>,
    update_info: Option<core_update::UpdateInfo>,
}

impl CaptureApp {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut settings = core_config::load_settings();
        settings.normalize();

        let (tx, events_rx) = mpsc::channel::<UiEvent>();
        let (send_tx, send_rx) = mpsc::channel::<SendJob>();

        let send_events = tx.clone();
        thread::spawn(move || {
            use video_shot_assistant::dedupe::SentImageHistory;
            let mut sent_history = SentImageHistory::load_default();
            while let Ok(job) = send_rx.recv() {
                let fingerprint = SentImageHistory::job_fingerprint(&job);
                if let Some(fingerprint) = &fingerprint
                    && sent_history.contains(&job, fingerprint)
                {
                    let file_name = job
                        .path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string();
                    let message = format!(
                        "检测到相同图片之前已发送过（同一目标和会话），已跳过发送：{file_name}"
                    );
                    if send_events.send(UiEvent::SendSkipped { message }).is_err() {
                        break;
                    }
                    continue;
                }
                let outcome = core_send::send_file(&job);
                let is_ok = outcome.ok;
                if send_events.send(UiEvent::Send(outcome)).is_err() {
                    break;
                }
                if is_ok {
                    if let Some(fingerprint) = &fingerprint {
                        sent_history.record(&job, fingerprint);
                        if let Err(err) = sent_history.save() {
                            let _ = send_events.send(UiEvent::Notice {
                                level: LogLevel::Warn,
                                message: format!("保存已发送图片历史失败：{err:#}"),
                            });
                        }
                    }
                    thread::sleep(Duration::from_millis(300));
                } else {
                    thread::sleep(Duration::from_millis(100));
                }
            }
        });

        let last_window_id = match &settings.source {
            SourceConfig::Window { id, .. } if *id != 0 => Some(*id),
            _ => None,
        };
        let last_monitor_id = match &settings.source {
            SourceConfig::Monitor { id, .. } => *id,
            SourceConfig::Region { monitor_id, .. } => *monitor_id,
            _ => 0,
        };
        let (init_x, init_y, init_w, init_h) = match &settings.source {
            SourceConfig::Region {
                x,
                y,
                width,
                height,
                ..
            } => (
                x.to_string(),
                y.to_string(),
                width.to_string(),
                height.to_string(),
            ),
            _ => ("0".into(), "0".into(), String::new(), String::new()),
        };

        let window_filter_input = cx.new(|cx| TextInput::new(cx, "", "搜索窗口标题或程序名…"));
        let region_x_input = cx.new(|cx| TextInput::new(cx, init_x, "X"));
        let region_y_input = cx.new(|cx| TextInput::new(cx, init_y, "Y"));
        let region_w_input = cx.new(|cx| TextInput::new(cx, init_w, "宽度"));
        let region_h_input = cx.new(|cx| TextInput::new(cx, init_h, "高度"));
        let change_region_x_init = settings.change_region_x.to_string();
        let change_region_y_init = settings.change_region_y.to_string();
        let change_region_w_init = if settings.change_region_width > 0 {
            settings.change_region_width.to_string()
        } else {
            String::new()
        };
        let change_region_h_init = if settings.change_region_height > 0 {
            settings.change_region_height.to_string()
        } else {
            String::new()
        };
        let change_region_x_input = cx.new(|cx| TextInput::new(cx, change_region_x_init, "0"));
        let change_region_y_input = cx.new(|cx| TextInput::new(cx, change_region_y_init, "0"));
        let change_region_w_input = cx.new(|cx| TextInput::new(cx, change_region_w_init, "宽度"));
        let change_region_h_input = cx.new(|cx| TextInput::new(cx, change_region_h_init, "高度"));
        let output_dir_input =
            cx.new(|cx| TextInput::new(cx, settings.output_dir.clone(), "输出目录"));
        let ffmpeg_input = cx.new(|cx| {
            TextInput::new(
                cx,
                settings.ffmpeg_path.clone(),
                "内置 FFmpeg（可填写外部 ffmpeg.exe 覆盖）",
            )
        });
        let dialog_input =
            cx.new(|cx| TextInput::new(cx, settings.send_dialog.clone(), "留空发送到当前会话"));
        let threshold_input = cx.new(|cx| {
            TextInput::new(
                cx,
                format_threshold_value(settings.change_threshold_pct),
                "0-100",
            )
        });
        let wechat_delay_input =
            cx.new(|cx| TextInput::new(cx, settings.send_delay_wechat_sec.to_string(), "0"));
        let qq_delay_input =
            cx.new(|cx| TextInput::new(cx, settings.send_delay_qq_sec.to_string(), "0"));
        let feishu_delay_input =
            cx.new(|cx| TextInput::new(cx, settings.send_delay_feishu_sec.to_string(), "0"));
        let console_input = cx.new(|cx| {
            let mut input = TextInput::new(cx, "", "输入命令，Enter 执行；help 查看命令");
            input.set_dark(true, cx);
            input
        });
        let console_focus = console_input.focus_handle(cx);
        let console_enter_tx = tx.clone();
        cx.intercept_keystrokes(move |event, window, cx| {
            let modifiers = &event.keystroke.modifiers;
            let plain =
                !modifiers.control && !modifiers.alt && !modifiers.shift && !modifiers.platform;
            if plain
                && event.keystroke.key.eq_ignore_ascii_case("enter")
                && console_focus.is_focused(window)
            {
                let _ = console_enter_tx.send(UiEvent::ConsoleEnter);
                cx.stop_propagation();
            }
        })
        .detach();

        let mut logs = VecDeque::new();
        logs.push_back(LogEntry::new(
            LogLevel::Info,
            format!("{} 已启动，正在读取窗口与显示器列表…", APP_TITLE),
        ));
        let mut console_log = VecDeque::new();
        console_log.push_back(LogEntry::new(
            LogLevel::Info,
            format!("{} 命令行窗口 v{}", APP_TITLE, env!("CARGO_PKG_VERSION")),
        ));
        console_log.push_back(LogEntry::new(
            LogLevel::Info,
            "输入 help 查看可用命令；start / stop 可控制采集任务",
        ));

        let own_hwnd = winutil::find_own_main_window(WINDOW_TITLE_HINT);
        let console_open = std::env::args().any(|arg| arg == "--console" || arg == "-c");
        let app_icon_pixels = image::load_from_memory(include_bytes!("../assets/app-icon.png"))
            .expect("decode embedded app icon")
            .to_rgba8();
        let app_icon = rgba_to_render_image(&app_icon_pixels);
        let mut app = Self {
            settings,
            window_filter_input,
            region_x_input,
            region_y_input,
            region_w_input,
            region_h_input,
            change_region_x_input,
            change_region_y_input,
            change_region_w_input,
            change_region_h_input,
            output_dir_input,
            ffmpeg_input,
            dialog_input,
            threshold_input,
            wechat_delay_input,
            qq_delay_input,
            feishu_delay_input,
            console_input,
            console_open,
            console_log,
            chat_targets: Vec::new(),
            chat_targets_hwnd: None,
            chat_targets_loading: false,
            sidebar_scroll: ScrollHandle::new(),
            window_list_scroll: ScrollHandle::new(),
            desktop_list_scroll: ScrollHandle::new(),
            region_list_scroll: ScrollHandle::new(),
            send_list_scroll: ScrollHandle::new(),
            chat_list_scroll: ScrollHandle::new(),
            log_scroll: ScrollHandle::new(),
            console_scroll: ScrollHandle::new(),
            slider_drag: widgets::SliderDrag::new(),
            scroll_drags: ScrollDrags::default(),
            roi_drag: Rc::new(Cell::new(None)),
            app_icon,
            windows: Vec::new(),
            windows_loaded: false,
            monitors: Vec::new(),
            preview: None,
            preview_size: None,
            preview_error: None,
            running: false,
            stopping: false,
            recording_mode: None,
            status_title: "就绪".into(),
            status_level: LogLevel::Info,
            logs,
            shots_this_session: 0,
            send_ok_count: 0,
            send_fail_count: 0,
            elapsed_ms: 0,
            last_diff_pct: None,
            latest_output: None,
            tx: tx.clone(),
            send_tx,
            preview_stop: Arc::new(AtomicBool::new(false)),
            preview_generation: 0,
            session_generation: 0,
            session_stop: None,
            session_started_at: None,
            last_elapsed_bucket: 0,
            own_hwnd,
            hotkey_guard: None,
            minimized_for_session: false,
            last_window_id,
            last_monitor_id,
            send_show_all: false,
            update_checking: false,
            update_status: None,
            update_info: None,
        };

        crate::preview::spawn_window_refresh(app.tx.clone());
        crate::preview::spawn_monitor_refresh(app.tx.clone());
        export::prewarm_embedded_ffmpeg();
        app.restart_preview(cx);
        app.start_update_check(true, cx);

        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let mut events = Vec::new();
                while let Ok(event) = events_rx.try_recv() {
                    events.push(event);
                    if events.len() >= 128 {
                        break;
                    }
                }
                let had_events = !events.is_empty();
                let result = this.update(cx, |view, cx| {
                    let mut changed = had_events;
                    if had_events {
                        view.handle_events(events, cx);
                    }
                    if view.pump_clock() {
                        changed = true;
                    }
                    if view.sync_threshold_from_input(cx) {
                        changed = true;
                    }
                    if view.sync_change_region_from_inputs(cx) {
                        changed = true;
                    }
                    if changed {
                        cx.notify();
                    }
                });
                if result.is_err() {
                    break;
                }
            }
        })
        .detach();

        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(260))
                .await;
            let hwnd = winutil::find_own_main_window(WINDOW_TITLE_HINT);
            let _ = this.update(cx, |view, cx| {
                if let Some(hwnd) = hwnd {
                    view.own_hwnd = Some(hwnd);
                    view.apply_topmost();
                }
                cx.notify();
            });
        })
        .detach();

        app
    }

    fn push_log(&mut self, level: LogLevel, message: impl Into<String>) {
        let entry = LogEntry::new(level, message);
        self.logs.push_front(entry.clone());
        while self.logs.len() > 100 {
            self.logs.pop_back();
        }
        self.console_log.push_back(entry);
        while self.console_log.len() > 400 {
            self.console_log.pop_front();
        }
    }

    fn push_console(&mut self, level: LogLevel, message: impl Into<String>) {
        self.console_log.push_back(LogEntry::new(level, message));
        while self.console_log.len() > 400 {
            self.console_log.pop_front();
        }
    }

    fn sync_threshold_from_input(&mut self, cx: &App) -> bool {
        let text = Self::read_input(&self.threshold_input, cx);
        let Ok(value) = text.trim().parse::<f32>() else {
            return false;
        };
        if !value.is_finite() || !(0.0..=100.0).contains(&value) {
            return false;
        }
        if (value - self.settings.change_threshold_pct).abs() <= 0.001 {
            return false;
        }
        self.settings.change_threshold_pct = value;
        true
    }

    fn pump_clock(&mut self) -> bool {
        if !self.running {
            return false;
        }
        let Some(started) = self.session_started_at else {
            return false;
        };
        let elapsed = started.elapsed().as_millis() as u64;
        self.elapsed_ms = elapsed;
        let bucket = elapsed / 250;
        if bucket != self.last_elapsed_bucket {
            self.last_elapsed_bucket = bucket;
            return true;
        }
        false
    }

    fn read_input(input: &Entity<TextInput>, cx: &App) -> String {
        input.read(cx).text()
    }

    fn collect_settings(&mut self, cx: &App) -> AppSettings {
        let mut settings = self.settings.clone();
        settings.output_dir = Self::read_input(&self.output_dir_input, cx)
            .trim()
            .to_string();
        settings.ffmpeg_path = Self::read_input(&self.ffmpeg_input, cx).trim().to_string();
        settings.send_dialog = Self::read_input(&self.dialog_input, cx).trim().to_string();
        settings.change_region_x = Self::read_input(&self.change_region_x_input, cx)
            .trim()
            .parse::<u32>()
            .unwrap_or(0);
        settings.change_region_y = Self::read_input(&self.change_region_y_input, cx)
            .trim()
            .parse::<u32>()
            .unwrap_or(0);
        settings.change_region_width = Self::read_input(&self.change_region_w_input, cx)
            .trim()
            .parse::<u32>()
            .unwrap_or(0);
        settings.change_region_height = Self::read_input(&self.change_region_h_input, cx)
            .trim()
            .parse::<u32>()
            .unwrap_or(0);
        settings.send_delay_wechat_sec =
            parse_delay_sec(&Self::read_input(&self.wechat_delay_input, cx));
        settings.send_delay_qq_sec = parse_delay_sec(&Self::read_input(&self.qq_delay_input, cx));
        settings.send_delay_feishu_sec =
            parse_delay_sec(&Self::read_input(&self.feishu_delay_input, cx));
        if let Ok(value) = Self::read_input(&self.threshold_input, cx)
            .trim()
            .parse::<f32>()
            && value.is_finite()
        {
            settings.change_threshold_pct = value;
        }

        if let SourceConfig::Region { monitor_id, .. } = settings.source {
            let x = Self::read_input(&self.region_x_input, cx)
                .trim()
                .parse::<u32>();
            let y = Self::read_input(&self.region_y_input, cx)
                .trim()
                .parse::<u32>();
            let w = Self::read_input(&self.region_w_input, cx)
                .trim()
                .parse::<u32>();
            let h = Self::read_input(&self.region_h_input, cx)
                .trim()
                .parse::<u32>();
            if let (Ok(x), Ok(y), Ok(w), Ok(h)) = (x, y, w, h) {
                settings.source = SourceConfig::Region {
                    monitor_id,
                    x,
                    y,
                    width: w,
                    height: h,
                };
            }
        }
        settings.normalize();
        settings
    }

    fn persist_settings(&mut self, cx: &App) {
        let settings = self.collect_settings(cx);
        if let Err(err) = core_config::save_settings(&settings) {
            log::warn!("save settings failed: {err:#}");
        }
    }

    fn apply_topmost(&self) {
        let Some(hwnd) = self.own_hwnd else {
            return;
        };
        if let Err(err) = winutil::set_topmost(hwnd, self.settings.always_on_top) {
            log::warn!("set topmost failed: {err:#}");
        }
    }

    fn toggle_topmost(&mut self, cx: &mut Context<Self>) {
        let next = !self.settings.always_on_top;
        if self.own_hwnd.is_none() {
            self.own_hwnd = winutil::find_own_main_window(WINDOW_TITLE_HINT);
        }
        let Some(hwnd) = self.own_hwnd else {
            self.push_log(LogLevel::Error, "未能找到应用主窗口，无法切换置顶状态");
            cx.notify();
            return;
        };
        match winutil::set_topmost(hwnd, next) {
            Ok(()) => {
                self.settings.always_on_top = next;
                self.push_log(
                    LogLevel::Info,
                    if next {
                        "窗口已置顶显示"
                    } else {
                        "已取消窗口置顶"
                    },
                );
                self.persist_settings(cx);
            }
            Err(err) => {
                self.push_log(LogLevel::Error, format!("切换置顶状态失败：{err:#}"));
            }
        }
        cx.notify();
    }

    fn restart_preview(&mut self, cx: &mut Context<Self>) {
        self.preview_stop.store(true, Ordering::Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        self.preview_stop = stop.clone();
        self.preview_generation += 1;
        self.roi_drag.set(None);
        self.preview = None;
        self.preview_size = None;
        self.preview_error = None;
        self.last_diff_pct = None;

        if !self.running {
            let region = self.settings.change_image_region();
            crate::preview::spawn_preview(
                self.settings.source.clone(),
                region,
                self.preview_generation,
                self.tx.clone(),
                stop,
            );
        }
        cx.notify();
    }

    fn sync_change_region_fields(&mut self, cx: &App) {
        self.settings.change_region_x = Self::read_input(&self.change_region_x_input, cx)
            .trim()
            .parse::<u32>()
            .unwrap_or(0);
        self.settings.change_region_y = Self::read_input(&self.change_region_y_input, cx)
            .trim()
            .parse::<u32>()
            .unwrap_or(0);
        self.settings.change_region_width = Self::read_input(&self.change_region_w_input, cx)
            .trim()
            .parse::<u32>()
            .unwrap_or(0);
        self.settings.change_region_height = Self::read_input(&self.change_region_h_input, cx)
            .trim()
            .parse::<u32>()
            .unwrap_or(0);
    }

    fn sync_change_region_from_inputs(&mut self, cx: &App) -> bool {
        if !self.settings.change_region_enabled {
            return false;
        }
        let x = Self::read_input(&self.change_region_x_input, cx)
            .trim()
            .parse::<u32>()
            .unwrap_or(0);
        let y = Self::read_input(&self.change_region_y_input, cx)
            .trim()
            .parse::<u32>()
            .unwrap_or(0);
        let width = Self::read_input(&self.change_region_w_input, cx)
            .trim()
            .parse::<u32>()
            .unwrap_or(0);
        let height = Self::read_input(&self.change_region_h_input, cx)
            .trim()
            .parse::<u32>()
            .unwrap_or(0);
        if self.settings.change_region_x == x
            && self.settings.change_region_y == y
            && self.settings.change_region_width == width
            && self.settings.change_region_height == height
        {
            return false;
        }
        self.settings.change_region_x = x;
        self.settings.change_region_y = y;
        self.settings.change_region_width = width;
        self.settings.change_region_height = height;
        true
    }

    fn restart_preview_keep(&mut self, cx: &mut Context<Self>) {
        self.preview_stop.store(true, Ordering::Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        self.preview_stop = stop.clone();
        self.preview_generation += 1;
        self.last_diff_pct = None;
        if !self.running {
            let region = self.settings.change_image_region();
            crate::preview::spawn_preview(
                self.settings.source.clone(),
                region,
                self.preview_generation,
                self.tx.clone(),
                stop,
            );
        }
        cx.notify();
    }

    fn apply_region_selection(
        &mut self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        cx: &mut Context<Self>,
    ) {
        self.settings.change_region_enabled = true;
        self.settings.change_region_x = x;
        self.settings.change_region_y = y;
        self.settings.change_region_width = width;
        self.settings.change_region_height = height;
        self.change_region_x_input
            .update(cx, |input, cx| input.set_text_silent(x.to_string(), cx));
        self.change_region_y_input
            .update(cx, |input, cx| input.set_text_silent(y.to_string(), cx));
        self.change_region_w_input
            .update(cx, |input, cx| input.set_text_silent(width.to_string(), cx));
        self.change_region_h_input.update(cx, |input, cx| {
            input.set_text_silent(height.to_string(), cx)
        });
        self.persist_settings(cx);
        self.push_log(
            LogLevel::Info,
            format!("已在实时预览中框选监测区域：({x}, {y}) {width}×{height}"),
        );
        self.restart_preview_keep(cx);
    }

    fn set_preview(&mut self, frame: Arc<RgbaImage>, diff_pct: Option<f32>) {
        let (width, height) = frame.dimensions();
        self.preview = Some(rgba_to_render_image(&frame));
        self.preview_size = Some((width, height));
        self.preview_error = None;
        if diff_pct.is_some() {
            self.last_diff_pct = diff_pct;
        }
    }

    fn set_region_inputs(
        &mut self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.region_x_input
            .update(cx, |input, cx| input.set_text(x.to_string(), window, cx));
        self.region_y_input
            .update(cx, |input, cx| input.set_text(y.to_string(), window, cx));
        self.region_w_input
            .update(cx, |input, cx| input.set_text(w.to_string(), window, cx));
        self.region_h_input
            .update(cx, |input, cx| input.set_text(h.to_string(), window, cx));
    }

    fn set_region_inputs_silent(&mut self, x: u32, y: u32, w: u32, h: u32, cx: &mut Context<Self>) {
        self.region_x_input
            .update(cx, |input, cx| input.set_text_silent(x.to_string(), cx));
        self.region_y_input
            .update(cx, |input, cx| input.set_text_silent(y.to_string(), cx));
        self.region_w_input
            .update(cx, |input, cx| input.set_text_silent(w.to_string(), cx));
        self.region_h_input
            .update(cx, |input, cx| input.set_text_silent(h.to_string(), cx));
    }

    fn pick_monitor(&self, preferred_id: u32) -> Option<MonitorInfo> {
        self.monitors
            .iter()
            .find(|m| m.id == preferred_id)
            .or_else(|| self.monitors.iter().find(|m| m.is_primary))
            .or_else(|| self.monitors.first())
            .cloned()
    }

    fn pick_window(&self, preferred_id: Option<u32>) -> Option<WindowInfo> {
        preferred_id
            .and_then(|id| self.windows.iter().find(|w| w.id == id))
            .or_else(|| self.windows.first())
            .cloned()
    }

    fn select_source_mode(
        &mut self,
        mode: SourceMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.running {
            self.push_log(LogLevel::Warn, "采集正在运行，请先停止后再切换目标类型");
            cx.notify();
            return;
        }
        let next = match mode {
            SourceMode::Window => {
                if let Some(info) = self.pick_window(self.last_window_id) {
                    self.last_window_id = Some(info.id);
                    SourceConfig::Window {
                        id: info.id,
                        title: info.title,
                    }
                } else {
                    SourceConfig::Window {
                        id: 0,
                        title: String::new(),
                    }
                }
            }
            SourceMode::Desktop => {
                if let Some(info) = self.pick_monitor(self.last_monitor_id) {
                    self.last_monitor_id = info.id;
                    SourceConfig::Monitor {
                        id: info.id,
                        name: monitor_source_name(&info),
                    }
                } else {
                    SourceConfig::Monitor {
                        id: 0,
                        name: String::new(),
                    }
                }
            }
            SourceMode::Region => {
                if let Some(info) = self.pick_monitor(self.last_monitor_id) {
                    self.last_monitor_id = info.id;
                    self.set_region_inputs(0, 0, info.width, info.height, window, cx);
                    SourceConfig::Region {
                        monitor_id: info.id,
                        x: 0,
                        y: 0,
                        width: info.width,
                        height: info.height,
                    }
                } else {
                    SourceConfig::Region {
                        monitor_id: 0,
                        x: 0,
                        y: 0,
                        width: 0,
                        height: 0,
                    }
                }
            }
        };
        self.settings.source = next;
        self.push_log(
            LogLevel::Info,
            format!("采集目标已切换为「{}」", mode.label()),
        );
        self.restart_preview(cx);
        self.persist_settings(cx);
    }

    fn select_window(&mut self, info: WindowInfo, _window: &mut Window, cx: &mut Context<Self>) {
        if self.running {
            self.push_log(LogLevel::Warn, "采集正在运行，请先停止后再切换目标窗口");
            cx.notify();
            return;
        }
        self.last_window_id = Some(info.id);
        self.settings.source = SourceConfig::Window {
            id: info.id,
            title: info.title.clone(),
        };
        self.restart_preview(cx);
        self.persist_settings(cx);
    }

    fn select_desktop_monitor(
        &mut self,
        info: MonitorInfo,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.running {
            self.push_log(LogLevel::Warn, "采集正在运行，请先停止后再切换显示器");
            cx.notify();
            return;
        }
        self.last_monitor_id = info.id;
        self.settings.source = SourceConfig::Monitor {
            id: info.id,
            name: monitor_source_name(&info),
        };
        self.restart_preview(cx);
        self.persist_settings(cx);
    }

    fn select_region_monitor(
        &mut self,
        info: MonitorInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.running {
            self.push_log(LogLevel::Warn, "采集正在运行，请先停止后再切换显示器");
            cx.notify();
            return;
        }
        if let Some(current) = self.pick_monitor(info.id) {
            self.last_monitor_id = current.id;
            self.set_region_inputs(0, 0, current.width, current.height, window, cx);
            self.settings.source = SourceConfig::Region {
                monitor_id: current.id,
                x: 0,
                y: 0,
                width: current.width,
                height: current.height,
            };
            self.restart_preview(cx);
            self.persist_settings(cx);
        }
    }

    fn apply_region(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.running {
            self.push_log(LogLevel::Warn, "采集正在运行，请先停止后再修改区域");
            cx.notify();
            return;
        }
        let monitor_id = match self.settings.source {
            SourceConfig::Region { monitor_id, .. } => monitor_id,
            _ => self.last_monitor_id,
        };
        let Some(monitor) = self.pick_monitor(monitor_id) else {
            self.push_log(LogLevel::Error, "显示器列表尚未就绪，无法应用区域");
            cx.notify();
            return;
        };
        let x_text = Self::read_input(&self.region_x_input, cx);
        let y_text = Self::read_input(&self.region_y_input, cx);
        let w_text = Self::read_input(&self.region_w_input, cx);
        let h_text = Self::read_input(&self.region_h_input, cx);
        let x = x_text.trim().parse::<u32>().unwrap_or(0);
        let y = y_text.trim().parse::<u32>().unwrap_or(0);
        let w = w_text.trim().parse::<u32>().unwrap_or(0);
        let h = h_text.trim().parse::<u32>().unwrap_or(0);
        if w == 0 || h == 0 {
            self.push_log(LogLevel::Error, "区域宽高必须为大于 0 的整数");
            self.status_title = "区域无效".into();
            self.status_level = LogLevel::Error;
            cx.notify();
            return;
        }
        if x >= monitor.width
            || y >= monitor.height
            || x.saturating_add(w) > monitor.width
            || y.saturating_add(h) > monitor.height
        {
            self.push_log(
                LogLevel::Error,
                format!(
                    "区域 ({x}, {y}, {w}×{h}) 超出显示器范围（{}×{}）",
                    monitor.width, monitor.height
                ),
            );
            self.status_title = "区域无效".into();
            self.status_level = LogLevel::Error;
            cx.notify();
            return;
        }
        self.last_monitor_id = monitor.id;
        self.settings.source = SourceConfig::Region {
            monitor_id: monitor.id,
            x,
            y,
            width: w,
            height: h,
        };
        self.push_log(
            LogLevel::Info,
            format!("已应用截图区域：({x}, {y}) · {w}×{h}"),
        );
        self.restart_preview(cx);
        self.persist_settings(cx);
    }

    fn fill_region_full(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let preferred = match self.settings.source {
            SourceConfig::Region { monitor_id, .. } => monitor_id,
            _ => self.last_monitor_id,
        };
        let Some(monitor) = self.pick_monitor(preferred) else {
            self.push_log(LogLevel::Error, "显示器列表尚未就绪，无法填充区域");
            cx.notify();
            return;
        };
        self.last_monitor_id = monitor.id;
        self.set_region_inputs(0, 0, monitor.width, monitor.height, window, cx);
        self.settings.source = SourceConfig::Region {
            monitor_id: monitor.id,
            x: 0,
            y: 0,
            width: monitor.width,
            height: monitor.height,
        };
        self.push_log(
            LogLevel::Info,
            format!("已选择整块屏幕区域：{}×{}", monitor.width, monitor.height),
        );
        self.restart_preview(cx);
        self.persist_settings(cx);
    }

    fn start_session(&mut self, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        let mut settings = self.collect_settings(cx);

        let validation: Result<(), String> = (|| {
            match &settings.source {
                SourceConfig::Window { id, title } => {
                    if *id == 0 && title.trim().is_empty() {
                        return Err("请先从窗口列表中选择一个目标窗口".into());
                    }
                    if self.windows_loaded
                        && !self.windows.is_empty()
                        && !self.windows.iter().any(|w| {
                            w.id == *id || (!title.trim().is_empty() && w.title == title.trim())
                        })
                    {
                        return Err("所选窗口已关闭，请刷新窗口列表后重新选择".into());
                    }
                }
                SourceConfig::Monitor { id, name } => {
                    let hint = name.trim();
                    if !self.monitors.is_empty()
                        && !self.monitors.iter().any(|m| {
                            m.id == *id
                                || (!hint.is_empty() && (m.name == hint || m.friendly_name == hint))
                        })
                    {
                        return Err("所选显示器已断开，请重新选择采集目标".into());
                    }
                }
                SourceConfig::Region { width, height, .. } => {
                    if *width == 0 || *height == 0 {
                        return Err("请先填写宽高并点击「应用区域」".into());
                    }
                }
            }
            if settings.auto_capture
                && settings.change_region_enabled
                && (settings.change_region_width == 0 || settings.change_region_height == 0)
            {
                return Err("已开启「仅监测指定区域变化」，请填写有效的区域宽度和高度".into());
            }
            if settings.export_mode == ExportMode::Video {
                if let Err(err) = export::resolve_ffmpeg(&settings.ffmpeg_path) {
                    return Err(format!("{err:#}"));
                }
            }
            if settings.send_enabled {
                let Some(target) = settings.send_target.clone() else {
                    return Err("已开启自动发送，请先勾选一个发送目标窗口".into());
                };
                if !winutil::is_window(target.hwnd as isize) {
                    return Err(format!(
                        "发送目标窗口「{}」已关闭，请刷新窗口列表后重新勾选",
                        target.title
                    ));
                }
            }
            Ok(())
        })();

        if let Err(message) = validation {
            self.push_log(LogLevel::Error, message.clone());
            self.status_title = "无法开始".into();
            self.status_level = LogLevel::Error;
            cx.notify();
            return;
        }

        if let Err(err) = core_config::save_settings(&settings) {
            log::warn!("save settings failed: {err:#}");
        }
        settings.normalize();
        self.settings = settings.clone();
        let normalized_threshold = format_threshold_value(settings.change_threshold_pct);
        if Self::read_input(&self.threshold_input, cx).trim() != normalized_threshold {
            self.threshold_input.update(cx, |input, cx| {
                input.set_text_silent(normalized_threshold, cx)
            });
        }

        self.preview_stop.store(true, Ordering::Relaxed);
        self.preview = None;
        self.preview_size = None;
        self.preview_error = None;
        self.preview_generation += 1;
        self.roi_drag.set(None);
        self.session_generation += 1;

        let stop = Arc::new(AtomicBool::new(false));
        self.session_stop = Some(stop.clone());
        self.running = true;
        self.stopping = false;
        self.recording_mode = Some(settings.export_mode);
        self.session_started_at = Some(Instant::now());
        self.last_elapsed_bucket = 0;
        self.elapsed_ms = 0;
        self.shots_this_session = 0;
        self.last_diff_pct = None;
        self.status_level = LogLevel::Info;
        self.status_title = match (settings.export_mode, settings.auto_capture) {
            (ExportMode::Video, _) => "正在启动录制…",
            (ExportMode::Image, true) => "正在启动监测…",
            (ExportMode::Image, false) => "正在截图…",
        }
        .into();

        let should_minimize = matches!(
            settings.source,
            SourceConfig::Monitor { .. } | SourceConfig::Region { .. }
        ) && (settings.export_mode == ExportMode::Video
            || settings.auto_capture);
        self.minimized_for_session = false;
        if let Some(guard) = self.hotkey_guard.take() {
            guard.release();
        }
        if should_minimize {
            if self.own_hwnd.is_none() {
                self.own_hwnd = winutil::find_own_main_window(WINDOW_TITLE_HINT);
            }
            if let Some(hwnd) = self.own_hwnd {
                match winutil::register_stop_hotkey(stop.clone()) {
                    Ok(guard) => {
                        self.hotkey_guard = Some(guard);
                        winutil::minimize_window(hwnd);
                        self.minimized_for_session = true;
                        self.push_log(
                            LogLevel::Info,
                            "为避免把本窗口录入画面，已自动最小化；按 Ctrl+Shift+F9 可立即停止采集（也可点击任务栏图标恢复窗口后点击停止）",
                        );
                    }
                    Err(err) => {
                        self.push_log(
                            LogLevel::Warn,
                            format!(
                                "无法注册全局停止热键（{err:#}），窗口保持可见。请移开或取消置顶本窗口，避免把它一起录入"
                            ),
                        );
                    }
                }
            } else {
                self.push_log(
                    LogLevel::Warn,
                    "未找到应用主窗口，无法自动最小化，请移开本窗口避免被录入",
                );
            }
        }

        let generation = self.session_generation;
        let tx = self.tx.clone();
        thread::spawn(move || {
            let (inner_tx, inner_rx) = mpsc::channel::<SessionEvent>();
            let forward_tx = tx.clone();
            let forward = thread::spawn(move || {
                while let Ok(event) = inner_rx.recv() {
                    let finished = matches!(event, SessionEvent::Finished { .. });
                    if forward_tx
                        .send(UiEvent::Session { generation, event })
                        .is_err()
                    {
                        break;
                    }
                    if finished {
                        break;
                    }
                }
            });
            core_session::run_session(settings, inner_tx, stop);
            let _ = forward.join();
        });

        cx.notify();
    }

    fn stop_session(&mut self, cx: &mut Context<Self>) {
        if !self.running || self.stopping {
            return;
        }
        if let Some(stop) = &self.session_stop {
            stop.store(true, Ordering::Relaxed);
            self.stopping = true;
            self.status_title = if self.recording_mode == Some(ExportMode::Video) {
                "正在停止并封装视频…".into()
            } else {
                "正在停止监测…".into()
            };
            self.status_level = LogLevel::Info;
            self.push_log(
                LogLevel::Info,
                if self.recording_mode == Some(ExportMode::Video) {
                    "收到停止指令，正在收尾 FFmpeg 编码…"
                } else {
                    "收到停止指令，正在结束监测…"
                },
            );
            cx.notify();
        }
    }

    fn on_primary_click(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.running {
            self.stop_session(cx);
        } else {
            let _ = window;
            self.start_session(cx);
        }
    }

    fn queue_send(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !path.is_file() {
            self.push_log(
                LogLevel::Error,
                format!("待发送文件不存在：{}", path.display()),
            );
            return;
        }
        let Some(target) = self.settings.send_target.clone() else {
            self.push_log(LogLevel::Warn, "未勾选发送目标窗口，已跳过发送");
            return;
        };
        let target = self.resolve_send_target(target);
        let Some(target) = target else {
            self.push_log(
                LogLevel::Error,
                "发送目标窗口已关闭，请刷新窗口列表后重新勾选",
            );
            return;
        };
        self.settings.send_target = Some(target.clone());
        let job = SendJob {
            path: path.clone(),
            target: target.clone(),
            dialog: Self::read_input(&self.dialog_input, cx).trim().to_string(),
            delay_ms: self.settings.send_delay_ms,
        };
        let file_name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let kind = if target.app_kind == AppKind::Other {
            AppKind::from_window_names(&target.app_name, &target.title)
        } else {
            target.app_kind
        };
        let delay_sec = if winutil::is_image_path(&path) {
            match kind {
                AppKind::WeChat => parse_delay_sec(&Self::read_input(&self.wechat_delay_input, cx)),
                AppKind::QQ => parse_delay_sec(&Self::read_input(&self.qq_delay_input, cx)),
                AppKind::Feishu => parse_delay_sec(&Self::read_input(&self.feishu_delay_input, cx)),
                _ => 0,
            }
        } else {
            0
        };
        if delay_sec > 0 {
            let send_tx = self.send_tx.clone();
            let log_tx = self.tx.clone();
            let delayed_job = job.clone();
            let delayed_name = file_name.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_secs(u64::from(delay_sec)));
                if send_tx.send(delayed_job).is_err() {
                    let _ = log_tx.send(UiEvent::Notice {
                        level: LogLevel::Error,
                        message: format!("延迟发送队列不可用，无法发送：{delayed_name}"),
                    });
                }
            });
            self.push_log(
                LogLevel::Info,
                format!(
                    "已加入延迟发送队列：{file_name}（等待 {delay_sec} 秒后发送；期间更清晰的画面会覆盖该截图）"
                ),
            );
            return;
        }
        match self.send_tx.send(job) {
            Ok(()) => {
                self.push_log(
                    LogLevel::Info,
                    format!("已加入自动发送队列：{file_name}（发送时请勿操作鼠标键盘）"),
                );
            }
            Err(_) => {
                self.push_log(LogLevel::Error, "发送队列不可用，无法加入发送任务");
            }
        }
    }

    fn resolve_send_target(&self, target: SendTargetConfig) -> Option<SendTargetConfig> {
        if winutil::is_window(target.hwnd as isize) {
            return Some(target);
        }
        let info = self.windows.iter().find(|w| {
            w.title == target.title
                && (target.app_name.is_empty() || w.app_name.eq_ignore_ascii_case(&target.app_name))
        })?;
        let kind = match target.app_kind {
            AppKind::Other => AppKind::from_window_names(&info.app_name, &info.title),
            kind => kind,
        };
        Some(SendTargetConfig {
            hwnd: info.id as i64,
            title: info.title.clone(),
            app_name: info.app_name.clone(),
            app_kind: kind,
        })
    }

    fn auto_send_if_enabled(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.settings.send_enabled {
            self.queue_send(path, cx);
        }
    }

    fn test_send_latest(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.latest_output.clone() else {
            self.push_log(
                LogLevel::Warn,
                "还没有可发送的截图或视频，请先完成一次截图或录制",
            );
            cx.notify();
            return;
        };
        if self.settings.send_target.is_none() {
            self.push_log(LogLevel::Warn, "请先勾选一个发送目标窗口");
            cx.notify();
            return;
        }
        self.queue_send(path, cx);
        cx.notify();
    }

    fn refresh_windows(&mut self, cx: &mut Context<Self>) {
        self.push_log(LogLevel::Info, "正在刷新窗口列表…");
        crate::preview::spawn_window_refresh(self.tx.clone());
        cx.notify();
    }

    fn refresh_monitors(&mut self, _cx: &mut Context<Self>) {
        crate::preview::spawn_monitor_refresh(self.tx.clone());
    }

    fn open_output_dir(&mut self, cx: &mut Context<Self>) {
        let text = Self::read_input(&self.output_dir_input, cx)
            .trim()
            .to_string();
        let path = if text.is_empty() {
            PathBuf::from(core_config::default_output_dir())
        } else {
            PathBuf::from(text)
        };
        if let Err(err) = std::fs::create_dir_all(&path) {
            self.push_log(LogLevel::Error, format!("创建输出目录失败：{err}"));
            cx.notify();
            return;
        }
        if let Err(err) = export::reveal_in_explorer(&path) {
            self.push_log(LogLevel::Error, format!("打开输出目录失败：{err:#}"));
        }
        cx.notify();
    }

    fn open_latest(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.latest_output.clone() else {
            self.push_log(LogLevel::Info, "还没有可打开的输出文件");
            cx.notify();
            return;
        };
        if let Err(err) = export::reveal_in_explorer(&path) {
            self.push_log(LogLevel::Error, format!("打开输出文件失败：{err:#}"));
        }
        cx.notify();
    }

    fn start_update_check(&mut self, automatic: bool, cx: &mut Context<Self>) {
        if self.update_checking {
            return;
        }
        self.update_checking = true;
        self.update_status = Some("正在检查更新…".into());
        if !automatic {
            self.push_log(LogLevel::Info, "正在检查新版本…");
        }
        let tx = self.tx.clone();
        thread::spawn(move || {
            if automatic {
                thread::sleep(Duration::from_millis(1_100));
            }
            let result = core_update::check_for_updates().map_err(|err| format!("{err:#}"));
            let _ = tx.send(UiEvent::UpdateCheck(result));
        });
        cx.notify();
    }

    fn open_update_url(&mut self, release_page: bool, cx: &mut Context<Self>) {
        let Some(info) = self.update_info.clone() else {
            return;
        };
        let url = if release_page {
            info.html_url.clone()
        } else {
            info.download_url
                .clone()
                .unwrap_or_else(|| info.html_url.clone())
        };
        if !url.starts_with("https://github.com/Luziboo-Code/Snapshot/") {
            self.push_log(LogLevel::Error, format!("更新地址无效，已取消打开：{url}"));
            cx.notify();
            return;
        }
        use std::os::windows::process::CommandExt;
        match std::process::Command::new("cmd")
            .args(["/C", "start", "", &url])
            .creation_flags(0x0800_0000)
            .spawn()
        {
            Ok(_) => self.push_log(LogLevel::Info, format!("已打开新版本页面：{url}")),
            Err(err) => self.push_log(LogLevel::Error, format!("打开更新页面失败：{err}")),
        }
        cx.notify();
    }

    fn handle_update_check(
        &mut self,
        result: Result<core_update::UpdateInfo, String>,
        cx: &mut Context<Self>,
    ) {
        self.update_checking = false;
        match result {
            Ok(info) => {
                if info.has_update {
                    let message = format!(
                        "发现新版本 {}（当前 v{}）",
                        info.latest_display, info.current
                    );
                    self.update_status = Some(format!("{message}，可前往下载"));
                    self.update_info = Some(info);
                    self.push_log(
                        LogLevel::Success,
                        format!("{message}，可点击左下角「下载新版」或查看发布说明"),
                    );
                } else {
                    self.update_status = Some(format!("已是最新版本 {}", info.latest_display));
                    self.update_info = None;
                    self.push_log(
                        LogLevel::Info,
                        format!("当前已是最新版本：{}", info.latest_display),
                    );
                }
            }
            Err(err) => {
                self.update_status = Some("检查更新失败，可稍后重试".into());
                self.update_info = None;
                self.push_log(LogLevel::Warn, format!("检查更新失败：{err}"));
            }
        }
        cx.notify();
    }

    fn clear_logs(&mut self, cx: &mut Context<Self>) {
        self.logs.clear();
        self.console_log.clear();
        cx.notify();
    }

    fn toggle_console(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.console_open = !self.console_open;
        if self.console_open {
            self.console_scroll.scroll_to_bottom();
            let focus = self.console_input.focus_handle(cx);
            window.focus(&focus, cx);
            window.on_next_frame(move |window, cx| {
                window.focus(&focus, cx);
            });
        } else {
            self.console_input
                .update(cx, |input, cx| input.set_text_silent("", cx));
        }
        cx.notify();
    }

    fn load_chat_targets(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.settings.send_target.clone() else {
            self.push_log(LogLevel::Warn, "请先勾选发送目标窗口，再读取会话列表");
            cx.notify();
            return;
        };
        if !winutil::is_window(target.hwnd as isize) {
            self.push_log(
                LogLevel::Error,
                "发送目标窗口已关闭，请刷新窗口列表后重新勾选",
            );
            cx.notify();
            return;
        }
        self.chat_targets_hwnd = Some(target.hwnd);
        self.chat_targets.clear();
        self.chat_targets_loading = true;
        self.push_log(
            LogLevel::Info,
            format!("正在读取「{}」的会话列表…", target.title),
        );
        crate::preview::spawn_chat_targets(target.hwnd, self.tx.clone());
        cx.notify();
    }

    fn execute_console_command(&mut self, raw: &str, cx: &mut Context<Self>) {
        let line = raw.trim();
        if line.is_empty() {
            return;
        }
        self.console_open = true;
        self.push_console(LogLevel::Info, format!("> {line}"));
        let mut parts = line.split_whitespace();
        let command = parts.next().unwrap_or("").to_ascii_lowercase();
        let argument = parts.next().unwrap_or("");
        match command.as_str() {
            "help" | "?" => {
                for text in [
                    "可用命令：",
                    "  help                  显示本帮助",
                    "  status                查看当前目标、格式、阈值、发送设置和状态",
                    "  start                 开始截图 / 监测 / 录制（等同于主按钮）",
                    "  stop                  停止当前采集任务",
                    "  threshold [0-100]     设置或查看画面变化阈值（默认 10%）",
                    "  send                  发送最近一次截图 / 视频到已勾选目标",
                    "  pin [on|off]          切换或设置窗口置顶",
                    "  open                  打开输出目录",
                    "  update                检查 GitHub 最新版本更新",
                    "  ffmpeg                查看内置 / 外部 FFmpeg 状态",
                    "  clear                 清空命令行输出",
                    "  close                 关闭命令行窗口",
                ] {
                    self.push_console(LogLevel::Info, text);
                }
            }
            "status" => {
                let (status, _) = self.format_status();
                let source = core_session::source_label(&self.settings.source);
                let mode = match self.settings.export_mode {
                    ExportMode::Image => format!("图片 · {}", self.settings.image_format.label()),
                    ExportMode::Video => format!(
                        "视频 · {} · {} FPS · CRF {}",
                        self.settings.video_format.label(),
                        self.settings.video_fps,
                        self.settings.video_crf
                    ),
                };
                let threshold = format_threshold_value(self.settings.change_threshold_pct);
                let send = if self.settings.send_enabled {
                    match &self.settings.send_target {
                        Some(target) => format!(
                            "已开启 · {} · {}",
                            target.title,
                            if self.settings.send_dialog.trim().is_empty() {
                                "当前会话"
                            } else {
                                self.settings.send_dialog.as_str()
                            }
                        ),
                        None => "已开启 · 尚未勾选目标".into(),
                    }
                } else {
                    "未开启".into()
                };
                self.push_console(LogLevel::Info, format!("状态：{status}"));
                self.push_console(LogLevel::Info, format!("目标：{source}"));
                self.push_console(LogLevel::Info, format!("导出：{mode}"));
                self.push_console(
                    LogLevel::Info,
                    format!(
                        "自动截图：{} · 阈值 {threshold}% · 间隔 {} ms · 最短 {} ms",
                        if self.settings.auto_capture {
                            "开启"
                        } else {
                            "关闭"
                        },
                        self.settings.check_interval_ms,
                        self.settings.min_shot_interval_ms
                    ),
                );
                self.push_console(LogLevel::Info, format!("自动发送：{send}"));
                self.push_console(
                    LogLevel::Info,
                    format!(
                        "本次截图：{} · 用时 {} ms",
                        self.shots_this_session, self.elapsed_ms
                    ),
                );
            }
            "start" => {
                if self.running {
                    self.push_console(LogLevel::Warn, "采集任务已在运行中");
                } else {
                    self.push_console(LogLevel::Info, "正在启动采集任务…");
                    self.start_session(cx);
                }
            }
            "stop" => {
                if self.running {
                    self.push_console(LogLevel::Info, "正在停止采集任务…");
                    self.stop_session(cx);
                } else {
                    self.push_console(LogLevel::Info, "当前没有正在运行的采集任务");
                }
            }
            "threshold" => {
                if argument.is_empty() {
                    self.push_console(
                        LogLevel::Info,
                        format!(
                            "当前变化阈值：{}%。用法：threshold <0-100>",
                            format_threshold_value(self.settings.change_threshold_pct)
                        ),
                    );
                } else {
                    match argument.parse::<f32>() {
                        Ok(value) if value.is_finite() => {
                            let value = value.clamp(0.0, 100.0);
                            self.settings.change_threshold_pct = value;
                            let text = format_threshold_value(value);
                            self.threshold_input.update(cx, |input, cx| {
                                input.set_text_silent(text.clone(), cx);
                            });
                            self.push_console(
                                LogLevel::Success,
                                format!("变化阈值已设置为 {text}%"),
                            );
                        }
                        _ => self.push_console(
                            LogLevel::Error,
                            "阈值必须是 0 到 100 之间的数字，例如：threshold 10",
                        ),
                    }
                }
            }
            "send" => {
                self.push_console(LogLevel::Info, "正在发送最近结果…");
                self.test_send_latest(cx);
            }
            "pin" => match argument.to_ascii_lowercase().as_str() {
                "on" | "true" | "1" => {
                    if !self.settings.always_on_top {
                        self.toggle_topmost(cx);
                    } else {
                        self.push_console(LogLevel::Info, "窗口已经是置顶状态");
                    }
                }
                "off" | "false" | "0" => {
                    if self.settings.always_on_top {
                        self.toggle_topmost(cx);
                    } else {
                        self.push_console(LogLevel::Info, "窗口当前未置顶");
                    }
                }
                _ => self.toggle_topmost(cx),
            },
            "open" => self.open_output_dir(cx),
            "update" => self.start_update_check(false, cx),
            "ffmpeg" => {
                let configured = Self::read_input(&self.ffmpeg_input, cx).trim().to_string();
                let source_desc = if configured.is_empty() {
                    format!(
                        "内置 FFmpeg（{}）",
                        video_shot_assistant::ffmpeg_bundle::bundle_id()
                    )
                } else {
                    format!("外部 FFmpeg：{configured}")
                };
                match export::resolve_ffmpeg(&configured) {
                    Ok(path) => self.push_console(
                        LogLevel::Success,
                        format!("{source_desc} · 可用：{}", path.display()),
                    ),
                    Err(err) => self
                        .push_console(LogLevel::Error, format!("{source_desc} · 不可用：{err:#}")),
                }
            }
            "clear" | "cls" => {
                self.console_log.clear();
                self.push_console(LogLevel::Info, "命令行输出已清空");
            }
            "close" | "exit" => {
                self.console_open = false;
            }
            _ => self.push_console(
                LogLevel::Error,
                format!("未知命令：{command}。输入 help 查看可用命令"),
            ),
        }
        self.console_scroll.scroll_to_bottom();
        cx.notify();
    }

    fn on_close(&mut self, cx: &mut Context<Self>) {
        self.preview_stop.store(true, Ordering::Relaxed);
        if let Some(stop) = &self.session_stop {
            stop.store(true, Ordering::Relaxed);
        }
        let settings = self.collect_settings(cx);
        let _ = core_config::save_settings(&settings);
        cx.quit();
    }

    fn handle_events(&mut self, events: Vec<UiEvent>, cx: &mut Context<Self>) {
        for event in events {
            match event {
                UiEvent::Windows(windows) => self.handle_windows(windows, cx),
                UiEvent::Monitors(monitors) => self.handle_monitors(monitors, cx),
                UiEvent::Session { generation, event } => {
                    self.handle_session(generation, event, cx)
                }
                UiEvent::Preview {
                    generation,
                    frame,
                    diff_pct,
                } => {
                    if !self.running && generation == self.preview_generation {
                        self.set_preview(frame, diff_pct);
                    }
                }
                UiEvent::PreviewError {
                    generation,
                    message,
                } => {
                    if !self.running && generation == self.preview_generation {
                        self.preview = None;
                        self.preview_size = None;
                        self.preview_error = Some(message);
                    }
                }
                UiEvent::Send(outcome) => {
                    if outcome.ok {
                        self.send_ok_count += 1;
                        self.status_title = "发送成功".into();
                        self.status_level = LogLevel::Success;
                    } else {
                        self.send_fail_count += 1;
                        self.status_title = "发送失败".into();
                        self.status_level = LogLevel::Error;
                    }
                    self.push_log(
                        if outcome.ok {
                            LogLevel::Success
                        } else {
                            LogLevel::Error
                        },
                        outcome.message,
                    );
                }
                UiEvent::SendSkipped { message } => {
                    self.status_title = "已跳过重复图片".into();
                    self.status_level = LogLevel::Info;
                    self.push_log(LogLevel::Info, message);
                }
                UiEvent::Notice { level, message } => {
                    self.push_log(level, message);
                }
                UiEvent::ChatTargets { hwnd, result } => {
                    if self.chat_targets_hwnd == Some(hwnd) {
                        self.chat_targets_loading = false;
                        match result {
                            Ok(names) if names.is_empty() => {
                                self.chat_targets.clear();
                                self.push_log(
                                    LogLevel::Warn,
                                    "未从目标窗口读取到会话列表：请确认聊天软件已登录并打开主界面，或直接在下方手动输入联系人名称",
                                );
                            }
                            Ok(names) => {
                                let count = names.len();
                                self.chat_targets = names;
                                self.push_log(
                                    LogLevel::Success,
                                    format!(
                                        "已读取到 {count} 个会话，可在列表中点选要发送的聊天窗口"
                                    ),
                                );
                            }
                            Err(err) => {
                                self.chat_targets.clear();
                                self.push_log(
                                    LogLevel::Error,
                                    format!("读取会话列表失败：{err}。可直接手动输入联系人名称"),
                                );
                            }
                        }
                    }
                }
                UiEvent::UpdateCheck(result) => {
                    self.handle_update_check(result, cx);
                }
                UiEvent::ConsoleEnter => {
                    if self.console_open {
                        let command = Self::read_input(&self.console_input, cx).trim().to_string();
                        if !command.is_empty() {
                            self.console_input
                                .update(cx, |input, cx| input.set_text_silent("", cx));
                            self.execute_console_command(&command, cx);
                        }
                    }
                }
            }
        }
    }

    fn handle_windows(&mut self, windows: Vec<WindowInfo>, cx: &mut Context<Self>) {
        self.windows = windows;
        self.windows_loaded = true;
        if self.windows.is_empty() {
            self.push_log(
                LogLevel::Warn,
                "未发现可采集的可见窗口，请先打开目标窗口后刷新",
            );
            return;
        }

        if let SourceConfig::Window { id, title } = self.settings.source.clone() {
            let still_exists = id != 0 && self.windows.iter().any(|w| w.id == id);
            if !still_exists {
                if let Some(found) = self.windows.iter().find(|w| w.title == title.trim()) {
                    self.settings.source = SourceConfig::Window {
                        id: found.id,
                        title: found.title.clone(),
                    };
                    self.last_window_id = Some(found.id);
                    if !self.running {
                        self.restart_preview(cx);
                    }
                }
            }
        }
    }

    fn handle_monitors(&mut self, monitors: Vec<MonitorInfo>, cx: &mut Context<Self>) {
        self.monitors = monitors;
        let Some(primary) = self
            .monitors
            .iter()
            .find(|m| m.is_primary)
            .or_else(|| self.monitors.first())
            .cloned()
        else {
            return;
        };

        match self.settings.source.clone() {
            SourceConfig::Monitor { id, name } => {
                let valid = self.monitors.iter().any(|m| {
                    m.id == id
                        || (!name.trim().is_empty() && (m.name == name || m.friendly_name == name))
                });
                if !valid || id == 0 {
                    self.settings.source = SourceConfig::Monitor {
                        id: primary.id,
                        name: monitor_source_name(&primary),
                    };
                    self.last_monitor_id = primary.id;
                    if !valid && !self.running {
                        self.restart_preview(cx);
                    }
                } else {
                    self.last_monitor_id = id;
                }
            }
            SourceConfig::Region {
                monitor_id,
                width,
                height,
                ..
            } => {
                let valid = self.monitors.iter().any(|m| m.id == monitor_id);
                if !valid || width == 0 || height == 0 {
                    self.last_monitor_id = primary.id;
                    self.set_region_inputs_silent(0, 0, primary.width, primary.height, cx);
                    self.settings.source = SourceConfig::Region {
                        monitor_id: primary.id,
                        x: 0,
                        y: 0,
                        width: primary.width,
                        height: primary.height,
                    };
                    if !self.running {
                        self.restart_preview(cx);
                    }
                }
            }
            SourceConfig::Window { .. } => {
                if self.last_monitor_id == 0 {
                    self.last_monitor_id = primary.id;
                }
            }
        }
    }

    fn handle_session(&mut self, generation: u64, event: SessionEvent, cx: &mut Context<Self>) {
        if generation != self.session_generation {
            return;
        }
        match event {
            SessionEvent::Started {
                mode, target_label, ..
            } => {
                self.recording_mode = Some(mode);
                self.status_title = match (mode, self.settings.auto_capture) {
                    (ExportMode::Video, _) => format!("正在录制{target_label}"),
                    (ExportMode::Image, true) => format!("正在监测{target_label}"),
                    (ExportMode::Image, false) => format!("正在截取{target_label}"),
                };
                self.status_level = LogLevel::Info;
            }
            SessionEvent::Preview { frame, diff_pct } => {
                self.set_preview(frame, diff_pct);
            }
            SessionEvent::ShotSaved {
                path,
                index,
                trigger,
                diff_pct,
            } => {
                self.shots_this_session += 1;
                self.latest_output = Some(path.clone());
                self.last_diff_pct = Some(diff_pct);
                self.status_title = match trigger {
                    ShotTrigger::Manual => "截图已保存".into(),
                    ShotTrigger::AutoChange => format!("已自动截图 · 第 {index} 张"),
                };
                self.status_level = LogLevel::Success;
                self.auto_send_if_enabled(path, cx);
            }
            SessionEvent::VideoProgress { frames, elapsed_ms } => {
                let _ = frames;
                self.elapsed_ms = elapsed_ms;
            }
            SessionEvent::VideoSaved {
                path,
                frames,
                elapsed_ms,
            } => {
                self.latest_output = Some(path.clone());
                self.elapsed_ms = elapsed_ms;
                self.status_title = format!("视频已保存 · {frames} 帧");
                self.status_level = LogLevel::Success;
                self.auto_send_if_enabled(path, cx);
            }
            SessionEvent::Log { level, message } => {
                if level == LogLevel::Error {
                    self.status_title = "发生错误".into();
                    self.status_level = LogLevel::Error;
                }
                self.push_log(level, message);
            }
            SessionEvent::Finished {
                saved_paths,
                error,
                reason,
                elapsed_ms,
            } => {
                self.running = false;
                self.stopping = false;
                self.session_stop = None;
                self.recording_mode = None;
                self.elapsed_ms = elapsed_ms;
                self.session_started_at = None;
                self.hotkey_guard = None;
                if self.minimized_for_session {
                    self.minimized_for_session = false;
                    if let Some(hwnd) = self.own_hwnd {
                        winutil::restore_window(hwnd);
                    }
                }
                if let Some(path) = saved_paths.last() {
                    self.latest_output = Some(path.clone());
                }
                if let Some(_error) = error {
                    self.status_title = "操作失败".into();
                    self.status_level = LogLevel::Error;
                } else {
                    let saved_any = !saved_paths.is_empty();
                    self.status_title = reason;
                    self.status_level = if saved_any {
                        LogLevel::Success
                    } else if self.settings.auto_capture
                        && self.settings.export_mode == ExportMode::Image
                    {
                        LogLevel::Info
                    } else {
                        LogLevel::Success
                    };
                }
                self.restart_preview(cx);
                self.persist_settings(cx);
            }
        }
    }

    fn format_status(&self) -> (String, LogLevel) {
        if self.running {
            let label = if self.stopping {
                if self.recording_mode == Some(ExportMode::Video) {
                    "正在停止并封装…".to_string()
                } else {
                    "正在停止…".to_string()
                }
            } else {
                match (
                    self.recording_mode.unwrap_or(self.settings.export_mode),
                    self.settings.auto_capture,
                ) {
                    (ExportMode::Video, _) => "录制中".to_string(),
                    (ExportMode::Image, true) => "监测中".to_string(),
                    (ExportMode::Image, false) => "截图中".to_string(),
                }
            };
            (label, LogLevel::Warn)
        } else {
            (self.status_title.clone(), self.status_level)
        }
    }

    fn render_titlebar(&self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let topmost = self.settings.always_on_top;
        div()
            .flex()
            .items_center()
            .h(px(TITLEBAR_HEIGHT))
            .w_full()
            .flex_none()
            .bg(theme::panel())
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .h_full()
                    .pl(px(16.))
                    .pr(px(10.))
                    .window_control_area(WindowControlArea::Drag)
                    .child(img(self.app_icon.clone()).size(px(26.)).flex_none())
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(theme::WEIGHT_BOLD)
                            .text_color(theme::text())
                            .child(APP_TITLE),
                    )
                    .child(div().w(px(1.)).h(px(14.)).bg(theme::border()).mx(px(2.)))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(theme::text2())
                            .child("视频截图助手"),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .pr(px(6.))
                    .child(
                        div()
                            .id("titlebar-console")
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .h(px(30.))
                            .px(px(9.))
                            .rounded_lg()
                            .cursor_pointer()
                            .bg(if self.console_open {
                                theme::console_panel()
                            } else {
                                theme::panel()
                            })
                            .text_color(if self.console_open {
                                theme::console_accent()
                            } else {
                                theme::text2()
                            })
                            .hover(|s| {
                                s.bg(if self.console_open {
                                    gpui::rgb(0x17233B)
                                } else {
                                    theme::hover()
                                })
                            })
                            .child(icon(
                                Icon::Terminal,
                                15.,
                                if self.console_open {
                                    theme::console_accent()
                                } else {
                                    theme::text2()
                                },
                            ))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(theme::WEIGHT_MEDIUM)
                                    .child("命令行"),
                            )
                            .on_click(
                                cx.listener(|this, _, window, cx| this.toggle_console(window, cx)),
                            ),
                    )
                    .child(
                        div()
                            .id("titlebar-pin")
                            .flex()
                            .items_center()
                            .gap_1()
                            .h(px(30.))
                            .px(px(9.))
                            .rounded_lg()
                            .cursor_pointer()
                            .bg(if topmost {
                                theme::accent_soft()
                            } else {
                                theme::panel()
                            })
                            .text_color(if topmost {
                                theme::accent()
                            } else {
                                theme::text2()
                            })
                            .hover(|s| {
                                s.bg(if topmost {
                                    theme::accent_soft_hover()
                                } else {
                                    theme::hover()
                                })
                            })
                            .child(icon(
                                if topmost { Icon::Pin } else { Icon::PinOff },
                                15.,
                                if topmost {
                                    theme::accent()
                                } else {
                                    theme::text2()
                                },
                            ))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(theme::WEIGHT_MEDIUM)
                                    .child(if topmost { "已置顶" } else { "置顶" }),
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_topmost(cx))),
                    )
                    .child(div().w(px(1.)).h(px(20.)).bg(theme::border()).mx(px(3.)))
                    .child(
                        div()
                            .id("titlebar-min")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(32.))
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::hover()))
                            .child(icon(Icon::Minimize, 15., theme::text2()))
                            .on_click(cx.listener(|_, _, window, _| window.minimize_window())),
                    )
                    .child(
                        div()
                            .id("titlebar-max")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(32.))
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::hover()))
                            .child(icon(Icon::Maximize, 14., theme::text2()))
                            .on_click(cx.listener(|_, _, window, _| window.zoom_window())),
                    )
                    .child(
                        div()
                            .id("titlebar-close")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(32.))
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::danger()).text_color(gpui::white()))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(theme::text2())
                                    .hover(|s| s.text_color(gpui::white()))
                                    .child(icon(Icon::Close, 15., theme::text2())),
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.on_close(cx))),
                    ),
            )
    }

    fn render_content(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .p(px(18.))
            .gap(px(12.))
            .child(self.render_preview(window, cx))
            .child(self.render_controls(window, cx))
            .child(self.render_stats(window, cx))
            .child(self.render_logs(window, cx))
    }
}

fn input_box(input: &Entity<TextInput>, window: &Window, cx: &App) -> Div {
    let focused = input.focus_handle(cx).is_focused(window);
    div()
        .flex()
        .items_center()
        .w_full()
        .min_w(px(0.))
        .h(px(32.))
        .px(px(10.))
        .rounded_lg()
        .bg(if focused {
            theme::panel()
        } else {
            theme::panel_alt()
        })
        .border_1()
        .border_color(if focused {
            theme::accent()
        } else {
            theme::border()
        })
        .child(input.clone())
}

fn compact_input_field(
    label: &'static str,
    input: &Entity<TextInput>,
    window: &Window,
    cx: &App,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .flex_1()
        .min_w(px(0.))
        .child(field_label(label))
        .child(input_box(input, window, cx))
}

fn input_box_dark(input: &Entity<TextInput>, window: &Window, cx: &App) -> Div {
    let focused = input.focus_handle(cx).is_focused(window);
    div()
        .flex()
        .items_center()
        .w_full()
        .min_w(px(0.))
        .h(px(32.))
        .px(px(10.))
        .rounded_lg()
        .bg(theme::console_bg())
        .border_1()
        .border_color(if focused {
            theme::console_accent()
        } else {
            theme::console_border()
        })
        .child(input.clone())
}

fn scrollbar_for(
    handle: ScrollHandle,
    drag: widgets::ScrollbarDrag,
    app: Entity<CaptureApp>,
) -> impl IntoElement {
    widgets::vertical_scrollbar(handle, drag, move |_window, cx| {
        let app = app.clone();
        let _ = app.update(cx, |_, cx| cx.notify());
    })
}

fn field_label(label: &'static str) -> Div {
    div()
        .text_size(px(11.5))
        .text_color(theme::text2())
        .font_weight(theme::WEIGHT_MEDIUM)
        .child(label)
}

fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .w_full()
        .bg(theme::panel())
        .border_1()
        .border_color(theme::border())
        .rounded_xl()
        .shadow_sm()
        .p(px(15.))
        .gap(px(11.))
}

fn section_header(index: &'static str, title: &'static str, icon_kind: Icon) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(26.))
                .rounded_lg()
                .bg(theme::accent_soft())
                .child(icon(icon_kind, 14., theme::accent())),
        )
        .child(
            div()
                .flex_1()
                .text_size(px(14.5))
                .font_weight(theme::WEIGHT_SEMI)
                .text_color(theme::text())
                .child(title),
        )
        .child(
            div()
                .text_size(px(10.5))
                .font_weight(theme::WEIGHT_MEDIUM)
                .text_color(theme::text3())
                .child(index),
        )
}

fn chip(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let label: SharedString = label.into();
    div()
        .id(id.into())
        .flex()
        .items_center()
        .justify_center()
        .px(px(9.))
        .h(px(27.))
        .rounded_md()
        .border_1()
        .border_color(if active {
            theme::accent_border()
        } else {
            theme::border()
        })
        .bg(if active {
            theme::accent_soft()
        } else {
            theme::panel_alt()
        })
        .text_color(if active {
            theme::accent()
        } else {
            theme::text2()
        })
        .text_size(px(12.))
        .when(active, |d| d.font_weight(theme::WEIGHT_SEMI))
        .cursor_pointer()
        .hover(|s| {
            s.bg(if active {
                theme::accent_soft_hover()
            } else {
                theme::hover()
            })
        })
        .child(label)
        .on_click(on_click)
}

fn toggle_visual(on: bool) -> Div {
    div()
        .flex()
        .items_center()
        .w(px(40.))
        .h(px(22.))
        .p(px(3.))
        .rounded_full()
        .bg(if on {
            theme::accent()
        } else {
            theme::border_strong()
        })
        .when(on, |d| d.justify_end())
        .when(!on, |d| d.justify_start())
        .child(
            div()
                .size(px(16.))
                .rounded_full()
                .bg(theme::panel())
                .shadow_xs(),
        )
}

fn switch_row(
    id: impl Into<SharedString>,
    title: &'static str,
    subtitle: &'static str,
    on: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id.into())
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .px(px(8.))
        .py(px(8.))
        .rounded_lg()
        .cursor_pointer()
        .bg(if on {
            theme::accent_soft()
        } else {
            theme::panel_alt()
        })
        .hover(|s| s.opacity(0.92))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .flex_1()
                .min_w(px(0.))
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(theme::WEIGHT_SEMI)
                        .text_color(theme::text())
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme::text2())
                        .child(subtitle),
                ),
        )
        .child(toggle_visual(on))
        .on_click(on_click)
}

fn app_badge(kind: AppKind) -> Div {
    let (label, fg, bg) = match kind {
        AppKind::WeChat => ("微", theme::success(), theme::success_soft()),
        AppKind::Feishu => ("飞", theme::accent(), theme::accent_soft()),
        AppKind::QQ => ("Q", theme::warn(), theme::warn_soft()),
        AppKind::Other => ("窗", theme::text2(), theme::panel_alt()),
    };
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_none()
        .size(px(28.))
        .rounded_lg()
        .bg(bg)
        .text_color(fg)
        .font_weight(theme::WEIGHT_SEMI)
        .text_size(px(12.5))
        .child(label)
}

fn activity_badge(icon_kind: Icon) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_none()
        .size(px(28.))
        .rounded_lg()
        .bg(theme::accent_soft())
        .child(icon(icon_kind, 14., theme::accent()))
}

fn rgba_to_render_image(image: &RgbaImage) -> Arc<RenderImage> {
    let mut frame = image.clone();
    for pixel in frame.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    let mut frames: SmallVec<[image::Frame; 1]> = SmallVec::new();
    frames.push(image::Frame::new(frame));
    Arc::new(RenderImage::new(frames))
}

fn format_elapsed(ms: u64) -> String {
    let total = ms / 1000;
    format!("{:02}:{:02}", total / 60, total % 60)
}

impl CaptureApp {
    fn render_sidebar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app = cx.entity();
        div()
            .flex()
            .flex_col()
            .w(px(SIDEBAR_WIDTH))
            .flex_none()
            .h_full()
            .bg(theme::panel())
            .border_r_1()
            .border_color(theme::border())
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .child(
                        div()
                            .id("sidebar-scroll")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.sidebar_scroll)
                            .p(px(14.))
                            .pr(px(8.))
                            .gap(px(12.))
                            .child(self.render_capture_card(window, cx))
                            .child(self.render_export_card(cx))
                            .child(self.render_auto_card(window, cx))
                            .child(self.render_send_card(window, cx))
                            .child(self.render_paths_card(window, cx)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(4.))
                            .right(px(2.))
                            .bottom(px(4.))
                            .w(px(11.))
                            .child(scrollbar_for(
                                self.sidebar_scroll.clone(),
                                self.scroll_drags.sidebar.clone(),
                                app,
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px(px(16.))
                    .py(px(8.))
                    .border_t_1()
                    .border_color(theme::border())
                    .text_size(px(11.))
                    .text_color(theme::text3())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(format!(
                                "版本 {}  ·  所有设置会自动保存",
                                env!("CARGO_PKG_VERSION")
                            ))
                            .child(
                                div()
                                    .id("check-update-btn")
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .px(px(8.))
                                    .py(px(3.))
                                    .rounded_md()
                                    .border_1()
                                    .border_color(theme::border())
                                    .bg(theme::panel_alt())
                                    .text_color(theme::accent())
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme::hover()))
                                    .child(if self.update_checking {
                                        "检查中…"
                                    } else {
                                        "检查更新"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.start_update_check(false, cx)
                                    })),
                            ),
                    )
                    .when_some(self.update_status.clone(), |d, status| {
                        d.child(
                            div()
                                .text_size(px(11.))
                                .text_color(if self.update_info.is_some() {
                                    theme::success()
                                } else {
                                    theme::text2()
                                })
                                .child(status),
                        )
                    })
                    .when_some(self.update_info.clone(), |d, info| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .text_size(px(10.5))
                                        .text_color(theme::text3())
                                        .truncate()
                                        .child(format!(
                                            "当前 v{} → {}",
                                            info.current, info.latest_display
                                        )),
                                )
                                .child(
                                    div()
                                        .id("update-open-release")
                                        .px(px(8.))
                                        .py(px(3.))
                                        .rounded_md()
                                        .border_1()
                                        .border_color(theme::border())
                                        .bg(theme::panel_alt())
                                        .text_color(theme::text2())
                                        .cursor_pointer()
                                        .hover(|s| s.bg(theme::hover()))
                                        .child("发布说明")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.open_update_url(true, cx)
                                        })),
                                )
                                .child(
                                    div()
                                        .id("update-download")
                                        .px(px(8.))
                                        .py(px(3.))
                                        .rounded_md()
                                        .bg(theme::accent())
                                        .text_color(gpui::white())
                                        .cursor_pointer()
                                        .hover(|s| s.bg(theme::accent_hover()))
                                        .child("下载新版")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.open_update_url(false, cx)
                                        })),
                                ),
                        )
                    }),
            )
    }

    fn render_capture_card(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = SourceMode::from_source(&self.settings.source);
        let tabs = [
            (SourceMode::Window, "source-tab-window"),
            (SourceMode::Desktop, "source-tab-desktop"),
            (SourceMode::Region, "source-tab-region"),
        ];
        let tab_elements = tabs.into_iter().map(|(tab_mode, id)| {
            let active = mode == tab_mode;
            div()
                .id(id)
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .h(px(46.))
                .rounded_lg()
                .border_1()
                .border_color(if active {
                    theme::accent_border()
                } else {
                    theme::border()
                })
                .bg(if active {
                    theme::accent_soft()
                } else {
                    theme::panel_alt()
                })
                .text_color(if active {
                    theme::accent()
                } else {
                    theme::text2()
                })
                .cursor_pointer()
                .hover(|s| {
                    s.bg(if active {
                        theme::accent_soft_hover()
                    } else {
                        theme::hover()
                    })
                })
                .child(icon(
                    tab_mode.icon(),
                    17.,
                    if active {
                        theme::accent()
                    } else {
                        theme::text2()
                    },
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(theme::WEIGHT_SEMI)
                                .child(tab_mode.label()),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(if active {
                                    theme::accent()
                                } else {
                                    theme::text3()
                                })
                                .child(match tab_mode {
                                    SourceMode::Window => "指定软件",
                                    SourceMode::Desktop => "整块屏幕",
                                    SourceMode::Region => "屏幕内矩形",
                                }),
                        ),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_source_mode(tab_mode, window, cx)
                }))
        });

        let mut card_el = card()
            .child(section_header(
                SourceMode::from_source(&self.settings.source).index(),
                "采集目标",
                Icon::Target,
            ))
            .child(div().flex().w_full().gap(px(7.)).children(tab_elements));

        match mode {
            SourceMode::Window => {
                card_el = card_el.child(self.render_window_picker(window, cx));
            }
            SourceMode::Desktop => {
                card_el = card_el.child(self.render_desktop_picker(cx));
            }
            SourceMode::Region => {
                card_el = card_el.child(self.render_region_picker(window, cx));
            }
        }
        card_el
    }

    fn render_window_picker(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let filter = Self::read_input(&self.window_filter_input, cx)
            .trim()
            .to_lowercase();
        let filtered: Vec<WindowInfo> = self
            .windows
            .iter()
            .filter(|w| {
                filter.is_empty()
                    || w.title.to_lowercase().contains(&filter)
                    || w.app_name.to_lowercase().contains(&filter)
            })
            .cloned()
            .collect();
        let total = self.windows.len();
        let selected_id = match self.settings.source {
            SourceConfig::Window { id, .. } => Some(id),
            _ => None,
        };

        let mut rows: Vec<AnyElement> = Vec::new();
        if !self.windows_loaded {
            rows.push(
                div()
                    .py(px(10.))
                    .text_size(px(12.))
                    .text_color(theme::text2())
                    .child("正在读取窗口列表…")
                    .into_any_element(),
            );
        } else if filtered.is_empty() {
            rows.push(
                div()
                    .py(px(10.))
                    .text_size(px(12.))
                    .text_color(theme::text2())
                    .child(if total == 0 {
                        "没有发现可见窗口，请打开目标软件后刷新"
                    } else {
                        "没有匹配的窗口，试试其他关键词"
                    })
                    .into_any_element(),
            );
        } else {
            for info in filtered {
                let selected = selected_id == Some(info.id);
                let meta = format!(
                    "{}  ·  {}×{}{}",
                    info.app_name,
                    info.width,
                    info.height,
                    if info.is_minimized {
                        "  ·  已最小化"
                    } else {
                        ""
                    }
                );
                let row_info = info.clone();
                rows.push(
                    div()
                        .id(SharedString::from(format!("win-row-{}", info.id)))
                        .flex()
                        .items_center()
                        .gap_2()
                        .w_full()
                        .px(px(8.))
                        .py(px(7.))
                        .rounded_lg()
                        .cursor_pointer()
                        .bg(if selected {
                            theme::accent_soft()
                        } else {
                            theme::panel()
                        })
                        .hover(|s| {
                            s.bg(if selected {
                                theme::accent_soft_hover()
                            } else {
                                theme::hover()
                            })
                        })
                        .child(activity_badge(Icon::Window))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(1.))
                                .flex_1()
                                .min_w(px(0.))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(12.5))
                                        .font_weight(if selected {
                                            theme::WEIGHT_SEMI
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(theme::text())
                                        .child(info.title.clone()),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(10.5))
                                        .text_color(theme::text2())
                                        .child(meta),
                                ),
                        )
                        .when(selected, |d| {
                            d.child(icon(Icon::Check, 15., theme::accent()))
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_window(row_info.clone(), window, cx)
                        }))
                        .into_any_element(),
                );
            }
        }

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_1()
                            .min_w(px(0.))
                            .child(
                                div()
                                    .flex_none()
                                    .child(icon(Icon::Search, 14., theme::text3())),
                            )
                            .child(input_box(&self.window_filter_input, window, cx)),
                    )
                    .child(
                        div()
                            .id("refresh-windows-header")
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_none()
                            .h(px(32.))
                            .px(px(10.))
                            .rounded_lg()
                            .border_1()
                            .border_color(theme::border())
                            .bg(theme::panel())
                            .cursor_pointer()
                            .text_color(theme::text2())
                            .text_size(px(12.))
                            .hover(|s| s.bg(theme::hover()))
                            .child(icon(Icon::Refresh, 14., theme::text2()))
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_windows(cx))),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .w_full()
                    .child(
                        div()
                            .id("window-list")
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .flex_1()
                            .min_w(px(0.))
                            .max_h(px(196.))
                            .overflow_y_scroll()
                            .track_scroll(&self.window_list_scroll)
                            .occlude()
                            .pr(px(14.))
                            .children(rows),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(0.))
                            .right(px(0.))
                            .bottom(px(0.))
                            .w(px(11.))
                            .child(scrollbar_for(
                                self.window_list_scroll.clone(),
                                self.scroll_drags.window_list.clone(),
                                cx.entity(),
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(11.))
                    .text_color(theme::text3())
                    .child(format!("共 {total} 个窗口，匹配 {}", self.windows.len()))
                    .child(format!(
                        "已选：{}",
                        match &self.settings.source {
                            SourceConfig::Window { title, .. } if !title.trim().is_empty() =>
                                title.as_str(),
                            _ => "未选择",
                        }
                    )),
            )
    }

    fn render_desktop_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let selected_id = match self.settings.source {
            SourceConfig::Monitor { id, .. } => id,
            _ => 0,
        };
        let mut rows: Vec<AnyElement> = Vec::new();
        if self.monitors.is_empty() {
            rows.push(
                div()
                    .py(px(10.))
                    .text_size(px(12.))
                    .text_color(theme::text2())
                    .child("正在读取显示器列表…")
                    .into_any_element(),
            );
        } else {
            for info in self.monitors.iter().cloned() {
                let selected = info.id == selected_id || (selected_id == 0 && info.is_primary);
                let row_info = info.clone();
                rows.push(
                    div()
                        .id(SharedString::from(format!("monitor-row-{}", info.id)))
                        .flex()
                        .items_center()
                        .gap_2()
                        .w_full()
                        .px(px(8.))
                        .py(px(8.))
                        .rounded_lg()
                        .cursor_pointer()
                        .bg(if selected {
                            theme::accent_soft()
                        } else {
                            theme::panel()
                        })
                        .hover(|s| {
                            s.bg(if selected {
                                theme::accent_soft_hover()
                            } else {
                                theme::hover()
                            })
                        })
                        .child(activity_badge(Icon::Desktop))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(1.))
                                .flex_1()
                                .min_w(px(0.))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(12.5))
                                        .font_weight(if selected {
                                            theme::WEIGHT_SEMI
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(theme::text())
                                        .child(info.display_name()),
                                )
                                .child(format!(
                                    "位置 ({}, {})  ·  缩放 {:.0}%",
                                    info.x,
                                    info.y,
                                    info.scale_factor * 100.0
                                ))
                                .text_size(px(10.5))
                                .text_color(theme::text2()),
                        )
                        .when(selected, |d| {
                            d.child(icon(Icon::Check, 15., theme::accent()))
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_desktop_monitor(row_info.clone(), window, cx)
                        }))
                        .into_any_element(),
                );
            }
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .relative()
                    .flex()
                    .w_full()
                    .child(
                        div()
                            .id("desktop-monitor-list")
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .flex_1()
                            .min_w(px(0.))
                            .max_h(px(150.))
                            .overflow_y_scroll()
                            .track_scroll(&self.desktop_list_scroll)
                            .occlude()
                            .pr(px(14.))
                            .children(rows),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(0.))
                            .right(px(0.))
                            .bottom(px(0.))
                            .w(px(11.))
                            .child(scrollbar_for(
                                self.desktop_list_scroll.clone(),
                                self.scroll_drags.desktop_list.clone(),
                                cx.entity(),
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(11.))
                    .text_color(theme::text3())
                    .child("整块屏幕的画面将作为采集源")
                    .child(
                        div()
                            .id("refresh-monitors-desktop")
                            .flex()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .text_color(theme::text2())
                            .hover(|s| s.text_color(theme::accent()))
                            .child(icon(Icon::Refresh, 13., theme::text2()))
                            .child("刷新显示器")
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_monitors(cx))),
                    ),
            )
    }

    fn render_region_picker(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected_monitor_id = match self.settings.source {
            SourceConfig::Region { monitor_id, .. } => monitor_id,
            _ => 0,
        };
        let mut monitor_rows: Vec<AnyElement> = Vec::new();
        for info in self.monitors.iter().cloned() {
            let selected = info.id == selected_monitor_id;
            let row_info = info.clone();
            monitor_rows.push(
                div()
                    .id(SharedString::from(format!("region-monitor-{}", info.id)))
                    .flex()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .px(px(8.))
                    .py(px(6.))
                    .rounded_lg()
                    .cursor_pointer()
                    .bg(if selected {
                        theme::accent_soft()
                    } else {
                        theme::panel()
                    })
                    .hover(|s| {
                        s.bg(if selected {
                            theme::accent_soft_hover()
                        } else {
                            theme::hover()
                        })
                    })
                    .child(icon(
                        Icon::Desktop,
                        15.,
                        if selected {
                            theme::accent()
                        } else {
                            theme::text2()
                        },
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(12.))
                            .text_color(theme::text())
                            .child(info.display_name()),
                    )
                    .when(selected, |d| {
                        d.child(icon(Icon::Check, 14., theme::accent()))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_region_monitor(row_info.clone(), window, cx)
                    }))
                    .into_any_element(),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(field_label("选择所在显示器"))
            .child(
                div()
                    .relative()
                    .flex()
                    .w_full()
                    .child(
                        div()
                            .id("region-monitor-list")
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .flex_1()
                            .min_w(px(0.))
                            .max_h(px(112.))
                            .overflow_y_scroll()
                            .track_scroll(&self.region_list_scroll)
                            .occlude()
                            .pr(px(14.))
                            .children(monitor_rows),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(0.))
                            .right(px(0.))
                            .bottom(px(0.))
                            .w(px(11.))
                            .child(scrollbar_for(
                                self.region_list_scroll.clone(),
                                self.scroll_drags.region_list.clone(),
                                cx.entity(),
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .flex_1()
                            .child(field_label("X"))
                            .child(input_box(&self.region_x_input, window, cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .flex_1()
                            .child(field_label("Y"))
                            .child(input_box(&self.region_y_input, window, cx)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .flex_1()
                            .child(field_label("宽度"))
                            .child(input_box(&self.region_w_input, window, cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .flex_1()
                            .child(field_label("高度"))
                            .child(input_box(&self.region_h_input, window, cx)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("region-apply")
                            .flex()
                            .flex_1()
                            .items_center()
                            .justify_center()
                            .gap_1()
                            .h(px(32.))
                            .rounded_lg()
                            .bg(theme::accent())
                            .text_color(gpui::white())
                            .text_size(px(12.5))
                            .font_weight(theme::WEIGHT_SEMI)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::accent_hover()))
                            .child(icon(Icon::Check, 14., gpui::white()))
                            .child("应用区域")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.apply_region(window, cx)),
                            ),
                    )
                    .child(
                        div()
                            .id("region-full")
                            .flex()
                            .flex_1()
                            .items_center()
                            .justify_center()
                            .h(px(32.))
                            .rounded_lg()
                            .border_1()
                            .border_color(theme::border())
                            .bg(theme::panel())
                            .text_color(theme::text2())
                            .text_size(px(12.5))
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::hover()))
                            .child("填满所选屏幕")
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.fill_region_full(window, cx)
                                }),
                            ),
                    ),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(theme::text3())
                    .child("坐标以所选显示器左上角为原点，单位为像素"),
            )
    }

    fn render_export_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = self.settings.export_mode;
        let mode_tabs = [
            (ExportMode::Image, "export-mode-image", Icon::Image),
            (ExportMode::Video, "export-mode-video", Icon::Video),
        ]
        .into_iter()
        .map(|(m, id, ic)| {
            let active = mode == m;
            div()
                .id(id)
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .h(px(36.))
                .rounded_lg()
                .border_1()
                .border_color(if active {
                    theme::accent_border()
                } else {
                    theme::border()
                })
                .bg(if active {
                    theme::accent_soft()
                } else {
                    theme::panel_alt()
                })
                .text_color(if active {
                    theme::accent()
                } else {
                    theme::text2()
                })
                .text_size(px(13.))
                .when(active, |d| d.font_weight(theme::WEIGHT_SEMI))
                .cursor_pointer()
                .hover(|s| {
                    s.bg(if active {
                        theme::accent_soft_hover()
                    } else {
                        theme::hover()
                    })
                })
                .child(icon(
                    ic,
                    16.,
                    if active {
                        theme::accent()
                    } else {
                        theme::text2()
                    },
                ))
                .child(m.label())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.export_mode = m;
                    this.persist_settings(cx);
                    cx.notify();
                }))
        });

        let mut content: Vec<AnyElement> = Vec::new();
        if mode == ExportMode::Image {
            let chips: Vec<AnyElement> = ImageFormatKind::ALL
                .into_iter()
                .map(|format| {
                    let active = self.settings.image_format == format;
                    chip(
                        SharedString::from(format!("img-fmt-{}", format.extension())),
                        format.label(),
                        active,
                        cx.listener(move |this, _, _, cx| {
                            this.settings.image_format = format;
                            this.persist_settings(cx);
                            cx.notify();
                        }),
                    )
                    .into_any_element()
                })
                .collect();
            content.push(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(field_label("图片格式"))
                    .child(div().flex().flex_wrap().gap(px(6.)).children(chips))
                    .into_any_element(),
            );
            content.push(
                div()
                    .text_size(px(11.5))
                    .text_color(theme::text2())
                    .child(if self.settings.auto_capture {
                        "已启用变化截图：开始后将持续监测画面，只在画面变化时保存图片。"
                    } else {
                        "关闭变化截图时：点击「立即截图」会直接保存当前画面的一张图片。"
                    })
                    .into_any_element(),
            );
        } else {
            let format_chips: Vec<AnyElement> = VideoFormatKind::ALL
                .into_iter()
                .map(|format| {
                    let active = self.settings.video_format == format;
                    chip(
                        SharedString::from(format!("vid-fmt-{}", format.short_label())),
                        format.label(),
                        active,
                        cx.listener(move |this, _, _, cx| {
                            this.settings.video_format = format;
                            this.persist_settings(cx);
                            cx.notify();
                        }),
                    )
                    .into_any_element()
                })
                .collect();

            let fps_chips: Vec<AnyElement> = [10u32, 15, 24, 30]
                .into_iter()
                .map(|fps| {
                    let active = self.settings.video_fps == fps;
                    chip(
                        SharedString::from(format!("vid-fps-{fps}")),
                        format!("{fps} FPS"),
                        active,
                        cx.listener(move |this, _, _, cx| {
                            this.settings.video_fps = fps;
                            this.persist_settings(cx);
                            cx.notify();
                        }),
                    )
                    .into_any_element()
                })
                .collect();

            let quality_chips: Vec<AnyElement> = [(18u8, "高画质"), (23, "标准"), (28, "小体积")]
                .into_iter()
                .map(|(crf, label)| {
                    let active = self.settings.video_crf == crf;
                    chip(
                        SharedString::from(format!("vid-crf-{crf}")),
                        label,
                        active,
                        cx.listener(move |this, _, _, cx| {
                            this.settings.video_crf = crf;
                            this.persist_settings(cx);
                            cx.notify();
                        }),
                    )
                    .into_any_element()
                })
                .collect();

            content.push(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(field_label("视频格式"))
                    .child(div().flex().flex_wrap().gap(px(6.)).children(format_chips))
                    .into_any_element(),
            );
            content.push(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(field_label("帧率"))
                    .child(div().flex().flex_wrap().gap(px(6.)).children(fps_chips))
                    .into_any_element(),
            );
            content.push(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(field_label("质量 / 压缩（CRF）"))
                    .child(div().flex().flex_wrap().gap(px(6.)).children(quality_chips))
                    .into_any_element(),
            );
            content.push(
                div()
                    .text_size(px(11.5))
                    .text_color(theme::text2())
                    .child(if self.settings.auto_capture {
                        "录制期间同时按变化阈值保存截图；再次点击「停止录制」完成视频封装。"
                    } else {
                        "点击「开始录制」启动；录制中再点「停止录制」，FFmpeg 会完成封装并保存视频。"
                    })
                    .into_any_element(),
            );
        }

        content.push(
            switch_row(
                "pdf-merge-toggle",
                "将全部截图整合为 PDF",
                "每次监测或录制结束时，把本次保存的全部截图按时间顺序合并成一个多页 PDF 文件",
                self.settings.merge_pdf,
                cx.listener(|this, _, _, cx| {
                    this.settings.merge_pdf = !this.settings.merge_pdf;
                    this.persist_settings(cx);
                    cx.notify();
                }),
            )
            .into_any_element(),
        );

        card()
            .child(section_header("02", "导出设置", Icon::Sliders))
            .child(div().flex().w_full().gap(px(7.)).children(mode_tabs))
            .children(content)
    }

    fn render_auto_card(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let auto = self.settings.auto_capture;
        let threshold_value = self.settings.change_threshold_pct;
        let app_entity = cx.entity();
        let threshold_entity = self.threshold_input.clone();
        let slider = widgets::percent_slider(
            threshold_value,
            self.slider_drag.clone(),
            move |value, _window, cx| {
                let _ = app_entity.update(cx, |this, cx| {
                    this.settings.change_threshold_pct = value;
                    threshold_entity.update(cx, |input, cx| {
                        input.set_text_silent(format_threshold_value(value), cx);
                    });
                    cx.notify();
                });
            },
        );
        let mut card_el = card()
            .child(section_header("03", "画面变化时自动截图", Icon::Sparkle))
            .child(switch_row(
                "auto-capture-toggle",
                "启用变化自动截图",
                if self.settings.export_mode == ExportMode::Video {
                    "录制过程中检测到画面变化时，额外保存当前帧为图片"
                } else {
                    "持续检查画面，变化达到阈值时自动保存截图"
                },
                auto,
                cx.listener(|this, _, window, cx| {
                    this.settings.auto_capture = !this.settings.auto_capture;
                    this.persist_settings(cx);
                    let _ = window;
                    cx.notify();
                }),
            ));

        if auto {
            let region_enabled = self.settings.change_region_enabled;
            card_el = card_el.child(switch_row(
                "auto-region-toggle",
                "仅监测指定区域的变化",
                "开启后可直接在右侧实时预览画面上拖拽框选要监测的区域，也可以填写下方坐标",
                region_enabled,
                cx.listener(|this, _, _, cx| {
                    this.settings.change_region_enabled = !this.settings.change_region_enabled;
                    this.roi_drag.set(None);
                    this.sync_change_region_fields(cx);
                    this.persist_settings(cx);
                    this.restart_preview_keep(cx);
                }),
            ));
            if region_enabled {
                card_el = card_el
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(compact_input_field(
                                "X",
                                &self.change_region_x_input,
                                window,
                                cx,
                            ))
                            .child(compact_input_field(
                                "Y",
                                &self.change_region_y_input,
                                window,
                                cx,
                            ))
                            .child(compact_input_field(
                                "宽",
                                &self.change_region_w_input,
                                window,
                                cx,
                            ))
                            .child(compact_input_field(
                                "高",
                                &self.change_region_h_input,
                                window,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text3())
                            .line_height(px(16.))
                            .child("坐标以采集画面左上角为像素原点（例如 X=0、Y=0、宽=800、高=600）；超出画面的部分会自动裁剪，区域外变化不计入阈值。开启后也可以直接在上方「实时预览」画面上拖拽框选监测区域，松手后自动填入这里。"),
                    );
            }
            let interval_chips: Vec<AnyElement> = [
                (300u64, "300 ms"),
                (500, "500 ms"),
                (1000, "1 秒"),
                (2000, "2 秒"),
            ]
            .into_iter()
            .map(|(ms, label)| {
                let active = self.settings.check_interval_ms == ms;
                chip(
                    SharedString::from(format!("auto-interval-{ms}")),
                    label,
                    active,
                    cx.listener(move |this, _, _, cx| {
                        this.settings.check_interval_ms = ms;
                        this.persist_settings(cx);
                        cx.notify();
                    }),
                )
                .into_any_element()
            })
            .collect();

            let cooldown_chips: Vec<AnyElement> = [
                (300u64, "300 ms"),
                (600, "600 ms"),
                (1000, "1 秒"),
                (2000, "2 秒"),
            ]
            .into_iter()
            .map(|(ms, label)| {
                let active = self.settings.min_shot_interval_ms == ms;
                chip(
                    SharedString::from(format!("auto-cooldown-{ms}")),
                    label,
                    active,
                    cx.listener(move |this, _, _, cx| {
                        this.settings.min_shot_interval_ms = ms;
                        this.persist_settings(cx);
                        cx.notify();
                    }),
                )
                .into_any_element()
            })
            .collect();

            card_el = card_el
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(field_label("检查间隔"))
                        .child(div().flex().flex_wrap().gap(px(6.)).children(interval_chips)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(7.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(field_label("变化阈值（0% - 100%，默认 10%）"))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.))
                                        .child(
                                            div()
                                                .w(px(82.))
                                                .child(input_box(&self.threshold_input, window, cx)),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .text_color(theme::text2())
                                                .child("%"),
                                        ),
                                ),
                        )
                        .child(slider)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_size(px(10.5))
                                .text_color(theme::text3())
                                .child("0% 更敏感")
                                .child(format!("当前 {:.1}%", threshold_value))
                                .child("100% 仅大幅变化"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(field_label("两次自动截图的最短间隔"))
                        .child(div().flex().flex_wrap().gap(px(6.)).children(cooldown_chips)),
                )
                .child(
                    div()
                        .p(px(9.))
                        .rounded_lg()
                        .bg(theme::panel_alt())
                        .border_1()
                        .border_color(theme::border())
                        .text_size(px(11.5))
                        .text_color(theme::text2())
                        .line_height(px(18.))
                        .child("阈值表示变化区域占监测画面的百分比（默认 10%）：拖动滑竿或直接输入数字即可调节。开始监测后会立即保存首帧作为第 1 张；之后变化达到阈值才保存。若画面内容相同但后续帧明显更清晰，会自动用更清晰的画面更新最近一张截图。开启「仅监测指定区域」时只比较区域内画面。"),
                );
        }
        card_el
    }

    fn send_candidates(&self) -> Vec<WindowInfo> {
        let mut list: Vec<WindowInfo> = self
            .windows
            .iter()
            .filter(|w| {
                self.send_show_all
                    || AppKind::from_window_names(&w.app_name, &w.title).is_communication()
            })
            .cloned()
            .collect();
        list.sort_by_key(|w| {
            let kind = AppKind::from_window_names(&w.app_name, &w.title);
            (
                !kind.is_communication(),
                w.app_name.to_lowercase(),
                w.title.to_lowercase(),
            )
        });
        list
    }

    fn render_send_card(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = self.settings.send_enabled;
        let dialog = self.dialog_input.clone();
        let mut card_el = card()
            .child(section_header("04", "自动发送", Icon::Send))
            .child(switch_row(
                "send-enable-toggle",
                "自动发送截图 / 视频",
                "每次保存后通过微信、飞书、QQ 等聊天窗口自动发送",
                enabled,
                cx.listener(|this, _, _, cx| {
                    this.settings.send_enabled = !this.settings.send_enabled;
                    this.persist_settings(cx);
                    cx.notify();
                }),
            ));

        if !enabled {
            return card_el;
        }

        let candidates = self.send_candidates();
        let selected_hwnd = self.settings.send_target.as_ref().map(|t| t.hwnd);
        let mut send_rows: Vec<AnyElement> = Vec::new();
        let mut shown_count = 0usize;
        if !self.windows_loaded {
            send_rows.push(
                div()
                    .py(px(8.))
                    .text_size(px(12.))
                    .text_color(theme::text2())
                    .child("正在读取窗口列表…")
                    .into_any_element(),
            );
        } else if candidates.is_empty() {
            send_rows.push(
                div()
                    .py(px(8.))
                    .text_size(px(12.))
                    .text_color(theme::text2())
                    .child(if self.send_show_all {
                        "没有可选的窗口，请先打开聊天软件"
                    } else {
                        "未发现微信 / 飞书 / QQ 窗口，可勾选下方「显示全部窗口」或点击刷新"
                    })
                    .into_any_element(),
            );
        } else {
            shown_count = candidates.len();
            for info in candidates {
                let kind = AppKind::from_window_names(&info.app_name, &info.title);
                let checked = selected_hwnd == Some(info.id as i64);
                let row_info = info.clone();
                send_rows.push(
                    div()
                        .id(SharedString::from(format!("send-win-{}", info.id)))
                        .flex()
                        .items_center()
                        .gap_2()
                        .w_full()
                        .px(px(8.))
                        .py(px(6.))
                        .rounded_lg()
                        .cursor_pointer()
                        .bg(if checked {
                            theme::accent_soft()
                        } else {
                            theme::panel()
                        })
                        .hover(|s| {
                            s.bg(if checked {
                                theme::accent_soft_hover()
                            } else {
                                theme::hover()
                            })
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_none()
                                .size(px(18.))
                                .rounded_md()
                                .border_1()
                                .border_color(if checked {
                                    theme::accent()
                                } else {
                                    theme::border_strong()
                                })
                                .bg(if checked {
                                    theme::accent()
                                } else {
                                    theme::panel()
                                })
                                .when(checked, |d| d.child(icon(Icon::Check, 12., gpui::white()))),
                        )
                        .child(app_badge(kind))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(0.))
                                .flex_1()
                                .min_w(px(0.))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(12.5))
                                        .text_color(theme::text())
                                        .font_weight(if checked {
                                            theme::WEIGHT_SEMI
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .child(info.title.clone()),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(10.5))
                                        .text_color(theme::text2())
                                        .child(format!("{}  ·  {}", kind.label(), info.app_name)),
                                ),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let hwnd = row_info.id as i64;
                            if this.settings.send_target.as_ref().map(|t| t.hwnd) == Some(hwnd) {
                                this.settings.send_target = None;
                            } else {
                                let app_kind =
                                    AppKind::from_window_names(&row_info.app_name, &row_info.title);
                                this.settings.send_target = Some(SendTargetConfig {
                                    hwnd,
                                    title: row_info.title.clone(),
                                    app_name: row_info.app_name.clone(),
                                    app_kind,
                                });
                            }
                            this.chat_targets.clear();
                            this.chat_targets_hwnd = None;
                            this.chat_targets_loading = false;
                            this.persist_settings(cx);
                            cx.notify();
                        }))
                        .into_any_element(),
                );
            }
        }

        let current_dialog = Self::read_input(&dialog, cx).trim().to_string();
        let mut chat_rows: Vec<AnyElement> = Vec::new();
        for name in self.chat_targets.iter().cloned() {
            let selected = current_dialog == name;
            let click_name = name.clone();
            let dialog_entity = self.dialog_input.clone();
            chat_rows.push(
                div()
                    .id(SharedString::from(format!("chat-row-{name}")))
                    .flex()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .px(px(7.))
                    .py(px(6.))
                    .rounded_lg()
                    .cursor_pointer()
                    .bg(if selected {
                        theme::accent_soft()
                    } else {
                        theme::panel()
                    })
                    .hover(|s| {
                        s.bg(if selected {
                            theme::accent_soft_hover()
                        } else {
                            theme::hover()
                        })
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_none()
                            .size(px(17.))
                            .rounded_full()
                            .border_1()
                            .border_color(if selected {
                                theme::accent()
                            } else {
                                theme::border_strong()
                            })
                            .bg(if selected {
                                theme::accent()
                            } else {
                                theme::panel()
                            })
                            .when(selected, |d| d.child(icon(Icon::Check, 11., gpui::white()))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(12.5))
                            .font_weight(if selected {
                                theme::WEIGHT_SEMI
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(theme::text())
                            .child(name.clone()),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.settings.send_dialog = click_name.clone();
                        dialog_entity.update(cx, |input, cx| {
                            input.set_text(click_name.clone(), window, cx);
                        });
                        this.persist_settings(cx);
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }

        let selected_summary = match &self.settings.send_target {
            Some(target) => format!("已勾选：{} · {}", target.app_kind.label(), target.title),
            None => "尚未勾选发送窗口".to_string(),
        };
        let shortcut_hint = match self
            .settings
            .send_target
            .as_ref()
            .map(|t| t.app_kind)
            .unwrap_or(AppKind::Other)
        {
            AppKind::Feishu => "飞书将使用 Ctrl+K 搜索会话，再粘贴内容并回车发送",
            AppKind::WeChat => "微信将使用 Ctrl+F 搜索会话，再粘贴内容并回车发送",
            AppKind::QQ => "QQ 将使用 Ctrl+F 搜索会话，再粘贴内容并回车发送",
            AppKind::Other => "通用窗口将使用 Ctrl+F 搜索会话，再粘贴内容并回车发送",
        };

        card_el = card_el
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(field_label("发送目标窗口（勾选一个）"))
                    .child(
                        div()
                            .id("send-show-all")
                            .flex()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .text_size(px(11.))
                            .text_color(if self.send_show_all { theme::accent() } else { theme::text2() })
                            .child(icon(Icon::Eye, 13., if self.send_show_all { theme::accent() } else { theme::text2() }))
                            .child("显示全部窗口")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.send_show_all = !this.send_show_all;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .w_full()
                    .child(
                        div()
                            .id("send-window-list")
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .flex_1()
                            .min_w(px(0.))
                            .max_h(px(162.))
                            .overflow_y_scroll()
                            .track_scroll(&self.send_list_scroll)
                            .occlude()
                            .p(px(3.))
                            .pr(px(15.))
                            .rounded_lg()
                            .border_1()
                            .border_color(theme::border())
                            .bg(theme::panel_alt())
                            .children(send_rows),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(4.))
                            .right(px(4.))
                            .bottom(px(4.))
                            .w(px(11.))
                            .child(scrollbar_for(
                                self.send_list_scroll.clone(),
                                self.scroll_drags.send_list.clone(),
                                cx.entity(),
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(if self.settings.send_target.is_some() {
                                theme::success()
                            } else {
                                theme::text2()
                            })
                            .child(selected_summary),
                    )
                    .child(
                        div()
                            .id("send-refresh-windows")
                            .flex()
                            .items_center()
                            .gap_1()
                            .flex_none()
                            .cursor_pointer()
                            .text_size(px(11.))
                            .text_color(theme::text2())
                            .hover(|s| s.text_color(theme::accent()))
                            .child(icon(Icon::Refresh, 13., theme::text2()))
                            .child("刷新")
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_windows(cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(field_label("指定会话 / 聊天窗口"))
                            .child(
                                div()
                                    .id("send-load-chats")
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .cursor_pointer()
                                    .text_size(px(11.5))
                                    .text_color(if self.settings.send_target.is_some() {
                                        theme::accent()
                                    } else {
                                        theme::text3()
                                    })
                                    .hover(|s| s.opacity(0.8))
                                    .child(icon(
                                        Icon::Refresh,
                                        13.,
                                        if self.settings.send_target.is_some() {
                                            theme::accent()
                                        } else {
                                            theme::text3()
                                        },
                                    ))
                                    .child(if self.chat_targets_loading {
                                        "正在读取会话…"
                                    } else {
                                        "读取会话列表"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.load_chat_targets(cx)
                                    })),
                            ),
                    )
                    .when(!self.chat_targets.is_empty(), |d| {
                        d.child(
                            div()
                                .relative()
                                .flex()
                                .w_full()
                                .child(
                                    div()
                                        .id("chat-target-list")
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .flex_1()
                                        .min_w(px(0.))
                                        .max_h(px(138.))
                                        .overflow_y_scroll()
                                        .track_scroll(&self.chat_list_scroll)
                                        .occlude()
                                        .p(px(3.))
                                        .pr(px(15.))
                                        .rounded_lg()
                                        .border_1()
                                        .border_color(theme::border())
                                        .bg(theme::panel_alt())
                                        .children(chat_rows),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .top(px(4.))
                                        .right(px(4.))
                                        .bottom(px(4.))
                                        .w(px(11.))
                                        .child(scrollbar_for(
                                            self.chat_list_scroll.clone(),
                                            self.scroll_drags.chat_list.clone(),
                                            cx.entity(),
                                        )),
                                ),
                        )
                    })
                    .when(
                        self.chat_targets.is_empty() && !self.chat_targets_loading,
                        |d| {
                            d.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(theme::text2())
                                    .line_height(px(17.))
                                    .child(if self.chat_targets_hwnd.is_some() {
                                        "未读取到会话列表：请确认聊天软件已登录并打开主界面，也可以直接在下方手动输入联系人名称。"
                                    } else {
                                        "点击「读取会话列表」可从聊天软件中获取当前会话并点选；也可以直接在下方手动输入联系人名称。"
                                    }),
                            )
                        },
                    )
                    .when(self.chat_targets_loading, |d| {
                        d.child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme::accent())
                                .child("正在读取会话列表，请稍候…"),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(field_label("已选会话 / 手动输入联系人（留空 = 当前打开的会话）"))
                    .child(input_box(&dialog, window, cx))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme::text2())
                            .line_height(px(17.))
                            .child(format!(
                                "{shortcut_hint}。可填写「文件传输助手」等自己的测试会话，避免误发。"
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(field_label("发送前延迟（秒，仅微信 / QQ / 飞书图片）"))
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(compact_input_field(
                                "微信",
                                &self.wechat_delay_input,
                                window,
                                cx,
                            ))
                            .child(compact_input_field(
                                "QQ",
                                &self.qq_delay_input,
                                window,
                                cx,
                            ))
                            .child(compact_input_field(
                                "飞书",
                                &self.feishu_delay_input,
                                window,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme::text2())
                            .line_height(px(17.))
                            .child("用于等待网络图片加载清晰：延迟期间若同一内容出现更清晰画面，会自动覆盖最近截图；延迟结束后再发送该文件，从而发出最清晰版本。0 表示立即发送。"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .id("send-test-latest")
                            .flex()
                            .items_center()
                            .gap_1()
                            .h(px(32.))
                            .px(px(10.))
                            .rounded_lg()
                            .border_1()
                            .border_color(theme::border())
                            .bg(if self.latest_output.is_some() { theme::panel() } else { theme::panel_alt() })
                            .text_size(px(12.))
                            .text_color(if self.latest_output.is_some() { theme::text() } else { theme::text3() })
                            .when(self.latest_output.is_some(), |d| d.cursor_pointer().hover(|s| s.bg(theme::hover())))
                            .child(icon(Icon::Send, 14., if self.latest_output.is_some() { theme::accent() } else { theme::text3() }))
                            .child("测试发送最新结果")
                            .when(self.latest_output.is_some(), |d| {
                                d.on_click(cx.listener(|this, _, _, cx| this.test_send_latest(cx)))
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text3())
                            .child(format!("发现 {shown_count} 个可选窗口")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .p(px(9.))
                    .rounded_lg()
                    .bg(theme::warn_soft())
                    .child(icon(Icon::Shield, 15., theme::warn()))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(11.))
                            .line_height(px(17.))
                            .text_color(theme::warn())
                            .child("自动发送会模拟前台切换、剪贴板粘贴与回车键。发送前请确认已勾选正确窗口和对话框，并在测试会话中先试用。相同图片发送到同一目标和会话时会自动跳过，避免重复发送。"),
                    ),
            );
        card_el
    }

    fn render_paths_card(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        card()
            .child(section_header("05", "输出与工具", Icon::Folder))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(field_label("输出目录"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(input_box(&self.output_dir_input, window, cx))
                            .child(
                                div()
                                    .id("open-output-dir")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_none()
                                    .size(px(32.))
                                    .rounded_lg()
                                    .border_1()
                                    .border_color(theme::border())
                                    .bg(theme::panel())
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme::hover()))
                                    .child(icon(Icon::Folder, 15., theme::text2()))
                                    .on_click(cx.listener(|this, _, _, cx| this.open_output_dir(cx))),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(field_label("FFmpeg 路径（已内置，留空即可使用）"))
                    .child(input_box(&self.ffmpeg_input, window, cx))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme::text2())
                            .line_height(px(17.))
                            .child("软件已内置压缩后的 FFmpeg，首次视频导出时会自动解压到本地应用数据目录，无需单独安装。填写外部 ffmpeg.exe 路径可覆盖内置版本。"),
                    ),
            )
    }
}

fn stat_card(
    icon_kind: Icon,
    icon_bg: gpui::Rgba,
    icon_fg: gpui::Rgba,
    label: &'static str,
    value: impl Into<SharedString>,
    value_color: gpui::Rgba,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(9.))
        .flex_1()
        .min_w(px(0.))
        .p(px(11.))
        .rounded_xl()
        .bg(theme::panel())
        .border_1()
        .border_color(theme::border())
        .shadow_sm()
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .flex_none()
                .size(px(32.))
                .rounded_lg()
                .bg(icon_bg)
                .child(icon(icon_kind, 16., icon_fg)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .flex_1()
                .min_w(px(0.))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme::text2())
                        .child(label),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(15.5))
                        .font_weight(theme::WEIGHT_SEMI)
                        .text_color(value_color)
                        .child(value.into()),
                ),
        )
}

fn preview_placeholder(icon_kind: Icon, title: &'static str, detail: String) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(7.))
        .px(px(26.))
        .child(icon(icon_kind, 30., theme::preview_muted()))
        .child(
            div()
                .text_size(px(14.5))
                .font_weight(theme::WEIGHT_SEMI)
                .text_color(theme::preview_text())
                .child(title),
        )
        .child(
            div()
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(theme::preview_muted())
                .text_center()
                .child(detail),
        )
}

impl CaptureApp {
    fn render_preview(&self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (status_label, status_level) = self.format_status();
        let (pill_bg, pill_fg) = if self.running {
            (theme::record_soft(), theme::danger())
        } else {
            match status_level {
                LogLevel::Info => (theme::accent_soft(), theme::accent()),
                LogLevel::Success => (theme::success_soft(), theme::success()),
                LogLevel::Warn => (theme::warn_soft(), theme::warn()),
                LogLevel::Error => (theme::danger_soft(), theme::danger()),
            }
        };
        let source_label = core_session::source_label(&self.settings.source);

        let (placeholder_icon, placeholder_title, placeholder_detail) =
            if let Some(err) = &self.preview_error {
                let minimized = err.contains("最小化");
                (
                    if minimized { Icon::Window } else { Icon::Alert },
                    if minimized {
                        "目标窗口已最小化"
                    } else {
                        "暂时无法预览"
                    },
                    err.clone(),
                )
            } else if matches!(self.settings.source, SourceConfig::Window { id: 0, .. }) {
                (
                    Icon::Window,
                    "请选择一个目标窗口",
                    "在上方的窗口列表中点击要采集的软件窗口，画面会实时显示在这里。".to_string(),
                )
            } else if matches!(
                self.settings.source,
                SourceConfig::Region { width: 0, .. } | SourceConfig::Region { height: 0, .. }
            ) {
                (
                    Icon::Region,
                    "请设置截图区域",
                    "选择显示器，填写 X / Y / 宽度 / 高度，然后点击「应用区域」。".to_string(),
                )
            } else {
                (
                Icon::Eye,
                "正在获取画面…",
                "首次捕获可能需要一两秒；最小化的目标窗口会在开始截图/录制时临时无感恢复并捕获。"
                    .to_string(),
            )
            };

        let overlay_label = if self.stopping {
            if self.recording_mode == Some(ExportMode::Video) {
                "正在停止并封装…".to_string()
            } else {
                "正在停止…".to_string()
            }
        } else {
            match (
                self.recording_mode.unwrap_or(self.settings.export_mode),
                self.settings.auto_capture,
            ) {
                (ExportMode::Video, _) => "正在录制".to_string(),
                (ExportMode::Image, true) => "正在监测画面变化".to_string(),
                (ExportMode::Image, false) => "正在截图".to_string(),
            }
        };

        let roi_select_enabled = self.settings.auto_capture
            && self.settings.change_region_enabled
            && self.preview.is_some()
            && !self.running;
        let roi_current = self.settings.change_image_region();
        let roi_hint = match roi_current {
            Some(region) => format!(
                "监测区域 ({}, {}) {}×{} · 在预览上拖拽可重新框选",
                region.x, region.y, region.width, region.height
            ),
            None => "在预览画面上拖拽框选要监测的区域".to_string(),
        };

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(224.))
            .bg(theme::panel())
            .border_1()
            .border_color(theme::border())
            .rounded_xl()
            .shadow_sm()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .h(px(44.))
                    .px(px(16.))
                    .border_b_1()
                    .border_color(theme::border())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_1()
                            .min_w(px(0.))
                            .child(icon(Icon::Eye, 16., theme::text2()))
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(14.))
                                    .font_weight(theme::WEIGHT_SEMI)
                                    .text_color(theme::text())
                                    .child("实时预览"),
                            )
                            .child(div().w(px(1.)).h(px(14.)).bg(theme::border()).flex_none())
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(theme::text2())
                                    .child(source_label),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .flex_none()
                            .h(px(26.))
                            .px(px(10.))
                            .rounded_full()
                            .bg(pill_bg)
                            .text_color(pill_fg)
                            .text_size(px(12.))
                            .font_weight(theme::WEIGHT_MEDIUM)
                            .child(div().size(px(7.)).rounded_full().bg(pill_fg))
                            .child(status_label),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .items_center()
                    .justify_center()
                    .bg(theme::preview_bg())
                    .overflow_hidden()
                    .when_some(self.preview.clone(), |d, preview| {
                        d.child(img(preview).size_full())
                    })
                    .when(roi_select_enabled, |d| {
                        let (image_width, image_height) = self.preview_size.unwrap_or((1, 1));
                        let drag = self.roi_drag.clone();
                        let notify_app = cx.entity();
                        let commit_app = cx.entity();
                        d.child(widgets::preview_region_selector(
                            image_width,
                            image_height,
                            roi_current,
                            drag,
                            move |_window, cx| {
                                let app = notify_app.clone();
                                let _ = app.update(cx, |_, cx| cx.notify());
                            },
                            move |region, _window, cx| {
                                let app = commit_app.clone();
                                let _ = app.update(cx, |this, cx| {
                                    this.apply_region_selection(
                                        region.x,
                                        region.y,
                                        region.width,
                                        region.height,
                                        cx,
                                    );
                                });
                            },
                        ))
                    })
                    .when(self.preview.is_none(), |d| {
                        d.child(preview_placeholder(
                            placeholder_icon,
                            placeholder_title,
                            placeholder_detail,
                        ))
                    })
                    .when(self.running, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(12.))
                                .left(px(12.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .px(px(10.))
                                .py(px(5.))
                                .rounded_full()
                                .bg(rgba(0xEF4444F0))
                                .text_color(gpui::white())
                                .text_size(px(11.5))
                                .font_weight(theme::WEIGHT_MEDIUM)
                                .child(icon(Icon::Record, 13., gpui::white()))
                                .child(overlay_label),
                        )
                    })
                    .when(!self.running, |d| {
                        d.when_some(self.last_diff_pct, |d, diff| {
                            d.child(
                                div()
                                    .absolute()
                                    .top(px(12.))
                                    .left(px(12.))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .px(px(10.))
                                    .py(px(5.))
                                    .rounded_full()
                                    .bg(rgba(0x0F172AD9))
                                    .border_1()
                                    .border_color(rgba(0xFFFFFF1F))
                                    .text_color(theme::preview_text())
                                    .text_size(px(11.5))
                                    .child(icon(Icon::Bolt, 13., theme::preview_text()))
                                    .child(format!("画面变化 {:.2}%", diff)),
                            )
                        })
                    })
                    .when(roi_select_enabled, |d| {
                        d.child(
                            div()
                                .absolute()
                                .bottom(px(12.))
                                .left(px(12.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .px(px(10.))
                                .py(px(5.))
                                .rounded_full()
                                .bg(rgba(0x0F172AE6))
                                .border_1()
                                .border_color(rgba(0xFFFFFF1F))
                                .text_color(theme::preview_text())
                                .text_size(px(11.))
                                .child(icon(Icon::Target, 12., theme::preview_text()))
                                .child(roi_hint),
                        )
                    })
                    .when_some(self.preview_size, |d, (w, h)| {
                        d.child(
                            div()
                                .absolute()
                                .bottom(px(12.))
                                .right(px(12.))
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .px(px(9.))
                                .py(px(4.))
                                .rounded_lg()
                                .bg(rgba(0x0F172AE6))
                                .border_1()
                                .border_color(rgba(0xFFFFFF1F))
                                .text_size(px(11.))
                                .text_color(theme::preview_text())
                                .child(icon(Icon::Target, 12., theme::preview_text()))
                                .child(format!("{w} × {h}")),
                        )
                    }),
            )
    }

    fn render_controls(&self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_video = self.settings.export_mode == ExportMode::Video;
        let primary_label = if self.running {
            if self.stopping {
                "正在停止…"
            } else {
                "停止"
            }
        } else if is_video {
            "开始录制"
        } else if self.settings.auto_capture {
            "开始监测"
        } else {
            "立即截图"
        };
        let primary_icon = if self.running {
            Icon::Stop
        } else if is_video {
            Icon::Record
        } else if self.settings.auto_capture {
            Icon::Play
        } else {
            Icon::Camera
        };
        let primary_bg = if self.running {
            theme::danger()
        } else {
            theme::accent()
        };
        let primary_hover = if self.running {
            theme::danger_hover()
        } else {
            theme::accent_hover()
        };
        let output_dir = {
            let text = Self::read_input(&self.output_dir_input, cx)
                .trim()
                .to_string();
            if text.is_empty() {
                core_config::default_output_dir()
            } else {
                text
            }
        };
        let detail_text = if let Some(path) = &self.latest_output {
            format!("最近输出：{}", path.display())
        } else {
            format!("输出目录：{output_dir}")
        };

        div()
            .flex()
            .items_center()
            .gap(px(11.))
            .w_full()
            .flex_none()
            .p(px(12.))
            .rounded_xl()
            .bg(theme::panel())
            .border_1()
            .border_color(theme::border())
            .shadow_sm()
            .child(
                div()
                    .id("primary-action")
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .flex_none()
                    .h(px(44.))
                    .px(px(20.))
                    .rounded_xl()
                    .bg(primary_bg)
                    .text_color(gpui::white())
                    .text_size(px(15.))
                    .font_weight(theme::WEIGHT_SEMI)
                    .cursor_pointer()
                    .when(self.stopping, |d| d.opacity(0.78))
                    .hover(move |s| s.bg(primary_hover))
                    .child(icon(primary_icon, 17., gpui::white()))
                    .child(primary_label)
                    .on_click(cx.listener(Self::on_primary_click)),
            )
            .child(
                div()
                    .id("controls-open-dir")
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(6.))
                    .flex_none()
                    .h(px(40.))
                    .px(px(12.))
                    .rounded_xl()
                    .border_1()
                    .border_color(theme::border())
                    .bg(theme::panel())
                    .text_color(theme::text())
                    .text_size(px(12.5))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::hover()))
                    .child(icon(Icon::Folder, 15., theme::text2()))
                    .child("输出目录")
                    .on_click(cx.listener(|this, _, _, cx| this.open_output_dir(cx))),
            )
            .when(self.latest_output.is_some(), |d| {
                d.child(
                    div()
                        .id("controls-open-latest")
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(6.))
                        .flex_none()
                        .h(px(40.))
                        .px(px(12.))
                        .rounded_xl()
                        .border_1()
                        .border_color(theme::border())
                        .bg(theme::panel())
                        .text_color(theme::text())
                        .text_size(px(12.5))
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::hover()))
                        .child(icon(Icon::Camera, 15., theme::text2()))
                        .child("最近结果")
                        .on_click(cx.listener(|this, _, _, cx| this.open_latest(cx))),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .flex_1()
                    .min_w(px(0.))
                    .pl(px(4.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme::text3())
                            .child("当前任务"),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.5))
                            .font_weight(theme::WEIGHT_MEDIUM)
                            .text_color(theme::text())
                            .child(core_session::source_label(&self.settings.source)),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(theme::text2())
                            .child(detail_text),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .flex_none()
                    .h(px(38.))
                    .px(px(10.))
                    .rounded_lg()
                    .bg(theme::panel_alt())
                    .border_1()
                    .border_color(theme::border())
                    .text_color(if self.running || self.elapsed_ms > 0 {
                        theme::text()
                    } else {
                        theme::text2()
                    })
                    .text_size(px(13.))
                    .font_weight(theme::WEIGHT_MEDIUM)
                    .child(icon(Icon::Clock, 15., theme::text2()))
                    .child(format_elapsed(self.elapsed_ms)),
            )
    }

    fn render_stats(&self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let diff_text = match self.last_diff_pct {
            Some(pct) => format!("{pct:.2}%"),
            None => "—".to_string(),
        };
        let diff_color = match self.last_diff_pct {
            Some(pct) if pct > 0.0 && pct >= self.settings.change_threshold_pct => theme::success(),
            Some(_) => theme::text(),
            None => theme::text2(),
        };
        let send_text = if self.send_ok_count == 0 && self.send_fail_count == 0 {
            "—".to_string()
        } else if self.send_fail_count == 0 {
            format!("成功 {}", self.send_ok_count)
        } else {
            format!(
                "成功 {} · 失败 {}",
                self.send_ok_count, self.send_fail_count
            )
        };
        let send_color = if self.send_fail_count > 0 {
            theme::danger()
        } else if self.send_ok_count > 0 {
            theme::success()
        } else {
            theme::text2()
        };
        let shots_color = if self.shots_this_session > 0 {
            theme::text()
        } else {
            theme::text2()
        };

        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .w_full()
            .flex_none()
            .child(stat_card(
                Icon::Camera,
                theme::accent_soft(),
                theme::accent(),
                "本次截图",
                self.shots_this_session.to_string(),
                shots_color,
            ))
            .child(stat_card(
                Icon::Bolt,
                theme::success_soft(),
                theme::success(),
                "最近变化幅度",
                diff_text,
                diff_color,
            ))
            .child(stat_card(
                Icon::Send,
                theme::warn_soft(),
                theme::warn(),
                "自动发送",
                send_text,
                send_color,
            ))
            .child(stat_card(
                Icon::Clock,
                theme::panel_alt(),
                theme::text2(),
                "本次用时",
                format_elapsed(self.elapsed_ms),
                if self.running {
                    theme::text()
                } else {
                    theme::text2()
                },
            ))
    }

    fn render_logs(&self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app = cx.entity();
        let log_rows: Vec<AnyElement> = self
            .logs
            .iter()
            .map(|entry| {
                let color = match entry.level {
                    LogLevel::Info => theme::text(),
                    LogLevel::Success => theme::success(),
                    LogLevel::Warn => theme::warn(),
                    LogLevel::Error => theme::danger(),
                };
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .py(px(4.))
                    .w_full()
                    .child(
                        div()
                            .size(px(6.))
                            .rounded_full()
                            .bg(color)
                            .mt(px(6.))
                            .flex_none(),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(56.))
                            .text_size(px(11.))
                            .text_color(theme::text3())
                            .child(entry.time.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .text_color(color)
                            .child(entry.message.clone()),
                    )
                    .into_any_element()
            })
            .collect();

        div()
            .flex()
            .flex_col()
            .w_full()
            .h(px(158.))
            .flex_none()
            .rounded_xl()
            .bg(theme::panel())
            .border_1()
            .border_color(theme::border())
            .shadow_sm()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_none()
                    .h(px(36.))
                    .px(px(15.))
                    .border_b_1()
                    .border_color(theme::border())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .child(icon(Icon::Info, 15., theme::text2()))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(theme::WEIGHT_SEMI)
                                    .text_color(theme::text())
                                    .child("运行日志"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(theme::text3())
                                    .child(format!("最近 {} 条", self.logs.len())),
                            ),
                    )
                    .child(
                        div()
                            .id("logs-clear")
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .text_color(theme::text2())
                            .hover(|s| s.text_color(theme::danger()))
                            .child(icon(Icon::Trash, 13., theme::text2()))
                            .child("清空")
                            .on_click(cx.listener(|this, _, _, cx| this.clear_logs(cx))),
                    ),
            )
            .when(self.logs.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .px(px(16.))
                        .text_size(px(12.))
                        .text_color(theme::text3())
                        .child("暂无日志。开始截图或录制后，操作记录会显示在这里。"),
                )
            })
            .when(!self.logs.is_empty(), |d| {
                d.child(
                    div()
                        .relative()
                        .flex()
                        .flex_1()
                        .min_h(px(0.))
                        .w_full()
                        .child(
                            div()
                                .id("log-list")
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w(px(0.))
                                .h_full()
                                .overflow_y_scroll()
                                .track_scroll(&self.log_scroll)
                                .occlude()
                                .px(px(13.))
                                .pr(px(23.))
                                .py(px(5.))
                                .children(log_rows),
                        )
                        .child(
                            div()
                                .absolute()
                                .top(px(4.))
                                .right(px(4.))
                                .bottom(px(4.))
                                .w(px(11.))
                                .child(scrollbar_for(
                                    self.log_scroll.clone(),
                                    self.scroll_drags.log.clone(),
                                    app,
                                )),
                        ),
                )
            })
    }

    fn render_console(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app = cx.entity();
        let console_rows: Vec<AnyElement> = self
            .console_log
            .iter()
            .map(|entry| {
                let is_command = entry.message.starts_with("> ");
                let color = if is_command {
                    theme::console_accent()
                } else {
                    match entry.level {
                        LogLevel::Info => theme::console_text(),
                        LogLevel::Success => theme::console_success(),
                        LogLevel::Warn => theme::console_warn(),
                        LogLevel::Error => theme::console_error(),
                    }
                };
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .py(px(2.))
                    .w_full()
                    .child(
                        div()
                            .flex_none()
                            .w(px(52.))
                            .text_size(px(10.5))
                            .text_color(theme::console_muted())
                            .child(entry.time.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .text_color(color)
                            .child(entry.message.clone()),
                    )
                    .into_any_element()
            })
            .collect();

        div()
            .id("console-window")
            .occlude()
            .absolute()
            .right(px(24.))
            .bottom(px(22.))
            .w(px(640.))
            .h(px(410.))
            .flex()
            .flex_col()
            .rounded_xl()
            .bg(theme::console_bg())
            .border_1()
            .border_color(theme::console_border())
            .shadow_2xl()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_none()
                    .h(px(40.))
                    .px(px(13.))
                    .bg(theme::console_panel())
                    .border_b_1()
                    .border_color(theme::console_border())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon(Icon::Terminal, 16., theme::console_accent()))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(theme::WEIGHT_SEMI)
                                    .text_color(theme::console_text())
                                    .child("命令行窗口"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(theme::console_muted())
                                    .child("输入 help 查看命令"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                div()
                                    .id("console-clear")
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .px(px(7.))
                                    .h(px(26.))
                                    .rounded_md()
                                    .cursor_pointer()
                                    .text_size(px(11.5))
                                    .text_color(theme::console_muted())
                                    .hover(|s| {
                                        s.bg(gpui::rgb(0x17233B)).text_color(theme::console_text())
                                    })
                                    .child(icon(Icon::Trash, 13., theme::console_muted()))
                                    .child("清空")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.console_log.clear();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("console-close")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(26.))
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(gpui::rgb(0x17233B)))
                                    .child(icon(Icon::Close, 14., theme::console_muted()))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.console_open = false;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .child(
                        div()
                            .id("console-output")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.console_scroll)
                            .occlude()
                            .px(px(12.))
                            .pr(px(24.))
                            .py(px(7.))
                            .children(console_rows),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(4.))
                            .right(px(4.))
                            .bottom(px(4.))
                            .w(px(11.))
                            .child(scrollbar_for(
                                self.console_scroll.clone(),
                                self.scroll_drags.console.clone(),
                                app,
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .flex_none()
                    .h(px(46.))
                    .px(px(12.))
                    .bg(theme::console_panel())
                    .border_t_1()
                    .border_color(theme::console_border())
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(theme::WEIGHT_BOLD)
                            .text_color(theme::console_accent())
                            .child(">"),
                    )
                    .child(div().flex_1().min_w(px(0.)).child(input_box_dark(
                        &self.console_input,
                        window,
                        cx,
                    )))
                    .child(
                        div()
                            .id("console-run")
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_none()
                            .h(px(32.))
                            .px(px(12.))
                            .rounded_lg()
                            .bg(theme::console_accent())
                            .text_color(gpui::rgb(0x0B1220))
                            .text_size(px(12.))
                            .font_weight(theme::WEIGHT_SEMI)
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.9))
                            .child("执行")
                            .on_click(cx.listener(|this, _, window, cx| {
                                let command =
                                    Self::read_input(&this.console_input, cx).trim().to_string();
                                if !command.is_empty() {
                                    this.console_input
                                        .update(cx, |input, cx| input.set_text_silent("", cx));
                                    this.execute_console_command(&command, cx);
                                }
                                window.focus(&this.console_input.focus_handle(cx), cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(10.5))
                            .text_color(theme::console_muted())
                            .child("Enter 执行"),
                    ),
            )
    }
}

impl Render for CaptureApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut root = div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::bg())
            .font_family(theme::FONT_FAMILY)
            .text_size(px(13.5))
            .text_color(theme::text())
            .overflow_hidden()
            .child(self.render_titlebar(window, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .child(self.render_sidebar(window, cx))
                    .child(self.render_content(window, cx)),
            );
        if self.console_open {
            root = root.child(self.render_console(window, cx));
        }
        root
    }
}
