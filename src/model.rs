//! Снимок показаний. Нет датчика — None (в JSON null), никогда не 0.
//! Имена полей читают чужие программы и ИИ-агенты: менять их — ломать чтение.

use serde::Serialize;

#[derive(Serialize, Clone, Default, Debug)]
pub struct Snapshot {
    /// Секунды Unix на момент снимка — по ним видно, свежий ли он.
    pub unix_time: u64,
    /// Процесс запущен с правами администратора.
    pub admin: bool,
    pub cpu: Cpu,
    /// Главная видеокарта — первая.
    pub gpus: Vec<Gpu>,
    pub ram: Ram,
    pub disks: Vec<Disk>,
    pub net: Net,
    /// None — батареи нет.
    pub battery: Option<Battery>,
    /// Что было за последние минуты: агент заглядывает редко, а перегрев случается между взглядами.
    pub recent: Vec<Recent>,
    /// За сколько последних секунд есть измерения, не больше 900: виджет могли только что запустить.
    pub recent_covers_s: u64,
}

#[derive(Serialize, Clone, Default, Debug)]
pub struct Cpu {
    pub name: String,
    /// "pawnio" — регистры процессора через драйвер; "pdh" — только счётчики Windows.
    pub source: String,
    /// Почему нет данных с драйвера (нет прав, не установлен, ошибка чтения).
    pub source_note: Option<String>,
    /// Не установлен сам драйвер PawnIO — окно подскажет, что делать.
    #[serde(skip)]
    pub no_driver: bool,
    pub package_c: Option<f64>,
    /// Ядра Intel. У AMD датчиков в ядрах нет — см. `chiplets_c`.
    pub cores_c: Vec<Option<f64>>,
    /// Кристаллы (CCD) AMD Ryzen.
    pub chiplets_c: Vec<f64>,
    /// Самое горячее ядро (Intel) или кристалл (AMD).
    pub max_core_c: Option<f64>,
    pub tjmax_c: Option<u32>,
    pub cores_mhz: Vec<Option<f64>>,
    pub avg_mhz: Option<f64>,
    pub load_pct: Option<f64>,
    pub package_w: Option<f64>,
    pub throttling: Option<bool>,
}

#[derive(Serialize, Clone, Default, Debug)]
pub struct Gpu {
    pub name: String,
    /// Карта ноутбука спит: её не спрашивали, чтобы не разбудить, поэтому чисел нет.
    pub asleep: bool,
    /// Сколько секунд числам этой карты. Не ноль только у карты ноутбука, которая ничего не делает: её
    /// спрашивают редко, чтобы дать уснуть.
    pub age_s: u64,
    pub temp_c: Option<f64>,
    pub core_mhz: Option<u32>,
    pub mem_mhz: Option<u32>,
    pub power_w: Option<f64>,
    pub fan_pct: Option<u32>,
    pub fan_rpm: Option<u32>,
    pub load_pct: Option<f64>,
    pub vram_used_mb: Option<u64>,
    pub vram_total_mb: Option<u64>,
}

#[derive(Serialize, Clone, Default, Debug)]
pub struct Ram {
    pub used_mb: Option<u64>,
    pub total_mb: Option<u64>,
}

#[derive(Serialize, Clone, Default, Debug)]
pub struct Disk {
    pub name: String,
    pub temp_c: Option<f64>,
    /// Сколько ресурса осталось у SSD, %: 100 — новый. Число самого диска; у жёстких дисков его нет.
    pub life_left_pct: Option<u32>,
    pub power_on_hours: Option<u32>,
    /// Битые секторы жёсткого диска: и уже заменённые запасными, и те, что ещё не прочитать.
    pub bad_sectors: Option<u32>,
    /// Диск сам сообщает о неполадке: предсказывает отказ, исчерпал запас или перешёл в режим «только чтение».
    pub failing: Option<bool>,
    pub busy_pct: Option<f64>,
    pub read_mb_s: Option<f64>,
    pub write_mb_s: Option<f64>,
}

#[derive(Serialize, Clone, Default, Debug)]
pub struct Net {
    pub down_mbit_s: Option<f64>,
    pub up_mbit_s: Option<f64>,
}

#[derive(Serialize, Clone, Default, Debug)]
pub struct Battery {
    pub charge_pct: Option<u32>,
    pub plugged_in: bool,
}

#[derive(Serialize, Clone, Default, Debug)]
pub struct Recent {
    pub minutes: u32,
    pub cpu_max_c: Option<f64>,
    pub cpu_avg_load_pct: Option<f64>,
    pub gpu_max_c: Option<f64>,
    pub gpu_avg_load_pct: Option<f64>,
}
