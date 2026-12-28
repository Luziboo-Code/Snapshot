use crate::capture::{WindowCaptureAction, capture_source};
use crate::config::{AppKind, AppSettings, ExportMode, SourceConfig, timestamp_compact};
use crate::diff::{
    DEFAULT_CHANGE_TOLERANCE, FrameSignature, ImageRegion, MIN_ADDED_CONTENT_PCT, frame_sharpness,
    is_significantly_sharper,
};
use crate::export::{
    build_video_encode_args, export_image, resolve_ffmpeg, spawn_video_encoder, unique_dir,
    unique_file,
};
use anyhow::{Context, Result};
use image::RgbaImage;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShotTrigger {
    Manual,
    AutoChange,
}

impl ShotTrigger {
    pub fn label(self) -> &'static str {
        match self {
            Self::Manual => "手动截图",
            Self::AutoChange => "画面变化",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingShotKind {
    Initial,
    Change,
}

struct PendingShot {
    kind: PendingShotKind,
    deadline: Instant,
    deadline_logged: bool,
}

fn auto_send_image_delay_sec(settings: &AppSettings) -> u32 {
    if !settings.send_enabled {
        return 0;
    }
    let Some(target) = &settings.send_target else {
        return 0;
    };
    let kind = match target.app_kind {
        AppKind::Other => AppKind::from_window_names(&target.app_name, &target.title),
        kind => kind,
    };
    match kind {
        AppKind::WeChat => settings.send_delay_wechat_sec,
        AppKind::QQ => settings.send_delay_qq_sec,
        AppKind::Feishu => settings.send_delay_feishu_sec,
        AppKind::Other => 0,
    }
    .min(120)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Success,
    Warn,
    Error,
}

#[derive(Debug)]
pub enum SessionEvent {
    Started {
        mode: ExportMode,
        session_dir: Option<PathBuf>,
        target_label: String,
    },
    Preview {
        frame: Arc<RgbaImage>,
        diff_pct: Option<f32>,
    },
    ShotSaved {
        path: PathBuf,
        index: u32,
        trigger: ShotTrigger,
        diff_pct: f32,
    },
    ShotUpdated {
        path: PathBuf,
        index: u32,
        diff_pct: f32,
    },
    VideoProgress {
        frames: u64,
        elapsed_ms: u64,
    },
    VideoSaved {
        path: PathBuf,
        frames: u64,
        elapsed_ms: u64,
    },
    Log {
        level: LogLevel,
        message: String,
    },
    Finished {
        saved_paths: Vec<PathBuf>,
        error: Option<String>,
        reason: String,
        elapsed_ms: u64,
    },
}

struct RunOutcome {
    saved_paths: Vec<PathBuf>,
    error: Option<String>,
    reason: String,
}

fn send_event(tx: &Sender<SessionEvent>, event: SessionEvent) {
    let _ = tx.send(event);
}

fn log_event(tx: &Sender<SessionEvent>, level: LogLevel, message: impl Into<String>) {
    send_event(
        tx,
        SessionEvent::Log {
            level,
            message: message.into(),
        },
    );
}

pub fn source_label(source: &SourceConfig) -> String {
    match source {
        SourceConfig::Window { title, id, .. } => {
            if title.trim().is_empty() {
                format!("窗口 #{id}")
            } else {
                format!("窗口「{}」", title.trim())
            }
        }
        SourceConfig::Monitor { id, name } => {
            if name.trim().is_empty() {
                format!("桌面 #{id}")
            } else {
                format!("桌面「{name}」")
            }
        }
        SourceConfig::Region {
            x,
            y,
            width,
            height,
            ..
        } => format!("区域 {x},{y} · {width}×{height}"),
    }
}

pub fn run_session(settings: AppSettings, tx: Sender<SessionEvent>, stop: Arc<AtomicBool>) {
    let started = Instant::now();
    let mut settings = settings;
    settings.normalize();

    let mut output_dir = PathBuf::from(&settings.output_dir);
    if let Err(err) = fs::create_dir_all(&output_dir) {
        let error = format!("创建输出目录失败：{err}");
        log_event(&tx, LogLevel::Error, error.clone());
        finish(&tx, started, None, Some(error), "启动失败".into());
        return;
    }
    if output_dir.as_os_str().is_empty() {
        output_dir = PathBuf::from(".");
    }

    let mut window_guard = match crate::capture::WindowCaptureGuard::prepare(&settings.source) {
        Ok(guard) => {
            if guard.ghosted() {
                log_event(
                    &tx,
                    LogLevel::Info,
                    "目标窗口当前处于最小化或被完全遮挡状态：采集期间已临时启用无感保持渲染，停止采集或窗口恢复显示后会自动还原",
                );
            }
            guard
        }
        Err(err) => {
            let message = format!("目标窗口不可用：{err:#}");
            log_event(&tx, LogLevel::Error, message.clone());
            finish(&tx, started, None, Some(message), "启动失败".into());
            return;
        }
    };

    let target_label = source_label(&settings.source);
    if settings.auto_capture
        && settings.change_region_enabled
        && settings.change_image_region().is_none()
    {
        log_event(
            &tx,
            LogLevel::Warn,
            "已开启「仅监测指定区域变化」，但区域宽度或高度为 0，本次按整幅画面监测",
        );
    }
    let mut outcome = match settings.export_mode {
        ExportMode::Image => {
            if settings.auto_capture {
                run_auto_images(
                    &settings,
                    &output_dir,
                    &tx,
                    &stop,
                    &mut window_guard,
                    &target_label,
                )
            } else {
                run_single_image(&settings, &output_dir, &tx, &target_label)
            }
        }
        ExportMode::Video => run_video(
            &settings,
            &output_dir,
            &tx,
            &stop,
            &mut window_guard,
            &target_label,
        ),
    };
    drop(window_guard);
    merge_pdf_if_enabled(&settings, &output_dir, &mut outcome, &tx);

    finish(&tx, started, Some(outcome), None, String::new());
}

fn is_pdf_source_image(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "webp" | "bmp")
    )
}

fn merge_pdf_if_enabled(
    settings: &AppSettings,
    output_dir: &Path,
    outcome: &mut RunOutcome,
    tx: &Sender<SessionEvent>,
) {
    if !settings.merge_pdf {
        return;
    }
    let images: Vec<PathBuf> = outcome
        .saved_paths
        .iter()
        .filter(|path| is_pdf_source_image(path))
        .cloned()
        .collect();
    if images.is_empty() {
        return;
    }
    let parent = images[0].parent().unwrap_or(output_dir);
    let pdf_path = if parent != output_dir {
        unique_file(parent, "snapshots", "pdf")
    } else {
        unique_file(
            output_dir,
            &format!("snapshot_{}", timestamp_compact()),
            "pdf",
        )
    };
    match crate::pdf::images_to_pdf(&images, &pdf_path) {
        Ok(pages) => {
            log_event(
                tx,
                LogLevel::Success,
                format!("已将 {pages} 张截图整合为 PDF：{}", pdf_path.display()),
            );
            outcome.saved_paths.push(pdf_path);
        }
        Err(err) => {
            log_event(tx, LogLevel::Error, format!("整合 PDF 失败：{err:#}"));
        }
    }
}

