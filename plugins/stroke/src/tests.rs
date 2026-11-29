use craft_plugin::MaskPath;
use craft_plugin_host::testing::{Pattern, Picture, TestPlugin};

type Point = [f64; 2];

fn arch(scale: f64) -> MaskPath {
    let at = |p: Point| p.map(|v| v * scale);
    let (from, to) = (at([40.0, 150.0]), at([280.0, 150.0]));
    MaskPath {
        vertices: vec![from, to],
        outs: vec![at([60.0, -130.0]), [0.0, 0.0]],
        ins: vec![[0.0, 0.0], at([-60.0, -130.0])],
        ..MaskPath::polyline("Arch", &[from, to], false)
    }
}

fn on_curve(mask: &MaskPath) -> Vec<(Point, Point)> {
    let (p0, p3) = (mask.vertices[0], mask.vertices[1]);
    let c1 = [p0[0] + mask.outs[0][0], p0[1] + mask.outs[0][1]];
    let c2 = [p3[0] + mask.ins[1][0], p3[1] + mask.ins[1][1]];
    (0..=4000)
        .map(|k| {
            let t = f64::from(k) / 4000.0;
            let u = 1.0 - t;
            let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
            let d = [3.0 * u * u, 6.0 * u * t, 3.0 * t * t];
            let point = [0, 1].map(|i| w[0] * p0[i] + w[1] * c1[i] + w[2] * c2[i] + w[3] * p3[i]);
            let tangent = [0, 1].map(|i| d[0] * (c1[i] - p0[i]) + d[1] * (c2[i] - c1[i]) + d[2] * (p3[i] - c2[i]));
            let len = tangent[0].hypot(tangent[1]);
            (point, [-tangent[1] / len, tangent[0] / len])
        })
        .collect()
}

fn by_arc_length(curve: &[(Point, Point)], fraction: f64) -> (Point, Point) {
    let lengths: Vec<f64> = curve
        .iter()
        .scan((0.0, curve[0].0), |(total, last), &(p, _)| {
            *total += (p[0] - last[0]).hypot(p[1] - last[1]);
            *last = p;
            Some(*total)
        })
        .collect();
    let goal = fraction * lengths[lengths.len() - 1];
    curve[lengths.partition_point(|&l| l < goal).min(curve.len() - 1)]
}

fn alpha(picture: &Picture, p: Point) -> f32 {
    picture.at(p[0].floor() as u32, p[1].floor() as u32)[3]
}

fn fractions(range: std::ops::RangeInclusive<u32>) -> impl Iterator<Item = f64> {
    range.map(|k| f64::from(k) / 20.0)
}

#[test]
fn a_stroke_follows_a_bezier_mask_and_end_trims_it() {
    let plugin = TestPlugin::of(crate::plugin);
    let mask = arch(1.0);
    let curve = on_curve(&mask);
    let render = plugin.render("stroke").on(Pattern::Empty).mask_path(mask).set("mask", 1.0).set("glow", 0.0);
    let whole = render.clone().run().unwrap();
    let half = render.set("end", 50.0).run().unwrap();
    for f in fractions(1..=19) {
        let (p, n) = by_arc_length(&curve, f);
        assert!(alpha(&whole, p) > 0.5, "the curve at {f} is lit");
        for side in [-15.0, 15.0] {
            assert_eq!(alpha(&whole, [p[0] + n[0] * side, p[1] + n[1] * side]), 0.0, "15 px off the curve at {f} is dark");
        }
    }
    assert_eq!(alpha(&whole, [160.0, 150.0]), 0.0, "the straight chord between the vertices is dark");
    for f in fractions(1..=9) {
        assert!(alpha(&half, by_arc_length(&curve, f).0) > 0.5, "the first half at {f} is lit");
    }
    for f in fractions(11..=19) {
        assert_eq!(alpha(&half, by_arc_length(&curve, f).0), 0.0, "the second half at {f} is dark");
    }
}

fn downsampled(picture: &Picture) -> Picture {
    let (width, height) = (picture.width / 2, picture.height / 2);
    let mut out = Picture::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let quad = [picture.at(2 * x, 2 * y), picture.at(2 * x + 1, 2 * y), picture.at(2 * x, 2 * y + 1), picture.at(2 * x + 1, 2 * y + 1)];
            out.pixels[(y * width + x) as usize] = std::array::from_fn(|c| quad.iter().map(|p| p[c]).sum::<f32>() / 4.0);
        }
    }
    out
}

#[test]
fn a_stroke_at_half_preview_scale_matches_full_scale_downsampled() {
    let plugin = TestPlugin::of(crate::plugin);
    let render = |width: u32, height: u32, scale: f64| {
        plugin.render("stroke").on(Pattern::Empty).size(width, height).scale(scale).mask_path(arch(0.5)).set("mask", 1.0).set("taper", 50.0).run().unwrap()
    };
    let full = downsampled(&render(160, 100, 1.0));
    let half = render(80, 50, 0.5);
    assert!(half.pixels.iter().any(|p| p[3] > 0.5), "the stroke is drawn");
    let worst = full.pixels.iter().zip(&half.pixels).flat_map(|(a, b)| a.iter().zip(b).map(|(a, b)| (a - b).abs())).fold(0.0f32, f32::max);
    assert!(worst <= 2.0 / 255.0, "half scale is within 2 levels of full scale downsampled, worst {}", worst * 255.0);
}

#[test]
fn none_draws_no_mask_a_chosen_mask_draws_only_itself_and_all_masks_draws_every_one() {
    let plugin = TestPlugin::of(crate::plugin);
    let (upper, lower) = ([[40.0, 40.0], [280.0, 40.0]], [[40.0, 140.0], [280.0, 140.0]]);
    let render = plugin.render("stroke").on(Pattern::Empty).mask(&upper, false).mask(&lower, false).set("glow", 0.0);
    let drawn = |render: &craft_plugin_host::testing::Render<'_>| {
        let picture = render.run().unwrap();
        [alpha(&picture, [160.0, 40.0]) > 0.5, alpha(&picture, [160.0, 140.0]) > 0.5]
    };
    assert_eq!(drawn(&render), [false, false], "None draws nothing");
    assert_eq!(drawn(&render.clone().set("mask", 2.0)), [false, true], "the second mask alone");
    assert_eq!(drawn(&render.clone().set("all_masks", true)), [true, true], "every mask");
    assert_eq!(drawn(&render.clone().set("mask", 1.0).set("all_masks", true)), [true, true], "All Masks wins over a chosen mask");
}
