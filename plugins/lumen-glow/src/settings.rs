use craft_plugin::math::srgb_to_linear;
use craft_plugin::{Cx, FromParam, Transfer, WorkingSpace};

use crate::knee::Knee;
use crate::profile::Profile;

const MAX_STRETCH_OCTAVES: f32 = 5.0;
const MAX_ABERRATION_OCTAVES: f32 = 1.0;
const MAX_PADDING: f32 = 4096.0;

craft_plugin::options! {
    pub enum Blend {
        Add = ("add", "Add"),
        Screen = ("screen", "Screen"),
    }
}

craft_plugin::options! {
    pub enum View {
        Final = ("final", "Final"),
        GlowOnly = ("glow-only", "Glow Only"),
        GlowSource = ("glow-source", "Glow Source"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tint {
    pub inner: [f32; 3],
    pub outer: [f32; 3],
    pub mix: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dither {
    pub seed: u32,
    pub origin: [i64; 2],
}

#[derive(Clone, Copy)]
pub struct Settings {
    pub profile: Profile,
    pub scale: f32,
    pub gain: f32,
    pub knee: Knee,
    pub stretch: [f32; 2],
    pub aberration: f32,
    pub tint: Option<Tint>,
    pub blend: Blend,
    pub view: View,
    pub source_opacity: f32,
    pub glow_opacity: f32,
    pub gamma: bool,
    pub dither: Option<Dither>,
}

impl Settings {
    pub fn from_cx(cx: &Cx) -> Settings {
        let unit = |id: &str| (cx.f(id) / 100.0) as f32;
        let gamma = cx.bool("Output/gamma");
        let decode = |v: f32| if gamma { srgb_to_linear(v) } else { v };
        let tint_space = if gamma { WorkingSpace { transfer: Transfer::Linear, ..cx.space } } else { cx.space };
        let colour = |id: &str| {
            let [r, g, b, _] = tint_space.of_srgb(cx.color(id));
            [r, g, b]
        };
        let threshold = decode(cx.f("Glow/threshold") as f32);
        Settings {
            profile: Profile { radius: cx.f("Glow/radius").max(0.0) as f32, falloff: unit("Glow/falloff") },
            scale: cx.scale.max(1e-3) as f32,
            gain: (cx.f("Glow/exposure") as f32).exp2(),
            knee: Knee::new(threshold, unit("Glow/smoothness")),
            stretch: stretch(cx.f("Glow/aspect") as f32),
            aberration: unit("Aberration/amount").clamp(0.0, 1.0) * MAX_ABERRATION_OCTAVES,
            tint: cx.bool("Colour/tint").then(|| Tint {
                inner: colour("Colour/inner"),
                outer: colour("Colour/outer"),
                mix: unit("Colour/mix").clamp(0.0, 1.0),
            }),
            blend: Blend::from_param(cx, "Output/blend"),
            view: View::from_param(cx, "Output/view"),
            source_opacity: unit("Output/source_opacity").clamp(0.0, 1.0),
            glow_opacity: unit("Output/glow_opacity").clamp(0.0, 1.0),
            gamma,
            dither: (cx.bool("Output/dither") && !cx.float)
                .then(|| Dither { seed: (cx.instance ^ (cx.instance >> 32)) as u32, origin: [cx.offset[0].round() as i64, cx.offset[1].round() as i64] }),
        }
    }

    pub fn channel_radius_scale(&self) -> [f32; 3] {
        [self.aberration.exp2(), 1.0, (-self.aberration).exp2()]
    }

    pub fn padding(&self) -> u32 {
        let widest = self.channel_radius_scale()[0];
        (Profile::tail_extent(self.profile.radius * widest) * self.scale).ceil().clamp(0.0, MAX_PADDING) as u32
    }
}

fn stretch(aspect: f32) -> [f32; 2] {
    let squeeze = (-aspect.abs().min(1.0) * MAX_STRETCH_OCTAVES).exp2();
    if aspect >= 0.0 { [1.0, squeeze] } else { [squeeze, 1.0] }
}

#[cfg(test)]
pub mod tests {
    use std::collections::BTreeMap;

    use craft_plugin::{ParamKind, RasterCx, Value};

    use super::*;

    pub fn settings_with(overrides: &[(&str, Value)]) -> Settings {
        Settings::from_cx(&cx_with(overrides, 1.0))
    }

    pub fn cx_with(overrides: &[(&str, Value)], scale: f64) -> Cx {
        cx_in(WorkingSpace::default(), overrides, scale)
    }

    fn cx_in(space: WorkingSpace, overrides: &[(&str, Value)], scale: f64) -> Cx {
        let mut params: BTreeMap<String, Value> = crate::spec::spec()
            .params
            .into_iter()
            .filter_map(|p| {
                let value = match p.kind {
                    ParamKind::Slider { default, .. } | ParamKind::Percent { default, .. } => Value::Number(default),
                    ParamKind::Checkbox { default } => Value::Bool(default),
                    ParamKind::Choice { default, .. } => Value::Text(default),
                    ParamKind::Color { default } => Value::List(default.to_vec()),
                    _ => return None,
                };
                Some((p.id, value))
            })
            .collect();
        for (id, value) in overrides {
            assert!(params.contains_key(*id), "no parameter {id}");
            params.insert(id.to_string(), value.clone());
        }
        Cx::new(RasterCx { params, scale, space, ..Default::default() })
    }

    #[test]
    fn a_tint_is_converted_into_a_linear_working_space_and_gamma_correct_decodes_it_once() {
        let inner = |linear: bool, gamma: bool| {
            let overrides = [("Colour/tint", Value::Bool(true)), ("Output/gamma", Value::Bool(gamma))];
            Settings::from_cx(&cx_in(WorkingSpace::from(linear), &overrides, 1.0)).tint.expect("the tint is on").inner
        };
        let (encoded, converted) = (inner(false, false), inner(true, false));
        assert_eq!(encoded[0], converted[0], "full red is the same in both");
        assert!(converted[1] < encoded[1] && converted[2] < encoded[2], "the sRGB tint {encoded:?} is darker as linear light: {converted:?}");
        assert_eq!(inner(true, true), converted, "Gamma Correct does not decode an already linear tint again");
        assert_eq!(inner(false, true), converted, "and decodes an sRGB tint once");
    }

    #[test]
    fn padding_grows_with_radius_and_is_capped() {
        let pad = |r: f64| settings_with(&[("Glow/radius", Value::Number(r))]).padding();
        assert_eq!([pad(10.0), pad(120.0), pad(400.0), pad(2000.0)], [14, 168, 560, 2800]);
        let wide = settings_with(&[("Glow/radius", Value::Number(3000.0)), ("Aberration/amount", Value::Number(100.0))]);
        assert_eq!(wide.padding(), 4096);
    }

    #[test]
    fn aspect_squeezes_the_minor_axis() {
        assert_eq!([stretch(0.0), stretch(0.2), stretch(-1.0)], [[1.0, 1.0], [1.0, 0.5], [1.0 / 32.0, 1.0]]);
    }
}
