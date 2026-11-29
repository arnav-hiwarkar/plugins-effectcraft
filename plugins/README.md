# Plugins

Each folder here is one plugin: a standalone Rust crate outside the workspace, built against the SDK, `craft-plugin`
from craft-libs at the `rev` the workspace `Cargo.toml` pins. They are the reference for what a plugin can do.

| Plugin | Kind | What it does |
|---|---|---|
| [Lumen Glow](lumen-glow) | Effect | A wide, energy-conserving glow from a pyramid of blurs, with threshold, falloff, aspect, tint, chromatic aberration and views |
| [Ember](ember) | Effect | A deterministic 3D particle system: point, box, sphere, mask-path or layer-alpha emitters, gravity, wind, drag, curl-noise turbulence and spin, a floor to bounce on, colour, size and opacity over life with ramps, discs, streaks and sparks, motion blur and the comp camera |
| [Plasma Beam](plasma-beam) | Effect | A white-hot core with layered coloured glow between two points or along the layer's masks, with presets, taper, trim, flicker and distortion |
| [Stroke](stroke) | Effect | A capped, tapered line along the layer's Bézier masks, trimmed by arc length, with a glow of the stroke alone |
| [Halo Flares](halo) | Effect | A lens flare from a light point: core glow, star rays, anamorphic streak, chromatic ring, iris ghosts along the line through the centre, lens-dirt bloom and a hoop, with six looks, edge trigger, shimmer, occlusion by another layer and Add or Screen compositing |
| [Forge 3D](forge-3d) | Effect | Lit, depth-correct 3D models over a layer, drawn by GPU draw passes: a cube, sphere, torus, extruded star or the bundled OBJ model, a grid or ring replicator with a colour ramp, a material, and the comp's camera and lights |
| [Curves](curves) | Effect and panel | Tone curves for RGB, red, green, blue and alpha drawn as a graph in Effect Controls, and a Curve Presets panel of thumbnails |
| [Retro](retro) | Effects | CRT Display (curvature, aperture grille, slot or dot mask, rolling scanlines, convergence error, phosphor glow, noise and flicker) and Neon Outline (luma or alpha edges with a three-radius bloom), the CRT's glow runs on the host's convolution kernel and Neon Outline on matching GPU kernels and a banded CPU render; `cargo xtask bench retro` times both |
| [Glide](glide) | Panel and commands | A cubic-bezier easing editor with a preset library that applies the curve to the selected keyframes in one undo step |
| [Cookbook](cookbook) | Effects, panels, a command, a task and a tool | Every recipe of [the cookbook](../docs/plugin-cookbook.md), each with its test; the page's code is checked against it |
| [Generate](generate) | Effects | Reference generators that draw without reading the layer: a linear or radial gradient ramp, a noise field from the host noise kernel (CPU and GPU from one plan) and a grid of soft dots that reports only the rectangle it drew |
| [Pulse](pulse) | Panel and task | Analyses a frequency band of a layer's audio in a cancellable background task and writes its energy per frame as slider keyframes in one undo step |
| [Time Warp](timewarp) | Effect | Plays the layer at another speed; frames in between come from host optical flow both ways and two warps (CPU and GPU from one plan), with frame blending and nearest frame as simpler methods |
| [Tracker](tracker) | Effect, panel and task | Tracks a box through a layer's frames by block matching in a cancellable task, stores the track on the layer, stabilises the layer on it and writes it as position keyframes on another layer in one undo step |

## Tracker

Apply **Track and Stabilise** to a layer and drag its box onto a feature in the viewer; the outer
rectangle and the ring set the Search Range, how far the feature may move between frames. Open
**Window ▸ Plug-ins ▸ Tracker**, select the layer and press **Track**. A task reads the layer's source
before its effects and transform, in layer pixels, by comp and layer id, at each comp frame inside the
work area. It finds the box's first-frame pixels by the smallest sum of absolute differences within
the search range around the last position, refines it to a fraction of a pixel with a parabola through
the neighbouring scores, and replaces the layer's `track` (versioned JSON) in one write at the end, so
Cancel or a failed frame keeps the old track. The effect then moves each frame so the feature stays
where it was on the first frame, in layer space, so a scaled or moved layer stabilises too. Select the
tracked layer, then another layer, and press **Apply to Layer** to write the points as Position
keyframes in one `engine.batch`. Apply needs a 2D target without a parent or separated Position, and a
tracked layer that is not scaled, rotated, skewed or animated (its pixels then map to the comp by one
offset); it refuses anything else before writing. The tests track a moving anti-aliased square to
within 0.25 px and hold it still to within 0.5 px.

