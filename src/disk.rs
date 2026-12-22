//! Диски: занятость — каждую секунду, температура и износ — редко и бережно.
//!
//! Занятость считает сама Windows, диск об этом не знает. А вопросы о температуре и износе доходят до
//! диска, поэтому:
//! - у каждого диска свой поток: жёсткий диск отвечает до полусекунды, а застрявший не должен
//!   останавливать остальные показания;
//! - спрашиваем только диски за драйверами самой Windows: с некоторыми драйверами Intel RST такой
//!   запрос вешал систему целиком;
//! - спящие диски не трогаем, а жёсткий диск спрашиваем, только если он сам работал: иначе он
//!   раскручивался бы ради нас;
//! - диск открываем на время вопроса: открытый Windows не даёт безопасно извлечь.

use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    BusType1394, BusTypeAta, BusTypeFileBackedVirtual, BusTypeMmc, BusTypeNvme, BusTypeSata, BusTypeSd, BusTypeUsb,
    BusTypeVirtual, CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, STORAGE_BUS_TYPE,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{
    AtaDataTypeLogPage, DEVICE_SEEK_PENALTY_DESCRIPTOR, DISK_PERFORMANCE, GUID_DEVINTERFACE_DISK, IOCTL_DISK_PERFORMANCE,
    IOCTL_STORAGE_PREDICT_FAILURE, IOCTL_STORAGE_QUERY_PROPERTY, NVMeDataTypeLogPage, PropertyStandardQuery, ProtocolTypeAta,
    ProtocolTypeNvme, STORAGE_DEVICE_DESCRIPTOR, STORAGE_PREDICT_FAILURE, STORAGE_PROPERTY_ID, STORAGE_PROPERTY_QUERY,
    STORAGE_TEMPERATURE_DATA_DESCRIPTOR, StorageDeviceProperty, StorageDeviceProtocolSpecificProperty,
    StorageDeviceSeekPenaltyProperty, StorageDeviceTemperatureProperty,
};
use windows_sys::Win32::System::Power::GetDevicePowerState;

use crate::devices::{self, Node};
use crate::model::Disk;
use crate::wear::{self, Smart, Wear};

/// Драйверы дисков из состава Windows.
const SAFE_DRIVERS: [&str; 3] = ["stornvme", "storahci", "atapi"];
const LOOK_AROUND: Duration = Duration::from_secs(5);
const SSD_PERIOD: Duration = Duration::from_secs(10);
const HDD_PERIOD: Duration = Duration::from_secs(60);
/// Простаивающий жёсткий диск не беспокоим; столько его прежняя температура ещё похожа на правду.
const HDD_REMEMBER: Duration = Duration::from_secs(600);
/// Износ меняется медленно.
const WEAR_PERIOD: Duration = Duration::from_secs(3600);
/// После стольких отказов подряд больше не спрашиваем: некоторые диски пишут каждый отказ в свой журнал ошибок.
const MAX_REFUSALS: u32 = 3;
/// Поток диска не появлялся дольше — застрял в драйвере: прежнюю температуру за нынешнюю не выдаём.
const STUCK: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct DiskSensor {
    /// Диски, какими они были в дереве устройств в прошлый раз.
    paths: Vec<Vec<u16>>,
    drives: Vec<Drive>,
}

struct Drive {
    path: Vec<u16>,
    name: String,
    prev: Option<DISK_PERFORMANCE>,
    known: Arc<Mutex<Known>>,
}

/// Что ответил сам диск; узнаёт это его поток.
#[derive(Default)]
struct Known {
    temp_c: Option<f64>,
    wear: Wear,
    /// Когда поток был у диска в последний раз.
    visited: Option<Instant>,
}

