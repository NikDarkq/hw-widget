//! Рисование окна: Direct2D и DirectWrite, как у самой Windows. Рисует процессор, а не видеокарта:
//! окно маленькое, меняется раз в секунду, и так виджет не занимает видеопамять и не будит карту ноутбука.

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::core::{HSTRING, Result, w};
use windows_numerics::Vector2;
use windows_sys::Win32::Foundation::RECT as Zone;

use crate::model::{Cpu, Disk, Gpu, Snapshot};
use crate::text::{num, tr};
use crate::theme::{Color, Theme};

/// Размеры — в единицах 1/96 дюйма; на экране умножаются на масштаб монитора.
pub const WIDTH: f32 = 300.0;
const PAD: f32 = 8.0;
const CARD_PAD: f32 = 12.0;
const GAP: f32 = 4.0;
const BUTTON: f32 = 28.0;

/// Знаки шрифта значков Windows (Segoe Fluent Icons, в Windows 10 — Segoe MDL2 Assets).
const ICON_PIN: &str = "\u{E718}";
const ICON_PINNED: &str = "\u{E842}";
const ICON_HIDE: &str = "\u{E921}";
const ICON_AGENT: &str = "\u{E99A}";

/// Отступ от предельной температуры процессора, °C: ближе — жёлтый, ещё ближе — красный.
const CPU_WARN_BELOW: f64 = 20.0;
const CPU_HOT_BELOW: f64 = 8.0;
/// Предел процессора, если сам он его не сообщает (AMD): у Ryzen это 90–95 °C.
const CPU_LIMIT_C: f64 = 95.0;
const GPU_WARN_C: f64 = 80.0;
const GPU_HOT_C: f64 = 88.0;
const DISK_WARN_C: f64 = 55.0;
const DISK_HOT_C: f64 = 65.0;
/// Ресурса SSD осталось столько или меньше — пора присматривать замену.
const LIFE_LOW_PCT: u32 = 10;

/// Больше ядер в строку не помещается — вместо чисел показываем разброс.
const CORES_IN_ROW: usize = 6;

/// Что сделать по щелчку.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    Pin,
    Hide,
    Elevate,
    Connect,
}

/// Всё, что видно в окне.
pub struct View<'a> {
    pub snapshot: &'a Snapshot,
    /// Имя агента, чем он занят, на связи ли он сейчас.
    pub agent: Option<(String, String, bool)>,
    /// Ответ на только что сделанный щелчок («Скопировано…») вместо строки агента.
    pub notice: Option<&'a str>,
    pub on_top: bool,
    pub hover: Option<Action>,
    /// Снимку больше нескольких секунд: сборщик завис.
    pub stale_s: Option<u64>,
}

pub struct Painter {
    target: ID2D1DCRenderTarget,
    fonts: Fonts,
    dwrite: IDWriteFactory,
    theme: Theme,
    dpi: f32,
    dc: HDC,
    bitmap: HBITMAP,
    bits: *mut u8,
    /// Пиксели.
    size: (i32, i32),
}

struct Fonts {
    small: IDWriteTextFormat,
    small_bold: IDWriteTextFormat,
    body: IDWriteTextFormat,
    big: IDWriteTextFormat,
    icons: IDWriteTextFormat,
    /// Цифры одной ширины: иначе числа, меняясь каждую секунду, дёргали бы строку.
    even_digits: IDWriteTypography,
}

