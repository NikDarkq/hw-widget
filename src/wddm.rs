//! Видеокарты любого производителя через графическое ядро Windows — те же числа, что в
//! Диспетчере задач: загрузка, видеопамять, температура, вентилятор, частоты. Прав админа не надо.

use std::time::{Duration, Instant};

use windows_sys::Wdk::Graphics::Direct3D::*;
use windows_sys::Win32::Foundation::{LUID, STATUS_SUCCESS};

use crate::model::Gpu;

const MIB: u64 = 1024 * 1024;
/// Дольше между опросами проходит, только если ПК спал: карту без дела спрашиваем раз в 20 секунд (gpu.rs).
const SLEPT: Duration = Duration::from_secs(30);
/// Биты D3DKMT_ADAPTERTYPE.
const RENDER_SUPPORTED: u32 = 1 << 0;
const SOFTWARE_DEVICE: u32 = 1 << 2;
const HYBRID_DISCRETE: u32 = 1 << 4;
const INDIRECT_DISPLAY: u32 = 1 << 6;
/// Нейропроцессоры (NPU).
const COMPUTE_ONLY: u32 = 1 << 11;

pub struct Adapter {
    handle: u32,
    luid: LUID,
    pub name: String,
    /// Место на шине PCI: шина, устройство, функция. По нему карту узнают NVML и дерево устройств.
    pub place: Option<(u32, u32, u32)>,
    /// Дискретная карта рядом со встроенной: такая в ноутбуке спит, пока не нужна.
    pub hybrid: bool,
    nodes: u32,
    /// Узел 3D — его частоту и показываем.
    main_node: u32,
    /// Номера сегментов собственной видеопамяти.
    local_segments: Vec<u32>,
    vram_total: u64,
    prev: Option<(Instant, Vec<i64>)>,
}

/// Все видеокарты; первая — с самой большой собственной памятью.
pub fn adapters() -> Vec<Adapter> {
    let mut list = D3DKMT_ENUMADAPTERS2::default();
    unsafe {
        if D3DKMTEnumAdapters2(&mut list) != STATUS_SUCCESS {
            return Vec::new();
        }
        let mut infos = vec![D3DKMT_ADAPTERINFO::default(); list.NumAdapters as usize];
        list.pAdapters = infos.as_mut_ptr();
        if D3DKMTEnumAdapters2(&mut list) != STATUS_SUCCESS {
            return Vec::new();
        }
        infos.truncate(list.NumAdapters as usize);
        let mut found: Vec<Adapter> = Vec::new();
        for a in infos.iter().filter_map(open) {
            // Программы виртуальных экранов показывают ту же карту ещё раз.
            if a.place.is_none() || found.iter().all(|f| f.place != a.place) {
                found.push(a);
            }
        }
        found.sort_by_key(|a| std::cmp::Reverse(a.vram_total));
        found
    }
}

fn open(info: &D3DKMT_ADAPTERINFO) -> Option<Adapter> {
    let mut a = Adapter {
        handle: info.hAdapter, // с этого места закроется сам
        luid: info.AdapterLuid,
        name: String::new(),
        place: None,
        hybrid: false,
        nodes: 0,
        main_node: 0,
        local_segments: Vec::new(),
        vram_total: 0,
        prev: None,
    };
    let kind: D3DKMT_ADAPTERTYPE = a.query(KMTQAITYPE_ADAPTERTYPE, Default::default())?;
    let kind = unsafe { kind.Anonymous.Value };
    if kind & RENDER_SUPPORTED == 0 || kind & (SOFTWARE_DEVICE | INDIRECT_DISPLAY | COMPUTE_ONLY) != 0 {
        return None;
    }
    a.hybrid = kind & HYBRID_DISCRETE != 0;
    let names: D3DKMT_ADAPTERREGISTRYINFO = a.query(KMTQAITYPE_ADAPTERREGISTRYINFO, unsafe { std::mem::zeroed() })?;
    let end = names.AdapterString.iter().position(|&u| u == 0).unwrap_or(0);
    a.name = String::from_utf16_lossy(&names.AdapterString[..end]);
    a.place = a
        .query(KMTQAITYPE_ADAPTERADDRESS, D3DKMT_ADAPTERADDRESS::default())
        .filter(|p| p.BusNumber != u32::MAX)
        .map(|p| (p.BusNumber, p.DeviceNumber, p.FunctionNumber));
    a.vram_total = a.query(KMTQAITYPE_GETSEGMENTSIZE, D3DKMT_SEGMENTSIZEINFO::default()).map_or(0, |s| s.DedicatedVideoMemorySize);
    let whole = unsafe { a.statistics(D3DKMT_QUERYSTATISTICS_ADAPTER, 0)?.AdapterInformation };
    a.nodes = whole.NodeCount;
    a.main_node = (0..a.nodes).find(|&n| a.is_3d(n)).unwrap_or(0);
    a.local_segments = (0..whole.NbSegments)
        .filter(|&id| a.statistics(D3DKMT_QUERYSTATISTICS_SEGMENT, id).is_some_and(|s| unsafe { s.SegmentInformation.Aperture } == 0))
        .collect();
    Some(a)
}

