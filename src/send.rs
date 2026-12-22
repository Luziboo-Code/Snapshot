use crate::config::{AppKind, SendTargetConfig, SourceConfig};
use crate::diff::{DEFAULT_CHANGE_TOLERANCE, FrameSignature, ImageRegion};
use crate::{uia, winutil};
use anyhow::{Context, Result, bail};
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

const INPUT_PASTE_VISIBLE_PCT: f32 = 0.25;
const INPUT_SEND_CLEARED_PCT: f32 = 0.25;

#[derive(Clone, Debug)]
pub struct SendJob {
    pub path: PathBuf,
    pub target: SendTargetConfig,
    pub dialog: String,
    pub delay_ms: u64,
}

#[derive(Clone, Debug)]
pub struct SendOutcome {
    pub path: PathBuf,
    pub ok: bool,
    pub message: String,
}

fn pause(ms: u64) {
    thread::sleep(Duration::from_millis(ms));
}

fn check_foreground(kind: AppKind, hwnd: isize) -> Result<()> {
    if !winutil::foreground_matches(hwnd) {
        bail!(
            "目标 {} 窗口失去前台焦点，已取消发送以避免按键误发到其他窗口",
            kind.label()
        );
    }
    Ok(())
}

fn click_message_input(hwnd: isize, kind: AppKind, prefer_uia: bool) -> Result<()> {
    if prefer_uia && let Some((x, y)) = uia::message_input_point(hwnd) {
        winutil::click_screen_point(x, y).context("点击消息输入框失败")?;
    } else {
        let (fraction_x, fraction_y) = match kind {
            AppKind::WeChat => (0.67, 0.81),
            AppKind::QQ => (0.62, 0.79),
            AppKind::Feishu => (0.68, 0.80),
            AppKind::Other => (0.65, 0.80),
        };
        winutil::click_window_fraction(hwnd, fraction_x, fraction_y)
            .context("点击消息输入框失败")?;
    }
    pause(280);
    Ok(())
}

fn capture_input_signature(hwnd: isize, window_title: &str) -> Option<FrameSignature> {
    let id = u32::try_from(hwnd).ok()?;
    if id == 0 {
        return None;
    }
    let source = SourceConfig::Window {
        id,
        title: window_title.to_string(),
    };
    let frame = crate::capture::capture_source(&source).ok()?;
    let (width, height) = (frame.width(), frame.height());
    if width < 80 || height < 80 {
        return None;
    }
    let x = width * 34 / 100;
    let y = height * 60 / 100;
    let right_margin = width * 3 / 100;
    let bottom_margin = height * 5 / 100;
    let region_width = width.saturating_sub(x + right_margin).max(1);
    let region_height = height.saturating_sub(y + bottom_margin).max(1);
    Some(FrameSignature::from_image_region(
        &frame,
        Some(ImageRegion {
            x,
            y,
            width: region_width,
            height: region_height,
        }),
    ))
}

pub fn send_file(job: &SendJob) -> SendOutcome {
    let previous_foreground = winutil::foreground_hwnd();
    let result = send_file_inner(job);
    restore_previous_foreground(previous_foreground, job.target.hwnd as isize);
    match result {
        Ok(message) => SendOutcome {
            path: job.path.clone(),
            ok: true,
            message,
        },
        Err(err) => SendOutcome {
            path: job.path.clone(),
            ok: false,
            message: format!("{err:#}"),
        },
    }
}

fn restore_previous_foreground(previous: isize, target: isize) {
    if previous == 0 || previous == target || !winutil::is_window(previous) {
        return;
    }
    if winutil::foreground_hwnd() == previous {
        return;
    }
    if let Err(err) = winutil::activate_window(previous) {
        log::warn!("恢复发送前的活动窗口失败：{err:#}");
        return;
    }
    thread::sleep(Duration::from_millis(100));
}

