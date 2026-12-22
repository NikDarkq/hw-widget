//! Вшивает в программы значок и сведения о версии. Файл .res собирается здесь же, без rc.exe и
//! windres: их нет ни в наборе Rust, ни у всех, кто станет собирать виджет из исходников.

use std::env::var;

const ICON: &str = "assets/hw-widget.ico";
const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;

fn main() {
    println!("cargo::rerun-if-changed={ICON}");
    let mut res = resource(0, 0, &[]); // так начинается любой .res
    let ico = std::fs::read(ICON).unwrap();
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    // В ресурсах вместо смещения картинки стоит её номер.
    let mut group = ico[..6].to_vec();
    for n in 1..=count {
        let entry = &ico[6 + (n as usize - 1) * 16..][..16];
        let field = |at: usize| u32::from_le_bytes(entry[at..at + 4].try_into().unwrap()) as usize;
        group.extend_from_slice(&entry[..12]);
        group.extend_from_slice(&n.to_le_bytes());
        res.extend(resource(RT_ICON, n, &ico[field(12)..][..field(8)]));
    }
    res.extend(resource(RT_GROUP_ICON, 1, &group));
    res.extend(resource(RT_VERSION, 1, &version()));
    let path = format!("{}/hw-widget.res", var("OUT_DIR").unwrap());
    std::fs::write(&path, res).unwrap();
    println!("cargo::rustc-link-arg-bins={path}");
}

fn resource(kind: u16, id: u16, data: &[u8]) -> Vec<u8> {
    const HEADER: u32 = 32;
    const LANG_NEUTRAL_MOVEABLE: u32 = 0x0030;
    let mut r = Vec::new();
    r.extend((data.len() as u32).to_le_bytes());
    r.extend(HEADER.to_le_bytes());
    for part in [0xFFFF, kind, 0xFFFF, id] {
        r.extend(part.to_le_bytes());
    }
    // В пустой первой записи одни нули, как у других сборщиков .res: по ней узнают этот формат.
    let flags = if kind == 0 { 0 } else { LANG_NEUTRAL_MOVEABLE };
    for part in [0, flags, 0, 0] {
        r.extend(part.to_le_bytes());
    }
    r.extend(data);
    r.resize(r.len().next_multiple_of(4), 0);
    r
}

/// VS_VERSIONINFO: по ней Диспетчер задач и свойства файла показывают имя программы.
fn version() -> Vec<u8> {
    let number = |name: &str| var(format!("CARGO_PKG_VERSION_{name}")).unwrap().parse::<u32>().unwrap();
    let (high, low) = (number("MAJOR") << 16 | number("MINOR"), number("PATCH") << 16);
    let text = var("CARGO_PKG_VERSION").unwrap();
    // VS_FIXEDFILEINFO: подпись, версия структуры, версии файла и программы, маска, флаги, ОС, вид, подвид, дата.
    let fixed: Vec<u8> = [0xFEEF_04BD, 0x0001_0000, high, low, high, low, 0x3F, 0, 0x0004_0004, 1, 0, 0, 0].iter().flat_map(|v: &u32| v.to_le_bytes()).collect();
    let strings: Vec<u8> = [("FileDescription", "HW Widget"), ("ProductName", "HW Widget"), ("FileVersion", &text), ("ProductVersion", &text)]
        .iter()
        .flat_map(|(name, value)| block(name, value.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect(), true, Vec::new()))
        .collect();
    // 0409 04B0 — английский, Unicode.
    let table = block("StringFileInfo", Vec::new(), true, block("040904B0", Vec::new(), true, strings));
    let translation = block("Translation", vec![0x09, 0x04, 0xB0, 0x04], false, Vec::new());
    let vars = block("VarFileInfo", Vec::new(), true, translation);
    block("VS_VERSION_INFO", fixed, false, [table, vars].concat())
}

/// Блок сведений о версии: длина, длина значения, вид, имя, значение, вложенные блоки; всё — по границе 4 байт.
fn block(name: &str, value: Vec<u8>, is_text: bool, children: Vec<u8>) -> Vec<u8> {
    let align = |v: &mut Vec<u8>| v.resize(v.len().next_multiple_of(4), 0);
    let mut b = vec![0u8; 2];
    let units = if is_text { value.len() / 2 } else { value.len() };
    b.extend((units as u16).to_le_bytes());
    b.extend((is_text as u16).to_le_bytes());
    b.extend(name.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    align(&mut b);
    b.extend(value);
    align(&mut b);
    b.extend(children);
    let length = b.len() as u16;
    b[..2].copy_from_slice(&length.to_le_bytes());
    b
}
