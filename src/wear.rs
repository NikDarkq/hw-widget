//! Износ дисков: что значат ответы самих дисков. Только чистые функции; спрашивает disk.rs.
//!
//! Сколько ресурса осталось у SSD, знает только он сам:
//! - NVMe пишет это в журнал здоровья — оттуда же берут число «Параметры» Windows 11;
//! - SATA — в SMART, каждое семейство по-своему, и в журнал статистики, страница 07h (стандарт ACS-2). Если они
//!   спорят, прав обычно SMART: его подтверждает счётчик стираний. Поэтому страницу спрашиваем, только когда семейство
//!   не узнали.
//!
//! Правила сверены с отчётами 122 тысяч настоящих накопителей (github.com/linuxhw/SMART, linuxhw/EnterpriseDrive,
//! bsdhw/SMART, CC BY 4.0): число показываем у 93 из 100, заведомо неверное — меньше чем у одного из тысячи.
//!
//! Жёсткие диски остаток ресурса не считают: у них показываем часы работы и битые секторы.

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct Wear {
    pub life_left_pct: Option<u32>,
    pub power_on_hours: Option<u32>,
    pub bad_sectors: Option<u32>,
    pub failing: Option<bool>,
}

/// Журнал здоровья NVMe. Судим о нём, как «Параметры» Windows 11.
pub fn nvme(log: &[u8; 512]) -> Option<Wear> {
    const SPARE_LOW: u8 = 1 << 0;
    /// Данные ненадёжны или диск перешёл в режим «только чтение». Есть и бит 1, но он значит всего лишь «горячий».
    const BROKEN: u8 = 1 << 2 | 1 << 3;
    let (warning, spare, spare_threshold, used) = (log[0], log[3], log[4], log[5]);
    if spare == 0 && spare_threshold == 0 {
        return None; // журнал не заполнен: так делают виртуальные диски
    }
    Some(Wear {
        // 255 — «254 % и больше», но у дисков, на которые ничего не записали (байты 48–63), — «не знаю».
        life_left_pct: (used != u8::MAX || log[48..64] != [0; 16]).then(|| left(used)),
        power_on_hours: hours(&log[128..]),
        bad_sectors: None,
        failing: Some(warning & BROKEN != 0 || warning & SPARE_LOW != 0 && spare < spare_threshold),
    })
}

/// Сколько израсходовано, по странице 07h журнала статистики: байт 8 — само число, байт 15 — есть ли оно.
pub fn standard_used(page: &[u8; 512]) -> Option<u8> {
    const SUPPORTED_AND_VALID: u8 = 0xC0;
    let known = page[2] == 7 && page[15] & SUPPORTED_AND_VALID == SUPPORTED_AND_VALID;
    Some(page[8]).filter(|&used| known && used != u8::MAX)
}

/// Израсходовать можно и больше ста процентов: паспортный ресурс — ещё не предел.
fn left(used_pct: u8) -> u32 {
    100u32.saturating_sub(used_pct.into())
}

/// Первые четыре байта — часы. Больше двадцати с лишним лет — значит, диск считает не часы, а минуты или секунды.
fn hours(raw: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(raw[..4].try_into().unwrap())).filter(|&h| h < 200_000)
}

/// Ответ диска на запрос SMART: предсказывает ли он свой отказ и страница с 30 записями по 12 байт — номер,
/// флаги (2), текущее, худшее, данные (6), запас.
pub struct Smart<'a> {
    failing: bool,
    page: &'a [u8],
}

impl Smart<'_> {
    /// `answer` — STORAGE_PREDICT_FAILURE: флаг (4 байта) и страница (512), сумма байтов которой кратна 256.
    pub fn parse(answer: &[u8]) -> Option<Smart<'_>> {
        let (failing, page) = answer.split_at_checked(4)?;
        let whole = page.len() == 512 && page.iter().fold(0u8, |sum, &b| sum.wrapping_add(b)) == 0;
        whole.then_some(Smart { failing: failing != [0; 4], page })
    }

    /// Текущее значение и данные записи.
    fn attribute(&self, id: u8) -> Option<(u8, [u8; 6])> {
        self.page[2..362].chunks_exact(12).find(|e| e[0] == id).map(|e| (e[3], e[5..11].try_into().unwrap()))
    }

    /// Запись 194, у некоторых — 190.
    pub fn temperature(&self) -> Option<f64> {
        let (_, raw) = self.attribute(194).or_else(|| self.attribute(190))?;
        Some(raw[0]).filter(|t| (1..100).contains(t)).map(f64::from)
    }

    fn wear(&self) -> Wear {
        let power_on_hours = self.attribute(9).and_then(|(_, raw)| hours(&raw));
        Wear { power_on_hours, failing: Some(self.failing), ..Default::default() }
    }
}

