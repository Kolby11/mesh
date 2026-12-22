//! CSS Color 4 color interpolation methods (04 §12.5).

use super::{Color, GradientStop};

/// Segments a lowered gradient interval is split into. A hue sweep needs more
/// so that sRGB mixing between two samples stays invisible.
const MIN_GRADIENT_SEGMENTS: u32 = 16;
const GRADIENT_DEGREES_PER_SEGMENT: f32 = 10.0;

/// A `<color-interpolation-method>`: the space colors mix in.
///
/// Every variant except `Auto` mixes premultiplied, as CSS specifies, so a
/// fully transparent end contributes no color. Results are sRGB bytes; a mix
/// outside sRGB is mapped into it by reducing its OKLCH chroma.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ColorInterpolation {
    /// Unpremultiplied sRGB, what MESH mixes in when no method is authored.
    #[default]
    Auto,
    Srgb,
    Oklab,
    Oklch(HueInterpolation),
}

/// Which way around the hue circle an OKLCH mix travels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum HueInterpolation {
    #[default]
    Shorter,
    Longer,
    Increasing,
    Decreasing,
}

impl HueInterpolation {
    /// The signed arc in degrees from `from` to `to`, both in `[0, 360)`.
    fn arc(self, from: f32, to: f32) -> f32 {
        let delta = to - from;
        match self {
            Self::Shorter if delta > 180.0 => delta - 360.0,
            Self::Shorter if delta < -180.0 => delta + 360.0,
            Self::Longer if delta > 0.0 && delta < 180.0 => delta - 360.0,
            Self::Longer if delta > -180.0 && delta <= 0.0 => delta + 360.0,
            Self::Increasing if delta < 0.0 => delta + 360.0,
            Self::Decreasing if delta > 0.0 => delta - 360.0,
            _ => delta,
        }
    }
}

impl ColorInterpolation {
    /// Parse `auto` or `in <space> [<direction> hue]`.
    pub fn from_css(value: &str) -> Option<Self> {
        let tokens = value.split_whitespace().collect::<Vec<_>>();
        match tokens.as_slice() {
            ["auto"] => Some(Self::Auto),
            ["in", "srgb"] => Some(Self::Srgb),
            ["in", "oklab"] => Some(Self::Oklab),
            ["in", "oklch"] => Some(Self::Oklch(HueInterpolation::Shorter)),
            ["in", "oklch", direction, "hue"] => Some(Self::Oklch(match *direction {
                "shorter" => HueInterpolation::Shorter,
                "longer" => HueInterpolation::Longer,
                "increasing" => HueInterpolation::Increasing,
                "decreasing" => HueInterpolation::Decreasing,
                _ => return None,
            })),
            _ => None,
        }
    }

    /// The color `progress` of the way from `from` to `to`. An overshooting
    /// easing passes values outside `[0, 1]`, which extrapolate. Progress 0
    /// and 1 return the ends unchanged.
    pub fn mix(self, from: Color, to: Color, progress: f32) -> Color {
        if progress == 0.0 || from == to && !self.sweeps_equal_hues() {
            return from;
        }
        if progress == 1.0 {
            return to;
        }
        if self == Self::Auto {
            let channel = |from: u8, to: u8| byte(lerp(f32::from(from), f32::from(to), progress));
            return Color {
                r: channel(from.r, to.r),
                g: channel(from.g, to.g),
                b: channel(from.b, to.b),
                a: channel(from.a, to.a),
            };
        }
        Mix::new(self, from, to).at(progress)
    }

    /// `longer hue` runs a full turn between two equal colors.
    fn sweeps_equal_hues(self) -> bool {
        self == Self::Oklch(HueInterpolation::Longer)
    }

