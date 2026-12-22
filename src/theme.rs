//! Цвета Windows 11 (значения из WinUI 3), тёмные и светлые. Тема — как у панели задач и
//! её всплывающих панелей (громкость, календарь), акцентный цвет — из настроек Windows.

use crate::settings::{read_bytes, read_u32};

/// 0xAARRGGBB, альфа не умножена.
pub type Color = u32;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Theme {
    pub dark: bool,
    pub window: Color,
    pub card: Color,
    pub card_stroke: Color,
    pub text: Color,
    pub text2: Color,
    pub text3: Color,
    pub track: Color,
    pub hover: Color,
    pub accent: Color,
    pub good: Color,
    pub warn: Color,
    pub hot: Color,
}

const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const ACCENT: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent";

impl Theme {
    pub fn current() -> Theme {
        let dark = read_u32(PERSONALIZE, "SystemUsesLightTheme") != Some(1);
        // Палитра: восемь цветов RGBA от светлого к тёмному. WinUI берёт для тёмной темы второй, для светлой — пятый.
        let accent = read_bytes(ACCENT, "AccentPalette").and_then(|p| {
            let c = p.get(if dark { 4..8 } else { 16..20 })?;
            Some(u32::from_be_bytes([0xFF, c[0], c[1], c[2]]))
        });
        Theme { accent: accent.unwrap_or(Theme::new(dark).accent), ..Theme::new(dark) }
    }

    pub fn new(dark: bool) -> Theme {
        if dark {
            Theme {
                dark,
                window: 0xFF20_2020,
                card: 0x0DFF_FFFF,
                card_stroke: 0x1900_0000,
                text: 0xFFFF_FFFF,
                text2: 0xC5FF_FFFF,
                text3: 0x87FF_FFFF,
                track: 0x26FF_FFFF,
                hover: 0x0FFF_FFFF,
                accent: 0xFF60_CDFF,
                good: 0xFF6C_CB5F,
                warn: 0xFFFC_E100,
                hot: 0xFFFF_99A4,
            }
        } else {
            Theme {
                dark,
                window: 0xFFF3_F3F3,
                card: 0xB3FF_FFFF,
                card_stroke: 0x0F00_0000,
                text: 0xE400_0000,
                text2: 0x9E00_0000,
                text3: 0x7200_0000,
                track: 0x1A00_0000,
                hover: 0x0900_0000,
                accent: 0xFF00_5FB8,
                good: 0xFF0F_7B0F,
                warn: 0xFF9D_5D00,
                hot: 0xFFC4_2B1C,
            }
        }
    }
}
