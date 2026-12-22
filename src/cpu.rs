//! Датчики процессора: регистры Intel или AMD через PawnIO, если можно; иначе счётчики Windows (PDH).

use std::arch::x86_64::{__cpuid, _rdtsc};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::System::SystemInformation::{
    GROUP_AFFINITY, GetLogicalProcessorInformationEx, LOGICAL_PROCESSOR_RELATIONSHIP, RelationProcessorCore,
    RelationProcessorPackage, SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
};
use windows_sys::Win32::System::Threading::{
    CreateMutexExW, GetCurrentThread, ReleaseMutex, SYNCHRONIZATION_SYNCHRONIZE, SetThreadGroupAffinity, WaitForSingleObject,
};
use windows_sys::w;

use crate::model::Cpu;
use crate::pawnio::{self, Driver, OpenError};
use crate::pdh::Pdh;
use crate::{amd, msr};

/// Дольше между опросами проходит, только если ПК спал. Счётчики после сна начинают заново, сравнивать их нельзя.
const SLEPT: Duration = Duration::from_secs(10);
/// Столько показываем прошлую температуру AMD, если датчики занял другой монитор железа.
const REMEMBER: Duration = Duration::from_secs(3);

pub struct CpuSensor {
    name: String,
    registers: Option<Registers>,
    note: Option<String>,
    no_driver: bool,
    pdh: Option<Pdh>,
    /// Когда спрашивали в прошлый раз.
    asked: Instant,
}

impl CpuSensor {
    /// Никогда не падает: чего нет, то отмечается в `source_note`.
    pub fn new() -> CpuSensor {
        let id = Id::read();
        let (registers, mut note, no_driver) = match Registers::open(&id) {
            Ok(r) => (Some(r), None, false),
            Err(e) => {
                let note = match &e {
                    OpenError::NotAdmin => "run HW Widget as administrator to read the CPU sensors".into(),
                    OpenError::NotInstalled(code) => format!("the PawnIO driver is not installed or not running, error {code}"),
                    OpenError::Other(why) => why.clone(),
                };
                (None, Some(note), matches!(e, OpenError::NotInstalled(_)))
            }
        };
        let pdh = match Pdh::new() {
            Ok(p) => Some(p),
            Err(e) => {
                note = Some(note.map_or(e.clone(), |n| format!("{n}; {e}")));
                None
            }
        };
        CpuSensor { name: id.name, registers, note, no_driver, pdh, asked: Instant::now() }
    }

    pub fn sample(&mut self) -> Cpu {
        // Пока ПК спит, простой не считается: счётчик Windows принял бы сон за работу и показал бы 100 %.
        let slept = std::mem::replace(&mut self.asked, Instant::now()).elapsed() >= SLEPT;
        let pdh = self.pdh.as_mut().map(|p| p.sample());
        let mut cpu = Cpu {
            name: self.name.clone(),
            source: "pdh".into(),
            source_note: self.note.clone(),
            no_driver: self.no_driver,
            load_pct: pdh.as_ref().and_then(|p| p.load_pct).filter(|_| !slept),
            ..Default::default()
        };
        match self.registers.as_mut().map(|r| r.sample(&mut cpu)) {
            Some(Ok(())) => cpu.source = "pawnio".into(),
            Some(Err(e)) => cpu.source_note = Some(e),
            None => {}
        }
        cpu.avg_mhz = mean(cpu.cores_mhz.iter().flatten()).or_else(|| pdh.and_then(|p| Some(p.nominal_mhz? * p.performance_pct? / 100.0)));
        cpu
    }
}

fn mean<'a>(values: impl Iterator<Item = &'a f64>) -> Option<f64> {
    let (sum, n) = values.fold((0.0, 0), |(sum, n), v| (sum + v, n + 1));
    (n > 0).then(|| sum / n as f64)
}

/// Что это за процессор — по команде CPUID.
struct Id {
    intel: bool,
    amd: bool,
    family: u32,
    model: u32,
    name: String,
    /// CPUID 6, EAX: какие есть датчики температуры.
    thermal: u32,
}

impl Id {
    fn read() -> Id {
        let zero = __cpuid(0);
        let vendor = [zero.ebx, zero.edx, zero.ecx].map(u32::to_le_bytes).concat();
        let (family, model) = family_model(__cpuid(1).eax);
        let brand: Vec<u8> =
            (0x8000_0002u32..=0x8000_0004).flat_map(|leaf| { let r = __cpuid(leaf); [r.eax, r.ebx, r.ecx, r.edx] }).flat_map(u32::to_le_bytes).collect();
        let brand = String::from_utf8_lossy(&brand);
        Id {
            intel: vendor == b"GenuineIntel",
            amd: vendor == b"AuthenticAMD",
            family,
            model,
            name: brand.trim_matches('\0').split_whitespace().collect::<Vec<_>>().join(" "),
            thermal: if zero.eax >= 6 { __cpuid(6).eax } else { 0 },
        }
    }
}