    /// Stops that look like `stops` mixed by this method once a painter mixes
    /// them linearly in unpremultiplied sRGB.
    pub(super) fn lower_stops(self, stops: &[GradientStop]) -> Vec<GradientStop> {
        let mut lowered: Vec<GradientStop> = Vec::new();
        let mut push = |stop: GradientStop| {
            if lowered.last() != Some(&stop) {
                lowered.push(stop);
            }
        };
        for pair in stops.windows(2) {
            let (from, to) = (pair[0], pair[1]);
            if to.position <= from.position {
                push(from);
                push(to);
                continue;
            }
            let mix = Mix::new(self, from.color, to.color);
            let segments = ((mix.hue_arc.abs() / GRADIENT_DEGREES_PER_SEGMENT).ceil() as u32)
                .max(MIN_GRADIENT_SEGMENTS);
            for segment in 0..=segments {
                let progress = segment as f32 / segments as f32;
                let mut color = mix.at(progress);
                // An opaque end is exact. A transparent one keeps its
                // neighbour's color, or unpremultiplied mixing would darken
                // toward the end's own channels.
                if segment == 0 && from.color.a != 0 {
                    color = from.color;
                } else if segment == segments && to.color.a != 0 {
                    color = to.color;
                }
                push(GradientStop {
                    color,
                    position: lerp(from.position, to.position, progress),
                });
            }
        }
        lowered
    }
}

/// One prepared pair of colors in the interpolation space.
struct Mix {
    space: ColorInterpolation,
    /// Space coordinates and alpha. The third coordinate is a hue in degrees
    /// for OKLCH, which is never premultiplied.
    from: ([f32; 3], f32),
    to: ([f32; 3], f32),
    hue_arc: f32,
}

impl Mix {
    fn new(space: ColorInterpolation, from: Color, to: Color) -> Self {
        let coordinates = |color: Color| match space {
            ColorInterpolation::Auto | ColorInterpolation::Srgb => srgb(color),
            ColorInterpolation::Oklab => linear_to_oklab(srgb(color).map(to_linear)),
            ColorInterpolation::Oklch(_) => {
                let [l, a, b] = linear_to_oklab(srgb(color).map(to_linear));
                [l, a.hypot(b), b.atan2(a).to_degrees().rem_euclid(360.0)]
            }
        };
        let (mut start, mut end) = (coordinates(from), coordinates(to));
        let mut hue_arc = 0.0;
        if let ColorInterpolation::Oklch(hue) = space {
            // A gray has no hue of its own: it takes the other end's, so the
            // mix gains color without passing through unrelated hues, even
            // for `longer hue`.
            match (is_gray(from), is_gray(to)) {
                (true, true) => (start[1], start[2], end[1], end[2]) = (0.0, 0.0, 0.0, 0.0),
                (true, false) => (start[1], start[2]) = (0.0, end[2]),
                (false, true) => (end[1], end[2]) = (0.0, start[2]),
                (false, false) => {}
            }
            if !is_gray(from) && !is_gray(to) {
                hue_arc = hue.arc(start[2], end[2]);
            }
        }
        Self {
            space,
            from: (start, f32::from(from.a) / 255.0),
            to: (end, f32::from(to.a) / 255.0),
            hue_arc,
        }
    }

    fn at(&self, progress: f32) -> Color {
        let (from, from_alpha) = self.from;
        let (to, to_alpha) = self.to;
        let alpha = lerp(from_alpha, to_alpha, progress).clamp(0.0, 1.0);
        // The weights stay finite where the mix is fully transparent, so its
        // color is the limit of the colors next to it.
        let (from_weight, to_weight) = {
            let from_weight = from_alpha * (1.0 - progress);
            let to_weight = to_alpha * progress;
            let total = from_weight + to_weight;
            if total.abs() > f32::EPSILON {
                (from_weight / total, to_weight / total)
            } else if from_alpha == 0.0 && to_alpha > 0.0 {
                (0.0, 1.0)
            } else if to_alpha == 0.0 && from_alpha > 0.0 {
                (1.0, 0.0)
            } else {
                (1.0 - progress, progress)
            }
        };
        let weighted = |index: usize| from[index] * from_weight + to[index] * to_weight;
        let rgb = match self.space {
            ColorInterpolation::Auto | ColorInterpolation::Srgb => {
                [weighted(0), weighted(1), weighted(2)]
            }
            ColorInterpolation::Oklab => {
                let (l, a, b) = (weighted(0), weighted(1), weighted(2));
                oklch_to_srgb(l, a.hypot(b), b.atan2(a))
            }
            ColorInterpolation::Oklch(_) => oklch_to_srgb(
                weighted(0),
                weighted(1).max(0.0),
                (from[2] + self.hue_arc * progress).to_radians(),
            ),
        };
        let [r, g, b] = rgb.map(|channel| byte(channel * 255.0));
        Color {
            r,
            g,
            b,
            a: byte(alpha * 255.0),
        }
    }
}

