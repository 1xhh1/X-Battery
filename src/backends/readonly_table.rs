//! 表驱动通用只读外设电量后端（`ReadonlyTable`）。
//!
//! 用于以声明式配置表承载公模与只读电量外设协议，新增同家族设备只需在 `TABLE` 追加表项并补充单测。
//! 部分只读协议帧与 VID/PID 映射参考自 GPL-3.0 项目 `s0ng1v/Octans`（Copyright s0ng1v, GPL-3.0-only），
//! 并按 X-Battery 规范以 Rust 独立实现严格帧头/校验和与只读门禁。
use super::*;
use crate::hid::HidDevice;
use std::time::{Duration, Instant};

pub struct ReadonlyTable;

const UNAVAILABLE: &str = "设备暂未响应，请唤醒或检查连接后重试";
const QUERY_TIMEOUT_MS: u32 = 450;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProtoKind {
    /// 海盗船 Bragi / Slipstream：`02 <route> 02 0F` → `01 [src] 02 00 <lo> <hi>`（0.1% 精度），
    /// Virtuoso 系列可选查 `0x10` 充电属性。
    CorsairBragi { route: u8, query_charging: bool },
    /// 海盗船 Void Elite：`C9 64` → `64 .. <lvl> B1 <state>`。
    CorsairVoidElite,
    /// 赛睿 Rival 3 Wireless / Gen 2：`00 AA 01` → `AA <pct> .. <chg>`。
    SteelSeriesRival3,
    /// 赛睿 Aerox Wireless 鼠标：`00 D2` → `D2 <raw>`（1..=21 为 5% 步进，bit 7 充电）。
    SteelSeriesAerox,
    /// 赛睿 Apex Pro TKL / Mini 无线键盘：先查链路 `00 BC`，在线后查 `00 D2`。
    SteelSeriesApexPro,
    /// Keychron 无线键盘：Feature `B3 06` → `B4 06 ... [20] = pct`。
    KeychronKeyboard,
    /// Keychron 1K Telink 无线鼠标：`51 06` → `06 .. [10] = pct, [11] = state`。
    KeychronTelink,
    /// Keychron 4K/8K / Darmoshark Nordic 无线鼠标：`41 00 81 01 ... cksum` → 电量 + 充电。
    NordicMouse { wireless: bool },
    /// 索尼 DualShock 4（USB/0BA0 报告 `0x01`；蓝牙只读 GetFeature 0x05/0x02 激活 78B `0x11`）。
    DualShock4 { dongle: bool },
    /// 任天堂 Switch Pro / Joy-Con（被动监听 `0x30` 输入报告）。
    SwitchPro,
    /// 北通鲲鹏 KP40D 2.4G：`02 15` → `02 15 <pct> .. <0x50|0x51>`。
    BeitongKp40,
    /// CompX 17 字节标准 Report `0x08`：`08 04` + 校验和 → 百分比 + 充电 + 电压。
    CompX17Output,
    /// VAXEE / ZYGEN 无线鼠标：Feature `0E A5 0B 01 01` → byte 5 × 5%。
    VaxeeFeature,
    /// 酷冷至尊 MM712 / MM731：`46 81` → `47 81 ... [10]=pct [11]=chg`。
    CoolerMasterMm,
}

#[derive(Clone, Copy)]
struct ProtoEntry {
    name: &'static str,
    vid: u16,
    pid: u16,
    /// `0` 表示忽略该字段匹配。
    usage_page: u16,
    /// `0` 表示忽略该字段匹配。
    usage: u16,
    /// 可选 Windows 接口编号过滤（如 `Some(3)` 匹配 `mi_03`）。
    mi: Option<u8>,
    family: DeviceFamily,
    proto: ProtoKind,
}