## Pulse

Open **Window ▸ Plug-ins ▸ Pulse**, type the audio layer's name (or leave it empty for the comp mix),
choose a band and press **Analyse**. A task reads the audio in 2 s chunks at 48 kHz, takes a 2048-point
FFT with a Hann window centred on each comp frame, and sums the band's energy. The panel shows
progress and a Cancel button, then draws the average spectrum and the resulting curve. The values,
scaled so the loudest frame is 100, go onto a Slider Control of a new null named `Pulse <low>-<high>
Hz`, as one keyframe per frame in one `engine.batch`: one undo removes them. A test in
`crates/plugin/tests/it/reference.rs` runs the app over a 60 s tone whose level rises linearly and checks the
curve, the undo and cancel.

## Plasma Beam

Pick a **Preset** (Default, Neon, Electric, Fire, Plasma, Portal, Blade, Laser). **Core** sets the Core Type (Two Points with draggable
handles in the viewer, or Layer Masks), Core Start and End, Core Size (log slider, 0.5 to 60 px, up to 200 by typing), Core Brightness,
Start and End Size for the taper and Start and End Offset to trim the beam. **Glow** takes its colour from the preset or from Glow Colour and
scales Glow Intensity, Spread and Bias. **Flicker** and **Distortion** (Amount, Scale, Speed, Core and Glow Amount) animate the beam.
**Render** composites with Add, Screen, On Transparent or On Black and boosts alpha. Each group is one `params!` struct in `src/spec.rs`
because the ids repeat across groups.

## Stroke

Pick a **Mask**, or tick **All Masks** to stroke every mask of the layer; with neither, nothing is drawn. **Width** and **Colour** set the line; **Start** and **End** trim it by
arc length, **Offset** slides the trimmed part along the path (round a closed mask) and **Taper** narrows it toward the end. **Glow**
and **Glow Radius** add a soft halo blurred from the stroke alone. The Bézier tangents are followed, not the flattened outline;
widths and the glow scale with the preview, and coverage is sampled on a grid that halves with the scale so a half-scale preview
matches the full frame shrunk.

## Ember

A deterministic particle system. **Emitter**: type (Point, Box, Sphere, Layer Masks or Layer Alpha), position in 3D, size, emission (Continuous or
Burst), Particles/sec and Velocity as log sliders, direction and elevation, spread, inherited motion, seed, pre-run and Max Particles.
Layer Masks emits along every mask of the layer, following its Bézier curves when the app sends them and its outline otherwise. Layer
Alpha emits from the opaque pixels of the effect's input, the layer as the effects above Ember leave it, at the current frame; an
instance with this emitter draws the whole frame at once, every other one draws in bands. **Physics**: gravity, wind, air resistance,
turbulence with its scale and evolution, spin, and a **Floor**: a level plane in the particles' 3D space through **Floor Point**, which
particles bounce off with **Bounce** of their speed. The comp camera sees the floor in perspective like the particles, so moving the
camera moves where they land on screen. **Particle**: life, shape (Soft Disc, Streak, Spark), size and its curve over life (Constant,
Shrink, Grow, Swell, or Drawn Curve from **Size Curve**), colour over life (**Colour From**) from three colours or from the **Colour Over Life** ramp (whose
opacity also fades the particle), intensity, opacity and fades. **Render**: Add or Normal blend, Comp Camera or Flat view, motion blur with
shutter angle and samples. All controls are one `params!` struct in `src/spec.rs`; new controls are added, never renamed, so saved
projects load unchanged.

## Forge 3D

Pick a **Model** (Cube, Sphere, Torus, Star or the bundled gem OBJ). **Transform** has the 3D position, three rotations, Size (log) and Scale.
**Replicator** repeats the model as a Grid or a Ring with Copies, Rows, spacing, Step Z, Ring Radius and an optional colour ramp to Last
Colour. **Material** sets Base Colour, Specular, Roughness and Rim. **Lighting** uses the comp's lights or a built-in key light, plus Ambient.
Smooth Edges draws at twice the size, Show Layer keeps the layer under the model. The draw is GPU only: on the CPU the layer passes through
unchanged, and the tests check the plan the effect hands the GPU.