fn lerp(from: f32, to: f32, progress: f32) -> f32 {
    from + (to - from) * progress
}

fn byte(value: f32) -> u8 {
    value.round().clamp(0.0, 255.0) as u8
}

fn is_gray(color: Color) -> bool {
    color.r == color.g && color.g == color.b
}

fn srgb(color: Color) -> [f32; 3] {
    [color.r, color.g, color.b].map(|channel| f32::from(channel) / 255.0)
}

fn to_linear(channel: f32) -> f32 {
    if channel <= 0.040_45 {
        channel / 12.92
    } else {
        ((channel + 0.055) / 1.055).powf(2.4)
    }
}

fn to_encoded(channel: f32) -> f32 {
    if channel <= 0.003_130_8 {
        channel * 12.92
    } else {
        1.055 * channel.powf(1.0 / 2.4) - 0.055
    }
}

fn linear_to_oklab([r, g, b]: [f32; 3]) -> [f32; 3] {
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

fn oklab_to_linear([l, a, b]: [f32; 3]) -> [f32; 3] {
    let long = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let medium = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let short = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    [
        4.076_741_7 * long - 3.307_711_6 * medium + 0.230_969_94 * short,
        -1.268_438 * long + 2.609_757_4 * medium - 0.341_319_4 * short,
        -0.004_196_086_3 * long - 0.703_418_6 * medium + 1.707_614_7 * short,
    ]
}

const PRECISION: f32 = 0.0001;

fn in_gamut(linear: [f32; 3]) -> bool {
    linear
        .iter()
        .all(|channel| (-PRECISION..=1.0 + PRECISION).contains(channel))
}

/// Encoded sRGB in `[0, 1]`, gamut-mapped as CSS Color 4 §13.2 does it:
/// lightness and hue hold while chroma drops until clipping the rest is not
/// noticeable. `hue` is in radians.
fn oklch_to_srgb(lightness: f32, chroma: f32, hue: f32) -> [f32; 3] {
    const NOTICEABLE: f32 = 0.02;
    if lightness >= 1.0 {
        return [1.0; 3];
    }
    if lightness <= 0.0 {
        return [0.0; 3];
    }
    let (sin, cos) = hue.sin_cos();
    let lab = |chroma: f32| [lightness, chroma * cos, chroma * sin];
    let clip = |rgb: [f32; 3]| rgb.map(|channel| channel.clamp(0.0, 1.0));
    let clip_error = |clipped: [f32; 3], lab: [f32; 3]| {
        let seen = linear_to_oklab(clipped);
        (0..3)
            .map(|i| (seen[i] - lab[i]).powi(2))
            .sum::<f32>()
            .sqrt()
    };

    let linear = oklab_to_linear(lab(chroma));
    let mut mapped = clip(linear);
    if !in_gamut(linear) && clip_error(mapped, lab(chroma)) >= NOTICEABLE {
        let (mut low, mut high) = (0.0, chroma);
        let mut low_in_gamut = true;
        while high - low > PRECISION {
            let middle = (low + high) / 2.0;
            let candidate = oklab_to_linear(lab(middle));
            if low_in_gamut && in_gamut(candidate) {
                low = middle;
                continue;
            }
            mapped = clip(candidate);
            let error = clip_error(mapped, lab(middle));
            if error >= NOTICEABLE {
                high = middle;
            } else if NOTICEABLE - error < PRECISION {
                break;
            } else {
                low_in_gamut = false;
                low = middle;
            }
        }
    }
    mapped.map(to_encoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Color = Color {
        r: 255,
        g: 0,
        b: 0,
        a: 255,
    };
    const BLUE: Color = Color {
        r: 0,
        g: 0,
        b: 255,
        a: 255,
    };
    const GRAY: Color = Color {
        r: 128,
        g: 128,
        b: 128,
        a: 255,
    };

    fn css(value: &str) -> Color {
        Color::from_css(value).unwrap_or_else(|| panic!("{value} parses"))
    }

    fn assert_close(actual: Color, expected: Color, context: &str) {
        let pairs = [
            (actual.r, expected.r),
            (actual.g, expected.g),
            (actual.b, expected.b),
            (actual.a, expected.a),
        ];
        assert!(
            pairs.iter().all(|&(a, b)| a.abs_diff(b) <= 3),
            "{context}: {actual:?} is not close to {expected:?}"
        );
    }

    fn hue(color: Color) -> f32 {
        let [_, a, b] = linear_to_oklab(srgb(color).map(to_linear));
        b.atan2(a).to_degrees().rem_euclid(360.0)
    }

    #[test]
    fn parses_css_interpolation_methods_and_rejects_the_rest() {
        for (value, method) in [
            ("auto", ColorInterpolation::Auto),
            ("in srgb", ColorInterpolation::Srgb),
            ("in oklab", ColorInterpolation::Oklab),
            (
                "in oklch",
                ColorInterpolation::Oklch(HueInterpolation::Shorter),
            ),
            (
                "in oklch longer hue",
                ColorInterpolation::Oklch(HueInterpolation::Longer),
            ),
        ] {
            assert_eq!(ColorInterpolation::from_css(value), Some(method), "{value}");
        }
        for value in [
            "",
            "oklch",
            "in hsl",
            "in oklab longer hue",
            "in oklch longer",
            "in oklch hue",
        ] {
            assert_eq!(ColorInterpolation::from_css(value), None, "{value}");
        }
    }

    #[test]
    fn mixes_match_css_color_mix() {
        // lightningcss reduces chroma even where CSS Color 4 accepts the
        // clipped color, so only mixes inside sRGB are comparable.
        let inside_srgb = |method: ColorInterpolation, from: Color, to: Color, progress: f32| {
            let mix = Mix::new(method, from, to);
            let (from_weight, to_weight) = {
                let (from, to) = (mix.from.1 * (1.0 - progress), mix.to.1 * progress);
                (from / (from + to), to / (from + to))
            };
            let at = |index: usize| mix.from.0[index] * from_weight + mix.to.0[index] * to_weight;
            match method {
                ColorInterpolation::Auto | ColorInterpolation::Srgb => true,
                ColorInterpolation::Oklab => in_gamut(oklab_to_linear([at(0), at(1), at(2)])),
                ColorInterpolation::Oklch(_) => {
                    let (sin, cos) = (mix.from.0[2] + mix.hue_arc * progress)
                        .to_radians()
                        .sin_cos();
                    in_gamut(oklab_to_linear([at(0), at(1) * cos, at(1) * sin]))
                }
            }
        };
        let mut compared = 0;
        let colors = [
            "#ff0000",
            "#0000ff",
            "#00ff00",
            "#7a5af8",
            "#f6b73c",
            "#808080",
            "#ffffff",
            "#ff000080",
        ];
        let methods = [
            "in srgb",
            "in oklab",
            "in oklch",
            "in oklch longer hue",
            "in oklch increasing hue",
            "in oklch decreasing hue",
        ];
        for method in methods {
            let mix = ColorInterpolation::from_css(method).unwrap();
            for from in colors {
                for to in colors.into_iter().filter(|to| *to != from) {
                    // `longer hue` between equal hues is a full turn in CSS;
                    // lightningcss does not turn.
                    if Mix::new(mix, css(from), css(to)).hue_arc == 360.0 {
                        continue;
                    }
                    for percent in [25, 50, 80] {
                        if !inside_srgb(mix, css(from), css(to), percent as f32 / 100.0) {
                            continue;
                        }
                        compared += 1;
                        let expression =
                            format!("color-mix({method}, {from} {}%, {to})", 100 - percent);
                        assert_close(
                            mix.mix(css(from), css(to), percent as f32 / 100.0),
                            css(&expression),
                            &expression,
                        );
                    }
                }
            }
        }
        assert!(compared > 500, "only {compared} comparable mixes");
    }

    #[test]
    fn a_mix_outside_srgb_is_clipped_only_while_clipping_is_not_noticeable() {
        // `color-mix(in oklab, red 75%, white)` is linear (1.077, 0.147,
        // 0.100); clipping it moves it 0.015 in OKLab, under the 0.02 limit.
        let mixed = ColorInterpolation::Oklab.mix(RED, css("#ffffff"), 0.25);
        assert_eq!(
            mixed,
            Color {
                r: 255,
                g: 107,
                b: 89,
                a: 255
            }
        );
        // Green to blue by hue passes cyans sRGB cannot show at that chroma.
        let method = ColorInterpolation::Oklch(HueInterpolation::Shorter);
        let (green, blue) = (css("#00ff00"), BLUE);
        let mixed = method.mix(green, blue, 0.5);
        let mean = (hue(green) + hue(blue)) / 2.0;
        assert!(
            (hue(mixed) - mean).abs() < 4.0,
            "{mixed:?}: {} vs {mean}",
            hue(mixed)
        );
    }

    #[test]
    fn gray_and_transparent_ends_add_no_hue() {
        let mixed = ColorInterpolation::Oklch(HueInterpolation::Shorter).mix(GRAY, BLUE, 0.5);
        assert!((hue(mixed) - hue(BLUE)).abs() < 2.0, "{mixed:?}");
        for method in ["in srgb", "in oklab", "in oklch"] {
            let method = ColorInterpolation::from_css(method).unwrap();
            assert_close(
                method.mix(RED, Color::TRANSPARENT, 0.5),
                Color { a: 128, ..RED },
                "fading to transparent keeps the color",
            );
        }
    }

    #[test]
    fn endpoints_are_exact_and_overshoot_stays_in_gamut() {
        for method in [
            "auto",
            "in srgb",
            "in oklab",
            "in oklch",
            "in oklch longer hue",
        ] {
            let method = ColorInterpolation::from_css(method).unwrap();
            assert_eq!(method.mix(RED, BLUE, 0.0), RED);
            assert_eq!(method.mix(RED, BLUE, 1.0), BLUE);
            assert_eq!(method.mix(RED, BLUE, 1.2).a, 255);
            assert_eq!(method.mix(RED, Color::TRANSPARENT, 1.2).a, 0);
        }
    }

    #[test]
    fn lowered_gradients_keep_authored_stops_and_fade_without_darkening() {
        let stop = |color, position| GradientStop { color, position };
        let oklch = ColorInterpolation::Oklch(HueInterpolation::Shorter);
        let stops = oklch.lower_stops(&[
            stop(RED, 0.0),
            stop(BLUE, 0.5),
            stop(GRAY, 0.5),
            stop(Color::TRANSPARENT, 1.0),
        ]);
        assert_eq!(stops.first(), Some(&stop(RED, 0.0)));
        assert!(stops.contains(&stop(BLUE, 0.5)) && stops.contains(&stop(GRAY, 0.5)));
        assert_eq!(stops.last(), Some(&stop(Color { a: 0, ..GRAY }, 1.0)));
        assert!(
            stops
                .windows(2)
                .all(|pair| pair[0].position <= pair[1].position)
        );
        let longer = ColorInterpolation::Oklch(HueInterpolation::Longer);
        assert!(longer.lower_stops(&[stop(RED, 0.0), stop(RED, 1.0)]).len() > 30);
    }
}
