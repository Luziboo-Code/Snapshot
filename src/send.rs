use crate::config::{AppKind, SendTargetConfig};
use crate::winutil;
use anyhow::{Context, Result, bail};
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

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

fn check_qq_foreground(is_qq: bool, hwnd: isize) -> Result<()> {
    if is_qq && !winutil::foreground_matches(hwnd) {
        bail!("目标 QQ 窗口失去前台焦点，已取消发送以避免把按键发送到其他窗口");
    }
    Ok(())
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
    pause(if is_qq { delay.max(350) } else { delay / 2 });
    check_qq_foreground(is_qq, hwnd)?;

    let dialog = job.dialog.trim();
    if !dialog.is_empty() {
        winutil::set_clipboard_text(dialog).context("写入搜索文本到剪贴板失败")?;
        pause(90);
        check_qq_foreground(is_qq, hwnd)?;
        if matches!(kind, AppKind::Feishu) {
            winutil::send_ctrl_k()?;
        } else {
            winutil::send_ctrl_f()?;
        }
        pause(if is_qq { delay.max(600) } else { delay / 2 });
        check_qq_foreground(is_qq, hwnd)?;
        winutil::send_ctrl_a()?;
        winutil::send_ctrl_v()?;
        pause(if is_qq { delay.max(650) } else { delay / 2 });
        check_qq_foreground(is_qq, hwnd)?;
        winutil::send_enter()?;
        pause(if is_qq {
            (delay + 450).max(1050)
        } else {
            delay + 250
        });
        check_qq_foreground(is_qq, hwnd)?;
    } else {
        pause(delay / 2);
        check_qq_foreground(is_qq, hwnd)?;
    }

    if is_qq {
        winutil::click_window_fraction(hwnd, 0.62, 0.79).context("点击 QQ 消息输入框失败")?;
        pause(220);
        check_qq_foreground(true, hwnd)?;
    }

    let is_image = winutil::is_image_path(&job.path);
    if is_image {
        let image = image::open(&job.path)
            .with_context(|| format!("读取截图失败: {}", job.path.display()))?
            .to_rgba8();
        winutil::set_clipboard_image(&image).context("复制截图到剪贴板失败")?;
    } else {
        winutil::set_clipboard_files(&[job.path.clone()]).context("复制文件到剪贴板失败")?;
    }
    pause(120);
    check_qq_foreground(is_qq, hwnd)?;

    winutil::send_ctrl_v().context("粘贴到目标窗口失败")?;
    if is_qq {
        pause(if is_image {
            (delay + 500).max(1100)
        } else {
            (delay + 1000).max(1800)
        });
        check_qq_foreground(true, hwnd)?;
        winutil::send_enter().context("按回车确认 QQ 发送失败")?;
        pause(420);
        if winutil::foreground_matches(hwnd) {
            winutil::send_enter().context("按回车发送失败")?;
            pause(220);
        }
    } else {
        if is_image {
            pause((delay / 2).max(200));
        } else {
            pause(delay + 500);
        }
        winutil::send_enter().context("按回车发送失败")?;
        pause(180);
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