## Curves

One Curves control drawn in Effect Controls: a graph for RGB, red, green, blue and alpha with draggable points (Alt-click deletes, arrow keys
nudge) and a Reset button. The **Curve Presets** panel shows a thumbnail for each of twelve looks and applies it to the selected Curves effect.
The value is one JSON text declared as a `custom` parameter in `params!`.

## Retro

**CRT Display** has Screen (Curvature, Corner Radius, Vignette), Mask (Aperture Grille, Slot Mask or Dots with Pitch and Strength),
Scanlines (Strength, Period, Roll Speed), Signal (Convergence Error, Noise, Flicker), Phosphor Glow (Amount, Radius as a log slider,
Threshold) and Compensation (Brightness, Contrast). The glow is a plan of three passes: the plugin's own bright-pass and reduction, the host's
separable convolution with the same Gaussian taps the plugin used before, and the plugin's display pass. It runs natively on the CPU and with
the app's own WGSL on the GPU. **Neon Outline** has Edges (Detect On Luma or Alpha, Threshold, Softness, Thickness), Colour (Core, Glow),
Bloom (Intensity, Radius as a log slider, Falloff, Flicker) and Lines Only; its three-width bloom still uses the plugin's own blur passes.

## Glide

Open **Window ▸ Plug-ins ▸ Glide**: drag the two handles of the cubic-bezier editor or type x1, y1, x2 and y2, pick one of the built-in or saved
presets, **Read Selection** to load the curve of the selected keyframes, then **Apply** (or turn on **Auto Apply**). Applying is one undo step.
Save the current curve under a name with **Save**; **Delete** removes a saved one.

## Lumen Glow

One plan of host kernels drives both renderers: `src/gpu.rs` builds it (a soft-knee emission and halving,
a pyramid of resample, blur, colour mix and sums, and one fused composite). Lumen has no WGSL and no CPU
kernels of its own; the app runs every pass natively on the CPU and with its own WGSL on the GPU.

## Halo Flares

Pick a **Look** (Sun, Anamorphic Blue, Warm Studio, Sci-Fi Ring, Vintage Zoom, Night Street, or Custom) and
move **Light Position**. Each element group (Glow, Rays, Streak, Ring, Ghosts, Dirt, Hoop) scales the look's
brightness, size and shape by percentages and tints it with its own colour; ray count, ghost count and iris
blades take the look's value at 0. **Behaviour** dims the flare as the light reaches the layer edge, shimmers
the rays with time, and, with **Occlusion** on, dims it by the alpha of the **Occluding Layer** around the light.
Sizes are in layer pixels and follow the render scale.

The flare is a function of pixel position, so the CPU render is pointwise and the GPU render is one kernel,
`halo_render`, fed by the same 48 floats and 6 integers (`src/flare.rs` and `src/halo.wgsl` hold the same element
functions, including the exp, log, sine and arctangent approximations). `plugins/halo/check` runs the plugin
through the app and checks that both paths agree on every look at 1080p:

```sh
cd plugins/halo/check && CARGO_TARGET_DIR=../../../target cargo test -j 4
```

## Build and run

The commands are the kit's `craft-ext`; the [quickstart](../docs/plugin-quickstart.md) says how to install it.

```sh
craft-ext build plugins/lumen-glow
```

This writes `plugin.wasm` into the folder and the package
`plugins/lumen-glow/org.craftkit.lumen-glow-<version>.craftplugin`. `craft-ext pack plugins/lumen-glow --native`
puts this machine's native build in the package too.

To install the package, use **Window ▸ Plug-ins ▸ Manage Plug-ins ▸ Install Plug-in...** and approve it, or:

```sh
shown=$(effectcraft-cli exec plugin.install '{"path": "plugins/lumen-glow/org.craftkit.lumen-glow-<version>.craftplugin"}' --json)
effectcraft-cli exec plugin.approve "$(jq -c '{id, digest, installation}' <<< "$shown")"
```

To try a build without installing it, list unpacked bundle folders in `EFFECTCRAFT_PLUGIN_PATH`, separated like
`PATH`. After `build`, `pack --out` writes one:

```sh
craft-ext pack plugins/lumen-glow --out plugins/dist
EFFECTCRAFT_PLUGIN_PATH="$PWD/plugins/dist/org.craftkit.lumen-glow" cargo run -p effectcraft
```