impl DiskSensor {
    pub fn sample(&mut self) -> Vec<Disk> {
        let paths = devices::paths(&GUID_DEVINTERFACE_DISK);
        if paths != self.paths {
            self.drives.retain(|d| paths.contains(&d.path));
            let new: Vec<Drive> = paths.iter().filter(|p| !self.paths.contains(p)).filter_map(|p| Drive::new(p)).collect();
            self.drives.extend(new);
            // Порядок — как в «Управлении дисками».
            self.drives.sort_by_key(|d| d.performance().map(|p| p.StorageDeviceNumber));
            self.paths = paths;
        }
        self.drives.iter_mut().map(Drive::sample).collect()
    }
}

impl Drive {
    /// None — диск внешний или виртуальный.
    fn new(path: &[u16]) -> Option<Drive> {
        let id = Device::open(path)?.identity()?;
        if is_external(id.bus, id.removable) {
            return None;
        }
        let name = id.model.clone();
        let known = Arc::new(Mutex::new(Known::default()));
        if let Some(mut examiner) = Examiner::new(path, id) {
            let known = Arc::downgrade(&known);
            std::thread::spawn(move || {
                // Диск убрали — его `known` больше нет.
                while let Some(known) = Weak::upgrade(&known) {
                    examiner.visit(&known);
                    drop(known);
                    std::thread::sleep(LOOK_AROUND);
                }
            });
        }
        Some(Drive { path: path.to_vec(), name, prev: None, known })
    }

    fn performance(&self) -> Option<DISK_PERFORMANCE> {
        Device::open(&self.path)?.performance()
    }

    fn sample(&mut self) -> Disk {
        let now = self.performance();
        let work = self.prev.zip(now).and_then(|(a, b)| activity(&a, &b));
        self.prev = now;
        let known = self.known.lock().unwrap();
        Disk {
            name: self.name.clone(),
            temp_c: known.temp_c.filter(|_| known.visited.is_some_and(|t| t.elapsed() < STUCK)),
            life_left_pct: known.wear.life_left_pct,
            power_on_hours: known.wear.power_on_hours,
            bad_sectors: known.wear.bad_sectors,
            failing: known.wear.failing,
            busy_pct: work.map(|w| w.0),
            read_mb_s: work.map(|w| w.1),
            write_mb_s: work.map(|w| w.2),
        }
    }
}

/// Внешние и виртуальные диски не показываем. На шине карт памяти бывает и встроенная память недорогих
/// ноутбуков (eMMC): она, в отличие от карты, несъёмная.
#[allow(non_upper_case_globals)]
fn is_external(bus: STORAGE_BUS_TYPE, removable: bool) -> bool {
    match bus {
        BusTypeUsb | BusType1394 | BusTypeVirtual | BusTypeFileBackedVirtual => true,
        BusTypeSd | BusTypeMmc => removable,
        _ => false,
    }
}

/// Занятость (%), чтение и запись (МБ/с) между двумя отметками. Время в них — в сотнях наносекунд.
fn activity(a: &DISK_PERFORMANCE, b: &DISK_PERFORMANCE) -> Option<(f64, f64, f64)> {
    let ticks = (b.QueryTime - a.QueryTime) as f64;
    if ticks <= 0.0 {
        return None;
    }
    let mb_s = |bytes: i64| bytes as f64 / 1e6 / (ticks / 1e7);
    let idle = (b.IdleTime - a.IdleTime) as f64 / ticks * 100.0;
    Some(((100.0 - idle).clamp(0.0, 100.0), mb_s(b.BytesRead - a.BytesRead), mb_s(b.BytesWritten - a.BytesWritten)))
}

/// Спрашивает один диск о температуре и износе, когда это можно и пора.
struct Examiner {
    path: Vec<u16>,
    id: Identity,
    spins: bool,
    /// Способы спросить температуру, лучший первым. Пусто — диск не отвечает ни на один.
    ways: Vec<fn(&Device) -> Option<f64>>,
    refusals: u32,
    asked: Option<Instant>,
    /// Сколько чтений и записей диск сделал к прошлому вопросу.
    work: Option<(u32, u32)>,
    wear_refusals: u32,
    wear_asked: Option<Instant>,
}