fn finish(
    tx: &Sender<SessionEvent>,
    started: Instant,
    outcome: Option<RunOutcome>,
    forced_error: Option<String>,
    forced_reason: String,
) {
    let (saved_paths, error, reason) = match outcome {
        Some(outcome) => {
            if forced_reason.is_empty() {
                (outcome.saved_paths, outcome.error, outcome.reason)
            } else {
                (
                    outcome.saved_paths,
                    forced_error.or(outcome.error),
                    forced_reason,
                )
            }
        }
        None => (Vec::new(), forced_error, forced_reason),
    };
    send_event(
        tx,
        SessionEvent::Finished {
            saved_paths,
            error,
            reason,
            elapsed_ms: started.elapsed().as_millis() as u64,
        },
    );
}

fn run_single_image(
    settings: &AppSettings,
    output_dir: &Path,
    tx: &Sender<SessionEvent>,
    target_label: &str,
) -> RunOutcome {
    send_event(
        tx,
        SessionEvent::Started {
            mode: ExportMode::Image,
            session_dir: None,
            target_label: target_label.to_string(),
        },
    );
    log_event(tx, LogLevel::Info, format!("正在截取{target_label}…"));

    let frame = match capture_source(&settings.source) {
        Ok(frame) => frame,
        Err(err) => {
            let message = format!("截图失败：{err:#}");
            log_event(tx, LogLevel::Error, message.clone());
            return RunOutcome {
                saved_paths: Vec::new(),
                error: Some(message),
                reason: "截图失败".into(),
            };
        }
    };

    send_event(
        tx,
        SessionEvent::Preview {
            frame: Arc::new(frame.clone()),
            diff_pct: None,
        },
    );

    let stem = format!("shot_{}", timestamp_compact());
    let path = unique_file(output_dir, &stem, settings.image_format.extension());
    match export_image(&frame, &path, settings.image_format, settings.image_quality) {
        Ok(()) => {
            log_event(
                tx,
                LogLevel::Success,
                format!("已保存图片：{}", path.display()),
            );
            send_event(
                tx,
                SessionEvent::ShotSaved {
                    path: path.clone(),
                    index: 1,
                    trigger: ShotTrigger::Manual,
                    diff_pct: 0.0,
                },
            );
            RunOutcome {
                saved_paths: vec![path],
                error: None,
                reason: "截图完成".into(),
            }
        }
        Err(err) => {
            let message = format!("保存图片失败：{err:#}");
            log_event(tx, LogLevel::Error, message.clone());
            RunOutcome {
                saved_paths: Vec::new(),
                error: Some(message),
                reason: "保存失败".into(),
            }
        }
    }
}

fn region_note(region: Option<ImageRegion>) -> String {
    match region {
        Some(region) => format!(
            "，仅监测区域 ({}, {}) {}×{}",
            region.x, region.y, region.width, region.height
        ),
        None => String::new(),
    }
}

fn log_guard_action(action: WindowCaptureAction, tx: &Sender<SessionEvent>, scene: &str) {
    match action {
        WindowCaptureAction::Ghosted => log_event(
            tx,
            LogLevel::Info,
            format!("检测到目标窗口被最小化：已临时无感恢复并保持渲染以继续{scene}，停止后会自动恢复最小化"),
        ),
        WindowCaptureAction::GhostedOccluded => log_event(
            tx,
            LogLevel::Info,
            format!("检测到目标窗口被其他窗口完全遮挡：已临时启用无感保持渲染（透明、鼠标穿透、不抢焦点）以继续{scene}，遮挡解除或停止采集后自动恢复显示"),
        ),
        WindowCaptureAction::Released => log_event(
            tx,
            LogLevel::Info,
            "目标窗口遮挡已解除：已取消透明保持渲染状态并恢复窗口正常显示，采集继续",
        ),
        WindowCaptureAction::UserRestored => log_event(
            tx,
            LogLevel::Info,
            "检测到你正在恢复目标窗口：已取消透明捕获状态并恢复窗口正常显示，采集继续；之后再次最小化时仍会自动恢复捕获",
        ),
        WindowCaptureAction::None => {}
    }
}

fn refresh_sharper_shot(
    settings: &AppSettings,
    path: &Path,
    frame: &RgbaImage,
    index: u32,
    previous_sharpness: f32,
    new_sharpness: f32,
    tx: &Sender<SessionEvent>,
) -> bool {
    match export_image(frame, path, settings.image_format, settings.image_quality) {
        Ok(()) => {
            log_event(
                tx,
                LogLevel::Success,
                format!(
                    "画面内容相同但更清晰（清晰度 {:.1} → {:.1}），已用更清晰的画面更新第 {index} 张截图：{}",
                    previous_sharpness,
                    new_sharpness,
                    path.file_name().unwrap_or_default().to_string_lossy()
                ),
            );
            true
        }
        Err(err) => {
            log_event(tx, LogLevel::Error, format!("更新更清晰截图失败：{err:#}"));
            false
        }
    }
}

fn added_content_for_replace(
    baseline: &FrameSignature,
    candidate: &FrameSignature,
    has_saved_shot: bool,
) -> Option<f32> {
    if !has_saved_shot {
        return None;
    }
    baseline
        .added_content_ratio(candidate, DEFAULT_CHANGE_TOLERANCE)
        .filter(|added| *added >= MIN_ADDED_CONTENT_PCT)
}

fn refresh_more_complete_shot(
    settings: &AppSettings,
    path: &Path,
    frame: &RgbaImage,
    index: u32,
    added_pct: f32,
    tx: &Sender<SessionEvent>,
) -> bool {
    match export_image(frame, path, settings.image_format, settings.image_quality) {
        Ok(()) => {
            log_event(
                tx,
                LogLevel::Success,
                format!(
                    "画面内容有新增，结果更完整（新增区域 {:.2}%），已用包含前序画面的更完整结果替换第 {index} 张截图：{}",
                    added_pct,
                    path.file_name().unwrap_or_default().to_string_lossy()
                ),
            );
            true
        }
        Err(err) => {
            log_event(tx, LogLevel::Error, format!("更新更完整截图失败：{err:#}"));
            false
        }
    }
}