/// Семейство и модель из CPUID 1, EAX: старшие части прибавляются только там, где они есть.
fn family_model(eax: u32) -> (u32, u32) {
    let base = eax >> 8 & 0xF;
    let family = if base == 0xF { base + (eax >> 20 & 0xFF) } else { base };
    let high = if base == 0xF || base == 6 { eax >> 16 & 0xF } else { 0 };
    (family, high << 4 | (eax >> 4 & 0xF))
}

struct Registers {
    dev: Driver,
    cores: Vec<GROUP_AFFINITY>,
    /// По одному ядру от каждого процессора: на серверных платах их бывает два.
    packages: Vec<GROUP_AFFINITY>,
    kind: Kind,
    mperf: u32,
    aperf: u32,
    base_mhz: Option<f64>,
    energy: Option<Energy>,
    prev: Option<Marks>,
}

enum Kind {
    Intel { tjmax: u32, package: bool },
    Amd { excess: f64, chiplets: Vec<u32>, pci: PciLock, last: Option<(Instant, Heat)> },
}

/// Температура процессора AMD и его кристаллов.
struct Heat {
    package: f64,
    chiplets: Vec<f64>,
}

/// Счётчик энергии процессора: регистр и сколько джоулей в единице.
struct Energy {
    register: u32,
    unit_j: f64,
}

/// Показания счётчиков на прошлом опросе: частота и ватты — это разница с ними.
struct Marks {
    at: Instant,
    tsc: u64,
    clocks: Vec<Option<(u64, u64)>>,
    /// От каждого процессора.
    energy: Vec<Option<u64>>,
}

impl Registers {
    fn open(id: &Id) -> Result<Registers, OpenError> {
        // Виртуальные машины датчиков процессора не показывают.
        const HAS_SENSOR: u32 = 1;
        const HAS_PACKAGE_SENSOR: u32 = 1 << 6;
        let other = |why: String| OpenError::Other(why);
        let cores = first_threads(RelationProcessorCore);
        let packages = first_threads(RelationProcessorPackage);
        let first = *packages.first().ok_or_else(|| other("cannot list the CPU cores".into()))?;
        let (dev, kind, mperf, aperf, unit, energy) = if id.intel && id.thermal & HAS_SENSOR != 0 {
            let dev = Driver::open(pawnio::INTEL)?;
            let tjmax = msr::tjmax(on_core(&first, || dev.msr(msr::MSR_TEMPERATURE_TARGET)).map_err(other)?);
            if tjmax == 0 {
                return Err(other("the CPU does not tell its temperature limit".into())); // без него отсчитывать не от чего
            }
            let kind = Kind::Intel { tjmax, package: id.thermal & HAS_PACKAGE_SENSOR != 0 };
            (dev, kind, msr::IA32_MPERF, msr::IA32_APERF, msr::MSR_RAPL_POWER_UNIT, msr::MSR_PKG_ENERGY_STATUS)
        } else if id.amd && (0x17..=0x1A).contains(&id.family) {
            let dev = Driver::open(pawnio::AMD_ZEN)?;
            let (excess, chiplets) = (amd::tctl_excess(&id.name), amd::chiplet_addresses(id.family, id.model));
            let kind = Kind::Amd { excess, chiplets, pci: PciLock::new(), last: None };
            (dev, kind, amd::MPERF, amd::APERF, amd::POWER_UNIT, amd::PACKAGE_ENERGY)
        } else {
            return Err(other(format!("temperature of this CPU is not supported (family {:#X}, model {:#X})", id.family, id.model)));
        };
        let decode = if id.intel && msr::is_silvermont(id.family, id.model) { msr::atom_energy_unit_j } else { msr::energy_unit_j };
        // Счётчика энергии нет у самых старых процессоров — тогда просто без ваттов.
        let energy = on_core(&first, || dev.msr(unit)).ok().map(|u| Energy { register: energy, unit_j: decode(u) });
        let base_mhz = if id.intel { on_core(&first, || dev.msr(msr::MSR_PLATFORM_INFO)).ok().map(msr::base_mhz) } else { None };
        Ok(Registers { dev, cores, packages, kind, mperf, aperf, base_mhz, energy, prev: None })
    }

