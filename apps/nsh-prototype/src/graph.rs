use std::{
    collections::{HashMap, HashSet, VecDeque},
    ops::{Add, Mul, Sub},
};

pub const WIDTH: f32 = 236.0;
pub const HEIGHT: f32 = 132.0;
// The 10-point port includes eight points of hit padding on each side.
pub const PORT_RADIUS: f32 = 13.;
pub const COL: f32 = 279.0;
pub const ROW: f32 = 226.0;
pub const SAMPLES: [&str; 3] = ["首屏性能优化", "纸月笔记改版", "并行开发压测"];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pos {
    pub x: f32,
    pub y: f32,
}

pub fn pos(x: f32, y: f32) -> Pos {
    Pos { x, y }
}

impl Add for Pos {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        pos(self.x + other.x, self.y + other.y)
    }
}

impl Sub for Pos {
    type Output = Self;
    fn sub(self, other: Self) -> Self {
        pos(self.x - other.x, self.y - other.y)
    }
}

impl Mul<f32> for Pos {
    type Output = Self;
    fn mul(self, scale: f32) -> Self {
        pos(self.x * scale, self.y * scale)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub offset: Pos,
    pub scale: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            offset: pos(32.0, 42.0),
            scale: 1.0,
        }
    }
}

impl Camera {
    pub fn screen(self, world: Pos) -> Pos {
        world * self.scale + self.offset
    }
    pub fn world(self, screen: Pos) -> Pos {
        (screen - self.offset) * self.scale.recip()
    }

    pub fn zoom(&mut self, at: Pos, factor: f32) {
        let anchor = self.world(at);
        // Fit can go below the manual zoom limit to show very large graphs.
        self.scale = (self.scale * factor).clamp(self.scale.min(0.15), 2.2);
        self.offset = at - anchor * self.scale;
    }

    pub fn wire_button_scale(self) -> f32 {
        // Leave room for the adjacent cards when the gap between rows shrinks.
        (self.scale * 3.).min(1.)
    }

    pub fn fit(frames: &[Frame], size: Pos, map: Option<Pos>) -> Self {
        let Some(mut region) = frames.iter().copied().reduce(Frame::union) else {
            return Self::default();
        };
        let top = toolbar_inset(size.x);
        region.size.y += 48.;
        let fit = |space: Pos| {
            let mut camera = Self::framing(region, space - pos(0., top - 28.), 28., 1.14);
            camera.offset.y += top - 28.;
            camera
        };
        let full = fit(size);
        let Some(map) = map else {
            return full;
        };
        let corner = Frame::between(size - map - pos(26., 20.), size);
        let blocked = frames.iter().any(|&frame| {
            let mut rect = frame;
            rect.size.y += 48.;
            full.project(rect).overlaps(corner)
        });
        if !blocked {
            return full;
        }
        // Reserve only the more economical strip when cards would fall under the map.
        let left = fit(pos(corner.origin.x, size.y));
        let above = fit(pos(size.x, corner.origin.y));
        if left.scale > above.scale {
            left
        } else {
            above
        }
    }

    pub fn framing(frame: Frame, size: Pos, inset: f32, maximum: f32) -> Self {
        let scale = ((size.x - 2.0 * inset) / frame.size.x)
            .min((size.y - 2.0 * inset) / frame.size.y)
            .clamp(0.001, maximum);
        Self {
            offset: size * 0.5 - frame.center() * scale,
            scale,
        }
    }

    pub fn viewport(self, size: Pos) -> Frame {
        Frame {
            origin: self.world(Pos::default()),
            size: size * self.scale.recip(),
        }
    }

    pub fn visible(self, frame: Frame, size: Pos) -> bool {
        self.project(frame).overlaps(
            Frame {
                origin: Pos::default(),
                size,
            }
            .padded(16.0),
        )
    }