fn save_auto_shot(
    settings: &AppSettings,
    session_dir: &Path,
    frame: &RgbaImage,
    index: u32,
    diff_pct: f32,
    first: bool,
    scene: &str,
    tx: &Sender<SessionEvent>,
) -> Option<PathBuf> {
    let stem = format!("shot_{:03}", index);
    let path = unique_file(session_dir, &stem, settings.image_format.extension());
    match export_image(frame, &path, settings.image_format, settings.image_quality) {
        Ok(()) => {
            let message = if first {
                format!(
                    "已保存首帧基准截图（第 {index} 张）：{}",
                    path.file_name().unwrap_or_default().to_string_lossy()
                )
            } else {
                format!(
                    "{scene}画面变化 {:.2}%，已自动保存第 {index} 张截图：{}",
                    diff_pct,
                    path.file_name().unwrap_or_default().to_string_lossy()
                )
            };
            log_event(tx, LogLevel::Success, message);
            send_event(
                tx,
                SessionEvent::Preview {
                    frame: Arc::new(frame.clone()),
                    diff_pct: Some(diff_pct),
                },
            );
            send_event(
                tx,
                SessionEvent::ShotSaved {
                    path: path.clone(),
                    index,
                    trigger: ShotTrigger::AutoChange,
                    diff_pct,
                },
            );
            Some(path)
        }
        Err(err) => {
            log_event(tx, LogLevel::Error, format!("保存自动截图失败：{err:#}"));
            None
        }
    }
}

