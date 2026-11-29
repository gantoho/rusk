//! Colour tokens.
//!
//! Colours are stored as normalised `f32` channels so a theme keeps the exact
//! values the renderer consumes (no 8-bit quantisation step). Theme files spell
//! them as `#RRGGBB` or `#RRGGBBAA`.

use serde::de::{self, Deserializer, Visitor};
use serde::{Deserialize, Serialize, Serializer};
use std::fmt;

/// A colour with linear-normalised channels in `0.0..=1.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    /// An opaque colour.
    pub const fn rgb(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b, a: 1.0 }
    }

    /// A colour with an explicit alpha channel.
    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    /// Parse `#RRGGBB` or `#RRGGBBAA` (the leading `#` is optional).
    pub fn from_hex(text: &str) -> Result<Self, String> {
        let digits = text.strip_prefix('#').unwrap_or(text);
        if digits.len() != 6 && digits.len() != 8 {
            return Err(format!(
                "invalid color `{text}`: expected #RRGGBB or #RRGGBBAA"
            ));
        }
        if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(format!(
                "invalid color `{text}`: expected hexadecimal digits"
            ));
        }

        let channel = |index: usize| -> f32 {
            let byte = u8::from_str_radix(&digits[index..index + 2], 16)
                .expect("checked hex digits above");
            f32::from(byte) / 255.0
        };

        let alpha = if digits.len() == 8 { channel(6) } else { 1.0 };
        Ok(Self {
            r: channel(0),
            g: channel(2),
            b: channel(4),
            a: alpha,
        })
    }

    /// The colour as `#rrggbb` (or `#rrggbbaa` when not fully opaque).
    pub fn to_hex(self) -> String {
        let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        if self.a >= 1.0 {
            format!(
                "#{:02x}{:02x}{:02x}",
                channel(self.r),
                channel(self.g),
                channel(self.b)
            )
        } else {
            format!(
                "#{:02x}{:02x}{:02x}{:02x}",
                channel(self.r),
                channel(self.g),
                channel(self.b),
                channel(self.a)
            )
        }
    }

    /// Mix the colour toward white by `amount` (`0.0..=1.0`).
    pub fn lighten(self, amount: f32) -> Self {
        let amount = amount.clamp(0.0, 1.0);
        Self {
            r: self.r + (1.0 - self.r) * amount,
            g: self.g + (1.0 - self.g) * amount,
            b: self.b + (1.0 - self.b) * amount,
            a: self.a,
        }
    }

    /// Mix the colour toward black by `amount` (`0.0..=1.0`).
    pub fn darken(self, amount: f32) -> Self {
        let amount = amount.clamp(0.0, 1.0);
        Self {
            r: self.r * (1.0 - amount),
            g: self.g * (1.0 - amount),
            b: self.b * (1.0 - amount),
            a: self.a,
        }
    }
}

impl Serialize for Color {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct HexVisitor;

        impl Visitor<'_> for HexVisitor {
            type Value = Color;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a hex colour like #RRGGBB or #RRGGBBAA")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                Color::from_hex(value).map_err(E::custom)
            }
        }

        deserializer.deserialize_str(HexVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::Color;

    #[test]
    fn parses_opaque_hex_case_insensitively() {
        let color = Color::from_hex("#0E1013").expect("valid");
        assert!((color.r - 14.0 / 255.0).abs() < f32::EPSILON);
        assert!((color.g - 16.0 / 255.0).abs() < f32::EPSILON);
        assert!((color.b - 19.0 / 255.0).abs() < f32::EPSILON);
        assert_eq!(color.a, 1.0);

        assert_eq!(Color::from_hex("0e1013"), Ok(color));
        assert_eq!(Color::from_hex("#0e1013ff"), Ok(color));
    }

    #[test]
    fn parses_alpha() {
        let color = Color::from_hex("#7aa2f724").expect("valid");
        assert!((color.a - 36.0 / 255.0).abs() < f32::EPSILON);
    }

    #[test]
    fn rejects_malformed_hex() {
        assert!(Color::from_hex("").is_err());
        assert!(Color::from_hex("#12345").is_err());
        assert!(Color::from_hex("#gggggg").is_err());
        assert!(Color::from_hex("red").is_err());
    }

    #[test]
    fn hex_round_trip() {
        let color = Color::from_hex("#7aa2f7bf").expect("valid");
        assert_eq!(color.to_hex(), "#7aa2f7bf");

        let opaque = Color::from_hex("#121419").expect("valid");
        assert_eq!(opaque.to_hex(), "#121419");
    }

    #[test]
    fn lighten_and_darken_blend_channels() {
        let base = Color::rgb(0.2, 0.4, 0.6);
        let lighter = base.lighten(0.5);
        assert!((lighter.r - 0.6).abs() < f32::EPSILON);
        assert!((lighter.g - 0.7).abs() < f32::EPSILON);
        assert!((lighter.b - 0.8).abs() < f32::EPSILON);

        let darker = base.darken(0.5);
        assert!((darker.r - 0.1).abs() < f32::EPSILON);
        assert!((darker.g - 0.2).abs() < f32::EPSILON);
        assert!((darker.b - 0.3).abs() < f32::EPSILON);
        assert_eq!(lighter.to_hex(), "#99b3cc");
    }
}