    pub fn project(self, frame: Frame) -> Frame {
        Frame {
            origin: self.screen(frame.origin),
            size: frame.size * self.scale,
        }
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Frame {
    pub origin: Pos,
    pub size: Pos,
}

impl Frame {
    pub fn between(a: Pos, b: Pos) -> Self {
        let origin = pos(a.x.min(b.x), a.y.min(b.y));
        Self {
            origin,
            size: pos((a.x - b.x).abs(), (a.y - b.y).abs()),
        }
    }

    pub fn center(self) -> Pos {
        self.origin + self.size * 0.5
    }
    pub fn end(self) -> Pos {
        self.origin + self.size
    }
    pub fn input(self) -> Pos {
        self.origin + pos(self.size.x * 0.5, 0.)
    }
    pub fn output(self) -> Pos {
        self.input() + pos(0., self.size.y)
    }

    pub fn append_button(self) -> Pos {
        self.output() + pos(0., 35.)
    }
    pub fn successor(self) -> Pos {
        self.output() + pos(-WIDTH * 0.5, ROW - HEIGHT)
    }
    pub fn padded(self, margin: f32) -> Self {
        let padding = pos(margin, margin);
        Self {
            origin: self.origin - padding,
            size: self.size + padding * 2.0,
        }
    }
    pub fn contains(self, at: Pos) -> bool {
        at.x >= self.origin.x
            && at.y >= self.origin.y
            && at.x <= self.end().x
            && at.y <= self.end().y
    }
    pub fn overlaps(self, other: Self) -> bool {
        self.origin.x <= other.end().x
            && self.end().x >= other.origin.x
            && self.origin.y <= other.end().y
            && self.end().y >= other.origin.y
    }

    pub fn union(self, other: Self) -> Self {
        Self::between(
            pos(
                self.origin.x.min(other.origin.x),
                self.origin.y.min(other.origin.y),
            ),
            pos(
                self.end().x.max(other.end().x),
                self.end().y.max(other.end().y),
            ),
        )
    }
}

impl Pos {
    pub fn distance(self, b: Pos) -> f32 {
        (self.x - b.x).hypot(self.y - b.y)
    }
    pub fn segment_distance(self, a: Pos, b: Pos) -> f32 {
        let v = b - a;
        let d = self - a;
        let fraction = (d.x * v.x + d.y * v.y) / (v.x * v.x + v.y * v.y).max(f32::EPSILON);
        self.distance(a + v * fraction.clamp(0.0, 1.0))
    }
}

// Screen-space geometry shared by drawing, hit testing and the insertion control.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Curve(pub Pos, pub Pos, pub Pos, pub Pos);

impl Curve {
    pub fn new(a: Pos, b: Pos, scale: f32) -> Self {
        let handle = pos(0., ((b.y - a.y).abs() * 0.67).max(30.0 * scale));
        Self(a, a + handle, b - handle, b)
    }
    pub fn bounds(self) -> Frame {
        Frame::between(self.0, self.3).union(Frame::between(self.1, self.2))
    }
    pub fn screen(self, camera: Camera) -> Self {
        Self(
            camera.screen(self.0),
            camera.screen(self.1),
            camera.screen(self.2),
            camera.screen(self.3),
        )
    }
    pub fn point(self, t: f32) -> Pos {
        let u = 1.0 - t;
        self.0 * (u * u * u)
            + self.1 * (3.0 * u * u * t)
            + self.2 * (3.0 * u * t * t)
            + self.3 * (t * t * t)
    }
    pub fn distance(self, at: Pos) -> f32 {
        if !self.bounds().padded(10.0).contains(at) {
            return f32::INFINITY;
        }
        let steps = ((self.0.distance(self.3) / 10.0).ceil() as usize).clamp(12, 128);
        let mut previous = self.0;
        let mut distance = f32::INFINITY;
        for i in 1..=steps {
            let next = self.point(i as f32 / steps as f32);
            distance = distance.min(at.segment_distance(previous, next));
            previous = next;
        }
        distance
    }
}

// Routes stay in world coordinates. Pan, zoom and hover reuse the same curves.
#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    pub edge: Edge,
    pub curves: Vec<Curve>,
}

impl Route {
    pub fn midpoint(&self) -> Pos {
        let length = |c: &Curve| (c.3.x - c.0.x).hypot(c.3.y - c.0.y);
        let mut offset = self.curves.iter().map(length).sum::<f32>() * 0.5;
        for part in &self.curves {
            let span = length(part);
            if offset <= span {
                return part.point(offset / span.max(0.01));
            }
            offset -= span;
        }
        self.curves[0].0
    }
}

// Use vertical exits even if the endpoint sits next to a taller plan group.
fn route(a: Frame, b: Frame, obstacles: &[Frame]) -> Vec<Curve> {
    let start = a.output();
    let end = b.input();
    let direct = Curve::new(start, end, 1.0);
    let blocked = |c: Curve, frame: Frame| {
        frame.overlaps(c.bounds()) && (0..=48).any(|i| frame.contains(c.point(i as f32 / 48.)))
    };
    let clear = |parts: &[Curve]| {
        parts
            .iter()
            .all(|&part| !obstacles.iter().any(|&f| blocked(part, f)))
    };
    let forward = end.y > start.y;
    if forward && clear(&[direct]) {
        return vec![direct];
    }
    let mut lanes = Vec::new();
    for &frame in obstacles.iter().filter(|&&f| blocked(direct, f)) {
        for bend in [
            pos(start.x, frame.end().y + 12.),
            pos(end.x, frame.origin.y - 12.),
        ] {
            if bend.y > start.y + 15. && bend.y < end.y - 15. {
                let parts = [Curve::new(start, bend, 1.), Curve::new(bend, end, 1.)];
                if clear(&parts) {
                    return parts.to_vec();
                }
            }
        }
        lanes.extend([frame.origin.x - 12., frame.end().x + 12.]);
    }
    let both = a.union(b);
    lanes.extend([both.origin.x - 22., both.end().x + 22.]);
    lanes.sort_by(|a, b| {
        let cost = |x: f32| (x - start.x).abs() + (x - end.x).abs();
        cost(*a).total_cmp(&cost(*b))
    });
    for x in lanes {
        if !forward && x > both.origin.x && x < both.end().x {
            continue;
        }
        let first = pos(x, start.y + 42.);
        let last = pos(x, end.y - 42.);
        let parts = [
            Curve::new(start, first, 1.),
            Curve(first, first, last, last),
            Curve::new(last, end, 1.),
        ];
        if clear(&parts) {
            return parts.to_vec();
        }
    }
    vec![direct]
}

pub fn routes(frames: &HashMap<usize, Frame>, edges: &[Edge]) -> Vec<Route> {
    let mut sorted = frames.iter().map(|(&id, &f)| (id, f)).collect::<Vec<_>>();
    sorted.sort_by(|a, b| a.1.origin.y.total_cmp(&b.1.origin.y));
    let tallest = sorted.iter().map(|(_, f)| f.size.y).fold(0.0, f32::max);
    edges
        .iter()
        .filter_map(|&(from, to)| {
            let a = *frames.get(&from)?;
            let b = *frames.get(&to)?;
            let start = a.output().y;
            let end = b.input().y;
            let (top, bottom) = if end > start {
                (start, end)
            } else {
                (end - 42., start + 42.)
            };
            let lo = sorted.partition_point(|(_, f)| f.origin.y + tallest <= top);
            let hi = sorted.partition_point(|(_, f)| f.origin.y < bottom);
            let obstacles = sorted[lo..hi]
                .iter()
                .filter(|(id, f)| *id != from && *id != to && f.end().y > top)
                .map(|(_, f)| f.padded(6.0))
                .collect::<Vec<_>>();
            Some(Route {
                edge: (from, to),
                curves: route(a, b, &obstacles),
            })
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Draft,
    Permission,
    Assisting,
    Failed,
    Reference,
    Skipped,
    Ready,
    Working,
    Review,
    Done,
}

impl Phase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Draft => "待配置",
            Self::Permission => "等待审批",
            Self::Assisting => "前台协助",
            Self::Failed => "执行失败",
            Self::Reference => "仅参考",
            Self::Skipped => "跳过",
            Self::Ready => "待执行",
            Self::Working => "进行中",
            Self::Review => "待验收",
            Self::Done => "已完成",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Progress {
    pub sequence: u64,
    pub value: u8,
}

impl Progress {
    pub fn phase(self) -> Phase {
        match self.value {
            0 => Phase::Ready,
            1..=89 => Phase::Working,
            90..=99 => Phase::Review,
            _ => Phase::Done,
        }
    }

    pub fn advance(self, sequence: u64) -> Self {
        if sequence <= self.sequence {
            return self;
        }
        let value = match self.phase() {
            Phase::Done => 0,
            Phase::Review => 100,
            _ => self.value + 4,
        };
        Self { sequence, value }
    }
}

pub type Edge = (usize, usize);

pub fn check_edge(
    ids: impl Iterator<Item = usize>,
    edges: &[Edge],
    from: usize,
    to: usize,
) -> Result<(), &'static str> {
    if from == to {
        return Err("请选择另一个任务");
    }
    let ids: HashSet<_> = ids.collect();
    if !ids.contains(&from) || !ids.contains(&to) {
        return Err("任务已移除");
    }
    if edges.contains(&(from, to)) {
        return Err("这条依赖已存在");
    }
    let mut next = HashMap::<usize, Vec<usize>>::new();
    for &(a, b) in edges {
        next.entry(a).or_default().push(b);
    }
    let mut visited = HashSet::new();
    let mut stack = vec![to];
    while let Some(i) = stack.pop() {
        if i == from {
            return Err("这条连线会形成循环依赖");
        }
        if visited.insert(i)
            && let Some(targets) = next.get(&i)
        {
            stack.extend_from_slice(targets);
        }
    }
    Ok(())
}

pub fn toolbar_inset(width: f32) -> f32 {
    if width < 630. { 119. } else { 73. }
}

// Stable Kahn traversal. Layout order follows task creation order within each rank.
pub fn arrangement(ids: &[usize], edges: &[Edge]) -> Vec<Pos> {
    let indices: HashMap<_, _> = ids.iter().enumerate().map(|(i, &id)| (id, i)).collect();
    let mut incoming = vec![0; ids.len()];
    let mut next = vec![Vec::new(); ids.len()];
    for (a, b) in edges {
        let (Some(&from), Some(&to)) = (indices.get(a), indices.get(b)) else {
            continue;
        };
        next[from].push(to);
        incoming[to] += 1;
    }
    let mut ranks = vec![0; ids.len()];
    let mut queue: VecDeque<_> = (0..ids.len()).filter(|&i| incoming[i] == 0).collect();
    while let Some(i) = queue.pop_front() {
        for &to in &next[i] {
            ranks[to] = ranks[to].max(ranks[i] + 1);
            incoming[to] -= 1;
            if incoming[to] == 0 {
                queue.push_back(to);
            }
        }
    }
    let mut counts = vec![0; ids.len()];
    for &rank in &ranks {
        counts[rank] += 1;
    }
    let mut columns = vec![0; ids.len()];
    ranks
        .into_iter()
        .map(|r| {
            let x = columns[r] as f32 - (counts[r] - 1) as f32 * 0.5;
            columns[r] += 1;
            pos(x * COL, r as f32 * ROW)
        })
        .collect()
}

pub struct Seed {
    pub title: String,
    pub area: &'static str,
    pub origin: Pos,
    pub value: u8,
}

pub fn sample(index: usize) -> (Vec<Seed>, Vec<Edge>) {
    if index == 2 {
        // A layered DAG. Each link advances exactly one row.
        let nodes = (0..500)
            .map(|i| Seed {
                title: format!("模块{:02} · 任务{:03}", i % 20 + 1, i + 1),
                area: ["Web", "Android", "iOS", "鸿蒙"][i % 4],
                origin: pos((i % 20) as f32 * COL, (i / 20) as f32 * ROW),
                value: ((i * 31) % 101) as u8,
            })
            .collect();
        let mut edges = Vec::with_capacity(1000);
        for i in 0..480 {
            let next_row = (i / 20 + 1) * 20;
            edges.push((i, i + 20));
            edges.push((i, next_row + (i + 1) % 20));
            if i % 12 == 0 {
                edges.push((i, next_row + (i + 2) % 20));
            }
        }
        return (nodes, edges);
    }
    let titles = if index == 0 {
        [
            "加载性能基线",
            "请求链路分析",
            "静态资源分包",
            "接口并发优化",
            "缓存策略调整",
            "弱网环境复验",
            "首屏集成验收",
        ]
    } else {
        [
            "梳理笔记分类",
            "定义笔记字段",
            "Android 笔记列表",
            "iOS 笔记列表",
            "鸿蒙笔记列表",
            "三端交互对比",
            "保存与重启验收",
        ]
    };
    let links = vec![
        (0, 2),
        (0, 3),
        (1, 3),
        (1, 4),
        (2, 5),
        (3, 5),
        (3, 6),
        (4, 6),
    ];
    let positions = arrangement(&[0, 1, 2, 3, 4, 5, 6], &links);
    let nodes = titles
        .into_iter()
        .enumerate()
        .map(|(i, title)| Seed {
            title: title.into(),
            area: if index == 0 {
                "Web"
            } else {
                ["三端", "三端", "Android", "iOS", "鸿蒙", "三端", "三端"][i]
            },
            origin: positions[i],
            value: [100, 100, 92, 47, 23, 0, 0][i],
        })
        .collect();
    (nodes, links)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stress_topology_and_cycle_guard() {
        let (tasks, edges) = sample(2);
        assert_eq!((tasks.len(), edges.len()), (500, 1000));
        assert_eq!(
            edges.iter().collect::<std::collections::HashSet<_>>().len(),
            1000
        );
        assert!(edges.iter().all(|&(a, b)| a < b && b < tasks.len()));
        assert!(check_edge(0..500, &edges, 0, 20).is_err());
        assert!(check_edge(0..500, &edges, 0, 0).is_err());
        assert!(check_edge(0..500, &edges, 480, 0).is_err());
        assert!(check_edge(0..500, &edges, 0, 480).is_ok());
        assert!(check_edge([0, 3, 7].into_iter(), &[(0, 3), (3, 7)], 7, 0).is_err());
        assert!(check_edge([0, 3, 7].into_iter(), &[(0, 3)], 3, 7).is_ok());
        assert!(check_edge([0, 3, 7].into_iter(), &[], 0, 2).is_err());
    }

    #[test]
    fn expanded_group_leaves_a_clear_path_and_a_clickable_midpoint() {
        let a = Frame {
            origin: pos(560., 226.),
            size: pos(WIDTH, HEIGHT),
        };
        let b = Frame {
            origin: pos(275., 960.),
            size: pos(WIDTH, HEIGHT),
        };
        let group = Frame {
            origin: pos(0., 226.),
            size: pos(520., 666.),
        };
        let frames = HashMap::from([(4, a), (6, b), (3, group)]);
        let paths = routes(&frames, &[(4, 6)]);
        let path = &paths[0];
        assert_eq!(path.curves[0].0, a.output());
        assert_eq!(path.curves.last().unwrap().3, b.input());
        assert!(
            path.curves
                .iter()
                .all(|curve| (0..=100).all(|i| !group.contains(curve.point(i as f32 / 100.))))
        );
        let at = path.midpoint();
        assert!(path.curves.iter().any(|c| c.distance(at) < 1.));
        assert_eq!(
            (at * 0.5 + a.output() * 0.5).segment_distance(at, a.output()),
            0.
        );
    }

    #[test]
    fn layout_centres_sparse_ranks_and_routes_around_intermediate_tasks() {
        let ids = [4, 8, 19, 24];
        let links = [(4, 8), (4, 19), (8, 24), (19, 24), (4, 24)];
        let layout = arrangement(&ids, &links);
        assert_eq!(
            layout,
            [
                pos(0., 0.),
                pos(-COL / 2., ROW),
                pos(COL / 2., ROW),
                pos(0., ROW * 2.)
            ]
        );
        let frames = HashMap::from_iter(ids.into_iter().zip(layout).map(|(id, origin)| {
            (
                id,
                Frame {
                    origin,
                    size: pos(WIDTH, HEIGHT),
                },
            )
        }));
        for path in routes(&frames, &links) {
            let (a, b) = path.edge;
            assert_eq!(path.curves[0].0, frames[&a].output());
            assert_eq!(path.curves.last().unwrap().3, frames[&b].input());
            assert!(path.curves[0].1.y > path.curves[0].0.y);
        }
    }

    #[test]
    fn stale_packets_and_zoom_anchor() {
        let progress = Progress {
            sequence: 100,
            value: 85,
        };
        assert_eq!(progress.advance(100), progress);
        assert_eq!(progress.advance(71), progress);
        let mut camera = Camera::default();
        let cursor = pos(200.0, 170.0);
        let before = camera.world(cursor);
        camera.zoom(cursor, 2.0);
        assert_eq!(before, camera.world(cursor));
    }
}