fn run_auto_images(
    settings: &AppSettings,
    output_dir: &Path,
    tx: &Sender<SessionEvent>,
    stop: &AtomicBool,
    window_guard: &mut crate::capture::WindowCaptureGuard,
    target_label: &str,
) -> RunOutcome {
    let session_dir = unique_dir(output_dir, &format!("monitor_{}", timestamp_compact()));
    if let Err(err) = fs::create_dir_all(&session_dir) {
        let message = format!("创建截图目录失败：{err}");
        log_event(tx, LogLevel::Error, message.clone());
        return RunOutcome {
            saved_paths: Vec::new(),
            error: Some(message),
            reason: "启动失败".into(),
        };
    }

    send_event(
        tx,
        SessionEvent::Started {
            mode: ExportMode::Image,
            session_dir: Some(session_dir.clone()),
            target_label: target_label.to_string(),
        },
    );
    let region = settings.change_image_region();
    log_event(
        tx,
        LogLevel::Info,
        format!(
            "开始监测{target_label}的画面变化（每 {} ms 检查，变化阈值 {:.2}%{}）",
            settings.check_interval_ms,
            settings.change_threshold_pct,
            region_note(region)
        ),
    );

    let interval = Duration::from_millis(settings.check_interval_ms.max(100));
    let min_shot_interval = Duration::from_millis(settings.min_shot_interval_ms);
    let delay_sec = auto_send_image_delay_sec(settings);
    let shot_delay = Duration::from_secs(u64::from(delay_sec));
    if delay_sec > 0 {
        log_event(
            tx,
            LogLevel::Info,
            format!(
                "已启用监测等待：{delay_sec} 秒（开始监测或检测到变化后先等待指定时间，等待结束后画面内容合适时立即截取并发送）"
            ),
        );
    }
    let mut baseline: Option<FrameSignature> = None;
    let mut last_saved_at: Option<Instant> = None;
    let mut last_saved_path: Option<PathBuf> = None;
    let mut last_saved_sharpness: Option<f32> = None;
    let mut saved_paths = Vec::new();
    let mut shot_index = 0u32;
    let mut pending_shot: Option<PendingShot> = None;
    let mut fail_count = 0u32;
    let mut had_success = false;
    let mut last_logged_error = String::new();
    let mut last_error_log_at: Option<Instant> = None;

    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let tick_started = Instant::now();
        let next_tick = tick_started + interval;

        log_guard_action(
            window_guard
                .ensure_capturable()
                .unwrap_or(WindowCaptureAction::None),
            tx,
            "捕获",
        );

        match capture_source(&settings.source) {
            Ok(frame) => {
                fail_count = 0;
                had_success = true;
                let now = Instant::now();
                let signature = FrameSignature::from_image_region(&frame, region);
                let mut ratio = 0.0f32;
                let mut saved_now = false;

                if let Some(mut pending) = pending_shot.take() {
                    match pending.kind {
                        PendingShotKind::Initial => {
                            if now >= pending.deadline {
                                shot_index = 1;
                                log_event(
                                    tx,
                                    LogLevel::Info,
                                    format!(
                                        "已等待 {delay_sec} 秒，正在截取最新画面并立即发送第 1 张截图"
                                    ),
                                );
                                if let Some(path) =
                                    save_auto_shot(settings, &session_dir, &frame, 1, 0.0, true, "", tx)
                                {
                                    saved_paths.push(path.clone());
                                    baseline = Some(signature);
                                    last_saved_at = Some(now);
                                    last_saved_path = Some(path);
                                    last_saved_sharpness = Some(frame_sharpness(&frame, region));
                                    saved_now = true;
                                } else {
                                    baseline = Some(signature);
                                    pending_shot = Some(pending);
                                }
                            } else {
                                baseline = Some(signature);
                                pending_shot = Some(pending);
                            }
                        }
                        PendingShotKind::Change => {
                            let base = baseline.as_ref().expect("baseline initialized");
                            ratio = base.change_ratio(&signature, DEFAULT_CHANGE_TOLERANCE);
                            let added_complete = added_content_for_replace(
                                base,
                                &signature,
                                last_saved_path.is_some(),
                            );
                            let suitable =
                                ratio > 0.0 && ratio >= settings.change_threshold_pct;
                            let deadline_reached = now >= pending.deadline;
                            if deadline_reached
                                && added_complete.is_none()
                                && !suitable
                                && !pending.deadline_logged
                            {
                                log_event(
                                    tx,
                                    LogLevel::Info,
                                    format!(
                                        "已等待 {delay_sec} 秒，当前画面尚未达到变化阈值（变化 {:.2}%）；将继续监测，出现合适画面后立即截取并发送",
                                        ratio
                                    ),
                                );
                                pending.deadline_logged = true;
                            }
                            if deadline_reached && added_complete.is_some() {
                                let added_pct = added_complete.expect("checked above");
                                let path = last_saved_path
                                    .clone()
                                    .expect("saved path exists for completeness update");
                                log_event(
                                    tx,
                                    LogLevel::Info,
                                    format!(
                                        "已等待 {delay_sec} 秒，画面内容有新增（更完整，新增 {:.2}%），立即用更完整画面替换第 {shot_index} 张截图并发送更新结果",
                                        added_pct
                                    ),
                                );
                                if refresh_more_complete_shot(
                                    settings,
                                    &path,
                                    &frame,
                                    shot_index,
                                    added_pct,
                                    tx,
                                ) {
                                    baseline = Some(signature);
                                    last_saved_at = Some(now);
                                    last_saved_sharpness = Some(frame_sharpness(&frame, region));
                                    send_event(
                                        tx,
                                        SessionEvent::ShotUpdated {
                                            path,
                                            index: shot_index,
                                            diff_pct: ratio,
                                        },
                                    );
                                } else {
                                    pending_shot = Some(pending);
                                }
                            } else if deadline_reached && suitable {
                                shot_index += 1;
                                log_event(
                                    tx,
                                    LogLevel::Info,
                                    format!(
                                        "已等待 {delay_sec} 秒且画面内容合适（变化 {:.2}%），立即截取并发送第 {shot_index} 张截图",
                                        ratio
                                    ),
                                );
                                if let Some(path) = save_auto_shot(
                                    settings,
                                    &session_dir,
                                    &frame,
                                    shot_index,
                                    ratio,
                                    false,
                                    "",
                                    tx,
                                ) {
                                    saved_paths.push(path.clone());
                                    baseline = Some(signature);
                                    last_saved_at = Some(now);
                                    last_saved_path = Some(path);
                                    last_saved_sharpness = Some(frame_sharpness(&frame, region));
                                    saved_now = true;
                                } else {
                                    pending_shot = Some(pending);
                                }
                            } else {
                                pending_shot = Some(pending);
                            }
                        }
                    }
                } else if baseline.is_none() {
                    baseline = Some(signature);
                    if delay_sec > 0 {
                        pending_shot = Some(PendingShot {
                            kind: PendingShotKind::Initial,
                            deadline: now + shot_delay,
                            deadline_logged: false,
                        });
                        log_event(
                            tx,
                            LogLevel::Info,
                            format!(
                                "监测已开始：先等待 {delay_sec} 秒，等待结束后将截取最新画面并立即发送首张截图"
                            ),
                        );
                    } else {
                        shot_index = 1;
                        if let Some(path) =
                            save_auto_shot(settings, &session_dir, &frame, 1, 0.0, true, "", tx)
                        {
                            saved_paths.push(path.clone());
                            last_saved_path = Some(path);
                            last_saved_sharpness = Some(frame_sharpness(&frame, region));
                            last_saved_at = Some(now);
                            saved_now = true;
                        }
                    }
                } else {
                    let base = baseline.as_ref().expect("baseline initialized");
                    ratio = base.change_ratio(&signature, DEFAULT_CHANGE_TOLERANCE);
                    let changed = ratio > 0.0 && ratio >= settings.change_threshold_pct;
                    let cooldown_ok = last_saved_at
                        .map(|t| t.elapsed() >= min_shot_interval)
                        .unwrap_or(true);

                    if cooldown_ok {
                        let added_complete = added_content_for_replace(
                            base,
                            &signature,
                            last_saved_path.is_some(),
                        );
                        if added_complete.is_some() || changed {
                            if delay_sec > 0 {
                                pending_shot = Some(PendingShot {
                                    kind: PendingShotKind::Change,
                                    deadline: now + shot_delay,
                                    deadline_logged: false,
                                });
                                let reason = match added_complete {
                                    Some(added_pct) => format!(
                                        "检测到画面内容有新增（更完整，新增 {:.2}%），先等待 {delay_sec} 秒；等待期间持续监测最新画面，等待结束后内容合适时立即用更完整结果替换并发送",
                                        added_pct
                                    ),
                                    None => format!(
                                        "检测到画面变化 {:.2}%，先等待 {delay_sec} 秒；等待期间持续监测最新画面，等待结束后画面内容合适时立即截取并发送",
                                        ratio
                                    ),
                                };
                                log_event(tx, LogLevel::Info, reason);
                            } else if let Some(added_pct) = added_complete {
                                let path = last_saved_path
                                    .clone()
                                    .expect("saved path exists for completeness update");
                                log_event(
                                    tx,
                                    LogLevel::Info,
                                    format!(
                                        "画面内容有新增（更完整，新增 {:.2}%），立即用更完整画面替换第 {shot_index} 张截图并发送更新结果",
                                        added_pct
                                    ),
                                );
                                if refresh_more_complete_shot(
                                    settings,
                                    &path,
                                    &frame,
                                    shot_index,
                                    added_pct,
                                    tx,
                                ) {
                                    baseline = Some(signature);
                                    last_saved_at = Some(now);
                                    last_saved_sharpness = Some(frame_sharpness(&frame, region));
                                    send_event(
                                        tx,
                                        SessionEvent::ShotUpdated {
                                            path,
                                            index: shot_index,
                                            diff_pct: ratio,
                                        },
                                    );
                                }
                            } else {
                                shot_index += 1;
                                if let Some(path) = save_auto_shot(
                                    settings,
                                    &session_dir,
                                    &frame,
                                    shot_index,
                                    ratio,
                                    false,
                                    "",
                                    tx,
                                ) {
                                    saved_paths.push(path.clone());
                                    baseline = Some(signature);
                                    last_saved_at = Some(now);
                                    last_saved_path = Some(path);
                                    last_saved_sharpness = Some(frame_sharpness(&frame, region));
                                    saved_now = true;
                                }
                            }
                        } else if let (Some(path), Some(old_sharpness)) =
                            (&last_saved_path, last_saved_sharpness)
                        {
                            let new_sharpness = frame_sharpness(&frame, region);
                            if is_significantly_sharper(old_sharpness, new_sharpness)
                                && refresh_sharper_shot(
                                    settings,
                                    path,
                                    &frame,
                                    shot_index,
                                    old_sharpness,
                                    new_sharpness,
                                    tx,
                                )
                            {
                                baseline = Some(signature);
                                last_saved_at = Some(now);
                                last_saved_sharpness = Some(new_sharpness);
                            }
                        }
                    }
                }

                if !saved_now {
                    send_event(
                        tx,
                        SessionEvent::Preview {
                            frame: Arc::new(frame),
                            diff_pct: Some(ratio),
                        },
                    );
                }
            }
            Err(err) => {
                fail_count += 1;
                let message = format!("{err:#}");
                let should_log = last_logged_error != message
                    || last_error_log_at
                        .map(|t| t.elapsed() >= Duration::from_secs(4))
                        .unwrap_or(true);
                if should_log {
                    log_event(tx, LogLevel::Error, format!("捕获失败：{message}"));
                    last_logged_error = message.clone();
                    last_error_log_at = Some(Instant::now());
                }
                if !had_success && fail_count >= 3 {
                    return RunOutcome {
                        saved_paths,
                        error: Some(format!("无法开始监测：{message}")),
                        reason: "目标不可用".into(),
                    };
                }
            }
        }

        if !wait_until(next_tick, stop) {
            break;
        }
    }

    let reason = if saved_paths.is_empty() {
        "已停止监测，本次没有检测到需要保存的画面变化".to_string()
    } else {
        format!("监测结束，共保存 {} 张截图", saved_paths.len())
    };
    if !saved_paths.is_empty() {
        log_event(tx, LogLevel::Success, reason.clone());
    } else {
        log_event(tx, LogLevel::Info, reason.clone());
    }
    RunOutcome {
        saved_paths,
        error: None,
        reason,
    }
}

