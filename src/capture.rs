use crate::config::SourceConfig;
use anyhow::{Context, Result, anyhow, bail};
use image::{Rgba, RgbaImage};
use std::ffi::c_void;
use windows::Win32::Foundation::{COLORREF, HWND};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetForegroundWindow, GetLayeredWindowAttributes, GetWindowLongPtrW,
    GetWindowPlacement, IsIconic, IsWindow, LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA,
    SW_MINIMIZE, SW_RESTORE, SW_SHOWNOACTIVATE, SetForegroundWindow, SetLayeredWindowAttributes,
    SetWindowLongPtrW, SetWindowPlacement, ShowWindow, WINDOWPLACEMENT, WS_EX_LAYERED,
    WS_EX_TRANSPARENT,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowCaptureAction {
    None,
    Ghosted,
    UserRestored,
}

pub struct WindowCaptureGuard {
    hwnd: isize,
    ghosted: bool,
    original_style: isize,
    original_placement: Option<WINDOWPLACEMENT>,
    original_layer: Option<(COLORREF, u8, LAYERED_WINDOW_ATTRIBUTES_FLAGS)>,
}

impl WindowCaptureGuard {
    pub fn prepare(source: &SourceConfig) -> Result<Self> {
        let SourceConfig::Window { .. } = source else {
            return Ok(Self::noop());
        };
        let window = find_window(source)?;
        let id = window.id().context("读取窗口句柄失败")?;
        let hwnd = id as isize;
        let raw = HWND(hwnd as *mut c_void);
        if !unsafe { IsWindow(Some(raw)) }.as_bool() {
            bail!("目标窗口已关闭或不可用");
        }
        let mut guard = Self {
            hwnd,
            ghosted: false,
            original_style: 0,
            original_placement: None,
            original_layer: None,
        };
        guard.ensure_capturable()?;
        Ok(guard)
    }

