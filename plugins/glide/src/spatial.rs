use craft_plugin::doc_core::{DocValue, Key, PropPath, Seg};

const SPATIAL_NAMES: [&str; 3] = ["position", "anchor", "anchor_point"];
const SAMPLES: u32 = 256;

pub fn is_spatial(prop: &PropPath, keys: &[Key]) -> bool {
    let point = keys.iter().all(|key| matches!(&key.value, DocValue::Point(point) if (2..=3).contains(&point.len())));
    let named = matches!(prop.0.last(), Some(Seg::Name(name)) if SPATIAL_NAMES.contains(&name.as_str()));
    let marked = keys.iter().any(|key| key.more.contains_key("spatial") || matches!(key.more.get("ease"), Some(DocValue::List(eases)) if eases.len() == 1));
    point && (named || marked)
}

fn tangent(key: &Key, side: usize) -> [f64; 3] {
    let found = match key.more.get("spatial") {
        Some(DocValue::List(sides)) => sides.get(side),
        _ => None,
    };
    match found {
        Some(DocValue::Point(point)) => axes(point),
        _ => [0.0; 3],
    }
}

fn axes(point: &[f64]) -> [f64; 3] {
    std::array::from_fn(|axis| point.get(axis).copied().unwrap_or_default())
}

pub fn path_length(start: &Key, end: &Key) -> Option<f64> {
    let (DocValue::Point(from), DocValue::Point(to)) = (&start.value, &end.value) else { return None };
    let (from, to) = (axes(from), axes(to));
    let (leaving, arriving) = (tangent(start, 1), tangent(end, 0));
    let at = |step: u32| {
        let u = f64::from(step) / f64::from(SAMPLES);
        let v = 1.0 - u;
        let weights = [v * v * v, 3.0 * v * v * u, 3.0 * v * u * u, u * u * u];
        std::array::from_fn::<f64, 3, _>(|axis| {
            let controls = [from[axis], from[axis] + leaving[axis], to[axis] + arriving[axis], to[axis]];
            weights.iter().zip(controls).map(|(weight, control)| weight * control).sum()
        })
    };
    let steps = (0..SAMPLES).map(|step| {
        let (a, b) = (at(step), at(step + 1));
        (0..3).map(|axis| (b[axis] - a[axis]).powi(2)).sum::<f64>().sqrt()
    });
    Some(steps.sum())
}
