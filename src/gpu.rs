//! Видеокарты. Любую видит графическое ядро Windows (wddm.rs); о картах NVIDIA больше знает
//! их собственный драйвер — NVML (nvml.dll, прав админа не надо).
//!
//! Дискретная карта ноутбука спит, пока не нужна, а любой вопрос к ней её будит: опрос раз в
//! секунду не дал бы ей уснуть вовсе и сажал бы батарею. Поэтому спит она или нет, узнаём у дерева
//! устройств, спящую не трогаем, а проснувшуюся без дела спрашиваем редко.

use std::time::{Duration, Instant};

use nvml_wrapper::enum_wrappers::device::{Clock, Sampling, TemperatureSensor};
use nvml_wrapper::enums::device::SampleValue;
use nvml_wrapper::{Device, Nvml};
use windows_sys::Win32::Devices::Display::GUID_DISPLAY_DEVICE_ARRIVAL;

use crate::devices::{self, Node};
use crate::model::Gpu;
use crate::sys;
use crate::wddm::{self, Adapter};

const MIB: u64 = 1024 * 1024;
/// Карта пропала (отключили, обновили драйвер) — столько ждём, прежде чем искать карты заново.
const SEARCH_AGAIN: Duration = Duration::from_secs(10);
/// Как часто спрашивать карту ноутбука, которая не спит, но ничем не занята: чтобы могла уснуть.
const IDLE_PERIOD: Duration = Duration::from_secs(20);
const IDLE_LOAD_PCT: f64 = 5.0;

pub struct GpuSensor {
    cards: Vec<Card>,
    nvml: Option<Nvml>,
    searched: Instant,
    /// Какие видеокарты были в дереве устройств, когда их искали.
    paths: Vec<Vec<u16>>,
}

struct Card {
    /// None — Windows эту карту видеокартой не считает: так работают карты NVIDIA для вычислений (TCC, MCDM).
    adapter: Option<Adapter>,
    /// Номер той же карты в NVML.
    nvidia: Option<u32>,
    /// Карта, которой можно и нужно давать спать.
    naps: Option<Node>,
    last: Option<(Instant, Gpu)>,
}

impl GpuSensor {
    pub fn new() -> GpuSensor {
        let laptop = sys::is_laptop();
        let paths = devices::paths(&GUID_DISPLAY_DEVICE_ARRIVAL);
        let nodes: Vec<Node> = paths.iter().filter_map(|p| Node::of(p)).collect();
        let node_of = |a: &Adapter| nodes.iter().copied().find(|n| a.place.is_some() && n.place() == a.place);
        let mut cards: Vec<Card> = wddm::adapters()
            .into_iter()
            .map(|a| Card { naps: if laptop && a.hybrid { node_of(&a) } else { None }, adapter: Some(a), nvidia: None, last: None })
            .collect();
        // NVML будит все карты NVIDIA сразу — если среди карт есть засыпающая, обходимся без него.
        let nvml = if cards.iter().all(|c| c.naps.is_none()) { Nvml::init().ok() } else { None };
        if let Some(nvml) = &nvml {
            for i in 0..nvml.device_count().unwrap_or(0) {
                let Ok(pci) = nvml.device_by_index(i).and_then(|d| d.pci_info()) else { continue };
                match cards.iter_mut().find(|c| c.adapter.as_ref().and_then(|a| a.place).is_some_and(|(bus, _, _)| bus == pci.bus)) {
                    Some(card) => card.nvidia = Some(i),
                    None => cards.push(Card { adapter: None, nvidia: Some(i), naps: None, last: None }),
                }
            }
        }
        GpuSensor { cards, nvml, searched: Instant::now(), paths }
    }

    /// Главная карта — первая.
    pub fn sample(&mut self) -> Vec<Gpu> {
        let nvml = self.nvml.as_ref();
        let read: Vec<Option<Gpu>> = self.cards.iter_mut().map(|c| c.sample(nvml)).collect();
        // Карта возвращается сама, а не по нашему вопросу: драйвер обновился, ноутбук включил её от сети.
        let changed = || devices::paths(&GUID_DISPLAY_DEVICE_ARRIVAL) != self.paths;
        if self.searched.elapsed() > SEARCH_AGAIN && (read.is_empty() || read.iter().any(Option::is_none) || changed()) {
            *self = GpuSensor::new();
        }
        read.into_iter().flatten().collect()
    }
}