impl Painter {
    pub fn new(theme: Theme, dpi: f32) -> Result<Painter> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let target = d2d.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                ..Default::default()
            })?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let fonts = Fonts::new(&dwrite)?;
            let mut p = Painter {
                target,
                fonts,
                dwrite,
                theme,
                dpi,
                dc: CreateCompatibleDC(None),
                bitmap: HBITMAP::default(),
                bits: std::ptr::null_mut(),
                size: (0, 0),
            };
            p.resize(400.0)?;
            Ok(p)
        }
    }

    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
    }

    pub fn dpi(&self) -> f32 {
        self.dpi
    }

    pub fn set_dpi(&mut self, dpi: f32) -> Result<()> {
        if dpi == self.dpi {
            return Ok(());
        }
        self.dpi = dpi;
        self.resize(400.0)
    }

    fn px(&self, dip: f32) -> i32 {
        (dip * self.dpi / 96.0).ceil() as i32
    }

    fn resize(&mut self, height: f32) -> Result<()> {
        let size = (self.px(WIDTH), self.px(height));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.0,
                biHeight: -size.1, // минус — строки сверху вниз
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(self.dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            SelectObject(self.dc, bitmap.into());
            let _ = DeleteObject(self.bitmap.into());
            (self.bitmap, self.bits, self.size) = (bitmap, bits.cast(), size);
            self.target.BindDC(self.dc, &RECT { left: 0, top: 0, right: size.0, bottom: size.1 })?;
            self.target.SetDpi(self.dpi, self.dpi);
        }
        Ok(())
    }

    /// Рисует окно в память. Возвращает его размер в пикселях и места, на которые можно нажать.
    pub fn draw(&mut self, view: &View) -> Result<((i32, i32), Vec<(Zone, Action)>)> {
        loop {
            let (height, zones) = self.pass(view)?;
            if self.px(height) <= self.size.1 {
                let zones = zones.into_iter().map(|(r, a)| (self.to_px(r), a)).collect();
                return Ok(((self.size.0, self.px(height)), zones));
            }
            self.resize(height)?; // не влезло (много видеокарт или дисков): берём холст больше
        }
    }

    fn to_px(&self, r: D2D_RECT_F) -> Zone {
        Zone { left: self.px(r.left), top: self.px(r.top), right: self.px(r.right), bottom: self.px(r.bottom) }
    }

    pub fn blit(&self, to: HDC, (w, h): (i32, i32)) {
        unsafe {
            let _ = BitBlt(to, 0, 0, w, h, Some(self.dc), 0, 0, SRCCOPY);
        }
    }

    fn pass(&self, view: &View) -> Result<(f32, Vec<(D2D_RECT_F, Action)>)> {
        unsafe {
            self.target.BeginDraw();
            self.target.Clear(Some(&color(self.theme.window)));
            let brush = self.target.CreateSolidColorBrush(&color(0), None)?;
            let mut c = Canvas { p: self, t: self.theme, brush, y: PAD, measuring: false, zones: Vec::new() };
            c.window(view);
            let done = (c.y + PAD - GAP, c.zones);
            self.target.EndDraw(None, None)?;
            Ok(done)
        }
    }
}

impl Drop for Painter {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bitmap.into());
        }
    }
}

