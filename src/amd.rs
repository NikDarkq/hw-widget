//! Температуры AMD Ryzen, Threadripper и EPYC (ядра Zen). Только чистые функции; адреса и биты —
//! как в драйвере Linux drivers/hwmon/k10temp.c и в LibreHardwareMonitor.

/// Регистры MSR: счётчики частоты только для чтения и энергия.
pub const MPERF: u32 = 0xC000_00E7;
pub const APERF: u32 = 0xC000_00E8;
pub const POWER_UNIT: u32 = 0xC001_0299;
pub const PACKAGE_ENERGY: u32 = 0xC001_029B;

/// SMN: общая температура процессора (Tctl); от этого же адреса отсчитываются датчики кристаллов.
pub const TCTL: u32 = 0x0005_9800;

/// Горячее процессор не бывает — он отключился бы. Такое число значит, что на шине столкнулись две программы.
const TOO_HOT_C: f64 = 125.0;

/// Датчик не ответил: на шине одни нули или одни единицы.
fn silent(raw: u32) -> bool {
    raw == 0 || raw == u32::MAX
}

/// Tctl: биты 31:21 по 0,125 °C. Бит 19 или биты 17:16 = 3 — шкала начинается с −49 °C.
pub fn tctl(raw: u32) -> Option<f64> {
    let t = (raw >> 21) as f64 * 0.125;
    let shifted = raw & (1 << 19) != 0 || raw >> 16 & 3 == 3;
    let t = if shifted { t - 49.0 } else { t };
    (!silent(raw) && t < TOO_HOT_C).then_some(t)
}

/// У первых Ryzen Tctl нарочно завышен, чтобы вентилятор крутился быстрее: настоящая температура ниже.
pub fn tctl_excess(cpu_name: &str) -> f64 {
    [("Ryzen 5 1600X", 20.0), ("Ryzen 7 1700X", 20.0), ("Ryzen 7 1800X", 20.0), ("Ryzen 7 2700X", 10.0), ("Threadripper 19", 27.0), ("Threadripper 29", 27.0)]
        .into_iter()
        .find(|(name, _)| cpu_name.contains(name))
        .map_or(0.0, |(_, excess)| excess)
}

/// Кристалл (CCD): бит 11 — датчик есть, биты 10:0 по 0,125 °C от −49 °C.
pub fn chiplet(raw: u32) -> Option<f64> {
    let t = (raw & 0x7FF) as f64 * 0.125 - 49.0;
    (!silent(raw) && raw & (1 << 11) != 0 && t < TOO_HOT_C).then_some(t)
}

/// Адреса датчиков кристаллов; какие из них есть на самом деле, скажет бит 11. Пусто — модель незнакомая.
pub fn chiplet_addresses(family: u32, model: u32) -> Vec<u32> {
    let (offset, count) = match (family, model) {
        (0x17, 0x01 | 0x08 | 0x11 | 0x18) => (0x154, 4),
        (0x17, 0x31 | 0x47 | 0x60 | 0x68 | 0x71) => (0x154, 8),
        (0x17, 0xA0..=0xAF) => (0x300, 8),
        (0x19, 0x00 | 0x01 | 0x08 | 0x21 | 0x50..=0x5F) => (0x154, 8),
        (0x19, 0x40..=0x4F) => (0x300, 8),
        (0x19, 0x60..=0x7F) => (0x308, 8),
        (0x19, 0x10..=0x1F | 0xA0..=0xAF) => (0x300, 12),
        (0x1A, 0x00..=0x1F) => (0x1F0, 16),
        (0x1A, 0x40..=0x4F) => (0x308, 8),
        _ => (0, 0),
    };
    (0..count).map(|i| TCTL + offset + i * 4).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tctl_counts_eighths_of_a_degree() {
        assert_eq!(tctl(400 << 21), Some(50.0));
        assert_eq!(tctl(401 << 21), Some(50.125));
    }

    #[test]
    fn tctl_has_a_second_scale() {
        // 99 × 8 = 792 → 99 − 49 = 50
        assert_eq!(tctl(792 << 21 | 1 << 19), Some(50.0));
        assert_eq!(tctl(792 << 21 | 3 << 16), Some(50.0));
        assert_eq!(tctl(792 << 21 | 1 << 16), Some(99.0), "одного бита из двух мало");
    }

    #[test]
    fn chiplet_reads_only_when_present() {
        assert_eq!(chiplet(1 << 11 | 872), Some(60.0));
        assert_eq!(chiplet(872), None);
        // Старшие биты к температуре не относятся.
        assert_eq!(chiplet(0xFFFF_F000 | 1 << 11 | 872), Some(60.0));
    }

    #[test]
    fn silent_bus_is_not_a_temperature() {
        assert_eq!((tctl(0), tctl(u32::MAX), chiplet(0), chiplet(u32::MAX)), (None, None, None, None));
    }

    /// Другая программа сбила адрес между двумя шагами чтения: на Ryzen 9 3900X так выходило 204,9 °C.
    #[test]
    fn impossible_temperature_is_a_collision_on_the_bus() {
        assert_eq!(chiplet(0x0FEF), None);
        assert_eq!(tctl(0xFFE0_0000), None);
        assert_eq!(chiplet(1 << 11 | 1391), Some(124.875));
    }

    #[test]
    fn chiplets_are_where_linux_looks_for_them() {
        let first = |family, model| chiplet_addresses(family, model).first().copied();
        assert_eq!(first(0x17, 0x71), Some(0x59954)); // Ryzen 3000
        assert_eq!(first(0x19, 0x21), Some(0x59954)); // Ryzen 5000
        assert_eq!(first(0x19, 0x61), Some(0x59B08)); // Ryzen 7000
        assert_eq!(first(0x1A, 0x44), Some(0x59B08)); // Ryzen 9000
        assert_eq!(first(0x1A, 0x02), Some(0x599F0)); // EPYC Turin
        assert_eq!(first(0x1A, 0x24), None); // Strix Point: одна температура на всё
        assert_eq!(chiplet_addresses(0x19, 0x61)[1], 0x59B0C);
    }

    #[test]
    fn only_first_ryzens_overstate_tctl() {
        assert_eq!(tctl_excess("AMD Ryzen 7 1800X Eight-Core Processor"), 20.0);
        assert_eq!(tctl_excess("AMD Ryzen Threadripper 2950X 16-Core Processor"), 27.0);
        assert_eq!(tctl_excess("AMD Ryzen 7 1700 Eight-Core Processor"), 0.0);
        assert_eq!(tctl_excess("AMD Ryzen 7 5800X3D 8-Core Processor"), 0.0);
    }
}
