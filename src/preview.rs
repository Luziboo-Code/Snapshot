use crate::events::UiEvent;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::sync::{Arc, atomic::AtomicBool};
use std::thread;
use std::time::{Duration, Instant};
use video_shot_assistant::{
    SourceConfig,
    capture::capture_source,
    diff::{DEFAULT_CHANGE_TOLERANCE, FrameSignature, ImageRegion},
};

pub fn spawn_preview(
    source: SourceConfig,
    region: Option<ImageRegion>,
    generation: u64,
    tx: Sender<UiEvent>,
    stop: Arc<AtomicBool>,
) {
    thread::spawn(move || {
        let mut last_error = String::new();
        let mut previous_signature: Option<FrameSignature> = None;
        loop {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let tick = Instant::now();
            match capture_source(&source) {
                Ok(frame) => {
                    last_error.clear();
                    let signature = FrameSignature::from_image_region(&frame, region);
                    let diff_pct = previous_signature
                        .as_ref()
                        .map(|base| base.change_ratio(&signature, DEFAULT_CHANGE_TOLERANCE));
                    previous_signature = Some(signature);
                    if tx
                        .send(UiEvent::Preview {
                            generation,
                            frame: Arc::new(frame),
                            diff_pct,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                Err(err) => {
                    let message = format!("{err:#}");
                    if message != last_error {
                        last_error = message.clone();
                        if tx
                            .send(UiEvent::PreviewError {
                                generation,
                                message,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                }
            }
            let period = if last_error.is_empty() {
                Duration::from_millis(700)
            } else {
                Duration::from_millis(1100)
            };
            let deadline = tick + period;
            while Instant::now() < deadline {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                thread::sleep(Duration::from_millis(40));
            }
        }
    });
}

pub fn spawn_window_refresh(tx: Sender<UiEvent>) {
    thread::spawn(
        move || match video_shot_assistant::capture::list_windows() {
            Ok(windows) => {
                let _ = tx.send(UiEvent::Windows(windows));
            }
            Err(err) => {
                let _ = tx.send(UiEvent::Notice {
                    level: video_shot_assistant::LogLevel::Warn,
                    message: format!("刷新窗口列表失败：{err:#}"),
                });
            }
        },
    );
}

pub fn spawn_chat_targets(hwnd: i64, tx: Sender<UiEvent>) {
    thread::spawn(move || {
        let result = video_shot_assistant::uia::list_chat_targets(hwnd as isize)
            .map_err(|err| format!("{err:#}"));
        let _ = tx.send(UiEvent::ChatTargets { hwnd, result });
    });
}

pub fn spawn_monitor_refresh(tx: Sender<UiEvent>) {
    thread::spawn(
        move || match video_shot_assistant::capture::list_monitors() {
            Ok(monitors) => {
                let _ = tx.send(UiEvent::Monitors(monitors));
            }
            Err(err) => {
                let _ = tx.send(UiEvent::Notice {
                    level: video_shot_assistant::LogLevel::Error,
                    message: format!("读取显示器列表失败：{err:#}"),
                });
            }
        },
    );
}