/// 精确匹配的只读外设协议表（按具体 VID/PID 登记，避免盲扫不兼容设备）。
const TABLE: &[ProtoEntry] = &[
    // ── 海盗船 Corsair ───────────────────────────────────────
    ProtoEntry {
        name: "Corsair Dark Core RGB Pro SE",
        vid: 0x1b1c,
        pid: 0x1b7f,
        usage_page: 0xff42,
        usage: 0x0001,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::CorsairBragi { route: 0x09, query_charging: false },
    },
    ProtoEntry {
        name: "Corsair M75 Wireless",
        vid: 0x1b1c,
        pid: 0x1bdc,
        usage_page: 0xff42,
        usage: 0x0001,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::CorsairBragi { route: 0x09, query_charging: false },
    },
    ProtoEntry {
        name: "Corsair K65 PLUS Wireless",
        vid: 0x1b1c,
        pid: 0x2b07,
        usage_page: 0xff42,
        usage: 0x0001,
        mi: None,
        family: DeviceFamily::Keyboard,
        proto: ProtoKind::CorsairBragi { route: 0x09, query_charging: false },
    },
    ProtoEntry {
        name: "Corsair Void v2 Wireless",
        vid: 0x1b1c,
        pid: 0x2a08,
        usage_page: 0,
        usage: 0,
        mi: Some(4),
        family: DeviceFamily::Headset,
        proto: ProtoKind::CorsairBragi { route: 0x09, query_charging: false },
    },
    ProtoEntry {
        name: "Corsair Virtuoso Max",
        vid: 0x1b1c,
        pid: 0x2a02,
        usage_page: 0xff42,
        usage: 0x0001,
        mi: None,
        family: DeviceFamily::Headset,
        proto: ProtoKind::CorsairBragi { route: 0x09, query_charging: false },
    },
    ProtoEntry {
        name: "Corsair Virtuoso RGB SE",
        vid: 0x1b1c,
        pid: 0x0a40,
        usage_page: 0xff42,
        usage: 0x0001,
        mi: None,
        family: DeviceFamily::Headset,
        proto: ProtoKind::CorsairBragi { route: 0x09, query_charging: true },
    },
    ProtoEntry {
        name: "Corsair Virtuoso RGB SE",
        vid: 0x1b1c,
        pid: 0x0a3e,
        usage_page: 0xff42,
        usage: 0x0001,
        mi: None,
        family: DeviceFamily::Headset,
        proto: ProtoKind::CorsairBragi { route: 0x09, query_charging: true },
    },
    ProtoEntry {
        name: "Corsair Virtuoso RGB SE",
        vid: 0x1b1c,
        pid: 0x0a3d,
        usage_page: 0xff42,
        usage: 0x0001,
        mi: None,
        family: DeviceFamily::Headset,
        proto: ProtoKind::CorsairBragi { route: 0x08, query_charging: true },
    },
    ProtoEntry {
        name: "Corsair Virtuoso RGB XT",
        vid: 0x1b1c,
        pid: 0x0a64,
        usage_page: 0xff42,
        usage: 0x0001,
        mi: None,
        family: DeviceFamily::Headset,
        proto: ProtoKind::CorsairBragi { route: 0x09, query_charging: true },
    },
    ProtoEntry {
        name: "Corsair Virtuoso RGB XT",
        vid: 0x1b1c,
        pid: 0x0a62,
        usage_page: 0xff42,
        usage: 0x0001,
        mi: None,
        family: DeviceFamily::Headset,
        proto: ProtoKind::CorsairBragi { route: 0x08, query_charging: true },
    },
    ProtoEntry {
        name: "Corsair HS80 Max",
        vid: 0x1b1c,
        pid: 0x0a97,
        usage_page: 0xff42,
        usage: 0x0001,
        mi: None,
        family: DeviceFamily::Headset,
        proto: ProtoKind::CorsairBragi { route: 0x09, query_charging: false },
    },
    ProtoEntry {
        name: "Corsair HS80 RGB Wireless",
        vid: 0x1b1c,
        pid: 0x0a69,
        usage_page: 0xff42,
        usage: 0x0001,
        mi: None,
        family: DeviceFamily::Headset,
        proto: ProtoKind::CorsairBragi { route: 0x08, query_charging: false },
    },
    ProtoEntry {
        name: "Corsair Void Elite Wireless",
        vid: 0x1b1c,
        pid: 0x0a55,
        usage_page: 0xffc5,
        usage: 0x0001,
        mi: None,
        family: DeviceFamily::Headset,
        proto: ProtoKind::CorsairVoidElite,
    },
    // ── 赛睿 SteelSeries 鼠标与键盘 ──────────────────────────
    ProtoEntry {
        name: "SteelSeries Rival 3 Wireless",
        vid: 0x1038,
        pid: 0x1830,
        usage_page: 0xffc0,
        usage: 0,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::SteelSeriesRival3,
    },
    ProtoEntry {
        name: "SteelSeries Rival 3 Gen 2",
        vid: 0x1038,
        pid: 0x1872,
        usage_page: 0xffc0,
        usage: 0,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::SteelSeriesRival3,
    },
    ProtoEntry {
        name: "SteelSeries Aerox 3 Wireless",
        vid: 0x1038,
        pid: 0x1838,
        usage_page: 0xffc0,
        usage: 0,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::SteelSeriesAerox,
    },
    ProtoEntry {
        name: "SteelSeries Aerox 3 Wireless",
        vid: 0x1038,
        pid: 0x183a,
        usage_page: 0xffc0,
        usage: 0,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::SteelSeriesAerox,
    },
    ProtoEntry {
        name: "SteelSeries Aerox 5 Wireless",
        vid: 0x1038,
        pid: 0x1852,
        usage_page: 0xffc0,
        usage: 0,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::SteelSeriesAerox,
    },
    ProtoEntry {
        name: "SteelSeries Aerox 5 Wireless",
        vid: 0x1038,
        pid: 0x1854,
        usage_page: 0xffc0,
        usage: 0,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::SteelSeriesAerox,
    },
    ProtoEntry {
        name: "SteelSeries Aerox 9 Wireless",
        vid: 0x1038,
        pid: 0x1858,
        usage_page: 0xffc0,
        usage: 0,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::SteelSeriesAerox,
    },
    ProtoEntry {
        name: "SteelSeries Apex Pro TKL Wireless",
        vid: 0x1038,
        pid: 0x1644,
        usage_page: 0xffc0,
        usage: 0x0001,
        mi: Some(3),
        family: DeviceFamily::Keyboard,
        proto: ProtoKind::SteelSeriesApexPro,
    },
    ProtoEntry {
        name: "SteelSeries Apex Pro Mini Wireless",
        vid: 0x1038,
        pid: 0x1624,
        usage_page: 0xffc0,
        usage: 0x0001,
        mi: Some(3),
        family: DeviceFamily::Keyboard,
        proto: ProtoKind::SteelSeriesApexPro,
    },
    // ── Keychron 渴创无线键盘与鼠标 ──────────────────────────
    ProtoEntry {
        name: "Keychron Wireless Keyboard",
        vid: 0x3434,
        pid: 0xd028,
        usage_page: 0,
        usage: 0,
        mi: Some(4),
        family: DeviceFamily::Keyboard,
        proto: ProtoKind::KeychronKeyboard,
    },
    ProtoEntry {
        name: "Keychron Wireless Keyboard",
        vid: 0x3434,
        pid: 0xd048,
        usage_page: 0,
        usage: 0,
        mi: Some(4),
        family: DeviceFamily::Keyboard,
        proto: ProtoKind::KeychronKeyboard,
    },
    ProtoEntry {
        name: "Keychron Wireless Receiver",
        vid: 0x3434,
        pid: 0xd031,
        usage_page: 0,
        usage: 0,
        mi: Some(4),
        family: DeviceFamily::Keyboard,
        proto: ProtoKind::KeychronKeyboard,
    },
    ProtoEntry {
        name: "Keychron Nape Pro",
        vid: 0x3434,
        pid: 0xd026,
        usage_page: 0xffc1,
        usage: 0x0001,
        mi: Some(1),
        family: DeviceFamily::Keyboard,
        proto: ProtoKind::KeychronKeyboard,
    },
    ProtoEntry {
        name: "Keychron M3 4K",
        vid: 0x3434,
        pid: 0xd03c,
        usage_page: 0xff0a,
        usage: 0x0001,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::NordicMouse { wireless: true },
    },
    ProtoEntry {
        name: "Keychron M3 Mini 4K",
        vid: 0x3434,
        pid: 0xd037,
        usage_page: 0xff0a,
        usage: 0x0001,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::NordicMouse { wireless: true },
    },
    ProtoEntry {
        name: "Keychron M3 Mini 4K",
        vid: 0x3434,
        pid: 0xd041,
        usage_page: 0xff0a,
        usage: 0x0001,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::NordicMouse { wireless: true },
    },
    ProtoEntry {
        name: "Keychron M3 Mini 4K",
        vid: 0x3434,
        pid: 0xd045,
        usage_page: 0xff0a,
        usage: 0x0001,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::NordicMouse { wireless: true },
    },
    ProtoEntry {
        name: "Keychron M6 4K",
        vid: 0x3434,
        pid: 0xd046,
        usage_page: 0xff0a,
        usage: 0x0001,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::NordicMouse { wireless: true },
    },
    ProtoEntry {
        name: "Keychron Wireless Mouse 8K",
        vid: 0x3434,
        pid: 0xd049,
        usage_page: 0xffc1,
        usage: 0x0001,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::NordicMouse { wireless: true },
    },
    ProtoEntry {
        name: "Keychron Wireless Mouse",
        vid: 0x3434,
        pid: 0xd030,
        usage_page: 0x008c,
        usage: 0x0001,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::KeychronTelink,
    },
    // ── 主机与国产热门手柄（PS4 / Switch / 北通鲲鹏）─────────
    ProtoEntry {
        name: "Sony DualShock 4",
        vid: 0x054c,
        pid: 0x05c4,
        usage_page: 0x0001,
        usage: 0x0005,
        mi: None,
        family: DeviceFamily::Gamepad,
        proto: ProtoKind::DualShock4 { dongle: false },
    },
    ProtoEntry {
        name: "Sony DualShock 4",
        vid: 0x054c,
        pid: 0x09cc,
        usage_page: 0x0001,
        usage: 0x0005,
        mi: None,
        family: DeviceFamily::Gamepad,
        proto: ProtoKind::DualShock4 { dongle: false },
    },
    ProtoEntry {
        name: "Sony DualShock 4 Wireless Adapter",
        vid: 0x054c,
        pid: 0x0ba0,
        usage_page: 0x0001,
        usage: 0x0005,
        mi: None,
        family: DeviceFamily::Gamepad,
        proto: ProtoKind::DualShock4 { dongle: true },
    },
    ProtoEntry {
        name: "Nintendo Switch Pro Controller",
        vid: 0x057e,
        pid: 0x2009,
        usage_page: 0x0001,
        usage: 0x0005,
        mi: None,
        family: DeviceFamily::Gamepad,
        proto: ProtoKind::SwitchPro,
    },
    ProtoEntry {
        name: "Nintendo Joy-Con (L)",
        vid: 0x057e,
        pid: 0x2006,
        usage_page: 0x0001,
        usage: 0x0005,
        mi: None,
        family: DeviceFamily::Gamepad,
        proto: ProtoKind::SwitchPro,
    },
    ProtoEntry {
        name: "Nintendo Joy-Con (R)",
        vid: 0x057e,
        pid: 0x2007,
        usage_page: 0x0001,
        usage: 0x0005,
        mi: None,
        family: DeviceFamily::Gamepad,
        proto: ProtoKind::SwitchPro,
    },
    ProtoEntry {
        name: "Beitong KP40D",
        vid: 0x20bc,
        pid: 0x515c,
        usage_page: 0x00ff,
        usage: 0x0003,
        mi: Some(1),
        family: DeviceFamily::Gamepad,
        proto: ProtoKind::BeitongKp40,
    },
    // ── 公模只读无线鼠标（Scyrox / VAXEE / 酷冷至尊）─────────
    ProtoEntry {
        name: "Scyrox Wireless Mouse",
        vid: 0x3554,
        pid: 0xf5f4,
        usage_page: 0xff02,
        usage: 0x0002,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::CompX17Output,
    },
    ProtoEntry {
        name: "Scyrox Wireless Mouse",
        vid: 0x3554,
        pid: 0xf5f7,
        usage_page: 0xff02,
        usage: 0x0002,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::CompX17Output,
    },
    ProtoEntry {
        name: "Scyrox Wireless Mouse",
        vid: 0x3554,
        pid: 0xf517,
        usage_page: 0xff02,
        usage: 0x0002,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::CompX17Output,
    },
    ProtoEntry {
        name: "Scyrox Mouse",
        vid: 0x3554,
        pid: 0xf5f6,
        usage_page: 0xff02,
        usage: 0x0002,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::CompX17Output,
    },
    ProtoEntry {
        name: "Scyrox Mouse",
        vid: 0x3554,
        pid: 0xf515,
        usage_page: 0xff02,
        usage: 0x0002,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::CompX17Output,
    },
    ProtoEntry {
        name: "VAXEE Wireless Mouse",
        vid: 0x3057,
        pid: 0x0001,
        usage_page: 0xff05,
        usage: 0,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::VaxeeFeature,
    },
    ProtoEntry {
        name: "VAXEE Wireless Mouse",
        vid: 0x3057,
        pid: 0x0002,
        usage_page: 0xff05,
        usage: 0,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::VaxeeFeature,
    },
    ProtoEntry {
        name: "VAXEE Wireless Mouse",
        vid: 0x3057,
        pid: 0x0003,
        usage_page: 0xff05,
        usage: 0,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::VaxeeFeature,
    },
    ProtoEntry {
        name: "VAXEE Wireless Mouse",
        vid: 0x3057,
        pid: 0x0004,
        usage_page: 0xff05,
        usage: 0,
        mi: None,
        family: DeviceFamily::Mouse,
        proto: ProtoKind::VaxeeFeature,
    },
    ProtoEntry {
        name: "Cooler Master MM712 / MM731",
        vid: 0x2516,
        pid: 0x01b7,
        usage_page: 0xff0a,
        usage: 0,
        mi: Some(3),
        family: DeviceFamily::Mouse,
        proto: ProtoKind::CoolerMasterMm,
    },
    ProtoEntry {
        name: "Cooler Master MM712",
        vid: 0x2516,
        pid: 0x0169,
        usage_page: 0xff0a,
        usage: 0,
        mi: Some(3),
        family: DeviceFamily::Mouse,
        proto: ProtoKind::CoolerMasterMm,
    },
    ProtoEntry {
        name: "Cooler Master MM731",
        vid: 0x2516,
        pid: 0x0167,
        usage_page: 0xff0a,
        usage: 0,
        mi: Some(3),
        family: DeviceFamily::Mouse,
        proto: ProtoKind::CoolerMasterMm,
    },
];