impl Examiner {
    /// None — этот диск спрашивать не следует.
    fn new(path: &[u16], id: Identity) -> Option<Examiner> {
        let driver = Node::of(path)?.parent()?.driver()?;
        if !SAFE_DRIVERS.iter().any(|d| d.eq_ignore_ascii_case(&driver)) {
            return None;
        }
        #[allow(non_upper_case_globals)]
        let ways: Vec<fn(&Device) -> Option<f64>> = match id.bus {
            BusTypeNvme => vec![Device::own_temperature],
            BusTypeSata | BusTypeAta => vec![Device::own_temperature, Device::smart_temperature],
            _ => return None,
        };
        let spins = Device::open(path)?.spins();
        Some(Examiner { path: path.to_vec(), id, spins, ways, refusals: 0, asked: None, work: None, wear_refusals: 0, wear_asked: None })
    }

    fn visit(&mut self, known: &Mutex<Known>) {
        let Some(device) = Device::open(&self.path) else { return };
        let plan = plan(self.spins, device.is_powered(), device.work() != self.work, self.asked.map(|t| t.elapsed()));
        // Диск отвечает долго — `known` на это время не занимаем.
        let (mut temp_c, mut wear) = (None, None);
        if plan == Plan::Ask {
            temp_c = self.temperature(&device);
            wear = self.wear(&device);
            (self.asked, self.work) = (Some(Instant::now()), device.work());
        }
        let mut known = known.lock().unwrap();
        known.visited = Some(Instant::now());
        if plan != Plan::Keep {
            known.temp_c = temp_c;
        }
        known.wear = wear.unwrap_or(known.wear);
    }

    /// None — ещё рано или диск не ответил.
    fn wear(&mut self, device: &Device) -> Option<Wear> {
        if self.wear_refusals == MAX_REFUSALS || self.wear_asked.is_some_and(|t| t.elapsed() < WEAR_PERIOD) {
            return None;
        }
        self.wear_asked = Some(Instant::now());
        let wear = device.wear(&self.id, self.spins);
        self.wear_refusals = if wear.is_some() { 0 } else { self.wear_refusals + 1 };
        wear
    }

    fn temperature(&mut self, device: &Device) -> Option<f64> {
        while let Some(way) = self.ways.first() {
            if let Some(t) = way(device) {
                self.refusals = 0;
                return Some(t);
            }
            self.refusals += 1;
            if self.ways.len() == 1 && self.refusals < MAX_REFUSALS {
                return None;
            }
            self.ways.remove(0);
            self.refusals = 0;
        }
        None
    }
}

#[derive(Debug, PartialEq)]
enum Plan {
    Ask,
    /// Прежнее число ещё годится.
    Keep,
    Forget,
}

/// `worked` — диск что-то делал с прошлого вопроса, `since` — сколько прошло (None — ещё не спрашивали).
fn plan(spins: bool, powered: bool, worked: bool, since: Option<Duration>) -> Plan {
    let period = if spins { HDD_PERIOD } else { SSD_PERIOD };
    match since {
        _ if !powered => Plan::Forget,
        None => Plan::Ask,
        Some(t) if t < period => Plan::Keep,
        Some(t) if spins && !worked => if t < HDD_REMEMBER { Plan::Keep } else { Plan::Forget },
        Some(_) => Plan::Ask,
    }
}

/// Как диск назвался.
#[derive(Clone, Debug, PartialEq)]
struct Identity {
    model: String,
    firmware: String,
    bus: STORAGE_BUS_TYPE,
    /// Съёмный, как карта памяти.
    removable: bool,
}

/// Диск, открытый без прав на его данные: для вопросов о нём самом их не нужно.
struct Device(HANDLE);

impl Drop for Device {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

impl Device {
    fn open(path: &[u16]) -> Option<Device> {
        let h = unsafe { CreateFileW(path.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, 0, null_mut()) };
        (h != INVALID_HANDLE_VALUE).then_some(Device(h))
    }

    fn control(&self, code: u32, input: &[u8], output: &mut [u8]) -> bool {
        let mut returned = 0;
        unsafe {
            DeviceIoControl(self.0, code, input.as_ptr().cast(), input.len() as u32, output.as_mut_ptr().cast(), output.len() as u32, &mut returned, null_mut()) != 0
        }
    }