impl Fonts {
    fn new(dw: &IDWriteFactory) -> Result<Fonts> {
        // Новые шрифты есть только в Windows 11.
        let first = |names: [&'static str; 2]| -> &'static str { if has_family(dw, names[0]) { names[0] } else { names[1] } };
        let small = first(["Segoe UI Variable Small", "Segoe UI"]);
        let text = first(["Segoe UI Variable Text", "Segoe UI"]);
        let big = first(["Segoe UI Variable Display", "Segoe UI"]);
        let icons = first(["Segoe Fluent Icons", "Segoe MDL2 Assets"]);
        let make = |family: &str, size: f32, weight: DWRITE_FONT_WEIGHT| -> Result<IDWriteTextFormat> {
            unsafe {
                let f = dw.CreateTextFormat(&HSTRING::from(family), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!(""))?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                let trimming = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
                f.SetTrimming(&trimming, &dw.CreateEllipsisTrimmingSign(&f)?)?;
                Ok(f)
            }
        };
        let even_digits = unsafe {
            let t = dw.CreateTypography()?;
            t.AddFontFeature(DWRITE_FONT_FEATURE { nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, parameter: 1 })?;
            t
        };
        Ok(Fonts {
            even_digits,
            small: make(small, 12.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            small_bold: make(small, 12.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            body: make(text, 14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            big: make(big, 28.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            icons: make(icons, 12.0, DWRITE_FONT_WEIGHT_NORMAL)?,
        })
    }
}

fn has_family(dw: &IDWriteFactory, name: &str) -> bool {
    let (mut fonts, mut index, mut exists) = (None, 0, Default::default());
    unsafe {
        let _ = dw.GetSystemFontCollection(&mut fonts, false);
        fonts.is_some_and(|f: IDWriteFontCollection| f.FindFamilyName(&HSTRING::from(name), &mut index, &mut exists).is_ok()) && exists.as_bool()
    }
}

fn color(c: Color) -> D2D1_COLOR_F {
    let part = |shift: u32| ((c >> shift) & 0xFF) as f32 / 255.0;
    D2D1_COLOR_F { a: part(24), r: part(16), g: part(8), b: part(0) }
}

struct Canvas<'a> {
    p: &'a Painter,
    t: Theme,
    brush: ID2D1SolidColorBrush,
    /// Верх следующей строки.
    y: f32,
    /// Первый проход карточки: только узнать высоту.
    measuring: bool,
    zones: Vec<(D2D_RECT_F, Action)>,
}

impl Canvas<'_> {
    fn window(&mut self, v: &View) {
        self.title(v);
        let s = v.snapshot;
        if s.unix_time == 0 {
            self.card(|c| c.line(tr("Собираю показания…", "Reading sensors…"), c.t.text2));
            return;
        }
        // Сверху: внизу предупреждение оказалось бы за краем экрана, если виджет стоит у нижнего края.
        if let Some(age) = v.stale_s {
            self.card(|c| c.line(&format!("{} {age} {}", tr("Данные устарели:", "Stale data:"), tr("с", "s")), c.t.hot));
        }
        self.card(|c| c.cpu(s));
        for g in &s.gpus {
            self.card(|c| c.gpu(g));
        }
        self.card(|c| c.rest(s));
        self.agent(v);
    }

    fn title(&mut self, v: &View) {
        self.text("HW Widget", &self.p.fonts.small, self.t.text2, PAD + 4.0, WIDTH, BUTTON);
        let mut right = WIDTH - PAD;
        for (icon, action, tint) in [
            (ICON_HIDE, Action::Hide, self.t.text2),
            (if v.on_top { ICON_PINNED } else { ICON_PIN }, Action::Pin, if v.on_top { self.t.accent } else { self.t.text2 }),
        ] {
            let r = rect(right - BUTTON - 4.0, self.y, BUTTON + 4.0, BUTTON);
            if v.hover == Some(action) {
                self.fill(r, 4.0, self.t.hover);
            }
            let w = self.width(icon, &self.p.fonts.icons);
            self.text(icon, &self.p.fonts.icons, tint, (r.left + r.right - w) / 2.0, WIDTH, BUTTON);
            self.zones.push((r, action));
            right = r.left - 2.0;
        }
        self.y += BUTTON + GAP;
    }

    fn cpu(&mut self, s: &Snapshot) {
        let c = &s.cpu;
        let limit = c.tjmax_c.map_or(CPU_LIMIT_C, f64::from);
        let (warn, hot) = (limit - CPU_WARN_BELOW, limit - CPU_HOT_BELOW);
        let mut facts = vec![ghz(c.avg_mhz), pct(c.load_pct)];
        facts.extend(c.package_w.map(watts));
        self.head(&short_cpu(&c.name), &facts, c.package_c.or(c.max_core_c), warn, hot);
        self.bar(c.load_pct);
        self.temperatures(c, warn, hot);
        if c.throttling == Some(true) {
            self.line(tr("Перегрев: процессор сбрасывает частоту", "Overheating: the CPU is slowing down"), self.t.hot);
        }
        if c.package_c.is_none() && c.max_core_c.is_none() {
            if !s.admin {
                self.link(tr("Показать температуру (права админа)", "Show temperature (needs admin)"), Action::Elevate);
            } else if c.no_driver {
                self.line(tr("Нет PawnIO: переустановите виджет", "No PawnIO driver: reinstall the widget"), self.t.text2);
            } else {
                self.line(tr("Датчики процессора не ответили", "The CPU sensors did not answer"), self.t.text2);
            }
        }
    }

    /// Ядра Intel или кристаллы AMD.
    fn temperatures(&mut self, c: &Cpu, warn: f64, hot: f64) {
        let known: Vec<f64> = if c.cores_c.is_empty() { c.chiplets_c.clone() } else { c.cores_c.iter().flatten().copied().collect() };
        if known.is_empty() {
            return;
        }
        let label = if c.cores_c.is_empty() { tr("Кристаллы", "Chiplets") } else { tr("Ядра", "Cores") };
        let mut x = self.left();
        x += self.text(label, &self.p.fonts.small, self.t.text2, x, WIDTH, 18.0) + 10.0;
        if known.len() <= CORES_IN_ROW {
            for t in known {
                x += self.text(&degrees(t), &self.p.fonts.small, heat(&self.t, t, warn, hot), x, WIDTH, 18.0) + 10.0;
            }
        } else {
            let (lo, hi) = known.iter().fold((f64::MAX, f64::MIN), |(lo, hi), &t| (lo.min(t), hi.max(t)));
            self.text(&format!("{lo:.0}–{}", degrees(hi)), &self.p.fonts.small, heat(&self.t, hi, warn, hot), x, WIDTH, 18.0);
        }
        self.y += 18.0;
    }

    fn gpu(&mut self, g: &Gpu) {
        let mut facts: Vec<String> = g.core_mhz.map(|m| format!("{m} {}", tr("МГц", "MHz"))).into_iter().collect();
        facts.push(if g.asleep { tr("спит", "asleep").into() } else { pct(g.load_pct) });
        facts.extend(g.power_w.map(watts));
        self.head(&short_gpu(&g.name), &facts, g.temp_c, GPU_WARN_C, GPU_HOT_C);
        self.bar(g.load_pct);
        let mut more = Vec::new();
        if let (Some(used), Some(total)) = (g.vram_used_mb, g.vram_total_mb) {
            more.push(format!("{} {}", "VRAM", of_gb(used, total)));
        }
        match (g.fan_pct, g.fan_rpm) {
            (Some(p), _) => more.push(format!("{} {}", tr("вентилятор", "fan"), pct(Some(p as f64)))),
            (None, Some(r)) => more.push(format!("{} {r} {}", tr("вент.", "fan"), tr("об/мин", "rpm"))),
            _ => {}
        }
        if !more.is_empty() {
            self.line(&more.join(" · "), self.t.text2);
        }
    }

    fn rest(&mut self, s: &Snapshot) {
        if let (Some(used), Some(total)) = (s.ram.used_mb, s.ram.total_mb) {
            self.pair(tr("Память", "Memory"), &of_gb(used, total), self.t.text);
            self.bar(Some(used as f64 / total as f64 * 100.0));
        }
        for d in &s.disks {
            self.disk(d);
        }
        if let (Some(down), Some(up)) = (s.net.down_mbit_s, s.net.up_mbit_s) {
            self.pair(tr("Сеть", "Network"), &format!("↓ {}  ↑ {} {}", num(down, 1), num(up, 1), tr("Мбит/с", "Mbit/s")), self.t.text);
        }
        if let Some(b) = &s.battery {
            let charge = pct(b.charge_pct.map(f64::from));
            let plugged = if b.plugged_in { tr(", от сети", ", plugged in") } else { "" };
            self.pair(tr("Батарея", "Battery"), &format!("{charge}{plugged}"), self.t.text);
        }
    }

    /// Название, износ и температура, а под ними — что с диском не так.
    fn disk(&mut self, d: &Disk) {
        let font = &self.p.fonts.small;
        let temp = d.temp_c.map_or("—".into(), degrees);
        let mut right = self.right() - self.width(&temp, font);
        self.text(&temp, font, d.temp_c.map_or(self.t.text3, |t| heat(&self.t, t, DISK_WARN_C, DISK_HOT_C)), right, WIDTH, 20.0);
        if let Some(wear) = wear(d) {
            let wear = format!("{wear} · ");
            right -= self.width(&wear, font);
            let low = d.life_left_pct.is_some_and(|left| left <= LIFE_LOW_PCT);
            self.text(&wear, font, if low { self.t.warn } else { self.t.text }, right, WIDTH, 20.0);
        }
        self.text(&d.name, font, self.t.text2, self.left(), right - 8.0, 20.0);
        self.y += 20.0;
        if d.failing == Some(true) {
            self.line(tr("Диск сообщает о сбое: сохраните важное", "Disk reports a problem: back up your data"), self.t.hot);
        } else if let Some(n) = d.bad_sectors.filter(|&n| n > 0) {
            self.line(&format!("{} {}", tr("Битых секторов:", "Bad sectors:"), grouped(n)), self.t.warn);
        }
    }

    fn agent(&mut self, v: &View) {
        if let Some(notice) = v.notice {
            self.card(|c| c.line(notice, c.t.text));
            return;
        }
        let Some((name, state, live)) = &v.agent else {
            self.card(|c| c.link(tr("Подключить ИИ-агента", "Connect an AI agent"), Action::Connect));
            return;
        };
        self.card(|c| {
            let x = c.left();
            c.text(ICON_AGENT, &c.p.fonts.icons, if *live { c.t.good } else { c.t.text3 }, x, WIDTH, 18.0);
            let state_w = c.width(state, &c.p.fonts.small);
            let right = c.right();
            c.text(name, &c.p.fonts.small_bold, c.t.text, x + 22.0, right - state_w - 8.0, 18.0);
            c.text(state, &c.p.fonts.small, if *live { c.t.good } else { c.t.text2 }, right - state_w, WIDTH, 18.0);
            c.y += 18.0;
        });
    }

    /// Карточка: содержимое проходит дважды — сначала узнать высоту, потом нарисовать поверх подложки.
    fn card(&mut self, mut content: impl FnMut(&mut Self)) {
        let top = self.y;
        self.measuring = true;
        self.y = top + CARD_PAD - 2.0;
        content(self);
        self.measuring = false;
        let r = rect(PAD, top, WIDTH - 2.0 * PAD, self.y + CARD_PAD - 2.0 - top);
        self.fill(r, 6.0, self.t.card);
        self.stroke(r, 6.0, self.t.card_stroke);
        self.y = top + CARD_PAD - 2.0;
        content(self);
        self.y = r.bottom + GAP;
    }

    /// Название и показания слева, крупная температура справа.
    fn head(&mut self, name: &str, facts: &[String], temp: Option<f64>, warn: f64, hot: f64) {
        let big = temp.map_or("—".into(), degrees);
        let w = self.width(&big, &self.p.fonts.big);
        let tint = temp.map_or(self.t.text3, |t| heat(&self.t, t, warn, hot));
        let right = self.right();
        self.text(&big, &self.p.fonts.big, tint, right - w, WIDTH, 38.0);
        self.text(name, &self.p.fonts.body, self.t.text, self.left(), right - w - 8.0, 20.0);
        self.y += 20.0;
        self.text(&facts.join(" · "), &self.p.fonts.small, self.t.text2, self.left(), right - w - 8.0, 18.0);
        self.y += 18.0;
    }

    fn line(&mut self, s: &str, tint: Color) {
        self.text(s, &self.p.fonts.small, tint, self.left(), self.right(), 18.0);
        self.y += 18.0;
    }

    fn link(&mut self, s: &str, action: Action) {
        let w = self.text(s, &self.p.fonts.small, self.t.accent, self.left(), self.right(), 18.0);
        if !self.measuring {
            self.zones.push((rect(self.left(), self.y, w, 18.0), action));
        }
        self.y += 18.0;
    }

    fn pair(&mut self, label: &str, value: &str, tint: Color) {
        let w = self.width(value, &self.p.fonts.small);
        self.text(value, &self.p.fonts.small, tint, self.right() - w, WIDTH, 20.0);
        self.text(label, &self.p.fonts.small, self.t.text2, self.left(), self.right() - w - 8.0, 20.0);
        self.y += 20.0;
    }

    /// Полоска загрузки.
    fn bar(&mut self, pct: Option<f64>) {
        let r = rect(self.left(), self.y + 4.0, self.right() - self.left(), 4.0);
        self.fill(r, 2.0, self.t.track);
        if let Some(p) = pct {
            let w = (r.right - r.left) * (p.clamp(0.0, 100.0) / 100.0) as f32;
            if w >= 1.0 {
                self.fill(D2D_RECT_F { right: r.left + w, ..r }, 2.0, self.t.accent);
            }
        }
        self.y += 12.0;
    }

    fn left(&self) -> f32 {
        PAD + CARD_PAD
    }

    fn right(&self) -> f32 {
        WIDTH - PAD - CARD_PAD
    }

    /// Рисует строку от `x`, обрезая у `right`; возвращает её ширину.
    fn text(&self, s: &str, font: &IDWriteTextFormat, tint: Color, x: f32, right: f32, height: f32) -> f32 {
        let Ok((layout, width)) = self.lay_out(s, font, right - x, height) else { return 0.0 };
        if !self.measuring {
            unsafe {
                self.brush.SetColor(&color(tint));
                self.p.target.DrawTextLayout(Vector2 { x, y: self.y }, &layout, &self.brush, D2D1_DRAW_TEXT_OPTIONS_CLIP);
            }
        }
        width
    }

    fn width(&self, s: &str, font: &IDWriteTextFormat) -> f32 {
        self.lay_out(s, font, f32::MAX, 0.0).map_or(0.0, |(_, width)| width.ceil())
    }

    fn lay_out(&self, s: &str, font: &IDWriteTextFormat, max_width: f32, height: f32) -> Result<(IDWriteTextLayout, f32)> {
        let units: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let layout = self.p.dwrite.CreateTextLayout(&units, font, max_width.max(0.0), height)?;
            layout.SetTypography(&self.p.fonts.even_digits, DWRITE_TEXT_RANGE { startPosition: 0, length: units.len() as u32 })?;
            let mut m = Default::default();
            layout.GetMetrics(&mut m)?;
            Ok((layout, m.widthIncludingTrailingWhitespace))
        }
    }

    fn fill(&self, r: D2D_RECT_F, radius: f32, tint: Color) {
        if !self.measuring {
            unsafe {
                self.brush.SetColor(&color(tint));
                self.p.target.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, &self.brush);
            }
        }
    }

    fn stroke(&self, r: D2D_RECT_F, radius: f32, tint: Color) {
        let r = D2D_RECT_F { left: r.left + 0.5, top: r.top + 0.5, right: r.right - 0.5, bottom: r.bottom - 0.5 };
        unsafe {
            self.brush.SetColor(&color(tint));
            self.p.target.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, &self.brush, 1.0, None);
        }
    }
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }
}

