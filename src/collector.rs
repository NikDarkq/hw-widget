//! Сбор всех показаний раз в секунду и выдача снимка в общую память.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hw_widget::shm::{self, Publisher};
use serde::Serialize;
use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL};

use crate::cpu::CpuSensor;
use crate::disk::DiskSensor;
use crate::gpu::GpuSensor;
use crate::model::{Recent, Snapshot};
use crate::net::NetSensor;
use crate::start;
use crate::sys;

pub const PERIOD: Duration = Duration::from_secs(1);

/// За столько последних минут считаем максимумы и средние (поле `recent`).
const WINDOWS_MIN: [u32; 3] = [1, 5, 15];

pub struct Collector {
    cpu: CpuSensor,
    gpu: GpuSensor,
    disks: DiskSensor,
    net: NetSensor,
    history: History,
    admin: bool,
}

impl Collector {
    pub fn new() -> Collector {
        Collector {
            cpu: CpuSensor::new(),
            gpu: GpuSensor::new(),
            disks: DiskSensor::default(),
            net: NetSensor::default(),
            history: History::default(),
            admin: start::is_admin(),
        }
    }

    pub fn sample(&mut self) -> Snapshot {
        let mut s = Snapshot {
            unix_time: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()),
            admin: self.admin,
            cpu: self.cpu.sample(),
            gpus: self.gpu.sample(),
            ram: sys::ram(),
            disks: self.disks.sample(),
            net: self.net.sample(),
            battery: sys::battery(),
            ..Default::default()
        };
        s.recent = self.history.add(&s);
        s.recent_covers_s = self.history.covers_s();
        s
    }
}

/// Снимок в JSON: числа — с одним знаком после запятой. Точнее датчики не бывают, а читают это
/// ИИ-агенты, которым каждая лишняя цифра — лишний токен.
pub fn to_json(s: &Snapshot) -> Vec<u8> {
    struct OneDigit;
    impl serde_json::ser::Formatter for OneDigit {
        fn write_f64<W: ?Sized + std::io::Write>(&mut self, w: &mut W, v: f64) -> std::io::Result<()> {
            write!(w, "{}", (v * 10.0).round() / 10.0)
        }
    }
    let mut json = Vec::new();
    s.serialize(&mut serde_json::Serializer::with_formatter(&mut json, OneDigit)).unwrap();
    json
}

/// Последние минуты: температура и загрузка процессора и самой горячей (самой занятой) видеокарты.
#[derive(Default)]
struct History(VecDeque<(u64, [Option<f64>; 4])>);

impl History {
    /// За сколько последних секунд есть измерения (не больше четверти часа).
    fn covers_s(&self) -> u64 {
        self.0.front().zip(self.0.back()).map_or(0, |(first, last)| last.0.saturating_sub(first.0))
    }

    fn add(&mut self, s: &Snapshot) -> Vec<Recent> {
        let max = |v: &mut dyn Iterator<Item = Option<f64>>| v.flatten().reduce(f64::max);
        let point = [
            max(&mut [s.cpu.package_c, s.cpu.max_core_c].into_iter()),
            s.cpu.load_pct,
            max(&mut s.gpus.iter().map(|g| g.temp_c)),
            max(&mut s.gpus.iter().map(|g| g.load_pct)),
        ];
        self.0.push_back((s.unix_time, point));
        let since = |minutes: u32| s.unix_time.saturating_sub(minutes as u64 * 60);
        // Часы могли и перевести назад — тогда старые точки оказались в будущем, им тоже не место.
        self.0.retain(|(at, _)| (since(WINDOWS_MIN[2]) + 1..=s.unix_time).contains(at));
        WINDOWS_MIN
            .into_iter()
            .map(|minutes| {
                let points = || self.0.iter().filter(move |(at, _)| *at > since(minutes)).map(|(_, p)| p);
                let highest = |i: usize| points().filter_map(|p| p[i]).reduce(f64::max);
                let average = |i: usize| {
                    let (sum, n) = points().filter_map(|p| p[i]).fold((0.0, 0), |(sum, n), v| (sum + v, n + 1));
                    (n > 0).then(|| sum / n as f64)
                };
                Recent {
                    minutes,
                    cpu_max_c: highest(0),
                    cpu_avg_load_pct: average(1),
                    gpu_max_c: highest(2),
                    gpu_avg_load_pct: average(3),
                }
            })
            .collect()
    }
}