fn resize_to(frame: RgbaImage, width: u32, height: u32) -> RgbaImage {
    if frame.width() == width && frame.height() == height {
        frame
    } else {
        image::imageops::resize(&frame, width, height, image::imageops::FilterType::Triangle)
    }
}

fn write_frame(stdin: &mut impl Write, frame: &RgbaImage) -> std::io::Result<()> {
    stdin.write_all(frame.as_raw())
}

fn read_child_stderr(child: Child) -> Result<(bool, String)> {
    let output = child.wait_with_output().context("等待 FFmpeg 退出失败")?;
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Ok((output.status.success(), stderr))
}

fn run_video(
    settings: &AppSettings,
    output_dir: &Path,
    tx: &Sender<SessionEvent>,
    stop: &AtomicBool,
    window_guard: &mut crate::capture::WindowCaptureGuard,
    target_label: &str,
) -> RunOutcome {
    let session_dir = unique_dir(output_dir, &format!("capture_{}", timestamp_compact()));
    if let Err(err) = fs::create_dir_all(&session_dir) {
        let message = format!("创建录制目录失败：{err}");
        log_event(tx, LogLevel::Error, message.clone());
        return RunOutcome {
            saved_paths: Vec::new(),
            error: Some(message),
            reason: "启动失败".into(),
        };
    }

    let ffmpeg = match resolve_ffmpeg(&settings.ffmpeg_path) {
        Ok(path) => path,
        Err(err) => {
            let message = format!("{err:#}");
            log_event(tx, LogLevel::Error, message.clone());
            return RunOutcome {
                saved_paths: Vec::new(),
                error: Some(message),
                reason: "缺少 FFmpeg".into(),
            };
        }
    };

    let _ = window_guard.ensure_capturable();
    let first_frame = match capture_source(&settings.source) {
        Ok(frame) => frame,
        Err(err) => {
            let message = format!("无法开始录制：{err:#}");
            log_event(tx, LogLevel::Error, message.clone());
            return RunOutcome {
                saved_paths: Vec::new(),
                error: Some(message),
                reason: "录制失败".into(),
            };
        }
    };
    let (width, height) = first_frame.dimensions();
    if width < 2 || height < 2 {
        let message = format!("画面尺寸过小（{width}×{height}），无法录制");
        log_event(tx, LogLevel::Error, message.clone());
        return RunOutcome {
            saved_paths: Vec::new(),
            error: Some(message),
            reason: "录制失败".into(),
        };
    }

    let video_path = unique_file(
        &session_dir,
        &format!("recording_{}", timestamp_compact()),
        settings.video_format.extension(),
    );
    let region_note_text = if settings.auto_capture {
        region_note(settings.change_image_region())
    } else {
        String::new()
    };
    log_event(
        tx,
        LogLevel::Info,
        format!(
            "录制{target_label} · {} · {} FPS · CRF {}{}",
            settings.video_format.label(),
            settings.video_fps,
            settings.video_crf,
            region_note_text
        ),
    );
    log_event(tx, LogLevel::Info, format!("FFmpeg：{}", ffmpeg.display()));

    let args_log = build_video_encode_args(
        settings.video_format,
        settings.video_fps,
        settings.video_crf,
        width,
        height,
        &video_path,
    );
    log::debug!("ffmpeg args: {}", args_log.join(" "));

    let mut encoder = match spawn_video_encoder(
        &ffmpeg,
        settings.video_format,
        settings.video_fps,
        settings.video_crf,
        width,
        height,
        &video_path,
    ) {
        Ok(child) => child,
        Err(err) => {
            let message = format!("启动 FFmpeg 失败：{err:#}");
            log_event(tx, LogLevel::Error, message.clone());
            return RunOutcome {
                saved_paths: Vec::new(),
                error: Some(message),
                reason: "启动编码器失败".into(),
            };
        }
    };
    let Some(mut stdin) = encoder.stdin.take() else {
        let _ = encoder.kill();
        let message = "无法打开 FFmpeg 输入管道".to_string();
        log_event(tx, LogLevel::Error, message.clone());
        return RunOutcome {
            saved_paths: Vec::new(),
            error: Some(message),
            reason: "启动编码器失败".into(),
        };
    };

    send_event(
        tx,
        SessionEvent::Started {
            mode: ExportMode::Video,
            session_dir: Some(session_dir.clone()),
            target_label: target_label.to_string(),
        },
    );

    let fps = settings.video_fps.max(1);
    let tick = Duration::from_secs_f64(1.0 / fps as f64);
    let started = Instant::now();
    let mut tick_index: u64 = 1;
    let mut frames_written: u64 = 0;
    let mut last_frame = first_frame;
    let mut write_error: Option<String> = None;

    if let Err(err) = write_frame(&mut stdin, &last_frame) {
        write_error = Some(format!("写入视频帧失败：{err}"));
    } else {
        frames_written += 1;
    }

    let region = settings.change_image_region();
    let delay_sec = auto_send_image_delay_sec(settings);
    let shot_delay = Duration::from_secs(u64::from(delay_sec));
    let mut baseline: Option<FrameSignature> = None;
    let mut last_auto_check = Instant::now();
    let mut last_saved_at: Option<Instant> = None;
    let mut last_saved_path: Option<PathBuf> = None;
    let mut last_saved_sharpness: Option<f32> = None;
    let mut last_preview_at: Option<Instant> = None;
    let mut last_progress_at = Instant::now();
    let mut shot_index = 0u32;
    let mut pending_shot: Option<PendingShot> = None;
    let mut saved_paths: Vec<PathBuf> = Vec::new();
    let mut last_ratio = 0.0f32;
    let mut last_logged_capture_error = String::new();
    let mut last_capture_log_at: Option<Instant> = None;
    let mut encoder_failed: Option<String> = None;

    if settings.auto_capture {
        baseline = Some(FrameSignature::from_image_region(&last_frame, region));
        if delay_sec > 0 {
            pending_shot = Some(PendingShot {
                kind: PendingShotKind::Initial,
                deadline: Instant::now() + shot_delay,
                deadline_logged: false,
            });
            log_event(
                tx,
                LogLevel::Info,
                format!(
                    "录制中已开启自动截图：先等待 {delay_sec} 秒，等待结束后将截取最新画面并立即发送首张截图"
                ),
            );
        } else {
            shot_index = 1;
            if let Some(path) = save_auto_shot(
                settings,
                &session_dir,
                &last_frame,
                1,
                0.0,
                true,
                "录制中",
                tx,
            ) {
                saved_paths.push(path.clone());
                last_saved_at = Some(Instant::now());
                last_saved_path = Some(path);
                last_saved_sharpness = Some(frame_sharpness(&last_frame, region));
            }
        }
    }

    send_event(
        tx,
        SessionEvent::Preview {
            frame: Arc::new(last_frame.clone()),
            diff_pct: None,
        },
    );

    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if write_error.is_some() {
            break;
        }

        if let Ok(Some(_status)) = encoder.try_wait() {
            encoder_failed = Some("FFmpeg 编码器提前退出".to_string());
            break;
        }

        let deadline = started + tick.mul_f64(tick_index as f64);
        if !wait_until(deadline, stop) {
            break;
        }

        log_guard_action(
            window_guard
                .ensure_capturable()
                .unwrap_or(WindowCaptureAction::None),
            tx,
            "录制",
        );

        match capture_source(&settings.source) {
            Ok(frame) => {
                last_frame = resize_to(frame, width, height);
            }
            Err(err) => {
                let message = format!("{err:#}");
                let should_log = last_logged_capture_error != message
                    || last_capture_log_at
                        .map(|t| t.elapsed() >= Duration::from_secs(4))
                        .unwrap_or(true);
                if should_log {
                    log_event(
                        tx,
                        LogLevel::Warn,
                        format!("录制过程中捕获失败，暂时沿用上一帧：{message}"),
                    );
                    last_logged_capture_error = message;
                    last_capture_log_at = Some(Instant::now());
                }
            }
        }

        if let Err(err) = write_frame(&mut stdin, &last_frame) {
            if err.kind() == ErrorKind::BrokenPipe {
                encoder_failed = Some("FFmpeg 编码器已关闭输入管道".to_string());
            } else {
                write_error = Some(format!("写入视频帧失败：{err}"));
            }
            break;
        }
        frames_written += 1;
        tick_index += 1;

        let elapsed_ticks = (started.elapsed().as_secs_f64() * fps as f64).floor() as u64;
        let max_catch_up = fps as u64 * 2;
        let mut caught_up = 0u64;
        while tick_index < elapsed_ticks && caught_up < max_catch_up {
            if let Err(err) = write_frame(&mut stdin, &last_frame) {
                if err.kind() == ErrorKind::BrokenPipe {
                    encoder_failed = Some("FFmpeg 编码器已关闭输入管道".to_string());
                } else {
                    write_error = Some(format!("写入视频帧失败：{err}"));
                }
                break;
            }
            frames_written += 1;
            tick_index += 1;
            caught_up += 1;
        }
        if write_error.is_some() || encoder_failed.is_some() {
            break;
        }

        if settings.auto_capture
            && last_auto_check.elapsed() >= Duration::from_millis(settings.check_interval_ms)
        {
            last_auto_check = Instant::now();
            let now = Instant::now();
            let signature = FrameSignature::from_image_region(&last_frame, region);
            let mut ratio = baseline
                .as_ref()
                .map(|base| base.change_ratio(&signature, DEFAULT_CHANGE_TOLERANCE))
                .unwrap_or(0.0);
            last_ratio = ratio;

            if let Some(mut pending) = pending_shot.take() {
                match pending.kind {
                    PendingShotKind::Initial => {
                        if now >= pending.deadline {
                            shot_index = 1;
                            log_event(
                                tx,
                                LogLevel::Info,
                                format!(
                                    "已等待 {delay_sec} 秒，正在截取最新画面并立即发送第 1 张截图"
                                ),
                            );
                            if let Some(path) = save_auto_shot(
                                settings,
                                &session_dir,
                                &last_frame,
                                1,
                                0.0,
                                true,
                                "录制中",
                                tx,
                            ) {
                                saved_paths.push(path.clone());
                                baseline = Some(signature);
                                last_saved_at = Some(now);
                                last_saved_path = Some(path);
                                last_saved_sharpness = Some(frame_sharpness(&last_frame, region));
                            } else {
                                baseline = Some(signature);
                                pending_shot = Some(pending);
                            }
                        } else {
                            baseline = Some(signature);
                            pending_shot = Some(pending);
                        }
                    }
                    PendingShotKind::Change => {
                        ratio = baseline
                            .as_ref()
                            .map(|base| base.change_ratio(&signature, DEFAULT_CHANGE_TOLERANCE))
                            .unwrap_or(0.0);
                        last_ratio = ratio;
                        let added_complete = baseline.as_ref().and_then(|base| {
                            added_content_for_replace(
                                base,
                                &signature,
                                last_saved_path.is_some(),
                            )
                        });
                        let suitable = ratio > 0.0 && ratio >= settings.change_threshold_pct;
                        let deadline_reached = now >= pending.deadline;
                        if deadline_reached
                            && added_complete.is_none()
                            && !suitable
                            && !pending.deadline_logged
                        {
                            log_event(
                                tx,
                                LogLevel::Info,
                                format!(
                                    "已等待 {delay_sec} 秒，当前画面尚未达到变化阈值（变化 {:.2}%）；将继续监测，出现合适画面后立即截取并发送",
                                    ratio
                                ),
                            );
                            pending.deadline_logged = true;
                        }
                        if deadline_reached && added_complete.is_some() {
                            let added_pct = added_complete.expect("checked above");
                            let path = last_saved_path
                                .clone()
                                .expect("saved path exists for completeness update");
                            log_event(
                                tx,
                                LogLevel::Info,
                                format!(
                                    "已等待 {delay_sec} 秒，画面内容有新增（更完整，新增 {:.2}%），立即用更完整画面替换第 {shot_index} 张截图并发送更新结果",
                                    added_pct
                                ),
                            );
                            if refresh_more_complete_shot(
                                settings,
                                &path,
                                &last_frame,
                                shot_index,
                                added_pct,
                                tx,
                            ) {
                                baseline = Some(signature);
                                last_saved_at = Some(now);
                                last_saved_sharpness = Some(frame_sharpness(&last_frame, region));
                                send_event(
                                    tx,
                                    SessionEvent::ShotUpdated {
                                        path,
                                        index: shot_index,
                                        diff_pct: ratio,
                                    },
                                );
                            } else {
                                pending_shot = Some(pending);
                            }
                        } else if deadline_reached && suitable {
                            shot_index += 1;
                            log_event(
                                tx,
                                LogLevel::Info,
                                format!(
                                    "已等待 {delay_sec} 秒且画面内容合适（变化 {:.2}%），立即截取并发送第 {shot_index} 张截图",
                                    ratio
                                ),
                            );
                            if let Some(path) = save_auto_shot(
                                settings,
                                &session_dir,
                                &last_frame,
                                shot_index,
                                ratio,
                                false,
                                "录制中",
                                tx,
                            ) {
                                saved_paths.push(path.clone());
                                baseline = Some(signature);
                                last_saved_at = Some(now);
                                last_saved_path = Some(path);
                                last_saved_sharpness = Some(frame_sharpness(&last_frame, region));
                            } else {
                                pending_shot = Some(pending);
                            }
                        } else {
                            pending_shot = Some(pending);
                        }
                    }
                }
            } else {
                let cooldown_ok = last_saved_at
                    .map(|t| t.elapsed() >= Duration::from_millis(settings.min_shot_interval_ms))
                    .unwrap_or(true);
                let changed =
                    ratio > 0.0 && ratio >= settings.change_threshold_pct && baseline.is_some();
                if cooldown_ok {
                    let added_complete = baseline.as_ref().and_then(|base| {
                        added_content_for_replace(
                            base,
                            &signature,
                            last_saved_path.is_some(),
                        )
                    });
                    if added_complete.is_some() || changed {
                        if delay_sec > 0 {
                            pending_shot = Some(PendingShot {
                                kind: PendingShotKind::Change,
                                deadline: now + shot_delay,
                                deadline_logged: false,
                            });
                            let reason = match added_complete {
                                Some(added_pct) => format!(
                                    "检测到画面内容有新增（更完整，新增 {:.2}%），先等待 {delay_sec} 秒；等待期间持续监测最新画面，等待结束后内容合适时立即用更完整结果替换并发送",
                                    added_pct
                                ),
                                None => format!(
                                    "检测到画面变化 {:.2}%，先等待 {delay_sec} 秒；等待期间持续监测最新画面，等待结束后画面内容合适时立即截取并发送",
                                    ratio
                                ),
                            };
                            log_event(tx, LogLevel::Info, reason);
                        } else if let Some(added_pct) = added_complete {
                            let path = last_saved_path
                                .clone()
                                .expect("saved path exists for completeness update");
                            log_event(
                                tx,
                                LogLevel::Info,
                                format!(
                                    "画面内容有新增（更完整，新增 {:.2}%），立即用更完整画面替换第 {shot_index} 张截图并发送更新结果",
                                    added_pct
                                ),
                            );
                            if refresh_more_complete_shot(
                                settings,
                                &path,
                                &last_frame,
                                shot_index,
                                added_pct,
                                tx,
                            ) {
                                baseline = Some(signature);
                                last_saved_at = Some(now);
                                last_saved_sharpness = Some(frame_sharpness(&last_frame, region));
                                send_event(
                                    tx,
                                    SessionEvent::ShotUpdated {
                                        path,
                                        index: shot_index,
                                        diff_pct: ratio,
                                    },
                                );
                            }
                        } else {
                            shot_index += 1;
                            if let Some(path) = save_auto_shot(
                                settings,
                                &session_dir,
                                &last_frame,
                                shot_index,
                                ratio,
                                false,
                                "录制中",
                                tx,
                            ) {
                                saved_paths.push(path.clone());
                                baseline = Some(signature);
                                last_saved_at = Some(now);
                                last_saved_path = Some(path);
                                last_saved_sharpness = Some(frame_sharpness(&last_frame, region));
                            }
                        }
                    } else if let (Some(path), Some(old_sharpness)) =
                        (&last_saved_path, last_saved_sharpness)
                    {
                        let new_sharpness = frame_sharpness(&last_frame, region);
                        if is_significantly_sharper(old_sharpness, new_sharpness)
                            && refresh_sharper_shot(
                                settings,
                                path,
                                &last_frame,
                                shot_index,
                                old_sharpness,
                                new_sharpness,
                                tx,
                            )
                        {
                            baseline = Some(signature);
                            last_saved_at = Some(now);
                            last_saved_sharpness = Some(new_sharpness);
                        }
                    }
                }
            }
        }

        if last_preview_at
            .map(|t| t.elapsed() >= Duration::from_millis(250))
            .unwrap_or(true)
        {
            last_preview_at = Some(Instant::now());
            send_event(
                tx,
                SessionEvent::Preview {
                    frame: Arc::new(last_frame.clone()),
                    diff_pct: settings.auto_capture.then_some(last_ratio),
                },
            );
        }

        if last_progress_at.elapsed() >= Duration::from_secs(1) {
            last_progress_at = Instant::now();
            send_event(
                tx,
                SessionEvent::VideoProgress {
                    frames: frames_written,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                },
            );
        }
    }

    drop(stdin);
    log_event(tx, LogLevel::Info, "正在完成视频封装…");
    let (succeeded, stderr) = match read_child_stderr(encoder) {
        Ok(result) => result,
        Err(err) => (false, format!("{err:#}")),
    };
    let elapsed_ms = started.elapsed().as_millis() as u64;

    if let Some(message) = write_error {
        log_event(tx, LogLevel::Error, message.clone());
        return RunOutcome {
            saved_paths,
            error: Some(message),
            reason: "写入视频失败".into(),
        };
    }

    if !succeeded || encoder_failed.is_some() {
        let detail = if !stderr.is_empty() {
            stderr
        } else {
            encoder_failed.unwrap_or_else(|| "FFmpeg 返回失败状态".to_string())
        };
        let message = format!("视频编码失败：{detail}");
        log_event(tx, LogLevel::Error, message.clone());
        return RunOutcome {
            saved_paths,
            error: Some(message),
            reason: "编码失败".into(),
        };
    }

    let size = fs::metadata(&video_path).map(|m| m.len()).unwrap_or(0);
    if size == 0 {
        let message = "视频编码结束，但输出文件为空".to_string();
        log_event(tx, LogLevel::Error, message.clone());
        return RunOutcome {
            saved_paths,
            error: Some(message),
            reason: "编码失败".into(),
        };
    }

    log_event(
        tx,
        LogLevel::Success,
        format!("视频已保存：{}", video_path.display()),
    );
    send_event(
        tx,
        SessionEvent::VideoSaved {
            path: video_path.clone(),
            frames: frames_written,
            elapsed_ms,
        },
    );
    saved_paths.push(video_path);

    let reason = if settings.auto_capture {
        format!(
            "录制结束，共 {} 帧，期间自动保存 {} 张变化截图",
            frames_written,
            saved_paths.len().saturating_sub(1)
        )
    } else {
        format!("录制结束，共 {frames_written} 帧")
    };
    log_event(tx, LogLevel::Success, reason.clone());
    RunOutcome {
        saved_paths,
        error: None,
        reason,
    }
}

