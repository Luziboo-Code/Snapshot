use anyhow::{Context, Result, bail};
use image::{DynamicImage, ImageFormat, RgbaImage};
use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, RECT};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MapVirtualKeyW, RegisterHotKey, SendInput, UnregisterHotKey, VIRTUAL_KEY,
    VK_BACK, VK_CONTROL, VK_F, VK_F9, VK_K, VK_MENU, VK_RETURN, VK_V, mouse_event,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GA_ROOT, GetAncestor, GetForegroundWindow, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, HWND_NOTOPMOST, HWND_TOPMOST,
    IsIconic, IsWindow, IsWindowVisible, MSG, PM_REMOVE, PeekMessageW, SW_MINIMIZE, SW_RESTORE,
    SW_SHOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SetCursorPos,
    SetForegroundWindow, SetWindowPos, ShowWindow, WM_HOTKEY,
};
use windows::core::BOOL;

fn hwnd_from(hwnd: isize) -> HWND {
    HWND(hwnd as *mut c_void)
}

pub fn is_window(hwnd: isize) -> bool {
    hwnd != 0 && unsafe { IsWindow(Some(hwnd_from(hwnd))) }.as_bool()
}

pub fn window_pid(hwnd: isize) -> u32 {
    if hwnd == 0 {
        return 0;
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd_from(hwnd), Some(&mut pid));
    }
    pid
}

pub fn window_title(hwnd: isize) -> String {
    if !is_window(hwnd) {
        return String::new();
    }
    unsafe {
        let len = GetWindowTextLengthW(hwnd_from(hwnd));
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let copied = GetWindowTextW(hwnd_from(hwnd), &mut buf) as usize;
        String::from_utf16_lossy(&buf[..copied.min(buf.len())])
    }
}

pub fn set_topmost(hwnd: isize, topmost: bool) -> Result<()> {
    if !is_window(hwnd) {
        bail!("找不到应用主窗口");
    }
    let insert_after = if topmost {
        HWND_TOPMOST
    } else {
        HWND_NOTOPMOST
    };
    unsafe {
        SetWindowPos(
            hwnd_from(hwnd),
            Some(insert_after),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        )
    }
    .context("设置窗口置顶失败")?;
    Ok(())
}

pub fn minimize_window(hwnd: isize) {
    if is_window(hwnd) {
        unsafe {
            let _ = ShowWindow(hwnd_from(hwnd), SW_MINIMIZE);
        }
    }
}

pub fn restore_window(hwnd: isize) {
    if !is_window(hwnd) {
        return;
    }
    unsafe {
        if IsIconic(hwnd_from(hwnd)).as_bool() {
            let _ = ShowWindow(hwnd_from(hwnd), SW_RESTORE);
        } else {
            let _ = ShowWindow(hwnd_from(hwnd), SW_SHOW);
        }
        let _ = SetForegroundWindow(hwnd_from(hwnd));
    }
}

const STOP_HOTKEY_ID: i32 = 0x5653;

pub struct StopHotkey {
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}

impl StopHotkey {
    pub fn release(mut self) {
        self.stop_watcher();
    }

    fn stop_watcher(&mut self) {
        if let Some(join) = self.join.take() {
            self.stop.store(true, Ordering::Relaxed);
            let _ = join.join();
        }
    }
}

impl Drop for StopHotkey {
    fn drop(&mut self) {
        self.stop_watcher();
    }
}