/// Поток-сборщик: живёт независимо от окна (в том числе спрятанного). `ready` — новый снимок готов.
pub fn spawn(shared: Arc<Mutex<Snapshot>>, ready: impl Fn() + Send + 'static) {
    std::thread::spawn(move || {
        // Все ядра может занять программа с приоритетом выше обычного, и очереди пришлось бы ждать десятками секунд.
        // Сам сборщик работает несколько миллисекунд в секунду.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) };
        let mut c = Collector::new();
        let mut out = None;
        loop {
            let start = Instant::now();
            let snap = c.sample();
            // Секцию прежнего виджета от админа обычный не откроет, пока её держит читатель, — повторим через секунду.
            if out.is_none() {
                out = Publisher::create(shm::NAME).ok();
            }
            if let Some(p) = &out {
                p.publish(&to_json(&snap));
            }
            *shared.lock().unwrap() = snap;
            ready();
            std::thread::sleep(PERIOD.saturating_sub(start.elapsed()));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Gpu;

    fn at(unix_time: u64, cpu_c: Option<f64>, load: f64, gpus_c: &[f64]) -> Snapshot {
        let mut s = Snapshot { unix_time, ..Default::default() };
        (s.cpu.package_c, s.cpu.load_pct) = (cpu_c, Some(load));
        s.gpus = gpus_c.iter().map(|t| Gpu { temp_c: Some(*t), ..Default::default() }).collect();
        s
    }

    #[test]
    fn recent_remembers_a_peak_until_its_window_passes() {
        let mut h = History::default();
        h.add(&at(10_000, Some(95.0), 100.0, &[50.0, 81.0]));
        let r = h.add(&at(10_059, Some(60.0), 0.0, &[50.0, 40.0]));
        assert_eq!((r[0].minutes, r[0].cpu_max_c, r[0].cpu_avg_load_pct, r[0].gpu_max_c), (1, Some(95.0), Some(50.0), Some(81.0)));
        let r = h.add(&at(10_060, Some(61.0), 0.0, &[50.0, 41.0]));
        assert_eq!((r[0].cpu_max_c, r[0].gpu_max_c), (Some(61.0), Some(50.0)), "минута прошла");
        assert_eq!((r[1].minutes, r[1].cpu_max_c, r[2].minutes, r[2].cpu_max_c), (5, Some(95.0), 15, Some(95.0)));
        let r = h.add(&at(10_900, None, 0.0, &[]));
        assert_eq!((r[2].cpu_max_c, r[2].gpu_max_c), (Some(61.0), Some(50.0)), "четверть часа прошла");
        assert_eq!((r[0].cpu_max_c, r[0].gpu_max_c), (None, None), "датчика нет — и максимума нет");
    }

    /// Виджет перезапустили во время тяжёлой задачи: агент должен видеть, что четверти часа измерений нет.
    #[test]
    fn snapshot_tells_how_long_the_history_is() {
        let mut h = History::default();
        h.add(&at(10_000, None, 0.0, &[]));
        assert_eq!(h.covers_s(), 0);
        h.add(&at(10_042, None, 0.0, &[]));
        assert_eq!(h.covers_s(), 42);
        h.add(&at(10_900, None, 0.0, &[]));
        assert_eq!(h.covers_s(), 858, "точка от 10 000 уже забыта");
    }

    #[test]
    fn recent_forgets_points_from_the_future_after_the_clock_is_set_back() {
        let mut h = History::default();
        h.add(&at(10_000, Some(95.0), 100.0, &[]));
        assert_eq!(h.add(&at(5_000, Some(50.0), 0.0, &[]))[2].cpu_max_c, Some(50.0));
    }

    #[test]
    fn numbers_have_one_digit_and_stay_valid_json() {
        let json = to_json(&at(7, Some(52.04999), 100.0, &[f64::NAN, 28.374]));
        let v: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!((v["cpu"]["package_c"].as_f64(), v["cpu"]["load_pct"].as_f64()), (Some(52.0), Some(100.0)));
        assert_eq!((v["gpus"][0]["temp_c"].as_f64(), v["gpus"][1]["temp_c"].as_f64()), (None, Some(28.4)));
    }

    #[test]
    fn missing_values_serialize_as_null_not_zero() {
        let json = String::from_utf8(to_json(&Snapshot::default())).unwrap();
        assert!(json.contains(r#""package_c":null"#), "{json}");
        assert!(json.contains(r#""gpus":[]"#), "{json}");
        assert!(json.contains(r#""used_mb":null"#), "{json}");
    }
}