fn path_has_mi(path: &str, expected: u8) -> bool {
    let lower = path.to_ascii_lowercase();
    let needle = format!("mi_{expected:02x}");
    lower
        .split('#')
        .nth(1)
        .is_some_and(|hw| hw.split('&').any(|part| part == needle))
}

fn capacities_match(proto: ProtoKind, i: &HidInterface) -> bool {
    match proto {
        ProtoKind::CorsairBragi { .. } => i.output_len >= 64 && i.input_len >= 5,
        ProtoKind::CorsairVoidElite => i.output_len >= 2 && i.input_len >= 5,
        ProtoKind::SteelSeriesRival3 | ProtoKind::SteelSeriesAerox | ProtoKind::SteelSeriesApexPro => {
            i.output_len >= 64 && i.input_len >= 3
        }
        ProtoKind::KeychronKeyboard => i.feature_len >= 64,
        ProtoKind::KeychronTelink => i.output_len >= 21 && i.input_len >= 11,
        ProtoKind::NordicMouse { .. } => i.output_len >= 64 && i.input_len >= 12,
        ProtoKind::DualShock4 { .. } => i.input_len == 64 || i.input_len >= 78,
        ProtoKind::SwitchPro => i.input_len >= 49,
        ProtoKind::BeitongKp40 => i.output_len >= 64 && i.input_len >= 5,
        ProtoKind::CompX17Output => i.output_len == 17 && i.input_len == 17,
        ProtoKind::VaxeeFeature => i.feature_len >= 64,
        ProtoKind::CoolerMasterMm => i.output_len >= 4 && i.input_len >= 12,
    }
}

