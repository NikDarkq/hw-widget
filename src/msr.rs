//! Регистры процессоров Intel и общие с AMD приёмы расчёта. Только чистые функции.

pub const IA32_THERM_STATUS: u32 = 0x19C;
pub const IA32_PACKAGE_THERM_STATUS: u32 = 0x1B1;
pub const MSR_TEMPERATURE_TARGET: u32 = 0x1A2;
pub const MSR_PLATFORM_INFO: u32 = 0xCE;
pub const IA32_MPERF: u32 = 0xE7;
pub const IA32_APERF: u32 = 0xE8;
pub const MSR_RAPL_POWER_UNIT: u32 = 0x606;
pub const MSR_PKG_ENERGY_STATUS: u32 = 0x611;

/// TjMax из MSR_TEMPERATURE_TARGET, биты 23:16.
pub fn tjmax(temp_target: u64) -> u32 {
    ((temp_target >> 16) & 0xFF) as u32
}

/// Температура ядра или всего процессора: предел минус показание (биты 22:16).
/// None, если бит 31 (Reading Valid) не выставлен.
pub fn temperature(tjmax: u32, therm_status: u64) -> Option<f64> {
    (therm_status & (1 << 31) != 0).then(|| tjmax as f64 - ((therm_status >> 16) & 0x7F) as f64)
}

/// Бит 0 THERM_STATUS: процессор сейчас сбрасывает частоту по температуре.
pub fn throttling(therm_status: u64) -> bool {
    therm_status & 1 != 0
}

/// Паспортная частота, с которой тикают TSC и MPERF: множитель (биты 15:8) × 100 МГц.
pub fn base_mhz(platform_info: u64) -> f64 {
    ((platform_info >> 8) & 0xFF) as f64 * 100.0
}

/// Измеренный TSC у Skylake и новее отличается от паспортной частоты до 0,8 % — тогда верим
/// паспорту. Разница больше — шина не 100 МГц (старый процессор, разгон): верим измерению.
pub fn tick_mhz(base_mhz: Option<f64>, tsc_mhz: f64) -> f64 {
    base_mhz.filter(|b| (b / tsc_mhz - 1.0).abs() < 0.01).unwrap_or(tsc_mhz)
}

/// Средняя частота ядра за интервал, пока оно не спало. MPERF тикает с постоянной частотой,
/// APERF — с настоящей: отсюда постоянная × ΔAPERF/ΔMPERF, и у Intel, и у AMD.
pub fn effective_mhz(tick_mhz: f64, d_aperf: u64, d_mperf: u64) -> Option<f64> {
    if d_mperf == 0 {
        return None;
    }
    Some(tick_mhz * d_aperf as f64 / d_mperf as f64)
}

/// Единица энергии RAPL в джоулях: 1 / 2^ESU, ESU — биты 12:8 регистра единиц (одинаково у Intel и AMD).
pub fn energy_unit_j(power_unit: u64) -> f64 {
    1.0 / (1u64 << ((power_unit >> 8) & 0x1F)) as f64
}

/// У Atom ядер Silvermont и Airmont те же биты значат другое: 2^ESU микроджоулей.
pub fn atom_energy_unit_j(power_unit: u64) -> f64 {
    1e-6 * (1u64 << ((power_unit >> 8) & 0x1F)) as f64
}

pub fn is_silvermont(family: u32, model: u32) -> bool {
    family == 6 && matches!(model, 0x37 | 0x4A | 0x4C | 0x4D | 0x5A | 0x5D)
}

/// Приращение 32-битного счётчика энергии с учётом переполнения.
pub fn energy_delta(prev: u64, now: u64) -> u64 {
    (now as u32).wrapping_sub(prev as u32) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tjmax_reads_bits_23_16() {
        assert_eq!(tjmax(0x0064_0000), 100);
    }

    #[test]
    fn temperature_is_tjmax_minus_readout_when_valid() {
        // readout 0x26 = 38 → 100 − 38 = 62
        assert_eq!(temperature(100, 0x8826_0000), Some(62.0));
        assert_eq!(temperature(100, 0x0026_0000), None);
    }

    #[test]
    fn clock_ticks_at_the_rated_frequency_unless_the_bus_is_not_100_mhz() {
        assert_eq!(base_mhz(0x2800), 4000.0);
        assert_eq!(tick_mhz(Some(1500.0), 1512.0), 1500.0); // Ice Lake: TSC от кварца
        assert_eq!(tick_mhz(Some(2000.0), 2666.7), 2666.7); // Nehalem: шина 133 МГц
        assert_eq!(tick_mhz(None, 3400.0), 3400.0);
    }

    #[test]
    fn throttling_is_bit_0_only() {
        assert!(throttling(1));
        assert!(!throttling(2));
    }

    #[test]
    fn effective_mhz_scales_by_aperf_over_mperf() {
        assert_eq!(effective_mhz(4000.0, 110, 100), Some(4400.0));
    }

    #[test]
    fn effective_mhz_is_none_without_mperf_ticks() {
        assert_eq!(effective_mhz(4000.0, 5, 0), None);
    }

    #[test]
    fn energy_unit_from_esu_bits() {
        // ESU = 0x0E = 14 → 1/16384 Дж (типично для Haswell)
        assert_eq!(energy_unit_j(0x000A_0E03), 1.0 / 16384.0);
        // Bay Trail: ESU = 5 → 32 мкДж
        assert!((atom_energy_unit_j(0x0000_0505) - 32e-6).abs() < 1e-12);
    }

    #[test]
    fn energy_delta_survives_32bit_wrap() {
        assert_eq!(energy_delta(0xFFFF_FFF0, 0x10), 0x20);
        assert_eq!(energy_delta(100, 300), 200);
    }
}
