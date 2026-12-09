//! 与 UI 库无关的 RGB 颜色（0xRRGGBB），用于文档、导出与 Agent 工具参数。

use serde::{Deserialize, Serialize};

/// RGB 颜色，序列化为 "#RRGGBB"（项目文件、配置里便于手工编辑）；也兼容纯数字。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgb(pub u32);

impl Serialize for Rgb {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl serde::de::Visitor<'_> for V {
            type Value = Rgb;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("\"#RRGGBB\" 或整数")
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Rgb, E> {
                Ok(Rgb::new(v as u32))
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Rgb, E> {
                Rgb::parse_hex(v).ok_or_else(|| E::custom(format!("无法识别颜色 `{v}`")))
            }
        }
        deserializer.deserialize_any(V)
    }
}

impl Rgb {
    pub const BLACK: Rgb = Rgb(0x00_00_00);
    pub const WHITE: Rgb = Rgb(0xFF_FF_FF);

    pub const fn new(rgb: u32) -> Rgb {
        Rgb(rgb & 0xFF_FF_FF)
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Rgb {
        Rgb(((r as u32) << 16) | ((g as u32) << 8) | b as u32)
    }

    pub fn r(self) -> u8 {
        (self.0 >> 16) as u8
    }

    pub fn g(self) -> u8 {
        (self.0 >> 8) as u8
    }

    pub fn b(self) -> u8 {
        self.0 as u8
    }

    /// `#RRGGBB`（大写）。
    pub fn to_hex(self) -> String {
        format!("#{:06X}", self.0)
    }

    /// 解析 `#RGB`、`#RRGGBB`、`RRGGBB`。
    pub fn parse_hex(s: &str) -> Option<Rgb> {
        let s = s.trim().trim_start_matches('#');
        let v = u32::from_str_radix(s, 16).ok()?;
        match s.len() {
            6 => Some(Rgb::new(v)),
            3 => {
                let (r, g, b) = ((v >> 8) & 0xF, (v >> 4) & 0xF, v & 0xF);
                Some(Rgb::rgb(
                    (r * 0x11) as u8,
                    (g * 0x11) as u8,
                    (b * 0x11) as u8,
                ))
            }
            _ => None,
        }
    }

    pub fn to_rgba8(self) -> (u8, u8, u8, u8) {
        (self.r(), self.g(), self.b(), 255)
    }

    /// 0..1 的 RGBA 分量。
    pub fn to_rgba(self) -> [f32; 4] {
        [
            self.r() as f32 / 255.0,
            self.g() as f32 / 255.0,
            self.b() as f32 / 255.0,
            1.0,
        ]
    }

    /// WCAG 相对亮度。
    pub fn luminance(self) -> f32 {
        let lin = |c: u8| {
            let c = c as f32 / 255.0;
            if c <= 0.03928 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(self.r()) + 0.7152 * lin(self.g()) + 0.0722 * lin(self.b())
    }

    pub fn is_dark(self) -> bool {
        self.luminance() < 0.5
    }

    /// 在该颜色上可读的前景色。
    pub fn contrast(self) -> Rgb {
        if self.is_dark() {
            Rgb::WHITE
        } else {
            Rgb::BLACK
        }
    }

    /// WCAG 对比度（1:1 – 21:1）。
    pub fn contrast_ratio(self, o: Rgb) -> f32 {
        let (a, b) = (self.luminance(), o.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// 近似 CMYK（各分量 0–100）：由 sRGB 分量直接换算，没有做色彩管理，
    /// 只能作为规范文档里的参考值，印刷前需要打样。
    pub fn to_cmyk(self) -> [u8; 4] {
        let [r, g, b, _] = self.to_rgba();
        let k = 1.0 - r.max(g).max(b);
        if k >= 1.0 {
            return [0, 0, 0, 100];
        }
        let of = |c: f32| ((1.0 - c - k) / (1.0 - k) * 100.0).round() as u8;
        [of(r), of(g), of(b), (k * 100.0).round() as u8]
    }

    pub fn mix(self, o: Rgb, t: f32) -> Rgb {
        let lerp = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Rgb::rgb(
            lerp(self.r(), o.r()),
            lerp(self.g(), o.g()),
            lerp(self.b(), o.b()),
        )
    }

    /// 常见颜色名（小写），供 Agent 与用户输入使用。
    pub fn named(name: &str) -> Option<Rgb> {
        let v = match name {
            "white" => 0xFF_FF_FF,
            "black" => 0x00_00_00,
            "red" => 0xE0_31_31,
            "blue" => 0x1F_6F_EB,
            "green" => 0x1E_9E_6A,
            "yellow" => 0xF2_BD_1B,
            "orange" => 0xE4_5A_2B,
            "purple" => 0x8E_44_AD,
            "pink" | "magenta" => 0xE8_3E_8C,
            "gray" | "grey" => 0x6C_75_7D,
            "navy" | "deepblue" => 0x1E_2A_3A,
            "teal" | "cyan" => 0x17_A_2_B8,
            "gold" => 0xD4_A0_17,
            "brown" => 0x8B_5A_2B,
            "coral" | "salmon" => 0xF4_7C_6A,
            "lime" => 0x7C_B5_18,
            "indigo" => 0x3F_51_B5,
            "violet" => 0x7E_57_C2,
            "silver" => 0xC0_C0_C0,
            "maroon" => 0x80_00_00,
            "olive" => 0x70_80_00,
            "sky" | "skyblue" => 0x5E_B8_E8,
            "mint" => 0x98_D7_C2,
            "cream" => 0xF5_E6_C8,
            "beige" => 0xE8_DCB8,
            _ => return None,
        };
        Some(Rgb(v))
    }

    /// 默认调色板：饱和度适中的设计用色，适合 logo 填色。
    pub fn palette() -> &'static [Rgb] {
        &PALETTE
    }
}

/// 默认调色板（最后一个为白色）。
const PALETTE: [Rgb; 10] = [
            Rgb::new(0x1F_6F_EB),
            Rgb::new(0xE4_5A_2B),
            Rgb::new(0x1E_9E_6A),
            Rgb::new(0xF2_BD_1B),
            Rgb::new(0x8E_44_AD),
            Rgb::new(0xE8_3E_8C),
            Rgb::new(0x17_A_2_B8),
            Rgb::new(0x2E_34_40),
            Rgb::new(0x6C_75_7D),
            Rgb::new(0xFF_FF_FF),
];

impl std::fmt::Display for Rgb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_hex())
    }
}