pub fn hard_disk(smart: &Smart) -> Wear {
    // Заменённых запасными — два байта: в остальных у некоторых дисков другие числа.
    let replaced = smart.attribute(5).map(|(_, r)| u16::from_le_bytes([r[0], r[1]]) as u32);
    // Ждущих замены — все шесть: так видно и счётчик, ушедший ниже нуля (у WD он двухбайтовый), и запись, где чисел несколько.
    let waiting = smart.attribute(197).map(|(_, r)| r.iter().rev().fold(0, |n, &b| n << 8 | b as u64));
    let waiting = waiting.filter(|n| *n < 10_000_000 && !(64_000..1 << 16).contains(n)).map(|n| n as u32);
    Wear { bad_sectors: [replaced, waiting].into_iter().flatten().reduce(|a, b| a + b), ..smart.wear() }
}

/// SATA-накопитель; `standard` спрашивает у него, сколько израсходовано, по стандартной странице.
pub fn ssd(model: &str, firmware: &str, smart: &Smart, standard: impl FnOnce() -> Option<u8>) -> Wear {
    Wear { life_left_pct: life(&model.to_ascii_uppercase(), firmware, smart, standard), ..smart.wear() }
}

/// Остаток ресурса. Семейство узнаём по набору записей SMART: одни и те же контроллеры продают под десятками марок.
fn life(model: &str, firmware: &str, smart: &Smart, standard: impl FnOnce() -> Option<u8>) -> Option<u32> {
    /// С этими прошивками врёт всё: износ то с первых часов почти полный, то считается по кругу, то не считается.
    const BROKEN_FIRMWARE: [&str; 3] = ["HDFE", "V8X", "OC34"];
    let made_by = |names: &[&str]| names.iter().any(|name| model.starts_with(name));
    let has = |ids: &[u8]| ids.iter().all(|&id| smart.attribute(id).is_some());
    let value = |id| smart.attribute(id).map_or(0, |(value, _)| value as u32);
    let raw = |id| smart.attribute(id).map_or([0; 6], |(_, raw)| raw);
    let percent = |n: u32| Some(n).filter(|&n| n <= 100);

    if BROKEN_FIRMWARE.iter().any(|name| firmware.starts_with(name)) || made_by(&["APPLE"]) {
        return None;
    }
    // Crucial и Micron. Израсходовав весь ресурс, считают дальше: 1, 0, 255, 254…
    if has(&[173, 202, 206]) {
        return Some(percent(value(202)).unwrap_or(0));
    }
    // Samsung, SK hynix и LiteOn, сделанные для HP. Ноль — запись не заполнена; 161 бывает только у подделок.
    let hp_lite_on = model.ends_with("-HP") && [" CV8-", " CVB-", " CVZ-"].iter().any(|series| model.contains(series));
    if (made_by(&["SAMSUNG", "SK HYNIX", "HFS", "SHGS"]) || hp_lite_on)
        && !has(&[161])
        && let Some(id) = [177, 173].into_iter().find(|&id| has(&[id]))
    {
        return percent(value(id)).filter(|&left| left > 0);
    }
    // Phison: Kingston A400, PNY CS900, Patriot Burst и многие другие.
    if has(&[218, 231]) {
        if firmware.starts_with("03") {
            return percent(value(231)); // текущее и сырое поменяны местами
        }
        let left = percent(raw(231)[0].into())?;
        // Сколько раз стирали блок: в среднем (173 или 244), а если этого нет — самый изношенный.
        let [m0, m1, a0, a1, ..] = raw(173);
        let [b0, b1, ..] = raw(244);
        let erased = [[a0, a1], [b0, b1], [m0, m1]].map(u16::from_le_bytes).into_iter().find(|&n| n > 0).unwrap_or(0) as u32;
        // Процент ресурса — это хотя бы 2,5 стирания: памяти слабее не бывает. Если меньше, то в записи не проценты.
        let used = 100 - left;
        return (used < 5 || erased * 2 >= used * 5).then_some(left);
    }
    // SandForce и Kingston UV400/UV500. Без записи 233 число 100 — не остаток, а постоянная.
    if has(&[195, 196, 231, 234]) && (has(&[233]) || value(231) < 100) {
        return percent(value(231));
    }
    // Maxio и JMicron: в сыром — израсходованное, в текущем — остаток, но не меньше десяти.
    if has(&[180, 231]) {
        let left = left(raw(231)[0]);
        return (value(231).abs_diff(left.max(10)) <= 1).then_some(left);
    }
    // Intel. Записи 202 и 245 бывают у версий для Dell: в 233 у них не проценты, зато верна страница.
    if model.contains("INTEL") && has(&[233]) && !has(&[202]) && !has(&[245]) {
        return percent(value(233));
    }
    let used = standard()?;
    // Toshiba и Kioxia: в 173 — 200 минус износ, а на странице у полностью изношенных снова ноль.
    if used == 0 && has(&[167, 168, 169, 173, 192]) && !has(&[218]) && raw(173) == [0; 6] && value(173) <= 100 {
        return None;
    }
    // WD и SanDisk: в 230 — весь износ и две его части, по два байта, а на странице только первая часть. Бывает,
    // что она больше целого, поэтому берём худшее.
    let [t0, total, a0, a1, b0, b1] = raw(230);
    let is_total = total | t0 != 0 && [[a0, a1], [b0, b1]].contains(&[t0, total]) && a1.abs_diff(used) <= 1;
    Some(left(if is_total { used.max(total) } else { used }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(bytes: &[(usize, u8)]) -> [u8; 512] {
        let mut p = [0; 512];
        bytes.iter().for_each(|&(at, b)| p[at] = b);
        p
    }

    #[test]
    fn nvme_health_log_tells_the_life_left() {
        // Запасных блоков 100 % при пороге 10 %, израсходовано 7 %, 1000 часов.
        let healthy = [(3, 100), (4, 10), (5, 7), (128, 0xE8), (129, 3)];
        assert_eq!(nvme(&page(&healthy)), Some(Wear { life_left_pct: Some(93), power_on_hours: Some(1000), bad_sectors: None, failing: Some(false) }));
        let with = |more: &[(usize, u8)]| nvme(&page(&[&healthy[..], more].concat())).unwrap();
        assert_eq!(with(&[(5, 130)]).life_left_pct, Some(0), "израсходовать можно и больше паспортного");
        assert_eq!(with(&[(5, 255)]).life_left_pct, None, "и ничего не записано: так отвечают виртуальные диски Parallels");
        assert_eq!(with(&[(5, 255), (50, 0x7A)]).life_left_pct, Some(0), "а у изношенных в 2,5 раза число дошло до упора");
        assert_eq!(with(&[(0, 1 << 1)]).failing, Some(false), "просто горячий");
        assert_eq!(with(&[(0, 1 << 0)]).failing, Some(false), "запаса мало, а на деле он полный");
        for sick in [&[(0, 1 << 0), (3, 5)][..], &[(0, 1 << 2)], &[(0, 1 << 3)]] {
            assert_eq!(with(sick).failing, Some(true), "{sick:?}");
        }
        assert_eq!(nvme(&page(&[(128, 5)])), None, "запас и порог по нулям: журнал не заполнен (QEMU)");
    }

    #[test]
    fn standard_page_tells_how_much_is_used() {
        // Так ответил Kingston KC600.
        assert_eq!(standard_used(&page(&[(0, 1), (2, 7), (8, 16), (15, 0xC0)])), Some(16));
        assert_eq!(standard_used(&page(&[(0, 1), (2, 7), (8, 255), (15, 0xC0)])), None, "Intel 520 с целым ресурсом отвечает так");
        assert_eq!(standard_used(&page(&[(0, 1), (2, 7), (8, 16), (15, 0x80)])), None, "поле есть, но числа в нём нет");
        assert_eq!(standard_used(&page(&[(0, 1), (2, 1), (8, 16), (15, 0xC0)])), None, "прислали другую страницу");
    }

    /// Ответ диска с заданными записями: номер, текущее значение, данные.
    fn answer(failing: bool, entries: &[(u8, u8, u64)]) -> Vec<u8> {
        let mut page = vec![0u8; 512];
        for (i, (id, value, raw)) in entries.iter().enumerate() {
            let e = &mut page[2 + i * 12..][..12];
            (e[0], e[3]) = (*id, *value);
            e[5..11].copy_from_slice(&raw.to_le_bytes()[..6]);
        }
        page[511] = page.iter().fold(0u8, |sum, &b| sum.wrapping_add(b)).wrapping_neg();
        [&(failing as u32).to_le_bytes()[..], &page].concat()
    }

    #[test]
    fn temperature_is_attribute_194_or_190() {
        // Старшие байты — минимум и максимум, к температуре сейчас не относятся.
        let of = |entries: &[(u8, u8, u64)]| Smart::parse(&answer(false, entries)).unwrap().temperature();
        assert_eq!(of(&[(1, 0, 200), (190, 0, 40), (194, 0, 17 << 16 | 38)]), Some(38.0));
        assert_eq!(of(&[(1, 0, 200), (190, 0, 40)]), Some(40.0));
        assert_eq!((of(&[(1, 0, 200)]), of(&[(194, 0, 0)]), of(&[(194, 0, 200)])), (None, None, None));
        let mut broken = answer(false, &[(194, 0, 38)]);
        broken[100] ^= 1;
        assert!(Smart::parse(&broken).is_none(), "сумма не сошлась");
        assert!(Smart::parse(&[]).is_none());
    }

    #[test]
    fn hard_disk_tells_hours_and_bad_sectors_but_no_percent() {
        let of = |failing, entries: &[(u8, u8, u64)]| hard_disk(&Smart::parse(&answer(failing, entries)).unwrap());
        // Настоящий WD5000AAKX.
        let wd = of(false, &[(5, 200, 0), (9, 40, 44_073), (197, 200, 0), (198, 200, 0)]);
        assert_eq!(wd, Wear { life_left_pct: None, power_on_hours: Some(44_073), bad_sectors: Some(0), failing: Some(false) });
        let sick = of(true, &[(5, 180, 24), (9, 90, 100), (197, 200, 3)]);
        assert_eq!((sick.bad_sectors, sick.failing), (Some(27), Some(true)));
        assert_eq!(of(false, &[(9, 1, 1_287_178)]).power_on_hours, None, "полтора века — значит, это не часы");
    }

    /// Настоящие диски, у которых в записях не только то, что ждёшь: атрибуты 5, 9 и 197 → битые секторы и часы.
    #[test]
    fn odd_numbers_of_real_hard_disks() {
        let cases = [
            ("HGST HTS545050A7E680", 74 << 16 | 1_448, 48_973, 8, 1_456, 48_973), // рядом с числом секторов ещё одно
            ("ST8000NM0055-1RM112", 55_516, 46_511, 248_384, 303_900, 46_511),    // их бывает и столько
            ("ST3160815AS", 0, 45_293, 0xFFFF_FFFF, 0, 45_293),                   // счётчик ушёл ниже нуля
            ("WDC WD5000BPVT-22HXZT3", 0, 26_057, 0xFFFF, 0, 26_057),             // и у WD, где он короче
            ("ST9320423AS", 0, 57 << 40 | 250 << 32 | 8_446, 178_842_438_213_219, 0, 8_446), // в одной записи несколько чисел
        ];
        for (model, replaced, on, waiting, bad, hours) in cases {
            let answer = answer(false, &[(5, 100, replaced), (9, 50, on), (197, 1, waiting)]);
            let wear = hard_disk(&Smart::parse(&answer).unwrap());
            assert_eq!((wear.bad_sectors, wear.power_on_hours), (Some(bad), Some(hours)), "{model}");
        }
    }

    /// Настоящие накопители: модель, прошивка, израсходовано по стандартной странице, атрибуты → остаток, который показываем.
    #[test]
    fn life_of_real_ssds() {
        type Case<'a> = (&'a str, &'a str, Option<u8>, &'a [(u8, u8, u64)], Option<u32>);
        let cases: [Case; 34] = [
            // Семейство не узнали — верим странице.
            ("KINGSTON SKC6001024G", "S4500104", Some(16), &[(169, 100, 84)], Some(84)),
            ("SanDisk SD8SBAT128G1002", "Z2317002", Some(127), &[(173, 100, 3_814), (230, 100, 25_600), (233, 100, 313_382)], Some(0)),
            // Toshiba и Kioxia: у изношенных на странице снова ноль.
            ("KIOXIA-EXCERIA SATA SSD", "SBFA12.7", Some(0), &[(167, 100, 0), (168, 100, 0), (169, 100, 1), (173, 1, 0), (192, 100, 23)], None),
            ("KIOXIA-EXCERIA SATA SSD", "SBFA12.7", Some(0), &[(167, 100, 0), (168, 100, 0), (169, 100, 0), (173, 200, 0), (192, 100, 54)], Some(100)),
            // Crucial и Micron. На странице 97 % ресурса — а стираний 2748 из 3000.
            ("Crucial_CT240M500SSD1", "MU05", Some(3), &[(173, 9, 2_748), (202, 9, 91), (206, 100, 0)], Some(9)),
            ("CT480BX500SSD1", "M6CR054", None, &[(173, 2, 980), (202, 2, 98), (206, 100, 0)], Some(2)),
            ("CT1000MX500SSD1", "M3CR033", Some(235), &[(173, 121, 3_530), (202, 121, 235), (206, 100, 0)], Some(0)),
            // Samsung и SK hynix.
            ("Samsung SSD 860 EVO 1TB", "RVT04B6Q", Some(89), &[(177, 15, 1_273), (195, 200, 0)], Some(15)),
            ("Samsung SSD 850 EVO 250GB", "EMT02B6Q", None, &[(177, 4, 2_029), (195, 200, 0)], Some(4)),
            ("SAMSUNG MZ7LN128HAHQ-000L1", "MVT05L0Q", Some(87), &[(173, 17, 1_054), (180, 100, 318), (233, 13, 2_041_227), (234, 100, 0)], Some(17)),
            ("SK hynix SC308 SATA 256GB", "30000P10", None, &[(177, 1, 1_614), (195, 99, 72_794_620), (231, 1, 153)], Some(1)),
            ("SAMSUNG MZ7TD256GMMC-00000", "FW200807", None, &[(161, 100, 0), (177, 100, 1_682_177), (195, 100, 59_700)], None), // подделка
            // У HP на странице не израсходованное, а оставшееся.
            ("SSSTC CVB-CD128-HP", "VBC1", Some(8), &[(173, 8, 2_776)], Some(8)),
            // Phison: на странице то ноль, то вдвое больше.
            ("KINGSTON SA400S37120G", "SBFK61K1", Some(0), &[(173, 100, 139_528_309), (218, 100, 0), (231, 100, 0), (244, 100, 2_129)], Some(0)),
            ("KINGSTON SA400S37240G", "S1Z40102", Some(193), &[(173, 100, 0), (218, 100, 0), (231, 56, 56), (244, 100, 443)], Some(56)),
            // У прошивок 03… текущее и сырое поменяны местами.
            ("KINGSTON SA400S37120G", "03070009", None, &[(173, 100, 0), (218, 100, 0), (231, 81, 19), (244, 100, 193)], Some(81)),
            ("KINGSTON SA400S37240G", "SBFK62C3", Some(0), &[(173, 100, 166), (218, 100, 2_527), (231, 0, 0), (244, 100, 140)], None), // не заполнено
            // Два одинаковых накопителя: второй пишет проценты, первый — 100 минус число стираний.
            ("PNY CS1311 240GB SSD", "CS131122", Some(214), &[(173, 100, 7_143_638), (218, 100, 594), (231, 100, 0)], None),
            ("PNY CS1311 240GB SSD", "CS131122", Some(23), &[(173, 100, 11_665_645), (218, 100, 0), (231, 100, 83)], Some(83)),
            ("Synology SAT5221-1920G", "F3MN902", Some(0), &[(173, 100, 4), (218, 100, 0), (231, 100, 0)], None), // почти новый
            // SandForce и Kingston UV.
            ("KINGSTON SUV400S37120G", "0C3FD6SD", Some(100), &[(180, 100, 691), (195, 100, 12_010), (196, 100, 0), (231, 2, 100), (233, 100, 191_764), (234, 100, 183_574)], Some(2)),
            ("OCZ-AGILITY3", "2.15", None, &[(195, 100, 0), (196, 100, 153), (231, 14, 1), (233, 0, 14_378), (234, 0, 11_373)], Some(14)),
            // Те же записи, но 100 в них — не остаток, а постоянная.
            ("Intenso SSD", "P0422C", Some(22), &[(195, 100, 0), (196, 100, 0), (231, 100, 268_439_625), (234, 100, 26_263)], Some(78)),
            ("BIWIN SSD", "O1026A", None, &[(195, 100, 3_983), (196, 100, 0), (231, 100, 0), (234, 100, 15_829)], None),
            ("KINGSTON SHPM2280P2H/480G", "OC34L5TM", Some(0), &[(177, 100, 1_220), (180, 100, 19_022), (195, 100, 358_708), (196, 100, 0), (231, 100, 0), (234, 100, 562_283)], None),
            // Maxio и JMicron: страница считает по самому изношенному блоку.
            ("MT-128", "H190117D", Some(178), &[(180, 100, 818), (231, 17, 83), (233, 100, 384_923_101_952)], Some(17)),
            // Intel; у версий для Dell 233 — не проценты.
            ("INTEL SSDSC2CT060A3", "300i", None, &[(192, 100, 98), (233, 51, 0)], Some(51)),
            ("INTEL SSDSC2BB160G4T", "D201DL13", Some(73), &[(195, 100, 0), (233, 100, 8_009_724), (245, 27, 0)], Some(27)),
            // WD и SanDisk: страница считает только часть износа, а бывает и наоборот.
            ("WDC WDS500G2B0A-00SM50", "415020WD", Some(2), &[(230, 75, 0x4B38_0200_4B38), (233, 100, 10_357)], Some(25)),
            ("WDC WDS120G2G0A-00JH30", "UE510000", Some(72), &[(230, 100, 0x114B_483C_114B), (233, 100, 43_071)], Some(28)),
            ("WD Blue SA510 2.5 1000GB", "52046100", None, &[(230, 100, 0x034F_0949_034F), (233, 100, 127_533)], None), // без страницы и это число не проверить
            // Прошивки и марки, у которых страница врёт: 86 % износа за первые 15 часов, счёт по кругу, вечный ноль.
            ("Patriot P220 256GB", "HDFED3.2", Some(86), &[(173, 100, 0)], None),
            ("ADATA SU630", "V8X01c83", Some(224), &[(161, 100, 0), (169, 100, 100), (206, 100, 128), (233, 100, 278)], None),
            ("APPLE SSD SM0128F", "UXM2EA1Q", Some(0), &[(169, 253, 0x100_0A40_0780), (173, 170, 0x266_0390_02F9)], None),
        ];
        for (model, firmware, standard, attributes, life) in cases {
            let answer = answer(false, attributes);
            let smart = Smart::parse(&answer).unwrap();
            assert_eq!(ssd(model, firmware, &smart, || standard).life_left_pct, life, "{model} {firmware} {standard:?}");
        }
        let answer = answer(false, &[(5, 100, 3), (9, 100, 2_769), (197, 100, 1)]);
        let wear = ssd("X", "1", &Smart::parse(&answer).unwrap(), || Some(16));
        assert_eq!(wear, Wear { life_left_pct: Some(84), power_on_hours: Some(2_769), bad_sectors: None, failing: Some(false) }, "5 и 197 у SSD — не битые секторы");
    }

    /// Intel 320 и 710, бывало, зависали, когда у них просили список журналов.
    #[test]
    fn known_ssds_are_not_asked_for_the_page() {
        let answer = answer(false, &[(192, 100, 12), (233, 1, 0)]);
        let wear = ssd("INTEL SSDSA2CW120G3", "4PC10362", &Smart::parse(&answer).unwrap(), || panic!("спросили страницу"));
        assert_eq!(wear.life_left_pct, Some(1));
    }
}
