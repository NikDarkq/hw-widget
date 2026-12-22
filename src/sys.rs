//! Память и батарея.

use windows_sys::Win32::System::Power::{GetPwrCapabilities, GetSystemPowerStatus, SYSTEM_POWER_CAPABILITIES, SYSTEM_POWER_STATUS};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

use crate::model::{Battery, Ram};

const MIB: u64 = 1024 * 1024;

pub fn ram() -> Ram {
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
        return Ram::default();
    }
    Ram {
        used_mb: Some((m.ullTotalPhys - m.ullAvailPhys) / MIB),
        total_mb: Some(m.ullTotalPhys / MIB),
    }
}

/// None — батареи нет: это настольный ПК.
pub fn battery() -> Option<Battery> {
    const NO_BATTERY: u8 = 128;
    const UNKNOWN: u8 = 255;
    let mut s = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut s) } == 0 || s.BatteryFlag == UNKNOWN || s.BatteryFlag & NO_BATTERY != 0 {
        return None;
    }
    Some(Battery {
        charge_pct: (s.BatteryLifePercent != UNKNOWN).then_some(s.BatteryLifePercent as u32),
        plugged_in: s.ACLineStatus == 1,
    })
}

/// Ноутбук или планшет: видеокарте в нём надо давать спать.
pub fn is_laptop() -> bool {
    let mut c = SYSTEM_POWER_CAPABILITIES::default();
    unsafe { GetPwrCapabilities(&mut c) && laptop(&c) }
}

/// Источник бесперебойного питания по USB для Windows тоже батарея, только «на короткое время».
fn laptop(c: &SYSTEM_POWER_CAPABILITIES) -> bool {
    c.LidPresent || c.SystemBatteriesPresent && !c.BatteriesAreShortTerm
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Источник бесперебойного питания Windows тоже показывает батареей, но видеокарта от этого не засыпает.
    #[test]
    fn ups_does_not_make_a_laptop() {
        let pc = |lid, battery, short_term| SYSTEM_POWER_CAPABILITIES { LidPresent: lid, SystemBatteriesPresent: battery, BatteriesAreShortTerm: short_term, ..Default::default() };
        assert!(!laptop(&pc(false, false, false)), "настольный ПК");
        assert!(!laptop(&pc(false, true, true)), "настольный ПК с ИБП");
        assert!(laptop(&pc(true, true, false)));
        assert!(laptop(&pc(false, true, false)), "планшет: крышки нет");
    }

    #[test]
    fn used_memory_is_below_total() {
        let r = ram();
        assert!(r.total_mb.unwrap() > 500);
        assert!((1..r.total_mb.unwrap()).contains(&r.used_mb.unwrap()));
    }
}