    fn property<T>(&self, id: STORAGE_PROPERTY_ID, parse: impl Fn(&[u8]) -> Option<T>) -> Option<T> {
        let q = STORAGE_PROPERTY_QUERY { PropertyId: id, QueryType: PropertyStandardQuery, AdditionalParameters: [0] };
        let q = unsafe { std::slice::from_raw_parts((&raw const q).cast::<u8>(), size_of_val(&q)) };
        let mut buf = [0u8; 1024];
        if self.control(IOCTL_STORAGE_QUERY_PROPERTY, q, &mut buf) { parse(&buf) } else { None }
    }

    fn identity(&self) -> Option<Identity> {
        self.property(StorageDeviceProperty, parse_identity)
    }

    /// Жёсткий диск с крутящимися пластинами. Не знает — считаем, что да: так бережнее.
    fn spins(&self) -> bool {
        self.property(StorageDeviceSeekPenaltyProperty, |buf| Some(read::<DEVICE_SEEK_PENALTY_DESCRIPTOR>(buf)?.IncursSeekPenalty)).unwrap_or(true)
    }

    /// false — Windows остановила диск. Сам диск от этого вопроса не просыпается.
    fn is_powered(&self) -> bool {
        let mut on = 1;
        unsafe { GetDevicePowerState(self.0, &mut on) == 0 || on != 0 }
    }

    /// Счётчики работы с начала жизни диска; ведёт их Windows.
    fn performance(&self) -> Option<DISK_PERFORMANCE> {
        let mut buf = [0u8; size_of::<DISK_PERFORMANCE>()];
        if self.control(IOCTL_DISK_PERFORMANCE, &[], &mut buf) { read(&buf) } else { None }
    }

    fn work(&self) -> Option<(u32, u32)> {
        self.performance().map(|p| (p.ReadCount, p.WriteCount))
    }

    /// Температура по-новому: NVMe и многие SATA-накопители.
    fn own_temperature(&self) -> Option<f64> {
        self.property(StorageDeviceTemperatureProperty, parse_temperature)
    }

    /// Температура из SMART: жёсткие диски и старые SSD.
    fn smart_temperature(&self) -> Option<f64> {
        Smart::parse(&self.smart()?)?.temperature()
    }

    fn smart(&self) -> Option<[u8; size_of::<STORAGE_PREDICT_FAILURE>()]> {
        let mut buf = [0u8; size_of::<STORAGE_PREDICT_FAILURE>()];
        self.control(IOCTL_STORAGE_PREDICT_FAILURE, &[], &mut buf).then_some(buf)
    }

    fn wear(&self, id: &Identity, spins: bool) -> Option<Wear> {
        const HEALTH: u32 = 0x02;
        if id.bus == BusTypeNvme {
            return wear::nvme(&self.log_page(ProtocolTypeNvme, NVMeDataTypeLogPage, HEALTH, 0)?);
        }
        let answer = self.smart()?;
        let smart = Smart::parse(&answer)?;
        Some(if spins { wear::hard_disk(&smart) } else { wear::ssd(&id.model, &id.firmware, &smart, || self.standard_used()) })
    }

    /// Сколько израсходовал SATA-накопитель, по стандартному журналу статистики. Сначала узнаём, ведёт ли его диск:
    /// просьбу о незнакомом журнале он счёл бы ошибкой.
    fn standard_used(&self) -> Option<u8> {
        const DIRECTORY: u32 = 0x00;
        const STATISTICS: u32 = 0x04;
        const SOLID_STATE: u8 = 0x07;
        let ask = |log, page| self.log_page(ProtocolTypeAta, AtaDataTypeLogPage, log, page);
        let pages_in_log = ask(DIRECTORY, 0)?[STATISTICS as usize * 2];
        if pages_in_log == 0 {
            return None;
        }
        let list = ask(STATISTICS, 0)?;
        list[9..].iter().take(list[8] as usize).find(|&&page| page == SOLID_STATE)?;
        wear::standard_used(&ask(STATISTICS, SOLID_STATE as u32)?)
    }

