use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use std::ffi::c_void;
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts,
};
use windows::core::{PCWSTR, w};

const MAX_RESPONSE_BYTES: usize = 512 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    pub current: String,
    pub latest: String,
    pub latest_display: String,
    pub has_update: bool,
    pub html_url: String,
    pub download_url: Option<String>,
    pub release_name: String,
    pub published_at: String,
    pub notes: String,
}

#[derive(Deserialize)]
struct ReleaseResponse {
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<ReleaseAsset>,
}

#[derive(Deserialize)]
struct ReleaseAsset {
    #[serde(default)]
    name: String,
    #[serde(default)]
    browser_download_url: String,
}

struct WinHttpHandle(*mut c_void);

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn parse_version(value: &str) -> Option<(u32, u32, u32)> {
    let trimmed = value.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?.trim();
    if core.is_empty() {
        return None;
    }
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts
        .next()
        .map(|part| part.parse::<u32>().ok())
        .unwrap_or(Some(0))?;
    let patch = parts
        .next()
        .map(|part| part.parse::<u32>().ok())
        .unwrap_or(Some(0))?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_version(current), parse_version(latest)) {
        (Some(current), Some(latest)) => latest > current,
        _ => false,
    }
}

fn display_version(tag: &str) -> String {
    let trimmed = tag.trim();
    if trimmed.starts_with('v') || trimmed.starts_with('V') {
        trimmed.to_string()
    } else {
        format!("v{trimmed}")
    }
}

pub fn parse_release_json(body: &str, current_version: &str) -> Result<UpdateInfo> {
    let release: ReleaseResponse =
        serde_json::from_str(body).context("解析 GitHub Release 信息失败")?;
    let tag = release.tag_name.trim();
    if tag.is_empty() {
        bail!("GitHub Release 信息缺少版本号");
    }
    let html_url = release.html_url.trim();
    if html_url.is_empty() {
        bail!("GitHub Release 信息缺少发布页面地址");
    }
    let download_url = release
        .assets
        .iter()
        .find(|asset| asset.name.trim().eq_ignore_ascii_case("Snapshot.exe"))
        .or_else(|| {
            release
                .assets
                .iter()
                .find(|asset| asset.name.to_ascii_lowercase().ends_with(".exe"))
        })
        .map(|asset| asset.browser_download_url.trim().to_string())
        .filter(|url| url.starts_with("https://"));
    let notes = release
        .body
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .join("  ");
    let notes: String = notes.chars().take(180).collect();
    let current = current_version
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();
    let latest = tag.trim_start_matches(['v', 'V']).to_string();
    Ok(UpdateInfo {
        has_update: is_newer_version(&current, &latest),
        current,
        latest_display: display_version(tag),
        latest,
        html_url: html_url.to_string(),
        download_url,
        release_name: release
            .name
            .unwrap_or_default()
            .trim()
            .trim_start_matches(['v', 'V'])
            .to_string(),
        published_at: release.published_at.unwrap_or_default().trim().to_string(),
        notes,
    })
}