fn wait_until(deadline: Instant, stop: &AtomicBool) -> bool {
    loop {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        let remaining = deadline - now;
        thread::sleep(remaining.min(Duration::from_millis(40)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_labels_are_human_readable() {
        let label = source_label(&SourceConfig::Window {
            id: 7,
            title: "文档".into(),
        });
        assert_eq!(label, "窗口「文档」");
        let label = source_label(&SourceConfig::Region {
            monitor_id: 1,
            x: 10,
            y: 20,
            width: 640,
            height: 480,
        });
        assert!(label.contains("640×480"));
    }

    #[test]
    fn send_delay_applies_only_to_enabled_supported_targets() {
        use crate::config::SendTargetConfig;

        let mut settings = AppSettings::default();
        settings.send_delay_wechat_sec = 4;
        settings.send_delay_qq_sec = 5;
        settings.send_delay_feishu_sec = 6;
        assert_eq!(auto_send_image_delay_sec(&settings), 0);

        settings.send_enabled = true;
        assert_eq!(auto_send_image_delay_sec(&settings), 0);

        let target = |app_kind: AppKind| SendTargetConfig {
            hwnd: 1,
            title: "飞书".into(),
            app_name: "Feishu.exe".into(),
            app_kind,
        };
        settings.send_target = Some(target(AppKind::Feishu));
        assert_eq!(auto_send_image_delay_sec(&settings), 6);

        settings.send_target = Some(target(AppKind::QQ));
        assert_eq!(auto_send_image_delay_sec(&settings), 5);

        settings.send_target = Some(target(AppKind::WeChat));
        assert_eq!(auto_send_image_delay_sec(&settings), 4);

        settings.send_target = Some(target(AppKind::Other));
        assert_eq!(auto_send_image_delay_sec(&settings), 6);

        settings.send_enabled = false;
        assert_eq!(auto_send_image_delay_sec(&settings), 0);

        settings.send_enabled = true;
        settings.send_delay_feishu_sec = 999;
        assert_eq!(auto_send_image_delay_sec(&settings), 120);
    }

    #[test]
    fn wait_until_returns_immediately_when_stopped() {
        let stop = AtomicBool::new(true);
        let started = Instant::now();
        assert!(!wait_until(started + Duration::from_secs(5), &stop));
        assert!(started.elapsed() < Duration::from_millis(100));
    }

    #[test]
    fn unsupported_source_finishes_with_error_not_panic() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut settings = AppSettings::default();
        settings.source = SourceConfig::Region {
            monitor_id: 1,
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        };
        settings.auto_capture = false;
        let output_dir =
            std::env::temp_dir().join(format!("vsa_unsupported_{}", std::process::id()));
        settings.output_dir = output_dir.to_string_lossy().into_owned();
        run_session(settings, tx, Arc::new(AtomicBool::new(false)));
        let mut saw_finished_error = false;
        while let Ok(event) = rx.try_recv() {
            if let SessionEvent::Finished { error, .. } = event {
                assert!(error.is_some());
                saw_finished_error = true;
            }
        }
        assert!(saw_finished_error);
        let _ = fs::remove_dir_all(&output_dir);
    }

    #[test]
    #[ignore = "captures the primary display; run manually with -- --ignored"]
    fn real_desktop_capture_single_image_and_auto_monitor() {
        let settings = AppSettings::default();
        let monitors = crate::capture::list_monitors().unwrap();
        let primary = monitors.iter().find(|m| m.is_primary).unwrap();
        let mut settings = settings;
        settings.source = SourceConfig::Monitor {
            id: primary.id,
            name: primary.name.clone(),
        };
        settings.output_dir = std::env::temp_dir()
            .join(format!("vsa_real_test_{}", std::process::id()))
            .to_string_lossy()
            .into_owned();
        let _ = fs::remove_dir_all(&settings.output_dir);
        let (tx, rx) = std::sync::mpsc::channel();
        run_session(settings.clone(), tx, Arc::new(AtomicBool::new(false)));
        let events: Vec<_> = rx.try_iter().collect();
        let image = events.iter().find_map(|e| match e {
            SessionEvent::ShotSaved { path, .. } => Some(path.clone()),
            _ => None,
        });
        let path = image.expect("a screenshot should be saved");
        assert!(path.is_file() && fs::metadata(&path).unwrap().len() > 1000);
        let _ = fs::remove_dir_all(&settings.output_dir);
    }

    #[test]
    #[ignore = "records the primary display for ~1.5s with FFmpeg; run manually with -- --ignored"]
    fn real_desktop_record_video() {
        let monitors = crate::capture::list_monitors().unwrap();
        let primary = monitors.iter().find(|m| m.is_primary).unwrap();
        let mut settings = AppSettings::default();
        settings.source = SourceConfig::Monitor {
            id: primary.id,
            name: primary.name.clone(),
        };
        settings.export_mode = ExportMode::Video;
        settings.video_fps = 10;
        settings.video_format = crate::config::VideoFormatKind::Mp4H264;
        settings.output_dir = std::env::temp_dir()
            .join(format!("vsa_real_video_{}", std::process::id()))
            .to_string_lossy()
            .into_owned();
        let _ = fs::remove_dir_all(&settings.output_dir);
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1600));
            stop2.store(true, Ordering::Relaxed);
        });
        let (tx, rx) = std::sync::mpsc::channel();
        run_session(settings.clone(), tx, stop);
        handle.join().unwrap();
        let events: Vec<_> = rx.try_iter().collect();
        let video = events.iter().find_map(|e| match e {
            SessionEvent::VideoSaved { path, frames, .. } => Some((path.clone(), *frames)),
            _ => None,
        });
        let (path, frames) = video.expect("video should be saved");
        assert!(frames >= 5, "only {frames} frames");
        assert!(path.is_file() && fs::metadata(&path).unwrap().len() > 1000);
        let _ = fs::remove_dir_all(&settings.output_dir);
    }

    #[test]
    fn pdf_merge_setting_generates_pdf_for_session_images() {
        let output_dir = std::env::temp_dir().join(format!(
            "vsa_session_pdf_test_{}_{}",
            std::process::id(),
            timestamp_compact()
        ));
        let session_dir = output_dir.join("monitor_test");
        fs::create_dir_all(&session_dir).unwrap();
        let first = session_dir.join("shot_001.png");
        let second = session_dir.join("shot_002.png");
        image::RgbaImage::from_pixel(64, 48, image::Rgba([200, 40, 40, 255]))
            .save(&first)
            .unwrap();
        image::RgbaImage::from_pixel(80, 60, image::Rgba([40, 120, 200, 255]))
            .save(&second)
            .unwrap();
        let mut settings = AppSettings::default();
        settings.merge_pdf = true;
        let mut outcome = RunOutcome {
            saved_paths: vec![first.clone(), second.clone()],
            error: None,
            reason: String::new(),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        merge_pdf_if_enabled(&settings, &output_dir, &mut outcome, &tx);
        assert_eq!(outcome.saved_paths.len(), 3);
        let pdf_path = outcome.saved_paths.last().unwrap().clone();
        assert_eq!(pdf_path.file_name().unwrap(), "snapshots.pdf");
        let bytes = fs::read(&pdf_path).unwrap();
        assert!(bytes.starts_with(b"%PDF-1.4"));
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("/Count 2"));
        let messages: Vec<String> = rx
            .try_iter()
            .filter_map(|event| match event {
                SessionEvent::Log { message, .. } => Some(message),
                _ => None,
            })
            .collect();
        assert!(messages.iter().any(|line| line.contains("整合为 PDF")));
        let _ = fs::remove_dir_all(&output_dir);
    }
}