pub fn register_stop_hotkey(stop: Arc<AtomicBool>) -> Result<StopHotkey> {
    let (ready_tx, ready_rx) = mpsc::channel::<bool>();
    let watcher_stop = stop.clone();
    let join = thread::spawn(move || {
        let mut msg = MSG::default();
        unsafe {
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE);
        }
        let modifiers = HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_SHIFT.0 | MOD_NOREPEAT.0);
        let registered =
            unsafe { RegisterHotKey(None, STOP_HOTKEY_ID, modifiers, VK_F9.0 as u32) }.is_ok();
        let _ = ready_tx.send(registered);
        if !registered {
            return;
        }
        while !watcher_stop.load(Ordering::Relaxed) {
            let mut msg = MSG::default();
            let got = unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) };
            if got.as_bool() && msg.message == WM_HOTKEY {
                watcher_stop.store(true, Ordering::Relaxed);
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        unsafe {
            let _ = UnregisterHotKey(None, STOP_HOTKEY_ID);
        }
    });

    match ready_rx.recv_timeout(Duration::from_millis(900)) {
        Ok(true) => Ok(StopHotkey {
            stop,
            join: Some(join),
        }),
        Ok(false) => {
            let _ = join.join();
            bail!("全局停止热键 Ctrl+Shift+F9 已被其他程序占用")
        }
        Err(_) => {
            stop_wait(&stop);
            let _ = join.join();
            bail!("注册全局停止热键 Ctrl+Shift+F9 超时")
        }
    }
}

fn stop_wait(stop: &AtomicBool) {
    stop.store(true, Ordering::Relaxed);
}

unsafe extern "system" fn enum_windows_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    unsafe {
        let list = &mut *(lparam.0 as *mut Vec<isize>);
        list.push(hwnd.0 as isize);
    }
    BOOL(1)
}

fn enum_all_top_windows() -> Vec<isize> {
    let mut handles: Vec<isize> = Vec::new();
    unsafe {
        let _ = EnumWindows(
            Some(enum_windows_cb),
            LPARAM((&mut handles as *mut Vec<isize>) as isize),
        );
    }
    handles
}

pub fn find_own_main_window(title_hint: &str) -> Option<isize> {
    let own_pid = std::process::id();
    let mut best: Option<((bool, i64), isize)> = None;
    for hwnd in enum_all_top_windows() {
        if window_pid(hwnd) != own_pid {
            continue;
        }
        if !unsafe { IsWindowVisible(hwnd_from(hwnd)) }.as_bool() {
            continue;
        }
        let title = window_title(hwnd);
        if title.trim().is_empty() {
            continue;
        }
        let mut rect = windows::Win32::Foundation::RECT::default();
        let area = if unsafe { GetWindowRect(hwnd_from(hwnd), &mut rect) }.is_ok() {
            let w = (rect.right - rect.left).max(0) as i64;
            let h = (rect.bottom - rect.top).max(0) as i64;
            w * h
        } else {
            0
        };
        let contains = !title_hint.is_empty() && title.contains(title_hint);
        let key = (contains, area);
        if best.as_ref().map(|(k, _)| key > *k).unwrap_or(true) {
            best = Some((key, hwnd));
        }
    }
    best.map(|(_, hwnd)| hwnd)
}

fn is_foreground_target(hwnd: isize) -> bool {
    let target = hwnd_from(hwnd);
    unsafe {
        let fg = GetForegroundWindow();
        if fg == target {
            return true;
        }
        if fg.0.is_null() {
            return false;
        }
        let root = GetAncestor(fg, GA_ROOT);
        root == target
    }
}

pub fn foreground_matches(hwnd: isize) -> bool {
    is_foreground_target(hwnd)
}

pub fn click_screen_point(x: i32, y: i32) -> Result<()> {
    unsafe {
        SetCursorPos(x, y).context("移动鼠标到目标窗口失败")?;
    }
    thread::sleep(Duration::from_millis(35));
    unsafe {
        mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0);
        thread::sleep(Duration::from_millis(45));
        mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0);
    }
    thread::sleep(Duration::from_millis(100));
    Ok(())
}

pub fn click_window_fraction(hwnd: isize, fraction_x: f32, fraction_y: f32) -> Result<()> {
    if !is_window(hwnd) {
        bail!("目标窗口已关闭，无法点击输入区域");
    }
    let target = hwnd_from(hwnd);
    let mut rect = RECT::default();
    unsafe {
        GetWindowRect(target, &mut rect).context("读取目标窗口位置失败")?;
    }
    let width = (rect.right - rect.left).max(1);
    let height = (rect.bottom - rect.top).max(1);
    let x = rect.left + (width as f32 * fraction_x.clamp(0.0, 1.0)) as i32;
    let y = rect.top + (height as f32 * fraction_y.clamp(0.0, 1.0)) as i32;
    click_screen_point(x, y)
}