    /// Дописывает в снимок то, что знают регистры.
    fn sample(&mut self, cpu: &mut Cpu) -> Result<(), String> {
        let mut clocks = Vec::new();
        let mut throttling = false;
        for core in &self.cores {
            let intel = matches!(self.kind, Kind::Intel { .. });
            let (status, pair) = on_core(core, || {
                let status = if intel { Some(self.dev.msr(msr::IA32_THERM_STATUS)?) } else { None };
                Ok((status, self.dev.msr(self.mperf).ok().zip(self.dev.msr(self.aperf).ok())))
            })?;
            if let (Kind::Intel { tjmax, .. }, Some(status)) = (&self.kind, status) {
                cpu.cores_c.push(msr::temperature(*tjmax, status));
                throttling |= msr::throttling(status);
            }
            clocks.push(pair);
        }
        // Время — рядом с энергией: из них и выходят ватты. И до температур: у AMD их, бывает, ждут.
        let (at, tsc) = (Instant::now(), unsafe { _rdtsc() });
        let energy: Vec<Option<u64>> = match &self.energy {
            // Ноль — счётчика на самом деле нет (так бывает в виртуальной машине).
            Some(e) => self.packages.iter().map(|p| on_core(p, || self.dev.msr(e.register)).ok().filter(|&j| j != 0)).collect(),
            None => Vec::new(),
        };
        match &mut self.kind {
            Kind::Intel { tjmax, package } => {
                cpu.tjmax_c = Some(*tjmax);
                cpu.max_core_c = cpu.cores_c.iter().flatten().copied().reduce(f64::max);
                for p in self.packages.iter().filter(|_| *package) {
                    if let Ok(status) = on_core(p, || self.dev.msr(msr::IA32_PACKAGE_THERM_STATUS)) {
                        cpu.package_c = [cpu.package_c, msr::temperature(*tjmax, status)].into_iter().flatten().reduce(f64::max);
                        throttling |= msr::throttling(status);
                    }
                }
                cpu.throttling = Some(throttling);
            }
            Kind::Amd { excess, chiplets, pci, last } => {
                if let Some(heat) = pci.lock().and_then(|_turn| Heat::read(&self.dev, *excess, chiplets)) {
                    *last = Some((at, heat));
                }
                if let Some((_, heat)) = last.as_ref().filter(|(t, _)| at.duration_since(*t) < REMEMBER) {
                    cpu.package_c = Some(heat.package);
                    cpu.chiplets_c = heat.chiplets.clone();
                    cpu.max_core_c = heat.chiplets.iter().copied().reduce(f64::max);
                    if self.packages.len() > 1 {
                        cpu.source_note = Some("the temperatures are of the first processor only".into());
                    }
                } else {
                    cpu.source_note = Some("the CPU temperature sensor did not answer, another hardware monitor may be using it".into());
                }
            }
        }
        if let Some(p) = self.prev.as_ref().filter(|p| at.duration_since(p.at) < SLEPT) {
            let dt = at.duration_since(p.at).as_secs_f64();
            let tick_mhz = msr::tick_mhz(self.base_mhz, tsc.wrapping_sub(p.tsc) as f64 / dt / 1e6);
            cpu.cores_mhz = clocks
                .iter()
                .zip(&p.clocks)
                .map(|(now, was)| {
                    let ((mperf, aperf), (was_mperf, was_aperf)) = ((*now)?, (*was)?);
                    msr::effective_mhz(tick_mhz, aperf.wrapping_sub(was_aperf), mperf.wrapping_sub(was_mperf))
                })
                .collect();
            if let Some(e) = &self.energy {
                let joules = |(now, was): (&Option<u64>, &Option<u64>)| Some(msr::energy_delta((*was)?, (*now)?) as f64 * e.unit_j);
                cpu.package_w = energy.iter().zip(&p.energy).map(joules).sum::<Option<f64>>().map(|j| j / dt);
            }
        }
        self.prev = Some(Marks { at, tsc, clocks, energy });
        Ok(())
    }
}

impl Heat {
    /// Только под замком шины PCI.
    fn read(dev: &Driver, excess: f64, chiplets: &[u32]) -> Option<Heat> {
        let package = amd::tctl(dev.smn(amd::TCTL).ok()?)? - excess;
        Some(Heat { package, chiplets: chiplets.iter().filter_map(|&a| amd::chiplet(dev.smn(a).ok()?)).collect() })
    }
}

/// Первый логический процессор каждого физического ядра или, если так попросить, каждого процессора.
/// Больше 64 логических процессоров Windows делит на группы.
fn first_threads(of: LOGICAL_PROCESSOR_RELATIONSHIP) -> Vec<GROUP_AFFINITY> {
    let mut len = 0u32;
    unsafe { GetLogicalProcessorInformationEx(of, null_mut(), &mut len) };
    let mut buf = vec![0u64; (len as usize).div_ceil(8)];
    let start = buf.as_mut_ptr().cast::<u8>();
    let mut found = Vec::new();
    unsafe {
        if GetLogicalProcessorInformationEx(of, start.cast(), &mut len) == 0 {
            return found;
        }
        let mut at = 0;
        while at < len as usize {
            let record = &*start.add(at).cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>();
            let mut thread = record.Anonymous.Processor.GroupMask[0];
            thread.Mask &= thread.Mask.wrapping_neg(); // младший бит — первый поток
            found.push(thread);
            at += record.Size as usize;
        }
    }
    found
}