fn heat(t: &Theme, v: f64, warn: f64, hot: f64) -> Color {
    if v >= hot {
        t.hot
    } else if v >= warn {
        t.warn
    } else {
        t.text
    }
}

fn degrees(v: f64) -> String {
    format!("{v:.0}°")
}

fn ghz(mhz: Option<f64>) -> String {
    format!("{} {}", mhz.map_or("—".into(), |m| num(m / 1000.0, 2)), tr("ГГц", "GHz"))
}

fn pct(v: Option<f64>) -> String {
    v.map_or("—".into(), |v| format!("{v:.0}")) + tr(" %", "%")
}

/// Остаток ресурса, а если диск его не знает (жёсткие диски) — сколько он отработал.
fn wear(d: &Disk) -> Option<String> {
    let life = d.life_left_pct.map(|left| format!("{} {}", tr("ресурс", "life"), pct(Some(left as f64))));
    life.or(d.power_on_hours.map(|h| format!("{} {}", grouped(h), tr("ч", "h"))))
}

/// Тысячи отделены: по-русски пробелом, по-английски запятой.
fn grouped(n: u32) -> String {
    let digits = n.to_string();
    let mut s = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            s.push_str(tr("\u{A0}", ","));
        }
        s.push(digit);
    }
    s
}

fn watts(v: f64) -> String {
    format!("{v:.0} {}", tr("Вт", "W"))
}

