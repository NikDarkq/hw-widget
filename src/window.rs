//! Окно виджета: без рамки, тащится за любое место, прячется в трей. Рисует последний снимок;
//! датчики опрашивает поток-сборщик (collector.rs).

use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hw_widget::agent::{Hello, WINDOW_CLASS};
use windows::Win32::Graphics::Gdi::HDC;
use windows_sys::Win32::Foundation::{CloseHandle, GlobalFree, HWND, LPARAM, LRESULT, POINT, RECT, WAIT_TIMEOUT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetDC, GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL,
    MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromRect, PAINTSTRUCT, PtInRect, ReleaseDC,
};
use windows_sys::Win32::System::DataExchange::{COPYDATASTRUCT, CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
};
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetDoubleClickTime, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows_sys::Win32::UI::Shell::{NIN_SELECT, NINF_KEY};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::w;

use crate::agents::Agents;
use crate::draw::{Action, Painter, View, WIDTH};
use crate::model::Snapshot;
use crate::settings::{self, KEY};
use crate::text::{self, tr};
use crate::theme::Theme;
use crate::tray::{self, Command, MenuState, Tray};
use crate::{collector, start};

const WM_TRAY: u32 = WM_APP + 1;
/// Сборщик положил новый снимок.
const WM_SNAPSHOT: u32 = WM_APP + 2;
/// Второй запуск программы просит первый показаться.
const WM_SHOW: u32 = WM_APP + 3;

/// Снимок старше этого — сборщик завис.
const STALE_AFTER_S: u64 = 3;
/// Столько миллисекунд без нового снимка — перерисовываем сами, чтобы показать, что числа устарели.
const SILENCE_MS: u32 = 2000;
const NOTICE: Duration = Duration::from_secs(4);
/// Бит в wParam сообщений мыши: левая кнопка нажата (MK_LBUTTON).
const LEFT_BUTTON: WPARAM = 1;
/// Отступ от угла экрана при первом запуске, в единицах 1/96 дюйма.
const MARGIN: f32 = 12.0;

struct Window {
    hwnd: HWND,
    tray: Option<Tray>,
    taskbar_created: u32,
    painter: Painter,
    theme: Theme,
    shared: Arc<Mutex<Snapshot>>,
    agents: Agents,
    admin: bool,
    on_top: bool,
    visible: bool,
    size: (i32, i32),
    zones: Vec<(RECT, Action)>,
    hover: Option<Action>,
    pressed: Option<Action>,
    /// Место окна, за которое его тащат, и сдвинулось ли оно.
    grab: Option<(POINT, bool)>,
    /// Когда щёлкнули по значку в трее.
    toggled: Option<Instant>,
    notice: Option<(String, Instant)>,
}

thread_local! {
    static WINDOW: RefCell<Option<Window>> = const { RefCell::new(None) };
}

/// Ответ окна на сообщение.
enum Reply {
    /// Пусть обработает Windows.
    Default,
    Done(LRESULT),
    /// Показать меню — уже отпустив состояние окна: пока меню открыто, снимки должны доходить.
    Menu,
}

pub fn is_running() -> bool {
    unsafe { !FindWindowW(WINDOW_CLASS, null()).is_null() }
}

/// Просит уже запущенный виджет показаться. false — он не запущен либо прав у него меньше, чем у нас, и он закрыт.
pub fn show_running() -> bool {
    let (hwnd, mut admin) = (unsafe { FindWindowW(WINDOW_CLASS, null()) }, 0);
    if hwnd.is_null() {
        return false;
    }
    let answered = unsafe { SendMessageTimeoutW(hwnd, WM_SHOW, 0, 0, SMTO_ABORTIFHUNG, 2000, &mut admin) } != 0;
    let replace = answered && admin == 0 && start::is_admin();
    if replace {
        quit_running();
    }
    !replace
}