    pub fn ensure_capturable(&mut self) -> Result<WindowCaptureAction> {
        if self.hwnd == 0 {
            return Ok(WindowCaptureAction::None);
        }
        let raw = HWND(self.hwnd as *mut c_void);
        if !unsafe { IsWindow(Some(raw)) }.as_bool() {
            return Ok(WindowCaptureAction::None);
        }

        if self.ghosted {
            if unsafe { IsIconic(raw) }.as_bool() {
                self.release_ghost_style(raw);
                self.clear_ghost_state();
                unsafe {
                    let _ = ShowWindow(raw, SW_RESTORE);
                    let _ = SetForegroundWindow(raw);
                }
                return Ok(WindowCaptureAction::UserRestored);
            }
            if unsafe { GetForegroundWindow() } == raw {
                self.release_ghost_style(raw);
                self.clear_ghost_state();
                return Ok(WindowCaptureAction::UserRestored);
            }
            return Ok(WindowCaptureAction::None);
        }

        if !unsafe { IsIconic(raw) }.as_bool() {
            return Ok(WindowCaptureAction::None);
        }

        let mut placement = WINDOWPLACEMENT {
            length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        self.original_placement = unsafe { GetWindowPlacement(raw, &mut placement) }
            .ok()
            .map(|_| placement);
        self.original_style = unsafe { GetWindowLongPtrW(raw, GWL_EXSTYLE) };
        let had_layered = self.original_style as u32 & WS_EX_LAYERED.0 != 0;
        self.original_layer = if had_layered {
            let mut color_key = COLORREF::default();
            let mut alpha = 0u8;
            let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS::default();
            unsafe {
                GetLayeredWindowAttributes(
                    raw,
                    Some(&mut color_key),
                    Some(&mut alpha),
                    Some(&mut flags),
                )
            }
            .ok()
            .map(|_| (color_key, alpha, flags))
        } else {
            None
        };

        let new_style =
            self.original_style | WS_EX_LAYERED.0 as isize | WS_EX_TRANSPARENT.0 as isize;
        unsafe {
            SetWindowLongPtrW(raw, GWL_EXSTYLE, new_style);
            SetLayeredWindowAttributes(raw, COLORREF(0), 0, LWA_ALPHA)
                .context("设置目标窗口透明捕获状态失败")?;
            let _ = ShowWindow(raw, SW_SHOWNOACTIVATE);
            if IsIconic(raw).as_bool() {
                let _ = ShowWindow(raw, SW_RESTORE);
            }
        }
        self.ghosted = true;
        Ok(WindowCaptureAction::Ghosted)
    }

    fn release_ghost_style(&self, raw: HWND) {
        unsafe {
            SetWindowLongPtrW(raw, GWL_EXSTYLE, self.original_style);
            if let Some((color_key, alpha, flags)) = self.original_layer {
                let _ = SetLayeredWindowAttributes(raw, color_key, alpha, flags);
            }
        }
    }

    fn clear_ghost_state(&mut self) {
        self.ghosted = false;
        self.original_style = 0;
        self.original_placement = None;
        self.original_layer = None;
    }

    fn noop() -> Self {
        Self {
            hwnd: 0,
            ghosted: false,
            original_style: 0,
            original_placement: None,
            original_layer: None,
        }
    }

    pub fn ghosted(&self) -> bool {
        self.ghosted
    }
}

impl Drop for WindowCaptureGuard {
    fn drop(&mut self) {
        if !self.ghosted || self.hwnd == 0 {
            return;
        }
        let raw = HWND(self.hwnd as *mut c_void);
        unsafe {
            if !IsWindow(Some(raw)).as_bool() {
                return;
            }
            if !IsIconic(raw).as_bool() {
                if let Some(placement) = &self.original_placement {
                    let _ = SetWindowPlacement(raw, placement);
                } else {
                    let _ = ShowWindow(raw, SW_MINIMIZE);
                }
            }
        }
        self.release_ghost_style(raw);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowInfo {
    pub id: u32,
    pub pid: u32,
    pub title: String,
    pub app_name: String,
    pub width: u32,
    pub height: u32,
    pub is_minimized: bool,
}

impl WindowInfo {
    pub fn display_name(&self) -> String {
        if self.title.trim().is_empty() {
            self.app_name.clone()
        } else if self.app_name.trim().is_empty() {
            self.title.clone()
        } else {
            format!("{}  ·  {}", self.title.trim(), self.app_name.trim())
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MonitorInfo {
    pub id: u32,
    pub name: String,
    pub friendly_name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub is_primary: bool,
    pub scale_factor: f32,
}

impl MonitorInfo {
    pub fn display_name(&self) -> String {
        let name = if !self.friendly_name.trim().is_empty() {
            self.friendly_name.trim()
        } else if !self.name.trim().is_empty() {
            self.name.trim()
        } else {
            "显示器"
        };
        format!(
            "{name} · {}×{}{}",
            self.width,
            self.height,
            if self.is_primary { " · 主屏" } else { "" }
        )
    }
}

fn normal_window_size(id: u32) -> Option<(u32, u32)> {
    let raw = HWND(id as isize as *mut c_void);
    if !unsafe { IsWindow(Some(raw)) }.as_bool() {
        return None;
    }
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    unsafe { GetWindowPlacement(raw, &mut placement) }.ok()?;
    let rect = placement.rcNormalPosition;
    let width = (rect.right - rect.left).max(0) as u32;
    let height = (rect.bottom - rect.top).max(0) as u32;
    (width > 0 && height > 0).then_some((width, height))
}

pub fn list_windows() -> Result<Vec<WindowInfo>> {
    let own_pid = std::process::id();
    let windows = xcap::Window::all().context("枚举窗口失败")?;
    let mut result = Vec::with_capacity(windows.len());
    for window in windows {
        let pid = window.pid().unwrap_or(0);
        if pid == own_pid || pid == 0 {
            continue;
        }
        let title = window.title().unwrap_or_default().trim().to_string();
        if title.is_empty() {
            continue;
        }
        let id = window.id().unwrap_or(0);
        if id == 0 {
            continue;
        }
        let is_minimized = window.is_minimized().unwrap_or(false);
        let mut width = window.width().unwrap_or(0);
        let mut height = window.height().unwrap_or(0);
        if is_minimized {
            if let Some((normal_width, normal_height)) = normal_window_size(id) {
                width = normal_width;
                height = normal_height;
            }
            if width < 40 || height < 30 {
                width = width.max(320);
                height = height.max(240);
            }
        } else if width < 40 || height < 30 {
            continue;
        }
        result.push(WindowInfo {
            id,
            pid,
            title,
            app_name: window.app_name().unwrap_or_default().trim().to_string(),
            width,
            height,
            is_minimized,
        });
    }
    result.sort_by(|a, b| {
        a.app_name
            .to_lowercase()
            .cmp(&b.app_name.to_lowercase())
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    Ok(result)
}

pub fn list_monitors() -> Result<Vec<MonitorInfo>> {
    let monitors = xcap::Monitor::all().context("枚举显示器失败")?;
    let mut result = Vec::with_capacity(monitors.len());
    for monitor in monitors {
        let id = monitor.id().unwrap_or(0);
        result.push(MonitorInfo {
            id,
            name: monitor.name().unwrap_or_default(),
            friendly_name: monitor.friendly_name().unwrap_or_default(),
            x: monitor.x().unwrap_or(0),
            y: monitor.y().unwrap_or(0),
            width: monitor.width().unwrap_or(0),
            height: monitor.height().unwrap_or(0),
            is_primary: monitor.is_primary().unwrap_or(false),
            scale_factor: monitor.scale_factor().unwrap_or(1.0),
        });
    }
    result.sort_by(|a, b| {
        b.is_primary
            .cmp(&a.is_primary)
            .then_with(|| a.x.cmp(&b.x))
            .then_with(|| a.y.cmp(&b.y))
    });
    if result.is_empty() {
        bail!("没有找到可用的显示器");
    }
    Ok(result)
}

fn find_window(source: &SourceConfig) -> Result<xcap::Window> {
    let (id, title_hint) = match source {
        SourceConfig::Window { id, title } => (*id, title.trim()),
        _ => bail!("当前采集目标不是窗口"),
    };
    let own_pid = std::process::id();
    let windows = xcap::Window::all().context("枚举窗口失败")?;

    if let Some(window) = windows
        .iter()
        .find(|window| window.id().ok() == Some(id) && window.pid().ok() != Some(own_pid))
    {
        return Ok(window.clone());
    }

    if !title_hint.is_empty()
        && let Some(window) = windows.iter().find(|window| {
            window.pid().ok() != Some(own_pid)
                && window
                    .title()
                    .ok()
                    .map(|t| t.trim() == title_hint)
                    .unwrap_or(false)
        })
    {
        return Ok(window.clone());
    }

    bail!("目标窗口已关闭或不可用，请刷新窗口列表后重新选择")
}

fn find_monitor(id: u32, name_hint: &str) -> Result<xcap::Monitor> {
    let monitors = xcap::Monitor::all().context("枚举显示器失败")?;
    if let Some(monitor) = monitors.iter().find(|m| m.id().ok() == Some(id)) {
        return Ok(monitor.clone());
    }
    if !name_hint.trim().is_empty()
        && let Some(monitor) = monitors.iter().find(|m| {
            m.name().ok().map(|n| n == name_hint).unwrap_or(false)
                || m.friendly_name()
                    .ok()
                    .map(|n| n == name_hint)
                    .unwrap_or(false)
        })
    {
        return Ok(monitor.clone());
    }
    if let Some(monitor) = monitors.iter().find(|m| m.is_primary().unwrap_or(false)) {
        return Ok(monitor.clone());
    }
    monitors
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("没有找到可用的显示器"))
}

pub fn capture_source(source: &SourceConfig) -> Result<RgbaImage> {
    match source {
        SourceConfig::Window { .. } => {
            let window = find_window(source)?;
            if window.is_minimized().unwrap_or(false) {
                bail!(
                    "目标窗口当前已最小化；开始截图或录制时会自动临时恢复并捕获，停止后会恢复最小化状态"
                );
            }
            window.capture_image().context("捕获指定窗口失败")
        }
        SourceConfig::Monitor { id, name } => {
            let monitor = find_monitor(*id, name)?;
            monitor.capture_image().context("捕获桌面画面失败")
        }
        SourceConfig::Region {
            monitor_id,
            x,
            y,
            width,
            height,
        } => {
            if *width == 0 || *height == 0 {
                bail!("截图区域的宽高必须大于 0");
            }
            let monitor = find_monitor(*monitor_id, "")?;
            let monitor_width = monitor.width().context("读取显示器宽度失败")?;
            let monitor_height = monitor.height().context("读取显示器高度失败")?;
            if *x >= monitor_width
                || *y >= monitor_height
                || x.saturating_add(*width) > monitor_width
                || y.saturating_add(*height) > monitor_height
            {
                bail!(
                    "区域 ({x}, {y}, {width}×{height}) 超出显示器范围（{monitor_width}×{monitor_height}）"
                );
            }
            monitor
                .capture_region(*x, *y, *width, *height)
                .context("捕获指定区域失败")
        }
    }
}

pub fn blank_frame(width: u32, height: u32, color: Rgba<u8>) -> RgbaImage {
    RgbaImage::from_pixel(width, height, color)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_info_display() {
        let info = WindowInfo {
            id: 1,
            pid: 2,
            title: "文档".into(),
            app_name: "notepad.exe".into(),
            width: 800,
            height: 600,
            is_minimized: false,
        };
        assert_eq!(info.display_name(), "文档  ·  notepad.exe");
    }

    #[test]
    fn region_validation_requires_size() {
        let source = SourceConfig::Region {
            monitor_id: 1,
            x: 0,
            y: 0,
            width: 0,
            height: 100,
        };
        let err = capture_source(&source).unwrap_err().to_string();
        assert!(err.contains("宽高"));
    }
}
