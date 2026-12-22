//! Счётчики Windows (PDH) по английским именам — работают и на русской Windows.

use std::ptr::{null, null_mut};

use windows_sys::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PdhAddEnglishCounterW,
    PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterValue, PdhOpenQueryW,
};
use windows_sys::core::PCWSTR;
use windows_sys::w;

pub struct PdhSample {
    /// Какую долю времени процессор был занят — как в Диспетчере задач Windows 11.
    pub load_pct: Option<f64>,
    /// Текущая производительность относительно номинала, %.
    pub performance_pct: Option<f64>,
    /// Номинальная частота, МГц.
    pub nominal_mhz: Option<f64>,
}

pub struct Pdh {
    query: PDH_HQUERY,
    load: PDH_HCOUNTER,
    performance: PDH_HCOUNTER,
    frequency: PDH_HCOUNTER,
}

unsafe impl Send for Pdh {}

impl Pdh {
    pub fn new() -> Result<Pdh, String> {
        let mut query: PDH_HQUERY = null_mut();
        let st = unsafe { PdhOpenQueryW(null(), 0, &mut query) };
        if st != 0 {
            return Err(format!("PdhOpenQuery: {st:#X}"));
        }
        let add = |path: PCWSTR| -> Result<PDH_HCOUNTER, String> {
            let mut c: PDH_HCOUNTER = null_mut();
            let st = unsafe { PdhAddEnglishCounterW(query, path, 0, &mut c) };
            if st != 0 {
                return Err(format!("PdhAddEnglishCounter: {st:#X}"));
            }
            Ok(c)
        };
        let pdh = Pdh {
            query,
            // Не «% Processor Utility»: тот умножает время на частоту и на турбо показывает 100 % при половине.
            load: add(w!(r"\Processor Information(_Total)\% Processor Time"))?,
            performance: add(w!(r"\Processor Information(_Total)\% Processor Performance"))?,
            frequency: add(w!(r"\Processor Information(_Total)\Processor Frequency"))?,
        };
        // Первый сбор — точка отсчёта для счётчиков-скоростей.
        unsafe { PdhCollectQueryData(pdh.query) };
        Ok(pdh)
    }

    pub fn sample(&mut self) -> PdhSample {
        unsafe { PdhCollectQueryData(self.query) };
        PdhSample {
            load_pct: value(self.load).map(|v| v.clamp(0.0, 100.0)),
            performance_pct: value(self.performance),
            nominal_mhz: value(self.frequency),
        }
    }
}

fn value(counter: PDH_HCOUNTER) -> Option<f64> {
    let mut v: PDH_FMT_COUNTERVALUE = unsafe { std::mem::zeroed() };
    let st = unsafe { PdhGetFormattedCounterValue(counter, PDH_FMT_DOUBLE, null_mut(), &mut v) };
    if st != 0 || v.CStatus != 0 {
        return None;
    }
    Some(unsafe { v.Anonymous.doubleValue })
}

impl Drop for Pdh {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.query) };
    }
}