pub fn activate_window(hwnd: isize) -> Result<()> {
    if !is_window(hwnd) {
        bail!("目标窗口已关闭，请重新选择发送目标");
    }
    let target = hwnd_from(hwnd);
    unsafe {
        if !IsWindowVisible(target).as_bool() {
            let _ = ShowWindow(target, SW_SHOW);
            thread::sleep(Duration::from_millis(160));
        }
        if IsIconic(target).as_bool() {
            let _ = ShowWindow(target, SW_RESTORE);
            thread::sleep(Duration::from_millis(180));
        }
    }
    if is_foreground_target(hwnd) {
        return Ok(());
    }

    unsafe {
        let fg = GetForegroundWindow();
        let current_tid = GetCurrentThreadId();
        let fg_tid = GetWindowThreadProcessId(fg, None);
        let target_tid = GetWindowThreadProcessId(target, None);

        let attached_fg = fg_tid != 0
            && fg_tid != current_tid
            && AttachThreadInput(current_tid, fg_tid, true).as_bool();
        let attached_target = target_tid != 0
            && target_tid != current_tid
            && AttachThreadInput(current_tid, target_tid, true).as_bool();

        let _ = BringWindowToTop(target);
        let _ = SetForegroundWindow(target);

        if attached_target {
            let _ = AttachThreadInput(current_tid, target_tid, false);
        }
        if attached_fg {
            let _ = AttachThreadInput(current_tid, fg_tid, false);
        }
    }
    thread::sleep(Duration::from_millis(90));

    if !is_foreground_target(hwnd) {
        send_key_tap(VK_MENU);
        thread::sleep(Duration::from_millis(40));
        unsafe {
            let _ = SetForegroundWindow(target);
        }
        thread::sleep(Duration::from_millis(120));
    }

    if !is_foreground_target(hwnd) {
        bail!("无法将目标窗口切换到前台，已取消发送以避免误发到其他窗口");
    }
    Ok(())
}

struct ClipboardGuard;
impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

fn with_clipboard(fill: impl FnOnce() -> Result<()>) -> Result<()> {
    for _ in 0..16 {
        if unsafe { OpenClipboard(None) }.is_ok() {
            let _guard = ClipboardGuard;
            unsafe {
                EmptyClipboard().context("清空剪贴板失败")?;
            }
            return fill();
        }
        thread::sleep(Duration::from_millis(25));
    }
    bail!("剪贴板被其他程序占用，请稍后重试")
}

fn put_clipboard_bytes(format: u32, bytes: &[u8]) -> Result<()> {
    unsafe {
        let hglobal: HGLOBAL =
            GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)).context("为剪贴板分配内存失败")?;
        let ptr = GlobalLock(hglobal);
        if ptr.is_null() {
            let _ = GlobalFree(Some(hglobal));
            bail!("锁定剪贴板内存失败");
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
        let _ = GlobalUnlock(hglobal);
        match SetClipboardData(format, Some(HANDLE(hglobal.0))) {
            Ok(_) => Ok(()),
            Err(err) => {
                let _ = GlobalFree(Some(hglobal));
                Err(err).context("写入剪贴板失败")
            }
        }
    }
}

