use craft_plugin::MaskPath;

pub type Point = [f64; 2];

const PIECES: usize = 32;

#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    points: Vec<Point>,
    lengths: Vec<f64>,
    closed: bool,
}

fn distance(a: Point, b: Point) -> f64 {
    ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt()
}

fn lerp(a: Point, b: Point, t: f64) -> Point {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

fn cubic(p0: Point, c1: Point, c2: Point, p3: Point, t: f64) -> Point {
    let u = 1.0 - t;
    let [a, b, c, d] = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
    [0, 1].map(|axis| a * p0[axis] + b * c1[axis] + c * c2[axis] + d * p3[axis])
}

fn offset(p: Point, by: Point) -> Point {
    [p[0] + by[0], p[1] + by[1]]
}

fn flatten(mask: &MaskPath) -> Vec<Point> {
    let Some(bezier) = mask.bezier() else {
        return mask.points.clone();
    };
    let n = bezier.vertices.len();
    let edges = if bezier.closed { n } else { n.saturating_sub(1) };
    let corner = |i: usize| (bezier.vertices.get(i).copied(), bezier.ins.get(i).copied(), bezier.outs.get(i).copied());
    let mut points = Vec::with_capacity(edges * PIECES + 1);
    for i in 0..edges {
        let (Some(from), _, Some(out)) = corner(i) else { continue };
        let (Some(to), Some(into), _) = corner((i + 1) % n) else { continue };
        let (c1, c2) = (offset(from, out), offset(to, into));
        points.extend((0..PIECES).map(|k| cubic(from, c1, c2, to, k as f64 / PIECES as f64)));
    }
    let last = if bezier.closed { bezier.vertices.first() } else { bezier.vertices.last() };
    points.extend(last.copied());
    points
}

impl Path {
    pub fn of(mask: &MaskPath) -> Path {
        let mut points: Vec<Point> = flatten(mask).into_iter().filter(|p| p[0].is_finite() && p[1].is_finite()).collect();
        let closed = mask.closed && points.len() > 2;
        if closed && mask.bezier().is_none() {
            points.extend(points.first().copied());
        }
        let lengths = points
            .iter()
            .scan((0.0, None), |(total, previous): &mut (f64, Option<Point>), &p| {
                *total += previous.map_or(0.0, |q| distance(q, p));
                *previous = Some(p);
                Some(*total)
            })
            .collect();
        Path { points, lengths, closed }
    }

    pub fn length(&self) -> f64 {
        self.lengths.last().copied().unwrap_or(0.0)
    }

    fn point_at(&self, s: f64) -> Option<Point> {
        let total = self.length();
        let s = if self.closed && s > total { s - total } else { s };
        let i = self.lengths.partition_point(|&l| l <= s).clamp(1, self.points.len().max(2) - 1);
        let (a, b) = (self.points.get(i - 1)?, self.points.get(i).or(self.points.get(i - 1))?);
        let (la, lb) = (self.lengths.get(i - 1)?, self.lengths.get(i).unwrap_or(&0.0));
        let t = if lb > la { ((s - la) / (lb - la)).clamp(0.0, 1.0) } else { 0.0 };
        Some(lerp(*a, *b, t))
    }

    pub fn trimmed(&self, from: f64, to: f64) -> Vec<(Point, f64)> {
        let total = self.length();
        let laps = if self.closed { 2 } else { 1 };
        let (Some(first), Some(last)) = (self.point_at(from), self.point_at(to)) else { return Vec::new() };
        let inner = (0..laps)
            .flat_map(|lap| self.points.iter().zip(&self.lengths).map(move |(&p, &l)| (p, l + f64::from(lap) * total)).filter(|&(_, l)| l > from && l < to));
        std::iter::once((first, 0.0)).chain(inner.map(|(p, l)| (p, l - from))).chain(std::iter::once((last, to - from))).collect()
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }
}