fn send_file_inner(job: &SendJob) -> Result<String> {
    if !job.path.is_file() {
        bail!("要发送的文件不存在：{}", job.path.display());
    }
    let hwnd = job.target.hwnd as isize;
    if !winutil::is_window(hwnd) {
        bail!("发送目标窗口已关闭，请重新选择");
    }
    if winutil::window_pid(hwnd) == std::process::id() {
        bail!("不能把截图发送给本应用自身");
    }
    let window_title = {
        let title = winutil::window_title(hwnd);
        if title.trim().is_empty() {
            job.target.title.clone()
        } else {
            title
        }
    };
    let kind = match job.target.app_kind {
        AppKind::Other => AppKind::from_window_names(&job.target.app_name, &window_title),
        other => other,
    };
    let is_qq = matches!(kind, AppKind::QQ);
    let delay = job.delay_ms.clamp(200, 3000);

    winutil::activate_window(hwnd).context("切换发送目标窗口失败")?;
    pause(if is_qq {
        delay.max(350)
    } else {
        delay / 2 + 140
    });
    check_foreground(kind, hwnd)?;

    let dialog = job.dialog.trim();
    if !dialog.is_empty() {
        winutil::set_clipboard_text(dialog).context("写入搜索文本到剪贴板失败")?;
        pause(100);
        check_foreground(kind, hwnd)?;
        if matches!(kind, AppKind::Feishu) {
            winutil::send_ctrl_k()?;
        } else {
            winutil::send_ctrl_f()?;
        }
        pause(if is_qq {
            delay.max(600)
        } else {
            (delay + 150).max(650)
        });
        check_foreground(kind, hwnd)?;
        winutil::send_ctrl_a()?;
        winutil::send_ctrl_v()?;
        pause(if is_qq {
            delay.max(650)
        } else {
            (delay + 200).max(700)
        });
        check_foreground(kind, hwnd)?;
        winutil::send_enter()?;
        pause(if is_qq {
            (delay + 500).max(1100)
        } else {
            (delay + 600).max(1100)
        });
        check_foreground(kind, hwnd)?;
    } else {
        pause(delay / 2);
        check_foreground(kind, hwnd)?;
    }

    click_message_input(hwnd, kind, true)?;
    check_foreground(kind, hwnd)?;
    let verify_input = matches!(kind, AppKind::WeChat | AppKind::Feishu | AppKind::QQ);
    let baseline = if verify_input {
        capture_input_signature(hwnd, &window_title)
    } else {
        None
    };

    let is_image = winutil::is_image_path(&job.path);
    if is_image {
        let image = image::open(&job.path)
            .with_context(|| format!("读取截图失败: {}", job.path.display()))?
            .to_rgba8();
        winutil::set_clipboard_image(&image).context("复制截图到剪贴板失败")?;
    } else {
        winutil::set_clipboard_files(&[job.path.clone()]).context("复制文件到剪贴板失败")?;
    }
    pause(150);
    check_foreground(kind, hwnd)?;

    let paste_wait = if is_image {
        if is_qq {
            (delay + 500).max(1100)
        } else {
            (delay + 500).max(950)
        }
    } else if is_qq {
        (delay + 1000).max(1800)
    } else {
        (delay + 900).max(1500)
    };

    let mut paste_verified: Option<FrameSignature> = None;
    let mut paste_confirmed = false;
    for attempt in 1..=2 {
        check_foreground(kind, hwnd)?;
        winutil::send_ctrl_v().context("粘贴到目标窗口失败")?;
        pause(paste_wait);
        check_foreground(kind, hwnd)?;
        let mut captured = if baseline.is_some() {
            capture_input_signature(hwnd, &window_title)
        } else {
            None
        };
        let mut change = baseline
            .as_ref()
            .zip(captured.as_ref())
            .map(|(base, after)| base.change_ratio(after, DEFAULT_CHANGE_TOLERANCE));
        if let Some(pct) = change
            && pct < INPUT_PASTE_VISIBLE_PCT
        {
            pause(350);
            captured = capture_input_signature(hwnd, &window_title);
            change = baseline
                .as_ref()
                .zip(captured.as_ref())
                .map(|(base, after)| base.change_ratio(after, DEFAULT_CHANGE_TOLERANCE));
        }
        match change {
            Some(pct) if pct < INPUT_PASTE_VISIBLE_PCT => {
                if attempt >= 2 {
                    bail!(
                        "粘贴后未检测到聊天输入框出现内容，可能未成功粘贴到 {} 输入框；已取消发送",
                        kind.label()
                    );
                }
                let _ = winutil::send_ctrl_a();
                pause(60);
                winutil::send_backspace();
                pause(140);
                click_message_input(hwnd, kind, false)?;
                check_foreground(kind, hwnd)?;
            }
            _ => {
                paste_verified = captured;
                paste_confirmed = true;
                break;
            }
        }
    }
    if !paste_confirmed {
        bail!("无法确认内容已粘贴到 {} 输入框，已取消发送", kind.label());
    }

    check_foreground(kind, hwnd)?;
    winutil::send_enter().context("按回车发送失败")?;
    if is_qq {
        pause(450);
        if winutil::foreground_matches(hwnd) {
            check_foreground(kind, hwnd)?;
            winutil::send_enter().context("按回车确认 QQ 发送失败")?;
            pause(320);
        }
    } else {
        pause(620);
    }

    if winutil::foreground_matches(hwnd)
        && let Some(post_paste) = paste_verified.as_ref()
        && let Some(after_send) = capture_input_signature(hwnd, &window_title)
    {
        let mut pct = post_paste.change_ratio(&after_send, DEFAULT_CHANGE_TOLERANCE);
        if pct < INPUT_SEND_CLEARED_PCT {
            pause(320);
            if let Some(after_wait) = capture_input_signature(hwnd, &window_title) {
                pct = post_paste.change_ratio(&after_wait, DEFAULT_CHANGE_TOLERANCE);
                if pct < INPUT_SEND_CLEARED_PCT {
                    check_foreground(kind, hwnd)?;
                    winutil::send_enter().context("再次按回车发送失败")?;
                    pause(if is_qq { 520 } else { 480 });
                    if let Some(after_retry) = capture_input_signature(hwnd, &window_title) {
                        let retry_pct =
                            post_paste.change_ratio(&after_retry, DEFAULT_CHANGE_TOLERANCE);
                        if retry_pct < INPUT_SEND_CLEARED_PCT {
                            bail!(
                                "按回车后聊天输入框内容仍未清空，{} 可能未成功发送；请检查会话窗口后重试",
                                kind.label()
                            );
                        }
                    }
                }
            }
        }
    } else if !winutil::foreground_matches(hwnd) {
        bail!(
            "发送过程中 {} 窗口失去前台焦点，可能未成功发送；请重新发送",
            kind.label()
        );
    }

    let target_name = if window_title.trim().is_empty() {
        format!("{} 窗口", kind.label())
    } else {
        format!("「{}」", window_title.trim())
    };
    let into = if dialog.is_empty() {
        String::new()
    } else {
        format!("，会话「{dialog}」")
    };
    let what = if is_image { "截图" } else { "文件" };
    Ok(format!("已向 {}{} 发送{what}", target_name, into))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::winutil::is_image_path;

    #[test]
    fn image_extension_detection() {
        assert!(is_image_path(std::path::Path::new("a.png")));
        assert!(is_image_path(std::path::Path::new("A.JPEG")));
        assert!(is_image_path(std::path::Path::new("a.webp")));
        assert!(!is_image_path(std::path::Path::new("a.mp4")));
        assert!(!is_image_path(std::path::Path::new("a.gif")));
    }

    #[test]
    fn missing_file_is_reported_without_side_effects() {
        let job = SendJob {
            path: std::env::temp_dir().join("vsa_definitely_missing_file_12345.png"),
            target: SendTargetConfig {
                hwnd: 0,
                title: "不存在".into(),
                app_name: "Weixin.exe".into(),
                app_kind: AppKind::WeChat,
            },
            dialog: "文件传输助手".into(),
            delay_ms: 600,
        };
        let outcome = send_file(&job);
        assert!(!outcome.ok);
        assert!(outcome.message.contains("不存在"));
    }

    #[test]
    fn invalid_target_is_rejected_without_touching_clipboard() {
        let path = std::env::temp_dir().join(format!("vsa_send_test_{}.png", std::process::id()));
        let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([10, 20, 30, 255]));
        img.save(&path).unwrap();
        let job = SendJob {
            path: path.clone(),
            target: SendTargetConfig {
                hwnd: 0,
                title: "已关闭".into(),
                app_name: "Weixin.exe".into(),
                app_kind: AppKind::WeChat,
            },
            dialog: "文件传输助手".into(),
            delay_ms: 600,
        };
        let outcome = send_file(&job);
        assert!(!outcome.ok);
        assert!(outcome.message.contains("已关闭"));
        let _ = std::fs::remove_file(&path);
    }
}