To write a plugin, run `craft-ext new <name>` in this folder (`--template` picks what to start from), then
`craft-ext dev plugins/<name>` with the app running (`cargo run -p effectcraft -- --control 9877`); the
[quickstart](../docs/plugin-quickstart.md) goes step by step.

`cargo test -p effectcraft-plugin reference::` builds every plugin here, installs Plasma Beam from a
`.craftplugin` file, loads the others into the app, renders with Plasma Beam and Lumen Glow, checks Curves,
Glide and Pulse in the app, and compares each stored frame in `plugins/*/tests/frames/` with a render of the
sandboxed build, failing when a stored frame is not listed in the test.

Forge 3D draws only on the GPU: with GPU Acceleration off it leaves the layer as it is. Files in a plugin's
`assets/` folder are copied into its bundle; Forge 3D reads `assets/gem.obj` from there. That model is our
own work, an icosahedron with a raised point on each face, written out by a script for this plugin.

To write your own, read [Write a plugin](../docs/plugin-sdk.md).

## How Ember works

Ember is a simulation. Frame N is stepped from frame N-1 with a fixed time step (two substeps per frame) and random
numbers seeded from the emitter seed, the substep and the particle index, so a frame never depends on render order.
Every tenth frame, and the last frame stepped, are stored in the plugin cache under a hash of every parameter the
simulation reads; a render steps forward from the nearest stored frame, and the cache is only a memo.
`layout()` steps the simulation once per frame, builds the screen-space draw list and stores it with row bins of
16 rows; each band of the parallel, pointwise render recalls the list and draws only the sprites in its bins. Layer Alpha is the
exception: it reads its emitter from the input frame, so its layout asks for the whole frame and its render steps the simulation.
`layout()` stops after 12 million particle-substeps and stores where it got to; the render finishes the catch-up.

```sh
cargo test --manifest-path plugins/ember/Cargo.toml --release            # unit tests and the host determinism tests
cargo run --manifest-path plugins/ember/Cargo.toml --release --example showcase -- <out-dir>   # camera PNG and timings
```

Keyframed parameters are read at each simulated frame. The stored frames are keyed by the host's fingerprint of the
parameters' history, so editing a keyframe starts a fresh simulation. The emitter's path is its real motion between
frames, which **Inherit Emitter Motion** passes to new particles. The emitter shape (masks or opaque pixels) is the one at the current frame.

## How Curves works

The Curves effect keeps its five curves (RGB, Red, Green, Blue, Alpha) in one custom parameter as JSON.
Its control in Effect Controls is a graph: click to add a point, drag to move it, drag it off the graph or
Alt-click it to remove it. The channel popup picks the curve and Reset straightens it. The curves are
monotone cubics, sampled into a 1024-entry table per channel, applied to straight colour with
`Layout::pointwise()`. Values above 1 and below 0 continue the end segments in a straight line.

The Curve Presets panel shows a scrollable grid of preset thumbnails. A click sets the Curves effect of
the selected layer, and adds one first if the layer has none.

A test in `crates/plugin/tests/it/reference.rs` applies the effect in the app and checks rendered pixels.

## How Retro works

`plugins/retro` holds two effects in one plugin, both under Stylize.

- **CRT Display** bends the picture into a curved screen with rounded black corners, then applies an aperture
  grille, slot mask or dot mask at a pitch in layer pixels, scanlines that roll slowly over time, a
  horizontal red and blue convergence error, a phosphor glow of the bright parts, a vignette, animated noise
  and flicker, and a brightness gain that makes up for the light the mask and scanlines remove.
- **Neon Outline** finds edges on luma or alpha, shapes them with a threshold, softness and thickness,
  colours the line core, and adds a bloom made from three blur radii summed with a falloff. It draws over
  the source or, with Lines Only, on its own.

Both do their wide blurs at a half, quarter or eighth of the resolution and declare
`Layout::neighbourhood(reach)`, so the app renders the CPU path in bands on all cores when the reach fits a
band. The GPU path is four compute passes per effect. `plugins/retro/check` tests the two paths against
each other through the real host (`cargo test --manifest-path plugins/retro/check/Cargo.toml`), and
`cargo xtask bench retro` prints the CPU sandboxed, CPU native and GPU times at 1920×1080.
