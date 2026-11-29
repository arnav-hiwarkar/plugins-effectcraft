use craft_plugin::Cx;

use crate::spec::{Blending, ColourFrom, Controls, Emission, EmitterType, Viewpoint};

pub type Vec3 = [f32; 3];

const QUANTUM: f32 = 1.0 / 256.0;
const DEFAULT_FRAME_RATE: f64 = 30.0;
const RAMP_STEPS: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub enum Emitter {
    Point,
    Box,
    Sphere,
    Masks(Vec<Vec<[f32; 2]>>),
    Alpha { cells: Vec<[f32; 2]>, size: f32 },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Footprint {
    #[default]
    None,
    Masks(Vec<Vec<[f64; 2]>>),
    Alpha {
        cells: Vec<[f64; 2]>,
        size: f64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Floor {
    pub height: f32,
    pub bounce: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sim {
    pub emitter: Emitter,
    pub position: Vec3,
    pub extent: Vec3,
    pub rate: f32,
    pub burst: bool,
    pub direction: Vec3,
    pub spread: f32,
    pub speed: f32,
    pub speed_random: f32,
    pub inherit: f32,
    pub seed: u32,
    pub pre_run_frames: u32,
    pub max_particles: u32,
    pub gravity: f32,
    pub wind: Vec3,
    pub drag: f32,
    pub turbulence: f32,
    pub turbulence_scale: f32,
    pub turbulence_evolution: f32,
    pub life: f32,
    pub life_random: f32,
    pub frame_rate: f32,
    pub floor: Option<Floor>,
}

craft_plugin::options! {
    pub enum Shape {
        Disc = ("soft-disc", "Soft Disc"),
        Streak = ("streak", "Streak"),
        Spark = ("spark", "Spark"),
    }
}

craft_plugin::options! {
    pub enum SizeCurve {
        Constant = ("constant", "Constant"),
        Shrink = ("shrink", "Shrink"),
        Grow = ("grow", "Grow"),
        Swell = ("swell", "Swell"),
        Drawn = ("drawn", "Drawn Curve"),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SizeOverLife {
    Constant,
    Shrink,
    Grow,
    Swell,
    Drawn(Vec<[f32; 1]>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Colours {
    Three([Vec3; 3]),
    Ramp(Vec<[f32; 4]>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub shape: Shape,
    pub size: f32,
    pub size_random: f32,
    pub size_over_life: SizeOverLife,
    pub streak: f32,
    pub colours: Colours,
    pub opacity: f32,
    pub fade_in: f32,
    pub fade_out: f32,
    pub additive: bool,
    pub camera: bool,
    pub shutter: f32,
    pub samples: u32,
    pub spin: f32,
    pub spin_random: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub sim: Sim,
    pub look: Look,
    pub frame: u32,
}

fn finite(value: f64) -> f32 {
    if value.is_finite() { value as f32 } else { 0.0 }
}

fn quantise(value: f32) -> f32 {
    (value / QUANTUM).round() * QUANTUM
}

fn ratio(value: f64) -> f32 {
    finite(value) / 100.0
}

fn to_layer(cx: &Cx, frame_px: [f64; 2]) -> [f32; 2] {
    let scale = cx.scale.max(1e-6);
    [0, 1].map(|axis| quantise(finite((frame_px[axis] - cx.offset[axis]) / scale)))
}

fn colour(c: [f32; 4]) -> Vec3 {
    [c[0], c[1], c[2]].map(|v| if v.is_finite() { v.max(0.0) } else { 0.0 })
}

pub fn direction(azimuth_deg: f32, elevation_deg: f32) -> Vec3 {
    let (a, e) = (azimuth_deg.to_radians(), elevation_deg.to_radians());
    [a.sin() * e.cos(), -a.cos() * e.cos(), -e.sin()]
}

fn size_over_life(curve: SizeCurve, drawn: &craft_plugin::Curve) -> SizeOverLife {
    match curve {
        SizeCurve::Constant => SizeOverLife::Constant,
        SizeCurve::Shrink => SizeOverLife::Shrink,
        SizeCurve::Grow => SizeOverLife::Grow,
        SizeCurve::Swell => SizeOverLife::Swell,
        SizeCurve::Drawn => SizeOverLife::Drawn((0..RAMP_STEPS).map(|i| [finite(drawn.at(i as f64 / (RAMP_STEPS - 1) as f64)).max(0.0)]).collect()),
    }
}

fn colours(cx: &Cx, c: &Controls) -> Colours {
    let gain = finite(c.intensity).max(0.0);
    match c.colour_from {
        ColourFrom::ThreeColours => {
            Colours::Three([c.colour_birth, c.colour_middle, c.colour_death].map(|rgba| colour(cx.space.of_srgb(rgba)).map(|v| v * gain)))
        }
        ColourFrom::Ramp => Colours::Ramp(
            (0..RAMP_STEPS)
                .map(|i| {
                    let rgba = cx.space.of_srgb(c.colour_ramp.sample(i as f64 / (RAMP_STEPS - 1) as f64));
                    let [r, g, b] = colour(rgba).map(|v| v * gain);
                    [r, g, b, if rgba[3].is_finite() { rgba[3].clamp(0.0, 1.0) } else { 0.0 }]
                })
                .collect(),
        ),
    }
}

impl Settings {
    pub fn read(cx: &Cx, footprint: Footprint) -> Settings {
        let c = Controls::read(cx);
        let now = cx.time.unwrap_or_default();
        let frame_rate = if now.frame_rate.is_finite() && now.frame_rate > 0.0 { now.frame_rate } else { DEFAULT_FRAME_RATE };
        let xy = to_layer(cx, [c.position[0], c.position[1]]);
        let emitter = match c.kind {
            EmitterType::Point => Emitter::Point,
            EmitterType::Box => Emitter::Box,
            EmitterType::Sphere => Emitter::Sphere,
            EmitterType::LayerMasks => match footprint {
                Footprint::Masks(masks) => Emitter::Masks(masks.into_iter().map(|points| points.into_iter().map(|p| to_layer(cx, p)).collect()).collect()),
                _ => Emitter::Masks(Vec::new()),
            },
            EmitterType::LayerAlpha => match footprint {
                Footprint::Alpha { cells, size } => {
                    Emitter::Alpha { cells: cells.into_iter().map(|p| to_layer(cx, p)).collect(), size: quantise(finite(size / cx.scale.max(1e-6))) }
                }
                _ => Emitter::Alpha { cells: Vec::new(), size: 0.0 },
            },
        };
        let pre_run = finite(c.pre_run).clamp(0.0, 10.0);
        let sim = Sim {
            emitter,
            position: [xy[0], xy[1], quantise(finite(c.position[2]))],
            extent: [c.size_x, c.size_y, c.size_z].map(|v| finite(v).abs()),
            rate: finite(c.rate).clamp(0.0, 200_000.0),
            burst: c.emission == Emission::Burst,
            direction: direction(finite(c.direction), finite(c.elevation)),
            spread: ratio(c.spread).clamp(0.0, 1.0),
            speed: finite(c.speed).max(0.0),
            speed_random: ratio(c.speed_random).clamp(0.0, 1.0),
            inherit: ratio(c.inherit),
            seed: finite(c.seed).max(0.0) as u32,
            pre_run_frames: (f64::from(pre_run) * frame_rate).round() as u32,
            max_particles: finite(c.max_particles).clamp(0.0, 500_000.0) as u32,
            gravity: finite(c.gravity),
            wind: [c.wind_x, c.wind_y, c.wind_z].map(finite),
            drag: finite(c.drag).max(0.0),
            turbulence: finite(c.turbulence).max(0.0),
            turbulence_scale: finite(c.turbulence_scale).max(1.0),
            turbulence_evolution: finite(c.turbulence_evolution).max(0.0),
            life: finite(c.life).max(0.01),
            life_random: ratio(c.life_random).clamp(0.0, 1.0),
            frame_rate: frame_rate as f32,
            floor: c.floor.then(|| Floor { height: to_layer(cx, c.floor_at)[1], bounce: ratio(c.bounce).clamp(0.0, 1.0) }),
        };
        let look = Look {
            shape: c.shape,
            size: finite(c.size).max(0.0),
            size_random: ratio(c.size_random).clamp(0.0, 1.0),
            size_over_life: size_over_life(c.size_over_life, &c.size_curve),
            streak: ratio(c.streak).max(0.0),
            colours: colours(cx, &c),
            opacity: ratio(c.opacity).clamp(0.0, 1.0),
            fade_in: ratio(c.fade_in).clamp(0.0, 1.0),
            fade_out: ratio(c.fade_out).clamp(0.0, 1.0),
            additive: c.blend == Blending::Add,
            camera: c.view == Viewpoint::CompCamera,
            shutter: if c.motion_blur { finite(c.shutter).clamp(0.0, 720.0) / 360.0 } else { 0.0 },
            samples: if c.motion_blur { finite(c.samples).clamp(1.0, 32.0) as u32 } else { 1 },
            spin: finite(c.spin).to_radians(),
            spin_random: ratio(c.spin_random).clamp(0.0, 1.0),
        };
        let frame = (now.time * frame_rate).round();
        let frame = if frame.is_finite() { frame.max(-1.0) } else { -1.0 };
        let sim_frame = frame + f64::from(sim.pre_run_frames);
        Settings { sim, look, frame: if sim_frame < 0.0 { u32::MAX } else { sim_frame.min(f64::from(u32::MAX - 1)) as u32 } }
    }
}

pub struct Hash(u64);

impl Hash {
    pub fn new() -> Hash {
        Hash(0xcbf2_9ce4_8422_2325)
    }

    pub fn u32(&mut self, value: u32) -> &mut Hash {
        for byte in value.to_le_bytes() {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
        self
    }

    pub fn f32(&mut self, value: f32) -> &mut Hash {
        self.u32(value.to_bits())
    }

    pub fn f32s(&mut self, values: &[f32]) -> &mut Hash {
        values.iter().for_each(|v| {
            self.f32(*v);
        });
        self
    }

    pub fn finish(&self) -> u64 {
        self.0
    }
}

impl Sim {
    pub fn fixed_hash(&self, history: u64) -> u64 {
        let mut h = Hash::new();
        h.u32((history >> 32) as u32).u32(history as u32);
        self.hash_emitter(&mut h);
        h.u32(u32::from(self.burst)).u32(self.seed).u32(self.max_particles).u32(self.pre_run_frames).f32(self.frame_rate);
        h.finish()
    }

    fn hash_emitter(&self, h: &mut Hash) {
        match &self.emitter {
            Emitter::Point => h.u32(0),
            Emitter::Box => h.u32(1),
            Emitter::Sphere => h.u32(2),
            Emitter::Masks(paths) => {
                h.u32(3).u32(paths.len() as u32);
                paths.iter().for_each(|path| {
                    h.u32(path.len() as u32);
                    path.iter().for_each(|p| {
                        h.f32s(p);
                    });
                });
                h
            }
            Emitter::Alpha { cells, size } => {
                h.u32(4).f32(*size).u32(cells.len() as u32);
                cells.iter().for_each(|p| {
                    h.f32s(p);
                });
                h
            }
        };
    }

    pub fn hash(&self) -> u64 {
        let mut h = Hash::new();
        self.hash_emitter(&mut h);
        h.f32s(&self.position).f32s(&self.extent).f32(self.rate).u32(u32::from(self.burst)).f32s(&self.direction);
        h.f32(self.spread).f32(self.speed).f32(self.speed_random).f32(self.inherit).u32(self.seed);
        h.u32(self.max_particles).u32(self.pre_run_frames).f32(self.gravity).f32s(&self.wind).f32(self.drag);
        h.f32(self.turbulence).f32(self.turbulence_scale).f32(self.turbulence_evolution);
        h.f32(self.life).f32(self.life_random).f32(self.frame_rate);
        if let Some(floor) = self.floor {
            h.f32(floor.height).f32(floor.bounce);
        }
        h.finish()
    }
}
