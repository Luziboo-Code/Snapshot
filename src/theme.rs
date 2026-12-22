use gpui::{FontFeatures, FontWeight, Rgba, rgb};
use std::sync::Arc;

pub const FONT_FAMILY: &str = "Noto Sans SC";
pub const FONT_MONO: &str = "Consolas";

pub fn tabular_nums() -> FontFeatures {
    FontFeatures(Arc::new(vec![
        ("tnum".to_string(), 1),
        ("lnum".to_string(), 1),
    ]))
}

pub fn bg() -> Rgba {
    rgb(0xEEF1F5)
}

pub fn sidebar_bg() -> Rgba {
    rgb(0xF6F8FB)
}

pub fn panel() -> Rgba {
    rgb(0xFFFFFF)
}

pub fn panel_alt() -> Rgba {
    rgb(0xF5F7FA)
}

pub fn hover() -> Rgba {
    rgb(0xEBEFF5)
}

pub fn border() -> Rgba {
    rgb(0xE1E6EE)
}

pub fn border_strong() -> Rgba {
    rgb(0xC9D2DF)
}

pub fn text() -> Rgba {
    rgb(0x121826)
}

pub fn text2() -> Rgba {
    rgb(0x4B5565)
}

pub fn text3() -> Rgba {
    rgb(0x8A95A6)
}

pub fn accent() -> Rgba {
    rgb(0x2F56D6)
}

pub fn accent_hover() -> Rgba {
    rgb(0x2445B8)
}

pub fn accent_soft() -> Rgba {
    rgb(0xEBF0FF)
}

pub fn accent_soft_hover() -> Rgba {
    rgb(0xDCE5FF)
}

pub fn success() -> Rgba {
    rgb(0x0F7B5A)
}

pub fn success_soft() -> Rgba {
    rgb(0xE7F6F0)
}

pub fn warn() -> Rgba {
    rgb(0xAD5A0B)
}

pub fn warn_soft() -> Rgba {
    rgb(0xFFF4E4)
}

pub fn danger() -> Rgba {
    rgb(0xBF3434)
}

pub fn danger_hover() -> Rgba {
    rgb(0x9E2B2B)
}

pub fn danger_soft() -> Rgba {
    rgb(0xFCECEC)
}

pub fn record_soft() -> Rgba {
    rgb(0xFCECEC)
}

pub fn preview_bg() -> Rgba {
    rgb(0x101724)
}

pub fn preview_text() -> Rgba {
    rgb(0xD6DEE9)
}

pub fn preview_muted() -> Rgba {
    rgb(0x748196)
}

pub fn scrollbar_track() -> Rgba {
    rgb(0xE8ECF2)
}

pub fn scrollbar_thumb() -> Rgba {
    rgb(0xB8C2D1)
}

pub fn scrollbar_thumb_hover() -> Rgba {
    rgb(0x7C8BA1)
}

pub fn console_bg() -> Rgba {
    rgb(0x0C111A)
}

pub fn console_panel() -> Rgba {
    rgb(0x141C29)
}

pub fn console_border() -> Rgba {
    rgb(0x243247)
}

pub fn console_text() -> Rgba {
    rgb(0xE3E9F2)
}

pub fn console_muted() -> Rgba {
    rgb(0x7E8CA0)
}

pub fn console_accent() -> Rgba {
    rgb(0x8AB4FF)
}

pub fn console_success() -> Rgba {
    rgb(0x7EE0B8)
}

pub fn console_warn() -> Rgba {
    rgb(0xFFD27A)
}

pub fn console_error() -> Rgba {
    rgb(0xFFA6A6)
}

pub const WEIGHT_MEDIUM: FontWeight = FontWeight::MEDIUM;
pub const WEIGHT_SEMI: FontWeight = FontWeight::SEMIBOLD;
pub const WEIGHT_BOLD: FontWeight = FontWeight::BOLD;