fn fetch_latest_release_json() -> Result<String> {
    unsafe {
        let session = WinHttpOpen(
            w!("Snapshot-UpdateChecker/1.0"),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            bail!("初始化 WinHTTP 失败");
        }
        let session = WinHttpHandle(session);
        WinHttpSetTimeouts(session.0, 5_000, 5_000, 8_000, 10_000)
            .context("设置更新检查网络超时失败")?;

        let connection = WinHttpConnect(session.0, w!("api.github.com"), 443, 0);
        if connection.is_null() {
            bail!("连接 GitHub API 失败");
        }
        let connection = WinHttpHandle(connection);

        let request = WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            w!("/repos/Luziboo-Code/Snapshot/releases/latest"),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if request.is_null() {
            bail!("创建更新检查请求失败");
        }
        let request = WinHttpHandle(request);

        WinHttpSendRequest(request.0, None, None, 0, 0, 0).context("发送更新检查请求失败")?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).context("读取更新检查响应失败")?;

        let mut status = 0u32;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        let mut index = 0u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut c_void),
            &mut status_len,
            &mut index,
        )
        .context("读取更新检查 HTTP 状态码失败")?;
        if status != 200 {
            if status == 403 || status == 429 {
                bail!("GitHub API 请求受限（HTTP {status}），请稍后手动重试");
            }
            bail!("GitHub API 返回 HTTP {status}");
        }

        let mut body = Vec::new();
        let mut buffer = [0u8; 8192];
        loop {
            let mut read = 0u32;
            let result = WinHttpReadData(
                request.0,
                buffer.as_mut_ptr() as *mut c_void,
                buffer.len() as u32,
                &mut read,
            );
            if let Err(err) = result {
                if body.is_empty() {
                    return Err(anyhow!(err)).context("读取更新检查响应内容失败");
                }
                break;
            }
            if read == 0 {
                break;
            }
            body.extend_from_slice(&buffer[..read as usize]);
            if body.len() > MAX_RESPONSE_BYTES {
                bail!("更新检查响应过大");
            }
        }
        String::from_utf8(body).context("更新检查响应不是有效的 UTF-8")
    }
}

pub fn check_for_updates() -> Result<UpdateInfo> {
    let body = fetch_latest_release_json()?;
    parse_release_json(&body, env!("CARGO_PKG_VERSION"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_comparison_handles_prefix_and_components() {
        assert!(is_newer_version("0.4.0", "v0.5.0"));
        assert!(is_newer_version("0.4.0", "0.4.1"));
        assert!(is_newer_version("0.9.9", "1.0.0"));
        assert!(is_newer_version("0.4.0", "v0.5.0-rc1"));
        assert!(!is_newer_version("0.4.0", "v0.4.0"));
        assert!(!is_newer_version("0.5.0", "v0.4.9"));
        assert!(!is_newer_version("0.4.0", "not-a-version"));
    }

    #[test]
    fn parses_latest_release_json() {
        let body = r###"{
            "tag_name": "v0.5.0",
            "html_url": "https://github.com/Luziboo-Code/Snapshot/releases/tag/v0.5.0",
            "name": "Snapshot v0.5.0",
            "published_at": "2026-12-21T10:00:00Z",
            "body": "## Snapshot v0.5.0\n\n- 新功能",
            "assets": [
                {"name": "Snapshot.exe", "browser_download_url": "https://github.com/Luziboo-Code/Snapshot/releases/download/v0.5.0/Snapshot.exe"},
                {"name": "Snapshot.exe.sha256", "browser_download_url": "https://github.com/Luziboo-Code/Snapshot/releases/download/v0.5.0/Snapshot.exe.sha256"}
            ]
        }"###;
        let info = parse_release_json(body, "0.4.0").unwrap();
        assert!(info.has_update);
        assert_eq!(info.latest, "0.5.0");
        assert_eq!(info.latest_display, "v0.5.0");
        assert_eq!(
            info.download_url.as_deref(),
            Some("https://github.com/Luziboo-Code/Snapshot/releases/download/v0.5.0/Snapshot.exe")
        );
        assert!(info.notes.contains("新功能"));
    }

    #[test]
    fn parses_current_release_as_up_to_date() {
        let body = r#"{
            "tag_name": "v0.4.0",
            "html_url": "https://github.com/Luziboo-Code/Snapshot/releases/tag/v0.4.0",
            "assets": []
        }"#;
        let info = parse_release_json(body, "0.4.0").unwrap();
        assert!(!info.has_update);
        assert_eq!(info.latest, "0.4.0");
    }

    #[test]
    #[ignore = "hits GitHub API over the network"]
    fn real_network_update_check() {
        let info = check_for_updates().unwrap();
        println!("{info:?}");
        assert!(!info.latest.is_empty());
        assert!(
            info.html_url
                .starts_with("https://github.com/Luziboo-Code/Snapshot/")
        );
    }
}