fn match_entry(i: &HidInterface) -> Option<&'static ProtoEntry> {
    TABLE.iter().find(|entry| {
        i.vendor_id == entry.vid
            && i.product_id == entry.pid
            && (entry.usage_page == 0 || i.usage_page == entry.usage_page)
            && (entry.usage == 0 || i.usage == entry.usage)
            && entry.mi.is_none_or(|mi| path_has_mi(&i.path, mi))
            && capacities_match(entry.proto, i)
    })
}

fn target(i: &HidInterface, entry: &ProtoEntry) -> Target {
    let mut t = Target::new(BackendId::ReadonlyTable, i, 0);
    let product = i.product.trim();
    t.name = if product.is_empty()
        || product.eq_ignore_ascii_case("Wireless Receiver")
        || product.eq_ignore_ascii_case("2.4G Wireless Receiver")
    {
        entry.name.into()
    } else {
        product.into()
    };
    t.family = entry.family;
    t
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Parsed {
    Battery(Battery),
    Offline,
}

fn exact_battery(percent: u8, charging: Option<bool>, voltage_mv: Option<u16>) -> Parsed {
    Parsed::Battery(Battery {
        percent: Some(percent),
        estimated_percent: None,
        charging,
        voltage_mv,
        approximate: false,
        level: None,
    })
}

fn estimated_battery(percent: u8, charging: Option<bool>) -> Parsed {
    let level = match percent {
        0..=9 => BatteryLevel::Critical,
        10..=20 => BatteryLevel::Low,
        21..=50 => BatteryLevel::Medium,
        51..=99 => BatteryLevel::Good,
        _ => BatteryLevel::Full,
    };
    Parsed::Battery(Battery {
        percent: None,
        estimated_percent: Some(percent),
        charging,
        voltage_mv: None,
        approximate: true,
        level: Some(level),
    })
}

// ── 各协议家族纯解析函数（全部有独立单测覆盖）────────────────

fn build_corsair_bragi(route: u8, prop: u8, len: usize) -> Vec<u8> {
    let mut buf = vec![0u8; len.clamp(64, 65)];
    let off = usize::from(buf.len() >= 65);
    buf[off] = 0x02;
    buf[off + 1] = route;
    buf[off + 2] = 0x02;
    buf[off + 3] = prop;
    buf
}

fn parse_corsair_bragi_raw(buf: &[u8]) -> Option<u16> {
    let d = if buf.len() >= 6 && buf[0] == 0x00 && buf[1] == 0x01 {
        &buf[1..]
    } else {
        buf
    };
    if d.len() < 5 || d[0] != 0x01 {
        return None;
    }
    if d[1] == 0x02 && d[2] == 0x00 {
        return Some(u16::from_le_bytes([d[3], d[4]]));
    }
    if d.len() >= 6 && d[2] == 0x02 && d[3] == 0x00 {
        return Some(u16::from_le_bytes([d[4], d[5]]));
    }
    None
}

fn parse_corsair_void_elite(buf: &[u8]) -> Option<Parsed> {
    let d = if buf.len() >= 6 && buf[0] == 0x00 && buf[1] == 0x64 {
        &buf[1..]
    } else {
        buf
    };
    if d.len() < 5 || d[0] != 0x64 || d[3] != 0xb1 {
        return None;
    }
    if d[4] == 0 {
        return Some(Parsed::Offline);
    }
    let level = d[2] & 0x7f;
    if level > 100 {
        return None;
    }
    Some(exact_battery(level, Some(d[4] == 4 || d[4] == 5), None))
}

fn parse_steelseries_rival3(buf: &[u8]) -> Option<Parsed> {
    let d = if buf.len() >= 5 && buf[0] == 0x00 && buf[1] == 0xaa {
        &buf[1..]
    } else {
        buf
    };
    if d.len() >= 4 && d[0] == 0xaa && d[1] <= 100 {
        return Some(exact_battery(d[1], Some(d[3] != 0), None));
    }
    None
}

fn parse_steelseries_aerox(buf: &[u8]) -> Option<Parsed> {
    let d = if buf.len() >= 3 && buf[0] == 0x00 && buf[1] == 0xd2 {
        &buf[1..]
    } else {
        buf
    };
    if d.len() < 2 || d[0] != 0xd2 {
        return None;
    }
    let raw = d[1];
    let charging = (raw & 0x80) != 0;
    let v = raw & 0x7f;
    if (1..=21).contains(&v) {
        Some(estimated_battery((v - 1) * 5, Some(charging)))
    } else if v <= 100 {
        Some(exact_battery(v, Some(charging), None))
    } else {
        None
    }
}

fn parse_keychron_keyboard(buf: &[u8]) -> Option<Parsed> {
    if buf.len() >= 21 && buf[0] == 0xb4 && buf[1] == 0x06 && buf[20] <= 100 {
        Some(exact_battery(buf[20], None, None))
    } else {
        None
    }
}

fn parse_keychron_telink(buf: &[u8]) -> Option<Parsed> {
    let body = if buf.len() >= 12 && buf[0] == 0x51 && buf[1] == 0x06 {
        &buf[1..]
    } else {
        buf
    };
    if body.len() < 11 || body[0] != 0x06 {
        return None;
    }
    if body[1] != 0x01 && !(body[3] == 0x34 && body[4] == 0x34) {
        return None;
    }
    let pct = body[10];
    if !(1..=100).contains(&pct) {
        return None;
    }
    let charging = (body.len() >= 12).then_some((body[11] & 0x03) == 1);
    Some(exact_battery(pct, charging, None))
}

fn build_nordic_mouse(wireless: bool, len: usize) -> Vec<u8> {
    let mut req = vec![0u8; len.clamp(64, 65)];
    let off = usize::from(req.len() >= 65);
    let body = &mut req[off..off + 64];
    body[0] = 0x01 | if wireless { 0x40 } else { 0x00 };
    body[2] = 0x81;
    body[3] = 0x01;
    let sum: u8 = body[..63].iter().fold(0u8, |acc, &b| acc.wrapping_add(b));
    body[63] = 0xa1u8.wrapping_sub(sum);
    req
}

fn parse_nordic_mouse(buf: &[u8]) -> Option<Parsed> {
    let d = if buf.len() >= 13 && buf[0] == 0x00 && (buf[1] & 0x3f) == 0x01 && buf[4] == 0x01 {
        &buf[1..]
    } else {
        buf
    };
    if d.len() < 12 || (d[0] & 0x3f) != 0x01 || d[3] != 0x01 {
        return None;
    }
    let is_v2 = matches!(
        (d[6], d[7]),
        (0x15, 0x19) | (0x2d, 0x36) | (0xda, 0x0b) | (0x8a, 0x24) | (0x34, 0x34)
    ) || (d[6] > 100 && d[11] <= 100)
        || (d[6] == 0 && d[10] <= 3 && (1..=100).contains(&d[11]));
    let pct = if is_v2 { d[11] } else { d[6] };
    if pct > 100 || (pct == 0 && (!is_v2 || d[10] == 0)) {
        return None;
    }
    let raw_st = if is_v2 { d[10] } else { d[5] };
    let charging = match raw_st {
        1 => Some(true),
        0 | 2 | 3 => Some(false),
        _ => None,
    };
    Some(exact_battery(pct, charging, None))
}

fn parse_dualshock4(buf: &[u8], dongle: bool) -> Option<Parsed> {
    let b = if buf.len() >= 32 && buf[0] == 0x01 {
        if dongle && (buf[31] & 0x04) != 0 {
            return Some(Parsed::Offline);
        }
        buf[30]
    } else if buf.len() >= 34 && buf[0] == 0x11 {
        buf[32]
    } else {
        return None;
    };
    let lvl = b & 0x0f;
    let cable = (b & 0x10) != 0;
    let (pct, charging) = if cable {
        if lvl < 10 {
            ((lvl * 10 + 5).min(100), true)
        } else if lvl == 10 {
            (100, false)
        } else {
            return None;
        }
    } else if lvl <= 10 {
        ((lvl * 10 + 5).min(100), false)
    } else {
        return None;
    };
    Some(estimated_battery(pct, Some(charging)))
}

fn parse_switch_pro(buf: &[u8]) -> Option<Parsed> {
    if buf.len() < 3 || buf[0] != 0x30 {
        return None;
    }
    let hi = (buf[2] >> 4) & 0x0f;
    let charging = (hi & 0x01) != 0;
    let step = (hi >> 1) & 0x07;
    if step > 4 {
        return None;
    }
    Some(estimated_battery(step * 25, Some(charging)))
}

fn parse_beitong_kp40(buf: &[u8]) -> Option<Parsed> {
    if buf.len() < 5 || buf[0] != 0x02 || buf[1] != 0x15 {
        return None;
    }
    if buf[2] > 100 || !matches!(buf[4], 0x50 | 0x51) {
        return None;
    }
    Some(exact_battery(buf[2], Some(buf[4] == 0x51), None))
}

fn compx_checksum(frame: &[u8; 16]) -> u8 {
    let sum: u8 = frame.iter().fold(0u8, |acc, &b| acc.wrapping_add(b));
    0x55u8.wrapping_sub(sum)
}

fn build_compx17_battery() -> [u8; 17] {
    let mut frame = [0u8; 17];
    frame[0] = 0x08;
    frame[1] = 0x04;
    let head: [u8; 16] = frame[..16].try_into().unwrap();
    frame[16] = compx_checksum(&head);
    frame
}

fn parse_compx17(buf: &[u8]) -> Option<Parsed> {
    if buf.len() < 17 || !matches!(buf[0], 0x08 | 0x09) || buf[1] != 0x04 {
        return None;
    }
    let head: [u8; 16] = buf[..16].try_into().ok()?;
    let expected = compx_checksum(&head);
    let mut alt = head;
    alt[0] = 0x08;
    let expected_alt = compx_checksum(&alt);
    let expected_no_rid = expected.wrapping_add(buf[0]);
    if buf[16] != expected && buf[16] != expected_alt && buf[16] != expected_no_rid {
        return None;
    }
    if buf[6] > 100 {
        return None;
    }
    let mv = u16::from_be_bytes([buf[8], buf[9]]);
    Some(exact_battery(buf[6], Some(buf[7] != 0), (mv > 0).then_some(mv)))
}

fn parse_vaxee(buf: &[u8]) -> Option<Parsed> {
    if buf.len() < 6 || buf[5] > 20 {
        return None;
    }
    Some(estimated_battery(buf[5] * 5, None))
}

fn parse_cooler_master_mm(buf: &[u8]) -> Option<Parsed> {
    let d = if buf.len() >= 13 && buf[0] == 0x00 && buf[1] == 0x47 && buf[2] == 0x81 {
        &buf[1..]
    } else {
        buf
    };
    if d.len() < 12 || d[0] != 0x47 || d[1] != 0x81 || !(1..=100).contains(&d[10]) {
        return None;
    }
    Some(exact_battery(d[10], Some(d[11] != 0), None))
}

// ── 实时收发调度 ─────────────────────────────────────────────

fn query_entry(i: &HidInterface, entry: &ProtoEntry) -> Result<Parsed, String> {
    match entry.proto {
        ProtoKind::CorsairBragi { route, query_charging } => {
            let mut dev = HidDevice::open(i)?;
            let req = build_corsair_bragi(route, 0x0f, usize::from(i.output_len));
            let resp = dev
                .transact(&req, QUERY_TIMEOUT_MS, |r| parse_corsair_bragi_raw(r).is_some())
                .ok_or(UNAVAILABLE)?;
            let raw = parse_corsair_bragi_raw(&resp).ok_or(UNAVAILABLE)?;
            if raw == 0 || raw > 1000 {
                return Err(UNAVAILABLE.into());
            }
            let pct = ((u32::from(raw) + 5) / 10).min(100) as u8;
            let charging = if query_charging {
                let chg_req = build_corsair_bragi(route, 0x10, usize::from(i.output_len));
                dev.transact(&chg_req, 300, |r| parse_corsair_bragi_raw(r).is_some())
                    .and_then(|r| parse_corsair_bragi_raw(&r))
                    .and_then(|v| match v {
                        1 => Some(true),
                        2 => Some(false),
                        _ => None,
                    })
            } else {
                None
            };
            Ok(exact_battery(pct, charging, None))
        }
        ProtoKind::CorsairVoidElite => {
            let mut dev = HidDevice::open(i)?;
            let mut req = vec![0u8; usize::from(i.output_len).clamp(2, 65)];
            req[0] = 0xc9;
            req[1] = 0x64;
            let resp = dev
                .transact_control_output(&req, QUERY_TIMEOUT_MS, |r| parse_corsair_void_elite(r).is_some())
                .or_else(|| dev.transact(&req, QUERY_TIMEOUT_MS, |r| parse_corsair_void_elite(r).is_some()))
                .ok_or(UNAVAILABLE)?;
            parse_corsair_void_elite(&resp).ok_or_else(|| UNAVAILABLE.into())
        }
        ProtoKind::SteelSeriesRival3 => {
            let mut dev = HidDevice::open(i)?;
            let mut req = vec![0u8; usize::from(i.output_len).clamp(64, 65)];
            req[0] = 0x00;
            req[1] = 0xaa;
            req[2] = 0x01;
            let resp = dev
                .transact_control_output(&req, QUERY_TIMEOUT_MS, |r| parse_steelseries_rival3(r).is_some())
                .ok_or(UNAVAILABLE)?;
            parse_steelseries_rival3(&resp).ok_or_else(|| UNAVAILABLE.into())
        }
        ProtoKind::SteelSeriesAerox => {
            let mut dev = HidDevice::open(i)?;
            let mut req = vec![0u8; usize::from(i.output_len).clamp(64, 65)];
            req[0] = 0x00;
            req[1] = 0xd2;
            let resp = dev
                .transact_control_output(&req, QUERY_TIMEOUT_MS, |r| parse_steelseries_aerox(r).is_some())
                .ok_or(UNAVAILABLE)?;
            parse_steelseries_aerox(&resp).ok_or_else(|| UNAVAILABLE.into())
        }
        ProtoKind::SteelSeriesApexPro => {
            let mut dev = HidDevice::open(i)?;
            let len = usize::from(i.output_len).clamp(64, 65);
            let mut link_req = vec![0u8; len];
            link_req[0] = 0x00;
            link_req[1] = 0xbc;
            let link_resp = dev
                .transact_control_output(&link_req, 300, |r| {
                    let d = if r.len() >= 3 && r[0] == 0x00 && r[1] == 0xbc { &r[1..] } else { r };
                    d.len() >= 2 && d[0] == 0xbc
                })
                .ok_or(UNAVAILABLE)?;
            let ld = if link_resp.len() >= 3 && link_resp[0] == 0x00 && link_resp[1] == 0xbc {
                &link_resp[1..]
            } else {
                &link_resp
            };
            if ld.get(1).copied() != Some(0x01) {
                return Ok(Parsed::Offline);
            }
            let mut req = vec![0u8; len];
            req[0] = 0x00;
            req[1] = 0xd2;
            let resp = dev
                .transact_control_output(&req, QUERY_TIMEOUT_MS, |r| parse_steelseries_aerox(r).is_some())
                .ok_or(UNAVAILABLE)?;
            parse_steelseries_aerox(&resp).ok_or_else(|| UNAVAILABLE.into())
        }
        ProtoKind::KeychronKeyboard => {
            let mut ch = feature::FeatureChannel::open(i)?;
            let mut req = vec![0u8; usize::from(i.feature_len).min(65)];
            req[0] = 0xb3;
            req[1] = 0x06;
            ch.send(&req, 300)?;
            std::thread::sleep(Duration::from_millis(20));
            let resp = ch.receive(0xb4, 300)?;
            parse_keychron_keyboard(&resp).ok_or_else(|| UNAVAILABLE.into())
        }
        ProtoKind::KeychronTelink => {
            let mut dev = HidDevice::open(i)?;
            let mut req = vec![0u8; usize::from(i.output_len).clamp(21, 65)];
            req[0] = 0x51;
            req[1] = 0x06;
            let resp = dev
                .transact(&req, QUERY_TIMEOUT_MS, |r| parse_keychron_telink(r).is_some())
                .ok_or(UNAVAILABLE)?;
            parse_keychron_telink(&resp).ok_or_else(|| UNAVAILABLE.into())
        }
        ProtoKind::NordicMouse { wireless } => {
            let mut dev = HidDevice::open(i)?;
            let req = build_nordic_mouse(wireless, usize::from(i.output_len));
            let resp = dev
                .transact(&req, QUERY_TIMEOUT_MS, |r| parse_nordic_mouse(r).is_some())
                .ok_or(UNAVAILABLE)?;
            parse_nordic_mouse(&resp).ok_or_else(|| UNAVAILABLE.into())
        }
        ProtoKind::DualShock4 { dongle } => {
            if i.input_len >= 78 && i.feature_len >= 2 {
                // 只读 GetFeature 激活蓝牙完整 78B Report 0x11，零写入不干扰游戏。
                let _ = feature::FeatureChannel::open_with_length(i, usize::from(i.feature_len))
                    .and_then(|mut ch| ch.receive(0x05, 250).or_else(|_| ch.receive(0x02, 250)));
            }
            let mut dev = HidDevice::open_read_only(i)?;
            let deadline = Instant::now() + Duration::from_millis(500);
            for _ in 0..32 {
                let Some(left) = deadline.checked_duration_since(Instant::now()) else { break; };
                let Some(frame) = dev.read_report(left.as_millis().max(1) as u32) else { break; };
                if let Some(parsed) = parse_dualshock4(&frame, dongle) {
                    return Ok(parsed);
                }
            }
            Err(UNAVAILABLE.into())
        }
        ProtoKind::SwitchPro => {
            let mut dev = HidDevice::open_read_only(i)?;
            let deadline = Instant::now() + Duration::from_millis(500);
            for _ in 0..32 {
                let Some(left) = deadline.checked_duration_since(Instant::now()) else { break; };
                let Some(frame) = dev.read_report(left.as_millis().max(1) as u32) else { break; };
                if let Some(parsed) = parse_switch_pro(&frame) {
                    return Ok(parsed);
                }
            }
            Err(UNAVAILABLE.into())
        }
        ProtoKind::BeitongKp40 => {
            let mut dev = HidDevice::open(i)?;
            let mut req = vec![0u8; usize::from(i.output_len).clamp(64, 65)];
            req[0] = 0x02;
            req[1] = 0x15;
            let resp = dev
                .transact(&req, QUERY_TIMEOUT_MS, |r| parse_beitong_kp40(r).is_some())
                .ok_or(UNAVAILABLE)?;
            parse_beitong_kp40(&resp).ok_or_else(|| UNAVAILABLE.into())
        }
        ProtoKind::CompX17Output => {
            let mut dev = HidDevice::open(i)?;
            let req = build_compx17_battery();
            let resp = dev
                .transact_control_output(&req, QUERY_TIMEOUT_MS, |r| parse_compx17(r).is_some())
                .ok_or(UNAVAILABLE)?;
            parse_compx17(&resp).ok_or_else(|| UNAVAILABLE.into())
        }
        ProtoKind::VaxeeFeature => {
            let mut ch = feature::FeatureChannel::open(i)?;
            let mut req = vec![0u8; usize::from(i.feature_len).min(65)];
            req[0] = 0x0e;
            req[1] = 0xa5;
            req[2] = 0x0b;
            req[3] = 0x01;
            req[4] = 0x01;
            ch.send(&req, 300)?;
            std::thread::sleep(Duration::from_millis(20));
            let resp = ch.receive(0x0e, 300)?;
            parse_vaxee(&resp).ok_or_else(|| UNAVAILABLE.into())
        }
        ProtoKind::CoolerMasterMm => {
            let mut dev = HidDevice::open(i)?;
            let mut req = vec![0u8; usize::from(i.output_len).clamp(4, 65)];
            let off = usize::from(req.len() >= 65 || req.len() == 4);
            req[off] = 0x46;
            req[off + 1] = 0x81;
            let resp = dev
                .transact(&req, QUERY_TIMEOUT_MS, |r| parse_cooler_master_mm(r).is_some())
                .ok_or(UNAVAILABLE)?;
            parse_cooler_master_mm(&resp).ok_or_else(|| UNAVAILABLE.into())
        }
    }
}

impl DeviceBackend for ReadonlyTable {
    fn discover(&self, _: &HidApi, interfaces: &[HidInterface]) -> Result<Vec<Target>, String> {
        let mut seen_groups = std::collections::BTreeSet::new();
        let mut out = Vec::new();
        for i in interfaces {
            let Some(entry) = match_entry(i) else { continue; };
            let group = channel::collection_group(i);
            if !seen_groups.insert(group) {
                continue;
            }
            out.push(target(i, entry));
        }
        Ok(out)
    }

    fn read(&self, _: &HidApi, t: &Target, _: bool) -> Result<Snapshot, String> {
        let i = t.hid()?;
        if t.backend != BackendId::ReadonlyTable || t.address != 0 {
            return Err(UNAVAILABLE.into());
        }
        let entry = match_entry(i).ok_or(UNAVAILABLE)?;
        let lock = channel::lock(&channel::collection_group(i));
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        let started = Instant::now();
        let result = query_entry(i, entry);
        trace::record(
            i,
            BackendId::ReadonlyTable,
            "query-battery",
            0,
            0,
            0,
            0,
            started,
            match &result {
                Ok(Parsed::Battery(_)) => trace::Outcome::Ok,
                Ok(Parsed::Offline) => trace::Outcome::NoReply,
                Err(_) => trace::Outcome::InvalidData,
            },
        );
        let parsed = result?;
        let mut out_target = target(i, entry);
        out_target.verified_identity = true;
        match parsed {
            Parsed::Battery(battery) => Ok(Snapshot {
                target: out_target,
                battery: Some(battery),
                battery_at: Some(Instant::now()),
                battery_unavailable: false,
                connected: true,
                dpi: Dpi::default(),
                polling_rate: Default::default(),
            }),
            Parsed::Offline => Ok(Snapshot {
                target: out_target,
                battery: None,
                battery_at: None,
                battery_unavailable: false,
                connected: false,
                dpi: Dpi::default(),
                polling_rate: Default::default(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iface(
        vid: u16,
        pid: u16,
        up: u16,
        u: u16,
        mi: u8,
        lens: (u16, u16, u16),
    ) -> HidInterface {
        HidInterface {
            path: format!(
                r"\\?\hid#vid_{vid:04x}&pid_{pid:04x}&mi_{mi:02x}&col01#8&1234&0000#{{hid}}"
            ),
            vendor_id: vid,
            product_id: pid,
            usage_page: up,
            usage: u,
            input_len: lens.0,
            output_len: lens.1,
            feature_len: lens.2,
            product: String::new(),
            serial: String::new(),
        }
    }

    #[test]
    fn corsair_bragi_and_void_elite_parsers_cover_both_shapes_and_offline() {
        assert_eq!(parse_corsair_bragi_raw(&[0x01, 0x02, 0x00, 0x76, 0x03]), Some(886));
        assert_eq!(parse_corsair_bragi_raw(&[0x00, 0x01, 0x09, 0x02, 0x00, 0xE8, 0x03]), Some(1000));
        assert_eq!(parse_corsair_bragi_raw(&[0x02, 0x02, 0x00, 0x00, 0x00]), None);

        assert_eq!(
            parse_corsair_void_elite(&[0x64, 0x00, 74, 0xb1, 0x01]),
            Some(exact_battery(74, Some(false), None))
        );
        assert_eq!(
            parse_corsair_void_elite(&[0x64, 0x00, 74, 0xb1, 0x04]),
            Some(exact_battery(74, Some(true), None))
        );
        assert_eq!(
            parse_corsair_void_elite(&[0x64, 0x00, 0x00, 0xb1, 0x00]),
            Some(Parsed::Offline)
        );
    }

    #[test]
    fn steelseries_mice_and_keyboard_parsers_handle_steps_and_percentages() {
        assert_eq!(
            parse_steelseries_rival3(&[0x00, 0xaa, 65, 0x00, 0x01]),
            Some(exact_battery(65, Some(true), None))
        );
        assert_eq!(
            parse_steelseries_aerox(&[0x00, 0xd2, 0x80 | 15]),
            Some(estimated_battery(70, Some(true)))
        );
        assert_eq!(
            parse_steelseries_aerox(&[0xd2, 85]),
            Some(exact_battery(85, Some(false), None))
        );
    }

    #[test]
    fn keychron_and_nordic_mouse_parsers_validate_headers_and_checksums() {
        let mut kb = vec![0u8; 64];
        kb[0] = 0xb4;
        kb[1] = 0x06;
        kb[20] = 92;
        assert_eq!(parse_keychron_keyboard(&kb), Some(exact_battery(92, None, None)));

        let mut telink = vec![0u8; 21];
        telink[0] = 0x51;
        telink[1] = 0x06;
        telink[2] = 0x01;
        telink[11] = 77;
        telink[12] = 0x01;
        assert_eq!(parse_keychron_telink(&telink), Some(exact_battery(77, Some(true), None)));

        let req = build_nordic_mouse(true, 64);
        assert_eq!(req[0], 0x41);
        assert_eq!(req[2], 0x81);
        assert_eq!(req[3], 0x01);
        let mut nordic_v2 = vec![0u8; 64];
        nordic_v2[0] = 0x41;
        nordic_v2[3] = 0x01;
        nordic_v2[6] = 0x34;
        nordic_v2[7] = 0x34;
        nordic_v2[10] = 1;
        nordic_v2[11] = 88;
        assert_eq!(parse_nordic_mouse(&nordic_v2), Some(exact_battery(88, Some(true), None)));
    }

    #[test]
    fn dualshock4_switch_and_beitong_gamepad_parsers_work_correctly() {
        let mut ds4_usb = vec![0u8; 64];
        ds4_usb[0] = 0x01;
        ds4_usb[30] = 0x10 | 7; // cable + level 7 => 75% charging
        assert_eq!(parse_dualshock4(&ds4_usb, false), Some(estimated_battery(75, Some(true))));
        ds4_usb[31] = 0x04; // 0BA0 dongle disconnected bit
        assert_eq!(parse_dualshock4(&ds4_usb, true), Some(Parsed::Offline));

        let mut ds4_bt = vec![0u8; 78];
        ds4_bt[0] = 0x11;
        ds4_bt[32] = 8; // battery level 8 => 85% discharging
        assert_eq!(parse_dualshock4(&ds4_bt, false), Some(estimated_battery(85, Some(false))));

        assert_eq!(
            parse_switch_pro(&[0x30, 0x00, (3 << 5) | (1 << 4)]),
            Some(estimated_battery(75, Some(true)))
        );
        assert_eq!(
            parse_beitong_kp40(&[0x02, 0x15, 62, 0x00, 0x51]),
            Some(exact_battery(62, Some(true), None))
        );
        assert_eq!(parse_beitong_kp40(&[0x02, 0x15, 62, 0x00, 0x99]), None);
    }

    #[test]
    fn compx_vaxee_and_coolermaster_parsers_validate_payloads() {
        let mut compx = build_compx17_battery();
        compx[6] = 83;
        compx[7] = 1;
        compx[8] = 0x0f;
        compx[9] = 0xa0; // 4000 mV
        let head: [u8; 16] = compx[..16].try_into().unwrap();
        compx[16] = compx_checksum(&head);
        assert_eq!(
            parse_compx17(&compx),
            Some(exact_battery(83, Some(true), Some(4000)))
        );
        compx[16] ^= 0xff;
        assert_eq!(parse_compx17(&compx), None);

        assert_eq!(parse_vaxee(&[0x0e, 0, 0, 0, 0, 14]), Some(estimated_battery(70, None)));
        assert_eq!(parse_vaxee(&[0x0e, 0, 0, 0, 0, 21]), None);

        let mut cm = vec![0u8; 13];
        cm[0] = 0x00;
        cm[1] = 0x47;
        cm[2] = 0x81;
        cm[11] = 55;
        cm[12] = 0;
        assert_eq!(parse_cooler_master_mm(&cm), Some(exact_battery(55, Some(false), None)));
    }

    #[test]
    fn table_matching_selects_exact_entries_and_excludes_existing_backends() {
        let k65 = iface(0x1b1c, 0x2b07, 0xff42, 0x0001, 1, (65, 65, 0));
        assert_eq!(match_entry(&k65).map(|e| e.name), Some("Corsair K65 PLUS Wireless"));

        let apex = iface(0x1038, 0x1644, 0xffc0, 0x0001, 3, (65, 65, 0));
        assert_eq!(match_entry(&apex).map(|e| e.name), Some("SteelSeries Apex Pro TKL Wireless"));

        // 现有 SteelSeries Nova 耳机（0x2232）绝不能被 readonly_table 误匹配。
        let nova5 = iface(0x1038, 0x2232, 0xffc0, 0x0001, 3, (65, 65, 0));
        assert!(match_entry(&nova5).is_none());

        let kp40 = iface(0x20bc, 0x515c, 0x00ff, 0x0003, 1, (64, 64, 0));
        assert_eq!(match_entry(&kp40).map(|e| e.name), Some("Beitong KP40D"));
    }
}