/// Закрывает запущенный виджет и ждёт, пока он выйдет: установщику нужен свободный файл.
pub fn quit_running() {
    unsafe {
        let hwnd = FindWindowW(WINDOW_CLASS, null());
        if hwnd.is_null() {
            return;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        let process = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, pid);
        PostMessageW(hwnd, WM_CLOSE, 0, 0);
        if !process.is_null() {
            if WaitForSingleObject(process, 5000) == WAIT_TIMEOUT {
                TerminateProcess(process, 1);
            }
            CloseHandle(process);
        }
    }
}

/// Работает, пока пользователь не выберет «Выход».
pub fn run() -> Result<(), String> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let module = GetModuleHandleW(null());
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_proc),
            hInstance: module,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: WINDOW_CLASS,
            ..Default::default()
        };
        RegisterClassExW(&class);
        text::load();
        let on_top = settings::read_u32(KEY, "OnTop") != Some(0);
        let style = WS_EX_TOOLWINDOW | if on_top { WS_EX_TOPMOST } else { 0 };
        let hwnd = CreateWindowExW(style, WINDOW_CLASS, w!("HW Widget"), WS_POPUP, 0, 0, 1, 1, null_mut(), null_mut(), module, null());
        if hwnd.is_null() {
            return Err("CreateWindow".into());
        }
        // Сначала место, потом рисовальщик: у мониторов бывает разный масштаб.
        place(hwnd);
        let theme = Theme::current();
        let shared = Arc::new(Mutex::new(Snapshot::default()));
        let mut window = Window {
            hwnd,
            tray: None,
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            painter: Painter::new(theme, dpi_of(hwnd)).map_err(|e| e.to_string())?,
            theme,
            shared: shared.clone(),
            agents: Agents::load(),
            admin: start::is_admin(),
            on_top,
            visible: false,
            size: (0, 0),
            zones: Vec::new(),
            hover: None,
            pressed: None,
            grab: None,
            toggled: None,
            notice: None,
        };
        // Виджет от админа, а Проводник, второй запуск и агенты — нет: без разрешения их сообщения не дойдут.
        for message in [WM_CLOSE, WM_COPYDATA, WM_SHOW, WM_TRAY, window.taskbar_created, WM_SETTINGCHANGE, WM_DWMCOLORIZATIONCOLORCHANGED] {
            ChangeWindowMessageFilterEx(hwnd, message, MSGFLT_ALLOW, null_mut());
        }
        window.dress();
        window.tray = Some(Tray::new(hwnd, WM_TRAY));
        if settings::read_u32(KEY, "Hidden") != Some(1) {
            window.show(true);
        }
        WINDOW.set(Some(window));

        let target = hwnd as usize;
        collector::spawn(shared, move || _ = PostMessageW(target as HWND, WM_SNAPSHOT, 0, 0));

        let mut m = MSG::default();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
    // Direct2D отпускаем сами: при завершении процесса ему это уже поздно, и каждый выход кончался бы сбоем.
    WINDOW.take();
    Ok(())
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match with_window(|w| w.message(message, wparam, lparam)) {
        Some(Reply::Done(r)) => r,
        Some(Reply::Menu) => {
            if let Some(command) = with_window(|w| w.menu_state()).and_then(|s| tray::menu(hwnd, &s)) {
                with_window(|w| w.command(command));
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// None — окна ещё (или уже) нет, либо это вложенное сообщение от нашего же вызова Windows.
fn with_window<T>(f: impl FnOnce(&mut Window) -> T) -> Option<T> {
    WINDOW.with(|cell| cell.try_borrow_mut().ok()?.as_mut().map(f))
}

impl Window {
    fn message(&mut self, message: u32, wparam: WPARAM, lparam: LPARAM) -> Reply {
        match message {
            WM_SNAPSHOT => {
                if let Some(t) = &mut self.tray {
                    t.ensure();
                }
                unsafe { SetTimer(self.hwnd, 1, SILENCE_MS, None) };
                self.redraw();
            }
            WM_TIMER => self.redraw(),
            WM_PAINT => unsafe {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(self.hwnd, &mut ps);
                self.painter.blit(HDC(dc), self.size);
                EndPaint(self.hwnd, &ps);
            },
            // Щелчок по виджету не забирает ввод у программы, в которой работает пользователь.
            WM_MOUSEACTIVATE => return Reply::Done(MA_NOACTIVATE as LRESULT),
            WM_MOUSEMOVE if self.grab.is_some() && wparam & LEFT_BUTTON != 0 => self.drag(point(lparam)),
            WM_MOUSEMOVE => {
                self.drop_here(); // кнопку могли отпустить и без нас: например, на экране запроса Windows
                self.set_hover(self.zone_at(point(lparam)));
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
                unsafe { TrackMouseEvent(&mut t) };
            }
            WM_MOUSELEAVE => self.set_hover(None),
            WM_SETCURSOR if matches!(self.hover, Some(Action::Connect | Action::Elevate)) => {
                unsafe { SetCursor(LoadCursorW(null_mut(), IDC_HAND)) };
                return Reply::Done(1);
            }
            WM_LBUTTONDOWN => {
                self.pressed = self.zone_at(point(lparam));
                self.grab = self.pressed.is_none().then(|| (point(lparam), false));
                unsafe { SetCapture(self.hwnd) };
                self.raise(); // без активации (MA_NOACTIVATE) Windows окно вперёд не выносит
            }
            WM_LBUTTONUP => {
                unsafe { ReleaseCapture() };
                self.drop_here();
                let pressed = self.pressed.take();
                if pressed.is_some() && pressed == self.zone_at(point(lparam)) {
                    self.command(match pressed.unwrap() {
                        Action::Pin => Command::OnTop,
                        Action::Hide => Command::Toggle,
                        Action::Elevate => Command::Elevate,
                        Action::Connect => Command::Connect,
                    });
                }
            }
            WM_CONTEXTMENU => return Reply::Menu,
            WM_TRAY => match lparam as u32 & 0xFFFF {
                e if e == NIN_SELECT || e == NIN_SELECT | NINF_KEY => {
                    // И на двойной щелчок, и на Enter приходят два сообщения подряд.
                    let repeated = self.toggled.is_some_and(|t| t.elapsed().as_millis() < unsafe { GetDoubleClickTime() } as u128);
                    if !repeated {
                        self.toggled = Some(Instant::now());
                        // Окно без булавки могли закрыть другие окна — тогда его ищут, а не прячут.
                        self.show(!(self.visible && is_uncovered(self.hwnd)));
                    }
                }
                WM_CONTEXTMENU => return Reply::Menu,
                WM_MOUSEMOVE => self.update_tip(),
                _ => {}
            },
            WM_COPYDATA => {
                let hello = unsafe { (lparam as *const COPYDATASTRUCT).as_ref() }.and_then(Hello::receive);
                let Some(hello) = hello else { return Reply::Done(0) };
                self.agents.hello(hello, now());
                self.redraw();
                return Reply::Done(1);
            }
            WM_SHOW => {
                self.show(true);
                return Reply::Done(self.admin as LRESULT);
            }
            // Сменился масштаб или набор мониторов: место, где окно оставили, могло пропасть — или вернуться.
            WM_DPICHANGED | WM_DISPLAYCHANGE => {
                if self.grab.is_none() {
                    place(self.hwnd);
                }
                self.redraw();
            }
            WM_SETTINGCHANGE | WM_DWMCOLORIZATIONCOLORCHANGED => {
                let theme = Theme::current();
                if theme != self.theme {
                    self.theme = theme;
                    self.painter.set_theme(theme);
                    self.dress();
                    self.redraw();
                }
                return Reply::Default;
            }
            WM_ENDSESSION => self.agents.save(),
            WM_DESTROY => {
                self.agents.save();
                self.tray = None;
                unsafe { PostQuitMessage(0) };
            }
            m if m == self.taskbar_created => {
                if let Some(t) = &mut self.tray {
                    t.add();
                }
            }
            _ => return Reply::Default,
        }
        Reply::Done(0)
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Toggle => self.show(!self.visible),
            Command::OnTop => {
                self.on_top = !self.on_top;
                settings::write_u32("OnTop", self.on_top as u32);
                self.raise();
                self.redraw();
            }
            Command::Autostart => start::set_autostart(!start::autostart()),
            Command::Language => {
                text::switch();
                self.redraw();
            }
            Command::Connect => {
                let answer = if copy_text(self.hwnd, &invitation()) {
                    tr("Скопировано: вставьте в чат с агентом", "Copied: paste it into the agent's chat")
                } else {
                    tr("Буфер обмена занят, попробуйте ещё раз", "The clipboard is busy, try again")
                };
                self.notice = Some((answer.into(), Instant::now()));
                self.show(true);
            }
            // Новый экземпляр дождётся, пока этот освободит мьютекс (instance.rs).
            Command::Elevate if start::relaunch_elevated(self.hwnd) => self.close(),
            Command::Elevate => {}
            Command::Exit => self.close(),
        }
    }

    fn close(&self) {
        unsafe { PostMessageW(self.hwnd, WM_CLOSE, 0, 0) };
    }

    fn menu_state(&self) -> MenuState {
        MenuState { visible: self.visible, on_top: self.on_top, autostart: start::autostart(), elevated: self.admin }
    }

    fn show(&mut self, visible: bool) {
        self.visible = visible;
        self.hover = None;
        settings::write_u32("Hidden", !visible as u32);
        self.redraw();
        unsafe { ShowWindow(self.hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
        if visible {
            self.raise();
        }
    }

    /// Ставит окно поверх остальных: с булавкой — насовсем, без неё — до следующего щелчка по другому окну.
    fn raise(&self) {
        let place = |after: HWND| unsafe { SetWindowPos(self.hwnd, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
        place(HWND_TOPMOST);
        if !self.on_top {
            place(HWND_NOTOPMOST);
        }
    }

    /// Тащим окно сами. За «заголовок» (HTCAPTION) его тащила бы Windows, но она при этом забирает ввод у
    /// программы, в которой работает пользователь, и возвращает окну прежнюю высоту, если та сменилась на ходу.
    fn drag(&mut self, to: POINT) {
        let Some((from, moved)) = &mut self.grab else { return };
        // Окно могло уменьшиться: рука должна остаться на нём.
        *from = POINT { x: from.x.min(self.size.0 - 1), y: from.y.min(self.size.1 - 1) };
        if (to.x, to.y) == (from.x, from.y) {
            return;
        }
        *moved = true;
        let r = rect(self.hwnd);
        move_to(self.hwnd, r.left + to.x - from.x, r.top + to.y - from.y);
        if dpi_of(self.hwnd) != self.painter.dpi() {
            self.redraw();
        }
    }

    /// Окно отпустили. Простой щелчок места не меняет.
    fn drop_here(&mut self) {
        if let Some((_, true)) = self.grab.take() {
            let r = rect(self.hwnd);
            settings::write_u32("X", r.left as u32);
            settings::write_u32("Y", r.top as u32);
        }
    }

    /// Рисует последний снимок. Спрятанному окну рисовать незачем.
    fn redraw(&mut self) {
        if !self.visible {
            return;
        }
        let _ = self.painter.set_dpi(dpi_of(self.hwnd));
        if self.notice.as_ref().is_some_and(|(_, since)| since.elapsed() > NOTICE) {
            self.notice = None;
        }
        let snapshot = self.shared.lock().unwrap().clone();
        let age = now().saturating_sub(snapshot.unix_time);
        let view = View {
            agent: self.agents.line(now()),
            notice: self.notice.as_ref().map(|(text, _)| text.as_str()),
            on_top: self.on_top,
            hover: self.hover,
            stale_s: (snapshot.unix_time != 0 && age > STALE_AFTER_S).then_some(age),
            snapshot: &snapshot,
        };
        let Ok((size, zones)) = self.painter.draw(&view) else {
            // Direct2D так просит начать заново. Замершая картинка выдавала бы старые числа за нынешние.
            if let Ok(painter) = Painter::new(self.theme, dpi_of(self.hwnd)) {
                self.painter = painter;
            }
            return;
        };
        self.zones = zones;
        unsafe {
            if size != self.size {
                self.size = size;
                SetWindowPos(self.hwnd, null_mut(), 0, 0, size.0, size.1, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
            let dc = GetDC(self.hwnd);
            self.painter.blit(HDC(dc), size);
            ReleaseDC(self.hwnd, dc);
        }
    }

    fn update_tip(&mut self) {
        let s = self.shared.lock().unwrap().clone();
        let mut lines = vec!["HW Widget".to_string()];
        if let Some(t) = s.cpu.package_c.or(s.cpu.max_core_c) {
            lines.push(format!("{} {t:.0}°", tr("Процессор", "CPU")));
        }
        if let Some(t) = s.gpus.first().and_then(|g| g.temp_c) {
            lines.push(format!("{} {t:.0}°", tr("Видеокарта", "GPU")));
        }
        let age = now().saturating_sub(s.unix_time);
        if s.unix_time != 0 && age > STALE_AFTER_S {
            lines.truncate(1); // прошлые температуры нынешними не выдаём
            lines.push(format!("{} {age} {}", tr("Данные устарели:", "Stale data:"), tr("с", "s")));
        }
        if let Some((name, state, _)) = self.agents.line(now()) {
            lines.push(format!("{name}: {state}"));
        }
        if let Some(t) = &mut self.tray {
            t.tip(&lines.join("\n"));
        }
    }

    /// Скругление и тень — от Windows 11. Windows 10 про скругление не знает: там просто тень.
    fn dress(&self) {
        tray::dark_menus(self.theme.dark);
        unsafe {
            let set = |attribute: i32, value: i32| DwmSetWindowAttribute(self.hwnd, attribute as u32, (&raw const value).cast(), 4);
            set(DWMWA_USE_IMMERSIVE_DARK_MODE, self.theme.dark as i32);
            if set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND) < 0 {
                SetClassLongPtrW(self.hwnd, GCL_STYLE, CS_DROPSHADOW as isize);
            }
        }
    }

    fn zone_at(&self, p: POINT) -> Option<Action> {
        self.zones.iter().find(|(r, _)| unsafe { PtInRect(r, p) != 0 }).map(|z| z.1)
    }

    fn set_hover(&mut self, hover: Option<Action>) {
        if hover != self.hover {
            self.hover = hover;
            self.redraw();
        }
    }
}

/// Середину окна не закрывает другое окно.
fn is_uncovered(hwnd: HWND) -> bool {
    let r = rect(hwnd);
    unsafe { WindowFromPoint(POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 }) == hwnd }
}

/// Ставит окно туда, где его оставили. Если там больше нет экрана или окно ещё не двигали —
/// в правый верхний угол главного монитора.
fn place(hwnd: HWND) {
    let on = |p: POINT| unsafe {
        let title = RECT { left: p.x, top: p.y, right: p.x + WIDTH as i32, bottom: p.y + MARGIN as i32 };
        MonitorFromRect(&title, MONITOR_DEFAULTTONULL)
    };
    let left = saved_position().filter(|p| !on(*p).is_null());
    let monitor = left.map_or_else(|| unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) }, on);
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { GetMonitorInfoW(monitor, &mut info) };
    let (width, margin) = ((WIDTH * dpi(monitor) / 96.0) as i32, (MARGIN * dpi(monitor) / 96.0) as i32);
    let edge = info.rcWork.right - width;
    match left {
        // Масштаб или разрешение сменились, и правый край с температурами ушёл бы за экран.
        Some(p) if on(POINT { x: p.x + width - 1, ..p }).is_null() => move_to(hwnd, edge, p.y),
        Some(p) => move_to(hwnd, p.x, p.y),
        None => move_to(hwnd, edge - margin, info.rcWork.top + margin),
    }
}

/// Масштаб монитора, где левый верхний угол окна. Сама Windows судит по тому, где большая часть окна, но от
/// масштаба зависит размер: на стыке двух мониторов окно скакало бы туда и обратно.
fn dpi_of(hwnd: HWND) -> f32 {
    let r = rect(hwnd);
    dpi(unsafe { MonitorFromPoint(POINT { x: r.left, y: r.top }, MONITOR_DEFAULTTONEAREST) })
}

fn dpi(monitor: HMONITOR) -> f32 {
    let (mut x, mut y) = (96, 96);
    unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) };
    x as f32
}

fn move_to(hwnd: HWND, x: i32, y: i32) {
    unsafe { SetWindowPos(hwnd, null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) };
}

fn rect(hwnd: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut r) };
    r
}

