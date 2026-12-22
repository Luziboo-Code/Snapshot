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
    rgb(0xF4F4F5)
}

pub fn panel() -> Rgba {
    rgb(0xFFFFFF)
}

pub fn panel_alt() -> Rgba {
    rgb(0xF7F7F8)
}

pub fn hover() -> Rgba {
    rgb(0xEFEFF1)
}

pub fn border() -> Rgba {
    rgb(0xE7E7EA)
}

pub fn border_strong() -> Rgba {
    rgb(0xD4D4D8)
}

pub fn text() -> Rgba {
    rgb(0x18181B)
}

pub fn text2() -> Rgba {
    rgb(0x52525B)
}

pub fn text3() -> Rgba {
    rgb(0xA1A1AA)
}

pub fn accent() -> Rgba {
    rgb(0x2563EB)
}

pub fn accent_hover() -> Rgba {
    rgb(0x1D4ED8)
}

pub fn accent_soft() -> Rgba {
    rgb(0xEEF4FF)
}

pub fn accent_soft_hover() -> Rgba {
    rgb(0xE2ECFF)
}

pub fn success() -> Rgba {
    rgb(0x15803D)
}

pub fn success_soft() -> Rgba {
    rgb(0xF0FDF4)
}

pub fn warn() -> Rgba {
    rgb(0xB45309)
}

pub fn warn_soft() -> Rgba {
    rgb(0xFFFBEB)
}

pub fn danger() -> Rgba {
    rgb(0xB91C1C)
}

pub fn danger_hover() -> Rgba {
    rgb(0x991B1B)
}

pub fn danger_soft() -> Rgba {
    rgb(0xFEF2F2)
}

pub fn record_soft() -> Rgba {
    rgb(0xFEF2F2)
}

pub fn preview_bg() -> Rgba {
    rgb(0x0E0E10)
}

pub fn preview_text() -> Rgba {
    rgb(0xD4D4D8)
}

pub fn preview_muted() -> Rgba {
    rgb(0x71717A)
}

pub fn scrollbar_track() -> Rgba {
    rgb(0xECECEE)
}

pub fn scrollbar_thumb() -> Rgba {
    rgb(0xC4C4C8)
}

pub fn scrollbar_thumb_hover() -> Rgba {
    rgb(0x8A8A93)
}

pub fn console_bg() -> Rgba {
    rgb(0x0D0D0F)
}

pub fn console_panel() -> Rgba {
    rgb(0x161618)
}

pub fn console_border() -> Rgba {
    rgb(0x27272A)
}

pub fn console_text() -> Rgba {
    rgb(0xE4E4E7)
}

pub fn console_muted() -> Rgba {
    rgb(0x8B8B93)
}

pub fn console_accent() -> Rgba {
    rgb(0x93C5FD)
}

pub fn console_success() -> Rgba {
    rgb(0x86EFAC)
}

pub fn console_warn() -> Rgba {
    rgb(0xFCD34D)
}

pub fn console_error() -> Rgba {
    rgb(0xFCA5A5)
}

pub const WEIGHT_MEDIUM: FontWeight = FontWeight::MEDIUM;
pub const WEIGHT_SEMI: FontWeight = FontWeight::SEMIBOLD;
pub const WEIGHT_BOLD: FontWeight = FontWeight::BOLD;