    /// Страница журнала, который ведёт сам диск.
    fn log_page(&self, protocol: i32, kind: i32, log: u32, page: u32) -> Option<[u8; 512]> {
        /// Запрос и ответ начинаются одинаково: 8 байт и STORAGE_PROTOCOL_SPECIFIC_DATA (40 байт).
        const HEAD: usize = 48;
        let head = [StorageDeviceProtocolSpecificProperty as u32, PropertyStandardQuery as u32, protocol as u32, kind as u32, log, page, 40, 512];
        let mut buf = [0u8; HEAD + 512];
        buf.chunks_exact_mut(4).zip(head).for_each(|(cell, v)| cell.copy_from_slice(&v.to_le_bytes()));
        let question = buf;
        self.control(IOCTL_STORAGE_QUERY_PROPERTY, &question, &mut buf).then(|| buf[HEAD..].try_into().unwrap())
    }
}

/// Буфер байтов не выровнен под структуру — копируем, а не ссылаемся.
fn read<T: Copy>(buf: &[u8]) -> Option<T> {
    (buf.len() >= size_of::<T>()).then(|| unsafe { std::ptr::read_unaligned(buf.as_ptr().cast()) })
}

fn parse_identity(buf: &[u8]) -> Option<Identity> {
    let d: STORAGE_DEVICE_DESCRIPTOR = read(buf)?;
    let text = |offset: u32| {
        let bytes = buf.get(offset as usize..).filter(|_| offset != 0).unwrap_or(&[]);
        String::from_utf8_lossy(bytes.split(|&b| b == 0).next().unwrap_or(&[])).trim().to_string()
    };
    let (model, firmware) = (text(d.ProductIdOffset), text(d.ProductRevisionOffset));
    Some(Identity { model: if model.is_empty() { "Disk".into() } else { model }, firmware, bus: d.BusType, removable: d.RemovableMedia })
}

fn parse_temperature(buf: &[u8]) -> Option<f64> {
    const NOT_REPORTED: i16 = i16::MIN;
    let d: STORAGE_TEMPERATURE_DATA_DESCRIPTOR = read(buf)?;
    let t = d.TemperatureInfo[0].Temperature;
    (d.InfoCount != 0 && t != NOT_REPORTED).then_some(t as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Байты структуры, положенные со сдвигом 1 — заведомо невыровненно.
    fn misaligned<T>(v: &T) -> Vec<u8> {
        let bytes = unsafe { std::slice::from_raw_parts((v as *const T).cast::<u8>(), size_of::<T>()) };
        let mut out = vec![0u8; 1];
        out.extend_from_slice(bytes);
        out.resize(1 + 1024, 0);
        out
    }

    #[test]
    fn temperature_parses_from_unaligned_buffer() {
        let mut d = STORAGE_TEMPERATURE_DATA_DESCRIPTOR { InfoCount: 1, ..Default::default() };
        d.TemperatureInfo[0].Temperature = 33;
        assert_eq!(parse_temperature(&misaligned(&d)[1..]), Some(33.0));
        d.TemperatureInfo[0].Temperature = i16::MIN;
        assert_eq!(parse_temperature(&misaligned(&d)[1..]), None, "диск ответил «не знаю»");
        d.InfoCount = 0;
        assert_eq!(parse_temperature(&misaligned(&d)[1..]), None);
    }

    #[test]
    fn identity_parses_from_unaligned_buffer() {
        let off = size_of::<STORAGE_DEVICE_DESCRIPTOR>() + 4;
        let d = STORAGE_DEVICE_DESCRIPTOR { ProductIdOffset: off as u32, ProductRevisionOffset: off as u32 + 20, BusType: BusTypeSata, RemovableMedia: true, ..Default::default() };
        let mut buf = misaligned(&d);
        buf[1 + off..][..10].copy_from_slice(b"TEST DISK ");
        buf[1 + off + 20..][..4].copy_from_slice(b"1.0 ");
        let id = Identity { model: "TEST DISK".into(), firmware: "1.0".into(), bus: BusTypeSata, removable: true };
        assert_eq!(parse_identity(&buf[1..]), Some(id));
        assert_eq!(parse_identity(&misaligned(&STORAGE_DEVICE_DESCRIPTOR::default())[1..]).unwrap().model, "Disk");
    }

    #[test]
    fn soldered_memory_is_a_disk_and_a_card_is_not() {
        assert!(!is_external(BusTypeMmc, false) && !is_external(BusTypeSd, false), "eMMC недорогого ноутбука");
        assert!(is_external(BusTypeMmc, true) && is_external(BusTypeSd, true));
        assert!(is_external(BusTypeUsb, false) && !is_external(BusTypeNvme, false) && !is_external(BusTypeSata, true));
    }

    /// Диск застрял вместе со своим потоком: прежнее число за нынешнее не выдаём, а износ не устаревает.
    #[test]
    fn temperature_of_a_stuck_disk_is_not_shown() {
        let drive = |ago: u64| {
            let visited = Instant::now().checked_sub(Duration::from_secs(ago));
            let wear = Wear { life_left_pct: Some(84), ..Default::default() };
            Drive { path: vec![0], name: "X".into(), prev: None, known: Arc::new(Mutex::new(Known { temp_c: Some(40.0), wear, visited })) }.sample()
        };
        assert_eq!((drive(29).temp_c, drive(31).temp_c, drive(31).life_left_pct), (Some(40.0), None, Some(84)));
    }

    #[test]
    fn sleeping_and_idle_hard_disks_are_left_alone() {
        let s = |n| Some(Duration::from_secs(n));
        assert_eq!(plan(true, false, true, None), Plan::Forget, "спит — не будим даже ради первого раза");
        assert_eq!(plan(false, false, true, s(1000)), Plan::Forget);
        assert_eq!(plan(true, true, false, None), Plan::Ask);
        assert_eq!(plan(true, true, true, s(59)), Plan::Keep);
        assert_eq!(plan(true, true, true, s(60)), Plan::Ask);
        assert_eq!(plan(true, true, false, s(60)), Plan::Keep, "не работал — не спрашиваем");
        assert_eq!(plan(true, true, false, s(600)), Plan::Forget);
        assert_eq!(plan(false, true, false, s(10)), Plan::Ask, "у SSD нечему раскручиваться");
        assert_eq!(plan(false, true, true, s(9)), Plan::Keep);
    }

    #[test]
    fn activity_is_the_difference_of_two_marks() {
        let mark = |read, written, idle, at| DISK_PERFORMANCE { BytesRead: read, BytesWritten: written, IdleTime: idle, QueryTime: at, ..Default::default() };
        let start = mark(1_000_000, 5_000_000, 70_000_000, 100_000_000);
        // За 2 секунды: 1,5 с простоя, прочитано 40 МБ, записано 6 МБ.
        let end = mark(41_000_000, 11_000_000, 85_000_000, 120_000_000);
        assert_eq!(activity(&start, &end), Some((25.0, 20.0, 3.0)));
        assert_eq!(activity(&end, &end), None);
    }

    /// На этом ПК хотя бы один внутренний диск обязан найтись, считать работу и (если драйвер свой) отдать температуру.
    #[test]
    fn disks_of_this_pc_answer() {
        let mut s = DiskSensor::default();
        s.sample();
        std::thread::sleep(Duration::from_millis(1500));
        let disks = s.sample();
        println!("{disks:#?}");
        assert!(disks.iter().any(|d| !d.name.is_empty() && d.busy_pct.is_some_and(|b| (0.0..=100.0).contains(&b))), "{disks:?}");
        assert!(disks.iter().filter_map(|d| d.temp_c).all(|t| (1.0..100.0).contains(&t)), "{disks:?}");
        assert!(disks.iter().filter_map(|d| d.life_left_pct).all(|left| left <= 100), "{disks:?}");
    }
}