fn saved_position() -> Option<POINT> {
    let x = settings::read_u32(KEY, "X")?;
    let y = settings::read_u32(KEY, "Y")?;
    Some(POINT { x: x as i32, y: y as i32 })
}

/// Координаты мыши из lParam — со знаком: левый монитор бывает и с отрицательными.
fn point(lparam: LPARAM) -> POINT {
    POINT { x: lparam as i16 as i32, y: (lparam >> 16) as i16 as i32 }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Что скопировать, чтобы любой агент понял, как читать показания.
fn invitation() -> String {
    let beside = |file: &str| std::env::current_exe().unwrap_or_default().with_file_name(file).display().to_string();
    tr(
        "На этом ПК работает HW Widget — монитор железа. Чтобы узнать температуру, загрузку, частоты и мощность процессора \
         и видеокарты, память, диски и их износ, сеть, выполни:\n\
         \"{read}\" --agent \"<твоё имя и версия, например Claude Opus 5.6>\"\n\
         В PowerShell поставь перед командой знак &. Команда берёт текущие показания прямо из памяти виджета (файла на диске \
         нет) и печатает их в виде JSON; null — показания нет: либо нет такого датчика, либо устройство спит или простаивает. \
         Если нет температуры процессора, причина — в cpu.source_note. В recent — самая высокая температура и средняя \
         загрузка за последние 1, 5 и 15 минут.\n\
         Если умеешь подключать MCP-серверы (stdio): команда \"{mcp}\", без аргументов.",
        "HW Widget, a hardware monitor, is running on this PC. To get CPU and GPU temperature, load, clocks and power, \
         memory, disks and their wear, network, run:\n\
         \"{read}\" --agent \"<your name and version, for example Claude Opus 5.6>\"\n\
         In PowerShell put & before the command. It takes the current readings straight from the widget's memory (there is no \
         file on the disk) and prints them as JSON; null means there is no reading: no such sensor, or the device is asleep or \
         idle. If the CPU temperature is null, cpu.source_note says why. The recent field has the highest temperature and the \
         average load over the last 1, 5 and 15 minutes.\n\
         If you can add MCP servers (stdio): command \"{mcp}\", no arguments.",
    )
    .replace("{read}", &beside("hw-read.exe"))
    .replace("{mcp}", &beside("hw-mcp.exe"))
}

/// false — буфер обмена держит другая программа.
fn copy_text(hwnd: HWND, s: &str) -> bool {
    let units: Vec<u16> = s.encode_utf16().chain([0]).collect();
    unsafe {
        let opened = (0..10).any(|attempt| {
            std::thread::sleep(Duration::from_millis(if attempt == 0 { 0 } else { 20 }));
            OpenClipboard(hwnd) != 0
        });
        if !opened {
            return false;
        }
        EmptyClipboard();
        let memory = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2);
        if memory.is_null() {
            CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(units.as_ptr(), GlobalLock(memory).cast(), units.len());
        GlobalUnlock(memory);
        let copied = !SetClipboardData(CF_UNICODETEXT as u32, memory).is_null();
        if !copied {
            GlobalFree(memory);
        }
        CloseClipboard();
        copied
    }
}