fn push_u32_le(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_i32_le(out: &mut Vec<u8>, value: i32) {
    out.extend_from_slice(&value.to_le_bytes());
}

pub fn set_clipboard_image(image: &RgbaImage) -> Result<()> {
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
        bail!("截图尺寸无效，无法复制到剪贴板");
    }
    let pixel_bytes = width as usize * height as usize * 4;
    let mut dib = Vec::with_capacity(40 + pixel_bytes);
    push_u32_le(&mut dib, 40);
    push_i32_le(&mut dib, width as i32);
    push_i32_le(&mut dib, height as i32);
    dib.extend_from_slice(&1u16.to_le_bytes());
    dib.extend_from_slice(&32u16.to_le_bytes());
    push_u32_le(&mut dib, 0);
    push_u32_le(&mut dib, pixel_bytes as u32);
    push_i32_le(&mut dib, 0);
    push_i32_le(&mut dib, 0);
    push_u32_le(&mut dib, 0);
    push_u32_le(&mut dib, 0);

    let raw = image.as_raw();
    let row_bytes = width as usize * 4;
    for y in (0..height as usize).rev() {
        let row = &raw[y * row_bytes..(y + 1) * row_bytes];
        for px in row.chunks_exact(4) {
            dib.push(px[2]);
            dib.push(px[1]);
            dib.push(px[0]);
            dib.push(255);
        }
    }

    let mut png = Vec::new();
    DynamicImage::ImageRgba8(image.clone())
        .write_to(&mut std::io::Cursor::new(&mut png), ImageFormat::Png)
        .context("编码剪贴板 PNG 图片失败")?;
    let png_format = unsafe { RegisterClipboardFormatW(windows::core::w!("PNG")) };

    with_clipboard(|| {
        put_clipboard_bytes(CF_DIB.0 as u32, &dib)?;
        if png_format != 0 {
            put_clipboard_bytes(png_format, &png)?;
        }
        Ok(())
    })
}

pub fn set_clipboard_files(paths: &[PathBuf]) -> Result<()> {
    if paths.is_empty() {
        bail!("没有可发送的文件");
    }
    let mut wide_units: Vec<u16> = Vec::new();
    for path in paths {
        let absolute = std::path::absolute(path).unwrap_or_else(|_| path.clone());
        for unit in absolute.as_os_str().encode_wide() {
            wide_units.push(unit);
        }
        wide_units.push(0);
    }
    wide_units.push(0);

    let mut blob = Vec::with_capacity(20 + wide_units.len() * 2);
    push_u32_le(&mut blob, 20);
    push_u32_le(&mut blob, 0);
    push_u32_le(&mut blob, 0);
    push_u32_le(&mut blob, 0);
    push_u32_le(&mut blob, 1);
    for unit in wide_units {
        blob.extend_from_slice(&unit.to_le_bytes());
    }
    with_clipboard(|| put_clipboard_bytes(CF_HDROP.0 as u32, &blob))
}

pub fn set_clipboard_text(text: &str) -> Result<()> {
    let mut units: Vec<u16> = text.encode_utf16().collect();
    units.push(0);
    let mut blob = Vec::with_capacity(units.len() * 2);
    for unit in units {
        blob.extend_from_slice(&unit.to_le_bytes());
    }
    with_clipboard(|| put_clipboard_bytes(CF_UNICODETEXT.0 as u32, &blob))
}

fn key_input(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(u32::from(vk.0), MAPVK_VK_TO_VSC) as u16 };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: if key_up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send_inputs(inputs: &[INPUT]) -> Result<()> {
    let sent = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent as usize != inputs.len() {
        bail!("发送键盘输入失败（可能被更高权限窗口拦截）");
    }
    Ok(())
}

pub fn send_combo(modifiers: &[VIRTUAL_KEY], key: VIRTUAL_KEY) -> Result<()> {
    for modifier in modifiers {
        send_inputs(&[key_input(*modifier, false)])?;
        thread::sleep(Duration::from_millis(28));
    }
    send_inputs(&[key_input(key, false)])?;
    thread::sleep(Duration::from_millis(38));
    send_inputs(&[key_input(key, true)])?;
    thread::sleep(Duration::from_millis(24));
    for modifier in modifiers.iter().rev() {
        send_inputs(&[key_input(*modifier, true)])?;
        thread::sleep(Duration::from_millis(18));
    }
    thread::sleep(Duration::from_millis(55));
    Ok(())
}

pub fn send_key_tap(key: VIRTUAL_KEY) {
    let _ = send_inputs(&[key_input(key, false)]);
    thread::sleep(Duration::from_millis(35));
    let _ = send_inputs(&[key_input(key, true)]);
    thread::sleep(Duration::from_millis(45));
}