impl Card {
    fn sample(&mut self, nvml: Option<&Nvml>) -> Option<Gpu> {
        if let (Some(node), Some(adapter)) = (self.naps, &mut self.adapter) {
            match plan(node.is_awake(), self.last.as_ref().map(|(at, gpu)| (at.elapsed(), gpu.load_pct))) {
                Plan::Asleep => {
                    self.last = None;
                    adapter.forget();
                    return Some(Gpu { name: adapter.name.clone(), asleep: true, ..Default::default() });
                }
                Plan::Keep => return self.last.as_ref().map(|(at, gpu)| Gpu { age_s: at.elapsed().as_secs(), ..gpu.clone() }),
                Plan::Ask => {}
            }
        }
        let own = nvml.zip(self.nvidia).and_then(|(n, i)| nvidia(&n.device_by_index(i).ok()?));
        let gpu = own.or_else(|| self.adapter.as_mut()?.sample())?;
        self.last = Some((Instant::now(), gpu.clone()));
        Some(gpu)
    }
}

#[derive(Debug, PartialEq)]
enum Plan {
    Asleep,
    /// Прежние числа ещё годятся.
    Keep,
    Ask,
}

/// Что делать с картой ноутбука; `last` — давно ли спрашивали и какой была загрузка.
fn plan(awake: bool, last: Option<(Duration, Option<f64>)>) -> Plan {
    match last {
        _ if !awake => Plan::Asleep,
        Some((since, load)) if since < IDLE_PERIOD && load.is_some_and(|l| l < IDLE_LOAD_PCT) => Plan::Keep,
        _ => Plan::Ask,
    }
}

/// None — карта не отвечает.
fn nvidia(d: &Device) -> Option<Gpu> {
    let mem = d.memory_info().ok()?;
    Some(Gpu {
        name: d.name().unwrap_or_default(),
        asleep: false,
        age_s: 0,
        temp_c: d.temperature(TemperatureSensor::Gpu).ok().map(f64::from),
        core_mhz: d.clock_info(Clock::Graphics).ok(),
        mem_mhz: d.clock_info(Clock::Memory).ok(),
        // Последняя отметка из буфера драйвера: то же число, что power_usage(), но 0,1–0,2 мс CPU вместо 2–3.
        // У мобильных карт, которые ставят и в мини-ПК, такого буфера нет.
        power_w: (d.samples(Sampling::Power, None).ok())
            .and_then(|v| match v.last()?.value {
                SampleValue::U32(mw) => Some(mw),
                _ => None,
            })
            .or_else(|| d.power_usage().ok())
            .map(|mw| mw as f64 / 1000.0),
        fan_pct: d.fan_speed(0).ok(),
        fan_rpm: None,
        load_pct: d.utilization_rates().ok().map(|u| u.gpu as f64),
        vram_used_mb: Some(mem.used / MIB),
        vram_total_mb: Some(mem.total / MIB),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleeping_card_is_never_asked_and_idle_one_rarely() {
        let s = |n| Duration::from_secs(n);
        assert_eq!(plan(false, None), Plan::Asleep);
        assert_eq!(plan(false, Some((s(100), Some(90.0)))), Plan::Asleep);
        assert_eq!(plan(true, None), Plan::Ask, "проснулась — узнаём, что с ней");
        assert_eq!(plan(true, Some((s(1), None))), Plan::Ask, "загрузка ещё не известна: вдруг карту как раз и разбудили работой");
        assert_eq!(plan(true, Some((s(19), Some(1.0)))), Plan::Keep);
        assert_eq!(plan(true, Some((s(20), Some(1.0)))), Plan::Ask);
        assert_eq!(plan(true, Some((s(1), Some(60.0)))), Plan::Ask, "занята — всё равно не спит");
    }

    #[test]
    fn device_tree_knows_every_card_and_that_it_is_awake() {
        let nodes: Vec<Node> = devices::paths(&GUID_DISPLAY_DEVICE_ARRIVAL).iter().filter_map(|p| Node::of(p)).collect();
        for a in wddm::adapters().iter().filter(|a| a.place.is_some()) {
            let node = nodes.iter().find(|n| n.place() == a.place).unwrap_or_else(|| panic!("{} {:?}", a.name, a.place));
            println!("{} {:?} не спит: {}", a.name, a.place, node.is_awake());
        }
    }

    /// Два независимых пути к одной карте обязаны сойтись. Без карты NVIDIA сверять не с чем.
    #[test]
    fn windows_and_nvidia_driver_agree_about_the_same_card() {
        let mut s = GpuSensor::new();
        let Some(nvml) = &s.nvml else { return println!("NVML нет — пропущено") };
        for c in s.cards.iter_mut() {
            let Some(i) = c.nvidia else { continue };
            let theirs = nvidia(&nvml.device_by_index(i).unwrap()).expect("NVML");
            let ours = c.adapter.as_mut().expect("карта с экраном").sample().expect("WDDM");
            println!("{ours:?}\n{theirs:?}");
            assert_eq!(ours.name, theirs.name);
            assert!((ours.temp_c.unwrap() - theirs.temp_c.unwrap()).abs() <= 3.0);
            let (a, b) = (ours.vram_total_mb.unwrap() as f64, theirs.vram_total_mb.unwrap() as f64);
            assert!((a / b - 1.0).abs() < 0.05, "{a} {b}");
        }
    }
}
