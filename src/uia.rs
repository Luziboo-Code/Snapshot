use anyhow::{Context, Result, bail};
use std::ffi::c_void;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationCondition, IUIAutomationElement, TreeScope_Children,
    TreeScope_Descendants, UIA_DataItemControlTypeId, UIA_DocumentControlTypeId,
    UIA_EditControlTypeId, UIA_GroupControlTypeId, UIA_ListControlTypeId,
    UIA_ListItemControlTypeId, UIA_PaneControlTypeId, UIA_TextControlTypeId,
    UIA_TreeItemControlTypeId,
};

struct ComGuard {
    uninit: bool,
}

impl ComGuard {
    fn new() -> Result<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            Ok(Self { uninit: true })
        } else if hr.0 == 0x80010106u32 as i32 {
            Ok(Self { uninit: false })
        } else {
            bail!("初始化 COM 失败：{hr:?}")
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.uninit {
            unsafe { CoUninitialize() };
        }
    }
}

fn is_noise_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    let lower = trimmed.to_lowercase();
    if matches!(lower.as_str(), "am" | "pm") {
        return true;
    }
    let time_like = trimmed.contains(':') && trimmed.chars().count() <= 6;
    let date_like = (trimmed.ends_with('天') && trimmed.starts_with('星'))
        || trimmed == "昨天"
        || trimmed == "刚刚"
        || trimmed == "今天";
    if time_like || date_like {
        return true;
    }
    const LABELS: &[&str] = &[
        "消息",
        "聊天",
        "会话",
        "通讯录",
        "联系人",
        "搜索",
        "更多",
        "设置",
        "聊天列表",
        "会话列表",
        "消息列表",
        "置顶",
        "全部",
        "微信",
        "飞书",
        "qq",
        "chats",
        "messages",
        "search",
        "contacts",
    ];
    LABELS.contains(&lower.as_str())
}

fn clean_name(raw: &str) -> Option<String> {
    let first = raw.lines().map(str::trim).find(|line| !line.is_empty())?;
    let cleaned: String = first
        .chars()
        .filter(|c| !matches!(c, '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{feff}'))
        .collect();
    let cleaned = cleaned.trim().trim_end_matches(['.', '…']).trim();
    if cleaned.is_empty() || cleaned.chars().count() > 48 || is_noise_name(cleaned) {
        return None;
    }
    Some(cleaned.to_string())
}

fn push_unique(names: &mut Vec<String>, name: Option<String>) -> bool {
    let Some(name) = name else {
        return false;
    };
    if names.iter().any(|existing| existing == &name) {
        return false;
    }
    names.push(name);
    names.len() >= 200
}

fn child_name(
    element: &IUIAutomationElement,
    condition: &IUIAutomationCondition,
) -> Option<String> {
    if let Ok(descendants) = unsafe { element.FindAll(TreeScope_Descendants, condition) } {
        let len = unsafe { descendants.Length().unwrap_or(0) }.clamp(0, 140);
        for index in 0..len {
            let Ok(node) = (unsafe { descendants.GetElement(index) }) else {
                continue;
            };
            let Ok(control_type) = (unsafe { node.CurrentControlType() }) else {
                continue;
            };
            if control_type != UIA_TextControlTypeId {
                continue;
            }
            let Ok(raw_name) = (unsafe { node.CurrentName() }) else {
                continue;
            };
            if let Some(name) = clean_name(&raw_name.to_string()) {
                return Some(name);
            }
        }
    }
    let Ok(control_type) = (unsafe { element.CurrentControlType() }) else {
        return None;
    };
    let is_item = control_type == UIA_ListItemControlTypeId
        || control_type == UIA_DataItemControlTypeId
        || control_type == UIA_TreeItemControlTypeId;
    if !is_item {
        return None;
    }
    if let Ok(children) = unsafe { element.FindAll(TreeScope_Children, condition) } {
        let len = unsafe { children.Length().unwrap_or(0) }.clamp(0, 12);
        for index in 0..len {
            let Ok(child) = (unsafe { children.GetElement(index) }) else {
                continue;
            };
            let Ok(raw_name) = (unsafe { child.CurrentName() }) else {
                continue;
            };
            if let Some(name) = clean_name(&raw_name.to_string()) {
                return Some(name);
            }
        }
    }
    unsafe { element.CurrentName() }
        .ok()
        .and_then(|raw| clean_name(&raw.to_string()))
}

fn is_list_container(element: &IUIAutomationElement) -> bool {
    let Ok(control_type) = (unsafe { element.CurrentControlType() }) else {
        return false;
    };
    if control_type == UIA_ListControlTypeId {
        return true;
    }
    let is_container = control_type == UIA_GroupControlTypeId
        || control_type == UIA_PaneControlTypeId
        || control_type == UIA_DocumentControlTypeId;
    if !is_container {
        return false;
    }
    let Ok(raw_name) = (unsafe { element.CurrentName() }) else {
        return false;
    };
    let lower = raw_name.to_string().to_lowercase();
    const LABELS: &[&str] = &[
        "会话列表",
        "聊天列表",
        "消息列表",
        "会话",
        "chats",
        "messages",
        "conversations",
        "conversation list",
        "recent chats",
    ];
    LABELS
        .iter()
        .any(|label| lower == *label || lower.contains(label))
}

