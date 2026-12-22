//! Lengths relative to a node's font: `em`, `ch`, `ex` and `font-size-adjust`.

use std::sync::{Arc, OnceLock};

use super::{ComputedStyle, Dimension, FontStyle};

/// The face whose metrics are asked for.
#[derive(Debug, Clone, Copy)]
pub struct FontMetricsQuery<'a> {
    pub font_family: &'a str,
    pub font_weight: u16,
    pub font_style: FontStyle,
}

/// Metrics of a face as shares of the font size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FontMetrics {
    /// Advance of the digit zero, the `ch` unit.
    pub zero_advance: f32,
    /// Height of a lowercase x, the `ex` unit.
    pub x_height: f32,
}

impl Default for FontMetrics {
    /// The values CSS assumes for a font that does not report its own.
    fn default() -> Self {
        Self {
            zero_advance: 0.5,
            x_height: 0.5,
        }
    }
}

static FONT_METRICS_SOURCE: OnceLock<fn(&FontMetricsQuery<'_>) -> FontMetrics> = OnceLock::new();

/// Install where style resolution reads font metrics; the first source stays.
/// It answers for the fonts and aliases active on the calling thread. Without
/// one, [`FontMetrics::default`] applies.
pub fn set_font_metrics_source(source: fn(&FontMetricsQuery<'_>) -> FontMetrics) {
    let _ = FONT_METRICS_SOURCE.set(source);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontLengthUnit {
    Em,
    Ch,
    Ex,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FontLength {
    pub value: f32,
    pub unit: FontLengthUnit,
}

impl FontLength {
    pub(super) fn parse(value: &str) -> Option<Self> {
        let value = value.trim();
        let (number, unit) = [
            ("em", FontLengthUnit::Em),
            ("ch", FontLengthUnit::Ch),
            ("ex", FontLengthUnit::Ex),
        ]
        .into_iter()
        .find_map(|(suffix, unit)| Some((value.strip_suffix(suffix)?, unit)))?;
        let value = number
            .parse::<f32>()
            .ok()
            .filter(|value| value.is_finite())?;
        Some(Self { value, unit })
    }
}

/// The properties that accept a [`FontLength`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FontLengthSlot {
    Width,
    Height,
    MinWidth,
    MaxWidth,
    MinHeight,
    MaxHeight,
    LetterSpacing,
}

impl FontLengthSlot {
    const ALL: [Self; 7] = [
        Self::Width,
        Self::Height,
        Self::MinWidth,
        Self::MaxWidth,
        Self::MinHeight,
        Self::MaxHeight,
        Self::LetterSpacing,
    ];

    fn store(self, style: &mut ComputedStyle, px: f32) {
        let field = match self {
            Self::Width => &mut style.width,
            Self::Height => &mut style.height,
            Self::MinWidth => &mut style.min_width,
            Self::MaxWidth => &mut style.max_width,
            Self::MinHeight => &mut style.min_height,
            Self::MaxHeight => &mut style.max_height,
            Self::LetterSpacing => {
                style.letter_spacing = px;
                return;
            }
        };
        *field = Dimension::Px(px);
    }
}

/// The font-relative lengths of one node, by property.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FontLengths([Option<FontLength>; FontLengthSlot::ALL.len()]);

impl ComputedStyle {
    pub(super) fn set_font_length(&mut self, slot: FontLengthSlot, length: Option<FontLength>) {
        if self.font_lengths.is_none() && length.is_none() {
            return;
        }
        let lengths = Arc::make_mut(self.font_lengths.get_or_insert_default());
        lengths.0[slot as usize] = length;
        if lengths.0.iter().all(Option::is_none) {
            self.font_lengths = None;
        }
        self.resolve_font_lengths();
    }

    pub(super) fn resolve_font_metric_lengths(&mut self) {
        let lengths = self.font_lengths.clone();
        let needs_metrics = self.font_size_adjust.is_some()
            || lengths
                .iter()
                .flat_map(|lengths| lengths.0)
                .flatten()
                .any(|length| length.unit != FontLengthUnit::Em);
        let metrics = match FONT_METRICS_SOURCE.get() {
            Some(source) if needs_metrics => source(&FontMetricsQuery {
                font_family: &self.font_family,
                font_weight: self.font_weight,
                font_style: self.font_style,
            }),
            _ => FontMetrics::default(),
        };
        if let Some(adjust) = self.font_size_adjust {
            self.font_size_ratio = adjust / metrics.x_height;
        }
        let Some(lengths) = lengths else {
            return;
        };
        for (slot, length) in FontLengthSlot::ALL.into_iter().zip(lengths.0) {
            let Some(FontLength { value, unit }) = length else {
                continue;
            };
            let mut px = value
                * match unit {
                    FontLengthUnit::Em => self.font_size,
                    FontLengthUnit::Ch => metrics.zero_advance * self.used_font_size(),
                    FontLengthUnit::Ex => metrics.x_height * self.used_font_size(),
                };
            // Layout snaps boxes to whole pixels. Rounding a text measure up
            // keeps the characters it was authored for on the line.
            if unit == FontLengthUnit::Ch
                && matches!(
                    slot,
                    FontLengthSlot::Width | FontLengthSlot::MinWidth | FontLengthSlot::MaxWidth
                )
            {
                px = (px - 0.01).ceil();
            }
            slot.store(self, px);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_lengths_parse_only_their_own_units() {
        let parse = |value| FontLength::parse(value).map(|length| (length.value, length.unit));
        assert_eq!(parse("60ch"), Some((60.0, FontLengthUnit::Ch)));
        assert_eq!(parse(" 1.5ex "), Some((1.5, FontLengthUnit::Ex)));
        assert_eq!(parse("-0.02em"), Some((-0.02, FontLengthUnit::Em)));
        for other in [
            "2rem",
            "12px",
            "12",
            "50%",
            "ch",
            "infem",
            "auto",
            "fit-content",
        ] {
            assert_eq!(parse(other), None, "{other}");
        }
    }

    #[test]
    fn a_later_plain_length_replaces_a_font_relative_one() {
        let mut style = ComputedStyle {
            font_size: 20.0,
            ..Default::default()
        };
        let ch = FontLength::parse("10ch");
        style.set_font_length(FontLengthSlot::MaxWidth, ch);
        assert_eq!(style.max_width, Dimension::Px(100.0));
        style.font_size = 30.0;
        style.resolve_font_lengths();
        assert_eq!(style.max_width, Dimension::Px(150.0));

        style.set_font_length(FontLengthSlot::MaxWidth, None);
        assert_eq!(style.font_lengths, None);
        style.max_width = Dimension::Px(40.0);
        style.resolve_font_lengths();
        assert_eq!(style.max_width, Dimension::Px(40.0));
    }

    #[test]
    fn an_adjusted_font_keeps_the_line_spacing_of_its_authored_size() {
        let mut style = ComputedStyle {
            font_size: 20.0,
            line_height: 1.5,
            font_size_adjust: Some(0.6),
            ..Default::default()
        };
        style.resolve_font_lengths();
        assert!((style.used_font_size() - 24.0).abs() < 0.001);
        assert!((style.used_font_size() * style.used_line_height() - 30.0).abs() < 0.001);
    }
}