impl Adapter {
    /// None — карты больше нет (отключили, обновили драйвер): список пора собрать заново.
    pub fn sample(&mut self) -> Option<Gpu> {
        let now = Instant::now();
        let nodes: Option<Vec<_>> = (0..self.nodes).map(|n| Some(unsafe { self.statistics(D3DKMT_QUERYSTATISTICS_NODE, n)?.NodeInformation })).collect();
        let nodes = nodes?;
        let busy: Vec<i64> = nodes.iter().map(|n| n.GlobalInformation.RunningTime).collect();
        let load_pct = self.prev.as_ref().and_then(|(at, was)| load(was, &busy, now.duration_since(*at)));
        self.prev = Some((now, busy));
        let resident = |&id: &u32| Some(unsafe { self.statistics(D3DKMT_QUERYSTATISTICS_SEGMENT, id)?.SegmentInformation.BytesResident });
        let used: u64 = self.local_segments.iter().filter_map(resident).sum();
        let core_hz = nodes.get(self.main_node as usize).map_or(0, |n| n.NodePerfData.Frequency);
        let card: D3DKMT_ADAPTER_PERFDATA = self.query(KMTQAITYPE_ADAPTERPERFDATA, Default::default()).unwrap_or_default();
        let has_own_memory = self.vram_total != 0;
        Some(Gpu {
            name: self.name.clone(),
            temp_c: sane(card.Temperature, 2000).map(|t| t as f64 / 10.0),
            core_mhz: sane((core_hz / 1_000_000) as u32, 10_000),
            mem_mhz: sane((card.MemoryFrequency / 1_000_000) as u32, 100_000),
            fan_rpm: sane(card.FanRPM, 20_000),
            load_pct,
            vram_used_mb: has_own_memory.then_some(used / MIB),
            vram_total_mb: has_own_memory.then_some(self.vram_total / MIB),
            ..Default::default()
        })
    }

    /// Карта уснула: загрузку после сна нельзя считать от отметки до него — вышла бы средняя за весь сон.
    pub fn forget(&mut self) {
        self.prev = None;
    }

    fn is_3d(&self, node: u32) -> bool {
        let q = D3DKMT_NODEMETADATA { NodeOrdinalAndAdapterIndex: node, ..Default::default() };
        self.query(KMTQAITYPE_NODEMETADATA, q).is_some_and(|m| { let kind = m.NodeData.EngineType; kind == DXGK_ENGINE_TYPE_3D })
    }

    fn query<T>(&self, kind: KMTQUERYADAPTERINFOTYPE, mut data: T) -> Option<T> {
        let mut q = D3DKMT_QUERYADAPTERINFO {
            hAdapter: self.handle,
            Type: kind,
            pPrivateDriverData: (&raw mut data).cast(),
            PrivateDriverDataSize: size_of::<T>() as u32,
        };
        (unsafe { D3DKMTQueryAdapterInfo(&mut q) } == STATUS_SUCCESS).then_some(data)
    }

    fn statistics(&self, kind: D3DKMT_QUERYSTATISTICS_TYPE, index: u32) -> Option<D3DKMT_QUERYSTATISTICS_RESULT> {
        let mut q: D3DKMT_QUERYSTATISTICS = unsafe { std::mem::zeroed() };
        q.Type = kind;
        q.AdapterLuid = self.luid;
        q.Anonymous.QueryNode.NodeId = index; // у сегмента номер лежит там же
        // Ответ приходит в ту же структуру, хотя функция объявлена с неизменяемым указателем.
        (unsafe { D3DKMTQueryStatistics(&raw mut q) } == STATUS_SUCCESS).then_some(q.QueryResult)
    }
}

impl Drop for Adapter {
    fn drop(&mut self) {
        unsafe { D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: self.handle }) };
    }
}

/// Драйвер, который чего-то не знает, пишет ноль или вовсе небывалое число (вентилятор 65535).
fn sane(v: u32, max: u32) -> Option<u32> {
    (1..=max).contains(&v).then_some(v)
}

/// Загрузка, как в Диспетчере задач, — у самого занятого движка. Время работы — в сотнях наносекунд.
/// None — и если между отметками ПК спал: вышла бы средняя за весь сон.
fn load(was: &[i64], now: &[i64], since: Duration) -> Option<f64> {
    let busiest = was.iter().zip(now).map(|(a, b)| b - a).max()?;
    let ticks = since.as_nanos() as f64 / 100.0;
    (ticks > 0.0 && since < SLEPT).then(|| (busiest as f64 / ticks * 100.0).clamp(0.0, 100.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_is_the_busiest_engine() {
        // Полсекунды: 3D занят 0,1 с, видеодекодер — 0,2 с.
        let half = Duration::from_millis(500);
        assert_eq!(load(&[100, 0, 7], &[1_000_100, 2_000_000, 7], half), Some(40.0));
        assert_eq!(load(&[0], &[9_000_000], half), Some(100.0));
        assert_eq!(load(&[], &[], half), None);
        assert_eq!(load(&[0], &[9_000_000], Duration::from_secs(45)), None, "спал весь ПК: вышло бы 2 % у занятой карты");
    }

    #[test]
    fn unknown_values_are_not_shown() {
        assert_eq!((sane(0, 20_000), sane(65_535, 20_000), sane(1850, 20_000)), (None, None, Some(1850)));
    }
}