fn of_gb(used_mb: u64, total_mb: u64) -> String {
    let total = total_mb as f64 / 1024.0;
    let digits = if (total - total.round()).abs() < 0.05 { 0 } else { 1 };
    format!("{} / {} {}", num(used_mb as f64 / 1024.0, 1), num(total, digits), tr("ГБ", "GB"))
}

/// «Intel(R) Core(TM) i7-4790K CPU @ 4.00GHz» → «Core i7-4790K».
fn short_cpu(name: &str) -> String {
    let n = name.replace("(R)", "").replace("(TM)", "");
    let n = n.split(" @ ").next().unwrap_or("").split(" with ").next().unwrap_or("").split(" w/ ").next().unwrap_or("");
    let noise = |w: &str| {
        matches!(w, "Intel" | "AMD" | "CPU" | "Processor" | "Gen") || w.ends_with("-Core") || w.ends_with("th") || w.ends_with("rd")
    };
    n.split_whitespace().filter(|w| !noise(w)).collect::<Vec<_>>().join(" ")
}

fn short_gpu(name: &str) -> String {
    let n = name.replace("(R)", "").replace("(TM)", "");
    n.trim_start_matches("NVIDIA ").trim_start_matches("AMD ").trim_start_matches("Intel ").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Battery, Net, Ram, Recent};

    #[test]
    fn cpu_names_are_short() {
        for (full, short) in [
            ("Intel(R) Core(TM) i7-4790K CPU @ 4.00GHz", "Core i7-4790K"),
            ("12th Gen Intel(R) Core(TM) i5-12400F", "Core i5-12400F"),
            ("13th Gen Intel(R) Core(TM) i7-13700K", "Core i7-13700K"),
            ("Intel(R) Core(TM) Ultra 7 265K", "Core Ultra 7 265K"),
            ("Intel(R) Xeon(R) CPU E5-2670 v3 @ 2.30GHz", "Xeon E5-2670 v3"),
            ("AMD Ryzen 7 5800X3D 8-Core Processor", "Ryzen 7 5800X3D"),
            ("AMD Ryzen 5 5600G with Radeon Graphics", "Ryzen 5 5600G"),
            ("AMD Ryzen AI 9 HX 370 w/ Radeon 890M", "Ryzen AI 9 HX 370"),
        ] {
            assert_eq!(short_cpu(full), short);
        }
    }

    #[test]
    fn ssd_shows_its_life_and_hard_disk_its_hours() {
        let disk = |life_left_pct, power_on_hours| Disk { life_left_pct, power_on_hours, ..Default::default() };
        assert_eq!(wear(&disk(Some(84), Some(2_769))).as_deref(), Some("life 84%"));
        assert_eq!(wear(&disk(None, Some(44_073))).as_deref(), Some("44,073 h"));
        assert_eq!(wear(&disk(None, Some(12))).as_deref(), Some("12 h"));
        assert_eq!(wear(&disk(None, None)), None, "диск за чужим драйвером не спрашиваем");
        assert_eq!(grouped(1_234_567), "1,234,567");
    }

    fn desktop() -> Snapshot {
        Snapshot {
            unix_time: 1,
            admin: true,
            cpu: Cpu {
                name: "Intel(R) Core(TM) i5-10400 CPU @ 2.90GHz".into(),
                source: "pawnio".into(),
                package_c: Some(52.0),
                cores_c: [49.0, 52.0, 50.0, 51.0, 48.0, 50.0].map(Some).to_vec(),
                max_core_c: Some(52.0),
                tjmax_c: Some(100),
                avg_mhz: Some(4000.0),
                load_pct: Some(37.0),
                package_w: Some(64.0),
                throttling: Some(false),
                ..Default::default()
            },
            gpus: vec![Gpu {
                name: "NVIDIA GeForce RTX 4070".into(),
                temp_c: Some(44.0),
                core_mhz: Some(1920),
                power_w: Some(41.0),
                fan_pct: Some(30),
                load_pct: Some(8.0),
                vram_used_mb: Some(1950),
                vram_total_mb: Some(12282),
                ..Default::default()
            }],
            ram: Ram { used_mb: Some(13920), total_mb: Some(32684) },
            disks: vec![
                Disk { name: "Samsung SSD 990 PRO 1TB".into(), temp_c: Some(41.0), life_left_pct: Some(96), power_on_hours: Some(3_120), ..Default::default() },
                Disk { name: "ST2000DM008-2UB102".into(), temp_c: Some(33.0), power_on_hours: Some(21_480), bad_sectors: Some(0), ..Default::default() },
            ],
            net: Net { down_mbit_s: Some(1.2), up_mbit_s: Some(0.3) },
            recent: vec![Recent::default()],
            ..Default::default()
        }
    }

    fn hot_ryzen() -> Snapshot {
        let mut s = desktop();
        s.cpu = Cpu {
            name: "AMD Ryzen 9 7950X 16-Core Processor".into(),
            package_c: Some(91.0),
            chiplets_c: vec![90.5, 71.0],
            avg_mhz: Some(5012.0),
            load_pct: Some(100.0),
            package_w: Some(228.0),
            throttling: Some(true),
            ..Default::default()
        };
        s.gpus[0] = Gpu {
            name: "AMD Radeon RX 7900 XTX".into(),
            temp_c: Some(82.0),
            core_mhz: Some(2480),
            load_pct: Some(99.0),
            fan_rpm: Some(1850),
            vram_used_mb: Some(19000),
            vram_total_mb: Some(24560),
            ..Default::default()
        };
        s.gpus.push(Gpu { name: "AMD Radeon(TM) Graphics".into(), load_pct: Some(0.0), ..Default::default() });
        s.disks = vec![
            Disk { name: "Samsung SSD 860 EVO 500GB".into(), temp_c: Some(38.0), life_left_pct: Some(7), ..Default::default() },
            Disk { name: "WDC WD40EZRZ-00GXCB0".into(), temp_c: Some(57.0), power_on_hours: Some(61_044), bad_sectors: Some(1_304), ..Default::default() },
            Disk { name: "TOSHIBA DT01ACA200".into(), temp_c: Some(40.0), power_on_hours: Some(9_870), bad_sectors: Some(12), failing: Some(true), ..Default::default() },
            Disk { name: "Intel Raid 0 Volume".into(), ..Default::default() },
        ];
        s
    }

    fn laptop_without_rights() -> Snapshot {
        let mut s = desktop();
        s.admin = false;
        s.cpu = Cpu {
            name: "13th Gen Intel(R) Core(TM) i7-13700H".into(),
            avg_mhz: Some(2900.0),
            load_pct: Some(12.0),
            ..Default::default()
        };
        s.gpus = vec![
            Gpu { name: "NVIDIA GeForce RTX 4060 Laptop GPU".into(), asleep: true, ..Default::default() },
            Gpu { name: "Intel(R) Iris(R) Xe Graphics".into(), core_mhz: Some(300), load_pct: Some(7.0), ..Default::default() },
        ];
        s.disks.truncate(1);
        s.battery = Some(Battery { charge_pct: Some(83), plugged_in: true });
        s
    }

    /// Не проверка, а картинки, чтобы посмотреть на окно глазами: `cargo test pictures -- --ignored`.
    #[test]
    #[ignore = "пишет картинки в target/pictures"]
    fn pictures() {
        std::fs::create_dir_all("target/pictures").unwrap();
        for (russian, language) in [(false, "en"), (true, "ru")] {
            crate::text::set_russian(russian);
            pictures_in(language);
        }
    }

    fn pictures_in(language: &str) {
        let live = Some(("Claude Opus 5.6".to_string(), tr("читает", "reading").to_string(), true));
        let past = Some(("gemini-3-pro-preview-with-a-long-name".to_string(), tr("12 мин назад", "12 min ago").to_string(), false));
        for (name, s, agent, hover, on_top) in [
            ("desktop", desktop(), live, None, true),
            ("ryzen", hot_ryzen(), past, Some(Action::Hide), false),
            ("laptop", laptop_without_rights(), None, None, true),
        ] {
            for dark in [true, false] {
                for dpi in [96.0, 192.0] {
                    let mut p = Painter::new(Theme::new(dark), dpi).unwrap();
                    let view = View { snapshot: &s, agent: agent.clone(), notice: None, on_top, hover, stale_s: None };
                    let ((w, h), _) = p.draw(&view).unwrap();
                    let bytes = unsafe { std::slice::from_raw_parts(p.bits, (w * h * 4) as usize) };
                    let file = format!("target/pictures/{language}-{name}-{}-{dpi}-{w}x{h}.bgra", if dark { "dark" } else { "light" });
                    std::fs::write(file, bytes).unwrap();
                }
            }
        }
    }
}