fn collect_from_list(
    list: &IUIAutomationElement,
    condition: &IUIAutomationCondition,
    names: &mut Vec<String>,
) -> bool {
    let Ok(children) = (unsafe { list.FindAll(TreeScope_Children, condition) }) else {
        return false;
    };
    let len = unsafe { children.Length().unwrap_or(0) }.clamp(0, 80);
    for index in 0..len {
        let Ok(child) = (unsafe { children.GetElement(index) }) else {
            continue;
        };
        let Ok(control_type) = (unsafe { child.CurrentControlType() }) else {
            continue;
        };
        if control_type == UIA_TextControlTypeId {
            continue;
        }
        if push_unique(names, child_name(&child, condition)) {
            return true;
        }
    }
    false
}

pub fn list_chat_targets(hwnd: isize) -> Result<Vec<String>> {
    if hwnd == 0 {
        bail!("无效的发送目标窗口");
    }
    let _com = ComGuard::new()?;
    unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
                .context("创建 UI Automation 客户端失败")?;
        let root = automation
            .ElementFromHandle(HWND(hwnd as *mut c_void))
            .context("读取目标窗口界面元素失败")?;
        let condition = automation
            .CreateTrueCondition()
            .context("创建 UI Automation 查询条件失败")?;
        let elements = root
            .FindAll(TreeScope_Descendants, &condition)
            .context("枚举目标窗口会话列表失败")?;
        let len = elements.Length().unwrap_or(0).clamp(0, 6000);
        let mut names: Vec<String> = Vec::new();

        let mut lists: Vec<IUIAutomationElement> = Vec::new();
        for index in 0..len {
            let Ok(element) = elements.GetElement(index) else {
                continue;
            };
            if is_list_container(&element) {
                lists.push(element);
            }
        }
        'outer: for list in &lists {
            if collect_from_list(list, &condition, &mut names) {
                break 'outer;
            }
        }

        if names.is_empty() {
            for index in 0..len {
                let Ok(element) = elements.GetElement(index) else {
                    continue;
                };
                let Ok(control_type) = element.CurrentControlType() else {
                    continue;
                };
                let is_item = control_type == UIA_ListItemControlTypeId
                    || control_type == UIA_DataItemControlTypeId
                    || control_type == UIA_TreeItemControlTypeId;
                if !is_item {
                    continue;
                }
                if push_unique(&mut names, child_name(&element, &condition)) {
                    break;
                }
            }
        }
        Ok(names)
    }
}

pub fn message_input_point(hwnd: isize) -> Option<(i32, i32)> {
    if hwnd == 0 || !crate::winutil::is_window(hwnd) {
        return None;
    }
    let _com = ComGuard::new().ok()?;
    unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        let root = automation
            .ElementFromHandle(HWND(hwnd as *mut c_void))
            .ok()?;
        let window_rect = root.CurrentBoundingRectangle().ok()?;
        let window_width = (window_rect.right - window_rect.left).max(1);
        let window_height = (window_rect.bottom - window_rect.top).max(1);
        if window_width < 160 || window_height < 160 {
            return None;
        }
        let condition = automation.CreateTrueCondition().ok()?;
        let elements = root.FindAll(TreeScope_Descendants, &condition).ok()?;
        let len = elements.Length().unwrap_or(0).clamp(0, 6000);
        let min_width = (window_width * 16 / 100).max(90);
        let min_height = 20;
        let max_height = (window_height * 46 / 100).max(30);
        let mut best: Option<(i64, i32, i32)> = None;
        for index in 0..len {
            let Ok(element) = elements.GetElement(index) else {
                continue;
            };
            let Ok(control_type) = element.CurrentControlType() else {
                continue;
            };
            if control_type != UIA_EditControlTypeId && control_type != UIA_DocumentControlTypeId {
                continue;
            }
            let Ok(rect) = element.CurrentBoundingRectangle() else {
                continue;
            };
            let width = rect.right - rect.left;
            let height = rect.bottom - rect.top;
            if width < min_width || height < min_height || height > max_height {
                continue;
            }
            // Message editors sit in the lower-right area of chat windows; skip search boxes and headers.
            if rect.top < window_rect.top + window_height * 50 / 100 {
                continue;
            }
            if rect.left < window_rect.left + window_width * 28 / 100 {
                continue;
            }
            if rect.right > window_rect.right + 8 || rect.bottom > window_rect.bottom + 8 {
                continue;
            }
            let area = i64::from(width.max(0)) * i64::from(height.max(0));
            let center_x = rect.left + width / 2;
            let center_y = rect.top + height * 55 / 100;
            if best
                .as_ref()
                .map(|(best_area, _, _)| area > *best_area)
                .unwrap_or(true)
            {
                best = Some((area, center_x, center_y));
            }
        }
        best.map(|(_, x, y)| (x, y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_hwnd_has_no_message_input_point() {
        assert_eq!(message_input_point(0), None);
    }

    #[test]
    fn cleans_chat_names_and_filters_ui_noise() {
        assert_eq!(
            clean_name("文件传输助手\n[图片]").as_deref(),
            Some("文件传输助手")
        );
        assert_eq!(
            clean_name("  项目群 (12)  ").as_deref(),
            Some("项目群 (12)")
        );
        assert_eq!(clean_name("12:30"), None);
        assert_eq!(clean_name("128"), None);
        assert_eq!(clean_name("消息"), None);
        assert_eq!(clean_name(""), None);
        assert_eq!(clean_name("微信"), None);
    }

    #[test]
    fn invalid_handle_returns_error() {
        assert!(list_chat_targets(0).is_err());
    }
}