/// Выполняет `read` на заданном ядре: регистры у каждого ядра свои.
fn on_core<T>(core: &GROUP_AFFINITY, read: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let mut old = GROUP_AFFINITY::default();
    unsafe {
        let me = GetCurrentThread();
        if SetThreadGroupAffinity(me, core, &mut old) == 0 {
            return Err("cannot switch to a CPU core".into());
        }
        let result = read();
        SetThreadGroupAffinity(me, &old, null_mut());
        result
    }
}

/// Датчики AMD читаются в два шага через шину PCI. По общему уговору все мониторы железа
/// (HWiNFO, LibreHardwareMonitor и прочие) берут для этого один мьютекс, иначе собьют друг друга.
struct PciLock(HANDLE);

unsafe impl Send for PciLock {}

struct PciTurn<'a>(&'a PciLock);

impl PciLock {
    /// Просим только право ждать: полных прав на мьютекс, созданный службой Windows, не дают и администратору.
    fn new() -> PciLock {
        PciLock(unsafe { CreateMutexExW(null(), w!(r"Global\Access_PCI"), 0, SYNCHRONIZATION_SYNCHRONIZE) })
    }

    fn lock(&self) -> Option<PciTurn<'_>> {
        let got = unsafe { WaitForSingleObject(self.0, 100) };
        (got == WAIT_OBJECT_0 || got == WAIT_ABANDONED).then_some(PciTurn(self))
    }
}

impl Drop for PciTurn<'_> {
    fn drop(&mut self) {
        unsafe { ReleaseMutex(self.0.0) };
    }
}

impl Drop for PciLock {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn family_and_model_join_their_halves() {
        assert_eq!(family_model(0x0003_06C3), (6, 0x3C)); // i7-4790K
        assert_eq!(family_model(0x000B_0671), (6, 0xB7)); // Raptor Lake
        assert_eq!(family_model(0x0087_0F10), (0x17, 0x71)); // Ryzen 3000
        assert_eq!(family_model(0x00A6_0F12), (0x19, 0x61)); // Ryzen 7000
        assert_eq!(family_model(0x00B4_0F40), (0x1A, 0x44)); // Ryzen 9000
    }

    #[test]
    fn cores_are_distinct_and_the_thread_really_moves_to_each() {
        use windows_sys::Win32::System::Threading::{ALL_PROCESSOR_GROUPS, GetActiveProcessorCount};
        let cores = first_threads(RelationProcessorCore);
        let threads = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) } as usize;
        assert!((1..=threads).contains(&cores.len()), "{} ядер на {threads} потоков", cores.len());
        for core in &cores {
            let here = on_core(core, || Ok(unsafe { windows_sys::Win32::System::Threading::GetCurrentProcessorNumber() })).unwrap();
            assert_eq!(core.Mask, 1 << here);
        }
    }

    // Без админа (так гоняются тесты) драйвер не открыть: должен быть путь PDH,
    // с причиной и без выдуманных температур; частота и загрузка — со второго опроса.
    #[test]
    fn without_driver_falls_back_to_pdh_with_reason() {
        let mut s = CpuSensor::new();
        let _ = s.sample();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let c = s.sample();
        if c.source == "pawnio" {
            return; // запущено от админа с PawnIO — эта ветка не про то
        }
        assert_eq!(c.source, "pdh");
        assert!(c.source_note.is_some());
        assert!(c.package_c.is_none() && c.cores_c.is_empty() && c.tjmax_c.is_none());
        assert!(c.throttling.is_none());
        let mhz = c.avg_mhz.expect("частота из PDH");
        assert!((300.0..7000.0).contains(&mhz), "{mhz}");
        let load = c.load_pct.expect("загрузка из PDH");
        assert!((0.0..=100.0).contains(&load), "{load}");
        assert!(!c.name.is_empty());
    }

    #[test]
    fn no_load_is_claimed_right_after_sleep() {
        let mut s = CpuSensor::new();
        let mut look = |slept: u64| {
            std::thread::sleep(Duration::from_millis(1100));
            s.asked -= Duration::from_secs(slept);
            s.sample().load_pct
        };
        assert!(look(0).is_some());
        assert_eq!(look(60), None);
        assert!(look(0).is_some());
    }
}
