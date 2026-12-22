//! Скорость сети: сколько прошло через настоящие сетевые карты.

use std::ptr::null_mut;
use std::time::{Duration, Instant};

use windows_sys::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfEntry2, GetIfTable2, IF_TYPE_SOFTWARE_LOOPBACK, MIB_IF_ROW2,
};
use windows_sys::Win32::NetworkManagement::Ndis::{IfOperStatusUp, NET_LUID_LH};

use crate::model::Net;

/// Список карт меняется редко, а стоит в десятки раз дороже счётчиков одной карты.
const LOOK_AROUND: Duration = Duration::from_secs(30);
/// Бит MIB_IF_ROW2: настоящая сетевая карта.
const HARDWARE: u8 = 1 << 0;

#[derive(Default)]
pub struct NetSensor {
    cards: Vec<NET_LUID_LH>,
    listed: Option<Instant>,
    prev: Option<(Instant, u64, u64)>,
}

impl NetSensor {
    pub fn sample(&mut self) -> Net {
        if self.listed.is_none_or(|t| t.elapsed() > LOOK_AROUND) {
            let found = cards();
            let same = found.iter().map(value).eq(self.cards.iter().map(value));
            if !same {
                self.prev = None; // другие карты — другая точка отсчёта
            }
            (self.cards, self.listed) = (found, Some(Instant::now()));
        }
        let now = Instant::now();
        let (mut down, mut up) = (0, 0);
        let mut connected = !self.cards.is_empty();
        for luid in &self.cards {
            let mut row = MIB_IF_ROW2 { InterfaceLuid: *luid, ..Default::default() };
            if unsafe { GetIfEntry2(&mut row) } != 0 {
                self.listed = None; // карту вынули — в следующий раз соберём список заново
                return Net::default();
            }
            connected &= row.OperStatus == IfOperStatusUp && row.InterfaceAndOperStatusFlags._bitfield & HARDWARE != 0;
            (down, up) = (down + row.InOctets, up + row.OutOctets);
        }
        if !connected {
            self.listed = None; // сеть ещё не подключилась или сменилась: ищем карту каждую секунду
        }
        let speed = |was: u64, is: u64, dt: f64| (dt > 0.0).then(|| is.saturating_sub(was) as f64 * 8.0 / 1e6 / dt);
        let net = self.prev.map_or(Net::default(), |(at, was_down, was_up)| {
            let dt = now.duration_since(at).as_secs_f64();
            Net { down_mbit_s: speed(was_down, down, dt), up_mbit_s: speed(was_up, up, dt) }
        });
        self.prev = Some((now, down, up));
        net
    }
}

fn value(luid: &NET_LUID_LH) -> u64 {
    unsafe { luid.Value }
}

/// Работающие сетевые карты. Фильтры, VPN и виртуальные карты видят те же байты ещё раз —
/// их берём, только если настоящих нет (так бывает в виртуальной машине).
fn cards() -> Vec<NET_LUID_LH> {
    const FILTER: u8 = 1 << 1;
    let mut table = null_mut();
    unsafe {
        if GetIfTable2(&mut table) != 0 {
            return Vec::new();
        }
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
        let flags = |r: &MIB_IF_ROW2| r.InterfaceAndOperStatusFlags._bitfield;
        let working: Vec<&MIB_IF_ROW2> =
            rows.iter().filter(|r| r.OperStatus == IfOperStatusUp && r.Type != IF_TYPE_SOFTWARE_LOOPBACK && flags(r) & FILTER == 0).collect();
        let real: Vec<NET_LUID_LH> = working.iter().filter(|r| flags(r) & HARDWARE != 0).map(|r| r.InterfaceLuid).collect();
        let found = if real.is_empty() { working.iter().map(|r| r.InterfaceLuid).collect() } else { real };
        FreeMibTable(table.cast());
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_appears_on_the_second_look() {
        let mut s = NetSensor::default();
        assert!(s.sample().down_mbit_s.is_none());
        std::thread::sleep(Duration::from_millis(100));
        let n = s.sample();
        println!("карт {}, {n:?}", s.cards.len());
        assert!(n.down_mbit_s.is_some_and(|v| (0.0..100_000.0).contains(&v)), "{n:?}");
        s.listed = None; // пора заново осмотреться: карты те же — числа не должны пропасть
        assert!(s.sample().down_mbit_s.is_some());
    }

    /// Виджет запустился раньше, чем подключилась сеть: ждать полминуты, показывая ноль, нельзя.
    #[test]
    fn list_without_a_working_card_is_not_trusted() {
        let mut s = NetSensor { cards: Vec::new(), listed: Some(Instant::now()), prev: None };
        s.sample();
        assert!(s.listed.is_none(), "карт нет — осмотреться на следующем же шаге");
        s.sample();
        assert!(!s.cards.is_empty(), "на этом ПК сеть есть");
    }
}