pub fn send_ctrl(key: VIRTUAL_KEY) -> Result<()> {
    send_combo(&[VK_CONTROL], key)
}

pub fn send_enter() -> Result<()> {
    send_combo(&[], VK_RETURN)
}

pub fn send_backspace() {
    send_key_tap(VK_BACK);
}

pub fn send_ctrl_a() -> Result<()> {
    send_combo(&[VK_CONTROL], VIRTUAL_KEY(b'A' as u16))
}

pub fn send_ctrl_f() -> Result<()> {
    send_combo(&[VK_CONTROL], VK_F)
}

pub fn send_ctrl_k() -> Result<()> {
    send_combo(&[VK_CONTROL], VK_K)
}

pub fn send_ctrl_v() -> Result<()> {
    send_combo(&[VK_CONTROL], VK_V)
}

pub fn foreground_hwnd() -> isize {
    unsafe { GetForegroundWindow().0 as isize }
}

pub fn is_image_path(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "webp" | "bmp")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::DataExchange::GetClipboardData;
    use windows::Win32::System::Memory::GlobalSize;

    fn read_clipboard(format: u32) -> Vec<u8> {
        for _ in 0..20 {
            if unsafe { OpenClipboard(None) }.is_ok() {
                let result = (|| {
                    let handle = unsafe { GetClipboardData(format) }?;
                    let hglobal = HGLOBAL(handle.0);
                    let size = unsafe { GlobalSize(hglobal) };
                    let ptr = unsafe { GlobalLock(hglobal) };
                    if ptr.is_null() {
                        return Err(anyhow::anyhow!("clipboard memory is locked"));
                    }
                    let bytes =
                        unsafe { std::slice::from_raw_parts(ptr as *const u8, size) }.to_vec();
                    let _ = unsafe { GlobalUnlock(hglobal) };
                    Ok(bytes)
                })();
                unsafe {
                    let _ = CloseClipboard();
                }
                return result.expect("clipboard data should be readable");
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("clipboard did not open");
    }

    #[test]
    #[ignore = "replaces the system clipboard; run manually"]
    fn clipboard_roundtrip_for_images_files_and_text() {
        let image = RgbaImage::from_fn(16, 10, |x, y| {
            image::Rgba([(x * 10) as u8, (y * 20) as u8, 77, 255])
        });
        set_clipboard_image(&image).unwrap();
        let dib = read_clipboard(CF_DIB.0 as u32);
        assert_eq!(&dib[0..4], &40u32.to_le_bytes());
        assert_eq!(i32::from_le_bytes(dib[4..8].try_into().unwrap()), 16);
        assert_eq!(i32::from_le_bytes(dib[8..12].try_into().unwrap()), 10);
        assert_eq!(dib.len(), 40 + 16 * 10 * 4);
        let bottom_left = &dib[40..44];
        assert_eq!(bottom_left, &[77, 180, 0, 255]);
        let top_left = &dib[dib.len() - 16 * 4..dib.len() - 16 * 4 + 4];
        assert_eq!(top_left, &[77, 0, 0, 255]);

        let text = "文件传输助手";
        set_clipboard_text(text).unwrap();
        let bytes = read_clipboard(CF_UNICODETEXT.0 as u32);
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let end = units.iter().position(|u| *u == 0).unwrap();
        assert_eq!(String::from_utf16(&units[..end]).unwrap(), text);

        let path = std::path::absolute("C:/测试目录/示例 视频.mp4").unwrap();
        set_clipboard_files(&[path.clone()]).unwrap();
        let bytes = read_clipboard(CF_HDROP.0 as u32);
        assert_eq!(u32::from_le_bytes(bytes[0..4].try_into().unwrap()), 20);
        assert_eq!(u32::from_le_bytes(bytes[16..20].try_into().unwrap()), 1);
        let units: Vec<u16> = bytes[20..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let end = units.iter().position(|u| *u == 0).unwrap();
        let decoded = String::from_utf16(&units[..end]).unwrap();
        assert_eq!(decoded, path.to_string_lossy());
    }
}
