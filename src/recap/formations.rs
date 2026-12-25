//! Where every particle of the recap goes. A particle stands for a fixed number of tokens and
//! keeps its day, tool, model and kind for the whole story; each picture only rearranges the
//! same set. The layouts are those of Javis's recap.

use super::{CLOCK_BINS, Chapter, Snapshot, by_name, month_of};
use chrono::{Datelike, Days, NaiveDate};
use std::collections::HashSet;
use std::f64::consts::{FRAC_PI_2, PI, TAU};

type Point = [f64; 3];

const NONE: u8 = 255;
const RIDGE_MODELS: usize = 8;
/// Enough that the models left over are a sliver of the year.
const DEALT_MODELS: usize = 32;
const FOV: f64 = 32.0 * PI / 180.0;
const PARTICLES: f64 = 90_000.0;
pub(crate) const DIAL: f64 = 0.52;
pub(crate) const DISC: f64 = 0.6;

/// What a particle's tokens were.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Read,
    Write,
    Fresh,
    Output,
    Unknown,
}

pub(crate) fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

pub(crate) fn mix<const N: usize>(a: [f64; N], b: [f64; N], t: f64) -> [f64; N] {
    std::array::from_fn(|i| lerp(a[i], b[i], t))
}

/// `t` from 0 to 1.
pub(crate) fn unit(t: f64) -> f64 {
    t.clamp(0.0, 1.0)
}

pub(crate) fn ease(t: f64) -> f64 {
    let x = unit(t);
    x * x * x * (x * (x * 6.0 - 15.0) + 10.0)
}

/// The same numbers on every visit and in the export.
pub(crate) struct Random(pub u32);

impl Random {
    pub(crate) fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let a = self.0;
        let mut t = (a ^ (a >> 15)).wrapping_mul(1 | a);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }

    pub(crate) fn between(&mut self, from: f64, to: f64) -> f64 {
        from + self.next() * (to - from)
    }
}

/// The smallest step of 1, 2 or 5 that keeps the field inside its budget.
fn particle_unit(tokens: f64) -> f64 {
    let mut magnitude = 1.0;
    loop {
        for step in [1.0, 2.0, 5.0] {
            if tokens / (step * magnitude) <= PARTICLES {
                return step * magnitude;
            }
        }
        magnitude *= 10.0;
    }
}

/// Splits each day's particles over its categories. Remainders carry to the next day, so rare
/// categories still add up over the year.
fn deal_axis(
    counts: &[u32],
    size: usize,
    mut shares_of: impl FnMut(usize) -> Vec<(usize, f64)>,
) -> Vec<u8> {
    let mut out = Vec::new();
    let mut owed = vec![0.0; size + 1];
    for (day, &count) in counts.iter().enumerate() {
        let shares = shares_of(day);
        let sum: f64 = shares.iter().map(|share| share.1).sum();
        let sum = if sum == 0.0 { 1.0 } else { sum };
        for &(slot, amount) in &shares {
            owed[slot] += amount / sum * f64::from(count);
        }
        let mut take: Vec<_> = shares
            .iter()
            .map(|&(slot, _)| (slot, owed[slot].floor().max(0.0) as i64))
            .collect();
        let mut left = i64::from(count) - take.iter().map(|item| item.1).sum::<i64>();
        let mut order: Vec<_> = (0..take.len()).collect();
        let rest = |i: usize| owed[take[i].0] - take[i].1 as f64;
        order.sort_by(|&a, &b| rest(b).total_cmp(&rest(a)));
        for i in order.into_iter().take(left.max(0) as usize) {
            take[i].1 += 1;
            left -= 1;
        }
        for (slot, mut n) in take {
            if left < 0 {
                let cut = n.min(-left);
                n -= cut;
                left += cut;
            }
            owed[slot] -= n as f64;
            let slot = if slot == size { NONE } else { slot as u8 };
            out.resize(out.len() + n as usize, slot);
        }
        out.resize(out.len() + left.max(0) as usize, NONE);
    }
    out
}

/// Models worth a ridge: the biggest, plus every month's leader, in the order they took over.
fn ridge_models(snap: &Snapshot) -> Vec<&str> {
    let leaders: HashSet<_> = snap.relay.leaders.iter().map(|(_, id)| id).collect();
    let mut models: Vec<_> = snap.models.iter().collect();
    models.sort_by_key(|model| !leaders.contains(&model.name));
    let mut rows: Vec<_> = models
        .into_iter()
        .take(RIDGE_MODELS)
        .map(|model| {
            let mut seen = 0.0;
            let middle = snap.days.iter().find(|day| {
                seen += day.models.get(&model.name).copied().unwrap_or(0.0);
                seen >= model.tokens / 2.0
            });
            let middle = middle.or(snap.days.last()).map(|day| day.date);
            (middle, model.name.as_str())
        })
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| by_name(a.1, b.1)));
    rows.into_iter().map(|(_, id)| id).collect()
}

/// The particles of a year and what each of them stands for.
pub(crate) struct Field {
    /// How many tokens one stands for.
    pub unit: f64,
    /// The particles of each active day.
    counts: Vec<u32>,
    day: Vec<u16>,
    rank: Vec<u32>,
    tool: Vec<u8>,
    model: Vec<u8>,
    kind: Vec<Kind>,
    pub seed: Vec<[f32; 4]>,
    pub models: Vec<String>,
    /// How many of the models have a ridge.
    pub ridges: usize,
    /// How far into the period each active day is.
    calendar: Vec<i64>,
    span: i64,
}

impl Field {
    pub(crate) fn new(snap: &Snapshot) -> Self {
        let unit = particle_unit(snap.tokens);
        let mut counts = Vec::with_capacity(snap.days.len());
        let (mut running, mut placed) = (0.0, 0);
        for day in &snap.days {
            running += day.tokens / unit;
            let next = (running + 0.5).floor() as u32;
            counts.push(next - placed);
            placed = next;
        }
        let of_day = |(day, &count): (usize, &u32)| (0..count).map(move |rank| (day as u16, rank));
        let (day, rank) = counts.iter().enumerate().flat_map(of_day).unzip();
        let mut random = Random(20_260_101);
        let seed = (0..placed)
            .map(|_| std::array::from_fn(|_| random.next() as f32))
            .collect();
        let ridges = ridge_models(snap);
        let mut models = ridges.clone();
        let others = snap.models.iter().map(|model| model.name.as_str());
        models.extend(others.filter(|id| !ridges.contains(id)));
        models.truncate(DEALT_MODELS);
        let mix_of = |ids: &[&str], day: usize, by_tool: bool| {
            let day = &snap.days[day];
            let mut other = day.tokens;
            let mut shares = Vec::new();
            for (id, &tokens) in if by_tool { &day.tools } else { &day.models } {
                if let Some(slot) = ids.iter().position(|name| name == id) {
                    shares.push((slot, tokens));
                    other -= tokens;
                }
            }
            // Less than a token is only rounding.
            if other >= 1.0 || shares.is_empty() {
                shares.push((ids.len(), other.max(1.0)));
            }
            shares
        };
        let tools: Vec<_> = snap.tools.iter().map(|tool| tool.name.as_str()).collect();
        let kinds = [
            Kind::Read,
            Kind::Write,
            Kind::Fresh,
            Kind::Output,
            Kind::Unknown,
        ];
        let kind = deal_axis(&counts, kinds.len(), |day| {
            let day = &snap.days[day];
            let known = (day.tokens - day.unclassified).max(0.0);
            let fresh = (known - day.read - day.write - day.output).max(0.0);
            let amounts = [day.read, day.write, fresh, day.output, day.unclassified];
            let shares = amounts.into_iter().enumerate();
            shares.filter(|(_, amount)| *amount > 0.0).collect()
        });
        let since = |date: NaiveDate| (date - snap.start).num_days();
        Self {
            unit,
            day,
            rank,
            tool: deal_axis(&counts, tools.len(), |day| mix_of(&tools, day, true)),
            model: deal_axis(&counts, models.len(), |day| mix_of(&models, day, false)),
            kind: kind
                .into_iter()
                .map(|slot| *kinds.get(slot as usize).unwrap_or(&Kind::Unknown))
                .collect(),
            seed,
            ridges: ridges.len(),
            models: models.into_iter().map(str::to_owned).collect(),
            calendar: snap.days.iter().map(|day| since(day.date)).collect(),
            span: (since(snap.end) + 1).max(1),
            counts,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.day.len()
    }

    fn first(&self) -> i64 {
        self.calendar[0]
    }

    fn last(&self) -> i64 {
        self.calendar[self.calendar.len() - 1]
    }

    /// From the first active day to the last.
    fn length(&self) -> f64 {
        (self.last() - self.first()) as f64
    }

    /// The day of a particle in the period.
    fn cal(&self, i: usize) -> f64 {
        self.calendar[self.day[i] as usize] as f64
    }

    fn seed(&self, i: usize) -> [f64; 4] {
        self.seed[i].map(f64::from)
    }

    /// How far a day may blur: a busy year needs smoothing, a first week must keep its days.
    fn blur(&self, most: f64) -> f64 {
        ((self.length() + 1.0) / 120.0 * most).clamp(0.3, most)
    }

    /// The running total on the avenue, `p` of the way down it: its tokens, cost and day.
    pub(crate) fn so_far(&self, snap: &Snapshot, p: f64) -> (f64, f64, NaiveDate) {
        let at = self.first() as f64 + self.length() * p;
        let (mut tokens, mut cost) = (0.0, 0.0);
        for (i, day) in snap.days.iter().enumerate() {
            let cal = self.calendar[i] as f64;
            if cal <= at {
                tokens += day.tokens;
                cost += day.cost;
                continue;
            }
            let before = self.calendar[i.saturating_sub(1)] as f64;
            let share = if cal > before {
                unit((at - before) / (cal - before))
            } else {
                0.0
            };
            tokens += day.tokens * share;
            cost += day.cost * share;
            break;
        }
        let day = (at + 0.5).floor().max(0.0) as u64;
        (tokens.min(snap.tokens), cost, snap.start + Days::new(day))
    }
}

/// The colours of a picture, each from 0 to 1.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Palette {
    pub ink: [f64; 3],
    pub accent: [f64; 3],
    /// In the order of the snapshot's tools.
    pub tools: Vec<[f64; 3]>,
}

impl Palette {
    fn tool(&self, slot: u8) -> [f64; 3] {
        *self.tools.get(slot as usize).unwrap_or(&self.ink)
    }
}

/// What a picture is drawn for.
pub(crate) struct Env<'a> {
    pub snap: &'a Snapshot,
    pub palette: &'a Palette,
    /// Places inside the digits of the opening.
    pub glyph: &'a [[f32; 2]],
    pub size: [f64; 2],
    /// The room of the longest label at the right edge.
    pub gutter: f64,
    /// Whether the chapter's question has been answered.
    pub revealed: bool,
    /// The square picture on the card.
    pub still: bool,
}

impl Env<'_> {
    pub(crate) fn aspect(&self) -> f64 {
        self.size[0] / self.size[1].max(1.0)
    }

    fn narrow(&self) -> bool {
        self.aspect() < 1.1
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Camera {
    pub eye: Point,
    pub look: Point,
    pub shift: [f64; 2],
    pub roll: f64,
    pub fov: f64,
    pub focus: f64,
    pub aperture: f64,
    pub fog: f64,
}

impl Camera {
    /// Circles a point at a distance.
    fn orbit(yaw: f64, pitch: f64, dist: f64, look: Point, aperture: f64, shift: [f64; 2]) -> Self {
        Self {
            eye: [
                look[0] + yaw.sin() * pitch.cos() * dist,
                look[1] + pitch.sin() * dist,
                look[2] + yaw.cos() * pitch.cos() * dist,
            ],
            look,
            shift,
            roll: 0.0,
            fov: FOV,
            focus: dist,
            aperture,
            fog: 0.0,
        }
    }
}

/// What a label in the picture names.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum Mark {
    First,
    Peak,
    Dearest,
    Tool(usize),
    Model(usize),
    PeakDay,
    UsualDay,
    Project(usize),
    CacheRead,
    CacheWrite,
    Fresh,
    Written,
    Paid,
    Bought,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Side {
    Top,
    Bottom,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Anchor {
    pub mark: Mark,
    pub at: Point,
    pub side: Side,
    /// The seconds before it shows.
    pub after: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Tick {
    Day(NaiveDate),
    Month(NaiveDate),
    Hour(u32),
}

/// Where the particles of a picture are, as the graphics card takes them.
#[derive(Default)]
pub(crate) struct Particles {
    /// The place and the size.
    pub pos: Vec<[f32; 4]>,
    /// The colour and the light.
    pub col: Vec<[f32; 4]>,
    pub delay: Vec<f32>,
    /// Where they come from when nothing was on before.
    pub origin: Option<[Vec<[f32; 4]>; 2]>,
}

impl Particles {
    fn new(field: &Field) -> Self {
        Self {
            pos: vec![[0.0; 4]; field.len()],
            col: vec![[0.0; 4]; field.len()],
            delay: vec![0.0; field.len()],
            origin: None,
        }
    }

    fn put(&mut self, i: usize, at: Point, size: f64, color: [f64; 3], light: f64) {
        self.pos[i] = [at[0], at[1], at[2], size].map(|v| v as f32);
        self.col[i] = [color[0], color[1], color[2], light].map(|v| v as f32);
    }
}

/// A tunnel the particles stream through along z.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Flow {
    pub near: f64,
    pub length: f64,
    pub speed: f64,
}

/// A picture within a chapter. Those of one chapter play in order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Beat {
    Open,
    Avenue,
    Skyline,
    Agent,
    Tools,
    Models,
    Clock,
    Peak,
    Projects,
    Output,
    Value,
    Limb,
    Eclipse,
    Finale,
}

impl Beat {
    /// The pictures of a chapter with this much to show.
    pub(crate) fn of(chapter: Chapter, snap: &Snapshot) -> &'static [Self] {
        match chapter {
            Chapter::Open => &[Self::Open],
            Chapter::Year if snap.days.len() < 4 => &[Self::Skyline],
            Chapter::Year => &[Self::Avenue, Self::Skyline],
            Chapter::Agent => &[Self::Agent],
            Chapter::Tools => &[Self::Tools],
            Chapter::Models => &[Self::Models],
            Chapter::Clock => &[Self::Clock],
            Chapter::Peak => &[Self::Peak],
            Chapter::Projects => &[Self::Projects],
            Chapter::Output => &[Self::Output],
            Chapter::Value => &[Self::Value],
            Chapter::Finale => &[Self::Limb, Self::Eclipse, Self::Finale],
        }
    }

    /// One picture further on, so its lines stay.
    pub(crate) fn same_cast(self, other: Self) -> bool {
        let cast = [Self::Limb, Self::Eclipse, Self::Finale];
        cast.contains(&self) && cast.contains(&other)
    }

    /// Runs along x, so what comes out of a tunnel is it from the start.
    pub(crate) fn is_stream(self) -> bool {
        matches!(self, Self::Tools | Self::Models)
    }
}

/// When the last day is in and the eclipse shines out.
pub(crate) const LIT: f64 = 2.6;

/// Everything about a picture but its particles.
pub(crate) struct Shape {
    pub beat: Beat,
    pub anchors: Vec<Anchor>,
    pub ticks: Vec<(Tick, Point, f64)>,
    /// Hairlines as pairs of points with their light.
    pub lines: Vec<[f32; 4]>,
    pub mirror: f64,
    /// How long it plays before the next one.
    pub seconds: f64,
    pub flow: Option<Flow>,
    /// The top of each active day's tower.
    pub towers: Vec<Point>,
    /// By the seconds it has been on and how far the way out of the tunnel is.
    camera: Box<dyn Fn(f64, f64) -> Camera + Send>,
}

impl Shape {
    fn new(beat: Beat, camera: impl Fn(f64, f64) -> Camera + Send + 'static) -> Self {
        Self {
            beat,
            anchors: Vec::new(),
            ticks: Vec::new(),
            lines: Vec::new(),
            mirror: 0.0,
            seconds: 5.0,
            flow: None,
            towers: Vec::new(),
            camera: Box::new(camera),
        }
    }

    pub(crate) fn camera(&self, t: f64, rush: f64) -> Camera {
        (self.camera)(t, rush)
    }

    /// How far down the avenue the camera is.
    pub(crate) fn progress(&self, t: f64) -> f64 {
        avenue_progress(t, self.seconds)
    }

    /// How fast a tunnel runs; it gathers pace while it is watched.
    pub(crate) fn pace(t: f64) -> f64 {
        0.8 + 0.9 * ease(t / 9.0)
    }

    /// How much of the year is around the eclipse. `None` when it isn't counting.
    pub(crate) fn tally(&self, t: f64) -> Option<f64> {
        (self.beat == Beat::Eclipse).then(|| unit((t - 0.6) / (LIT - 0.6)))
    }

    /// All of the eclipse shines out once the last day is in.
    pub(crate) fn flare(&self, t: f64) -> f64 {
        match self.beat {
            Beat::Eclipse if t < LIT => ease((t - LIT + 0.4) / 0.4),
            Beat::Eclipse => ((LIT - t) * 1.9).exp(),
            _ => 0.0,
        }
    }

    fn line(&mut self, a: Point, b: Point, light: f64) {
        for at in [a, b] {
            let point = [at[0], at[1], at[2], light];
            self.lines.push(point.map(|v| v as f32));
        }
    }

    fn anchor(&mut self, mark: Mark, at: Point, side: Side, after: f64) {
        self.anchors.push(Anchor {
            mark,
            at,
            side,
            after,
        });
    }

    fn months(&mut self, months: Vec<(NaiveDate, f64)>, at: impl Fn(f64) -> Point) {
        let ticks = months
            .into_iter()
            .map(|(month, x)| (Tick::Month(month), at(x), 1.2));
        self.ticks.extend(ticks);
    }
}

/// The picture of a beat.
pub(crate) fn form(beat: Beat, field: &Field, env: &Env) -> (Shape, Particles) {
    let make = match beat {
        Beat::Open => open,
        Beat::Avenue => avenue,
        Beat::Skyline => skyline,
        Beat::Agent => agent,
        Beat::Tools => tools,
        Beat::Models => models,
        Beat::Clock => clock,
        Beat::Peak => peak,
        Beat::Projects => projects,
        Beat::Output => output,
        Beat::Value => value,
        Beat::Limb => limb,
        Beat::Eclipse => eclipse,
        Beat::Finale => finale,
    };
    make(field, env)
}

fn even_sphere(i: u32, n: u32) -> Point {
    let y = 1.0 - (2.0 * f64::from(i) + 1.0) / f64::from(n);
    let r = (1.0 - y * y).max(0.0).sqrt();
    let theta = f64::from(i) * 2.399_963_229_728_653;
    [theta.cos() * r, y, theta.sin() * r]
}

fn on_sphere(a: f64, b: f64) -> Point {
    let y = 1.0 - 2.0 * a;
    let r = (1.0 - y * y).max(0.0).sqrt();
    [(b * TAU).cos() * r, y, (b * TAU).sin() * r]
}

/// One light, up and to the left, gives every sphere the same form.
fn lit(p: Point) -> f64 {
    unit(p[0] * -0.48 + p[1] * 0.62 + p[2] * 0.62).powf(1.3)
}

/// A curve between its days, rounded: a short history would otherwise show its corners.
fn sample(curve: &[f64], x: f64) -> f64 {
    let at = x.clamp(0.0, (curve.len() - 1) as f64);
    if curve.len() < 2 {
        return curve[0];
    }
    let i = (at.floor() as usize).min(curve.len() - 2);
    let t = at - i as f64;
    lerp(curve[i], curve[i + 1], t * t * (3.0 - 2.0 * t))
}

/// Daily amounts, smoothed so a band has a readable edge.
fn smoothed(field: &Field, amount: impl Fn(usize) -> f64, sigma: f64) -> Vec<f64> {
    let span = field.span as usize;
    let mut raw = vec![0.0; span];
    for (day, &cal) in field.calendar.iter().enumerate() {
        raw[cal as usize] += amount(day);
    }
    let reach = (sigma * 2.6).ceil() as i64;
    let kernel: Vec<_> = (-reach..=reach)
        .map(|k| (-(k as f64 / sigma).powi(2) / 2.0).exp())
        .collect();
    let sum: f64 = kernel.iter().sum();
    let at = |x: i64| raw[x.clamp(0, span as i64 - 1) as usize];
    let blurred = |x| {
        let parts = (-reach..=reach).zip(&kernel);
        parts.map(|(k, part)| at(x + k) * part / sum).sum()
    };
    (0..span as i64).map(blurred).collect()
}

fn most(values: &[f64]) -> f64 {
    values.iter().copied().fold(f64::MIN, f64::max)
}

/// Places days along a line from the first active day to the last, and the months on it.
fn timeline(
    field: &Field,
    snap: &Snapshot,
    width: f64,
) -> (impl Fn(f64) -> f64 + use<>, Vec<(NaiveDate, f64)>) {
    let from = field.first() - if field.length() < 14.0 { 1 } else { 2 };
    let to = (from + 1).max(field.last() + 1);
    let length = (to - from) as f64;
    let place = move |cal: f64| (((cal - from as f64) / length).clamp(-0.01, 1.01) - 0.5) * width;
    let days = (from..=to).map(|cal| (snap.start + chrono::TimeDelta::days(cal), cal as f64));
    let months = days
        .filter(|(date, _)| date.day() == 1)
        .map(|(date, cal)| (date, place(cal)));
    let months = months.collect();
    (place, months)
}

/// Half the world height a camera sees at distance one.
fn half_view() -> f64 {
    (FOV / 2.0).tan()
}

fn fit_distance(half_width: f64, half_height: f64, aspect: f64) -> f64 {
    (half_height / half_view()).max(half_width / (half_view() * aspect))
}

/// Sets a solid beside the copy on a wide stage, above it on a tall one, and clear of the
/// header and the bar, which keep their size. `reach` is its height from its centre, and
/// `labels` the room over it.
fn beside(
    env: &Env,
    half_width: f64,
    half_height: f64,
    reach: f64,
    labels: f64,
) -> (f64, [f64; 2]) {
    let narrow = env.narrow();
    let height = env.size[1];
    let top = 1.0 - (112.0 + labels * 2.0) / height;
    let foot = if narrow { -0.27 } else { 128.0 / height - 1.0 };
    let half = (fit_distance(half_width, half_height, env.aspect()) * half_view())
        .max(reach * 2.0 / (top - foot));
    let (across, up): (_, f64) = if narrow { (0.0, 0.28) } else { (0.3, 0.06) };
    let up = up.max(foot + reach / half).min(top - reach / half);
    (half / half_view(), [across, up])
}

/// The period spelled out in particles.
fn open(field: &Field, env: &Env) -> (Shape, Particles) {
    let mut f = Particles::new(field);
    let Palette { ink, accent, .. } = *env.palette;
    let mut origin = [Vec::new(), Vec::new()];
    for i in 0..field.len() {
        let [a, b, c, d] = field.seed(i);
        if a < 0.05 || env.glyph.is_empty() {
            let theta = b * TAU;
            let r = 1.4 + c * 4.0;
            let at = [theta.cos() * r, (d - 0.5) * 3.4, theta.sin() * r - 1.0];
            f.put(i, at, 0.007, ink, 0.22);
        } else {
            let points = env.glyph.len();
            let g = env.glyph[((b * points as f64) as usize).min(points - 1)].map(f64::from);
            let depth = (c - 0.5) * 0.3;
            let at = [g[0] + (d - 0.5) * 0.006, g[1] + (a - 0.5) * 0.006, depth];
            let color = mix(ink, accent, unit(0.5 - depth * 3.0) * 0.7);
            f.put(i, at, 0.0062, color, 0.2 + 0.32 * unit(0.5 + depth * 3.4));
        }
        f.delay[i] = (c * 0.9) as f32;
        let p = on_sphere(b, c);
        let r = 1.1 + d * d * 5.0;
        origin[0].push([p[0] * r * 1.5, p[1] * r * 0.8, p[2] * r, 0.006].map(|v| v as f32));
        let [red, green, blue, _] = f.col[i];
        origin[1].push([red, green, blue, 0.0]);
    }
    f.origin = Some(origin);
    let narrow = env.narrow();
    let dist = fit_distance(if narrow { 1.34 } else { 1.42 }, 0.9, env.aspect());
    let shape = Shape::new(Beat::Open, move |t, _| {
        let yaw = 0.3 * (t * 0.22 - 0.6).sin();
        let pitch = 0.05 + 0.05 * (t * 0.17).sin();
        let shift = [0.0, if narrow { 0.26 } else { 0.12 }];
        let dist = dist * (1.06 - 0.1 * ease(t / 9.0));
        Camera::orbit(yaw, pitch, dist, [0.0; 3], 0.016, shift)
    });
    (shape, f)
}

/// A hollow shaft for each day: its points around the edge of a square plan.
struct Towers {
    side: u32,
    ring: u32,
    levels: u32,
}

impl Towers {
    fn new(field: &Field) -> Self {
        let busiest = field.counts.iter().copied().max().unwrap_or(1);
        let ring = |side: u32| 4 * (side - 1);
        let mut side = 4;
        while busiest > 120 * ring(side) {
            side += 1;
        }
        let ring = ring(side);
        Self {
            side,
            ring,
            levels: busiest.div_ceil(ring).max(1),
        }
    }

    /// Where on the plan a particle is, its level, and whether that is the top.
    fn spot(&self, field: &Field, i: usize) -> ([f64; 2], f64, bool) {
        let slot = field.rank[i] % self.ring;
        let last = self.side - 1;
        let step = slot % last;
        let [x, z] = match slot / last {
            0 => [step, 0],
            1 => [last, step],
            2 => [last - step, last],
            _ => [0, last - step],
        }
        .map(|v| f64::from(v) / f64::from(last) - 0.5);
        let level = field.rank[i] / self.ring;
        let top = (field.counts[field.day[i] as usize] - 1) / self.ring;
        ([x, z], f64::from(level), level >= top)
    }
}

const AVENUE_STEP: f64 = 0.17;

fn avenue_progress(t: f64, seconds: f64) -> f64 {
    let x = unit((t - 0.5) / (seconds - 0.5));
    x * x * (3.0 - 2.0 * x) * 0.6 + x * 0.4
}

/// An avenue with one tower a day.
fn avenue(field: &Field, env: &Env) -> (Shape, Particles) {
    let mut f = Particles::new(field);
    let Palette { ink, accent, .. } = *env.palette;
    let towers = Towers::new(field);
    let rise = 2.7 / f64::from(towers.levels);
    let along = |cal: i64| -((cal / 2) as f64) * AVENUE_STEP;
    for i in 0..field.len() {
        let cal = field.calendar[field.day[i] as usize];
        let ([ex, ez], level, top) = towers.spot(field, i);
        let y = level * rise;
        let side = if cal % 2 == 0 { -0.42 } else { 0.42 };
        let at = [side + ex * 0.2, y, along(cal) + ez * 0.12];
        let (color, light) = if top {
            (accent, 0.95)
        } else {
            (ink, 0.3 + 0.3 * unit(y / 1.6))
        };
        f.put(i, at, 0.0085, color, light);
        let wait = unit((cal - field.first()) as f64 / 60.0);
        f.delay[i] = (field.seed(i)[0] * 0.35 + 0.35 * wait) as f32;
    }
    let (from, to) = (along(field.first()), along(field.last()));
    let seconds = (2.8 + field.length() * 0.05).clamp(3.0, 7.4);
    let mut shape = Shape::new(Beat::Avenue, move |t, _| {
        let p = avenue_progress(t, seconds);
        let z = lerp(from + 2.2, to + 1.5, p);
        Camera {
            eye: [0.05 * (t * 0.8).sin(), lerp(0.34, 1.0, ease(p)), z],
            look: [
                0.05 * (t * 0.8 + 1.0).sin(),
                lerp(0.3, 0.92, ease(p)),
                z - 3.0,
            ],
            roll: 0.03 * (t * 0.6).sin(),
            fov: FOV * 1.75,
            focus: 3.2,
            aperture: 0.02,
            shift: [0.0; 2],
            fog: 0.16,
        }
    });
    shape.mirror = 0.32;
    shape.seconds = seconds;
    (shape, f)
}

/// The whole city.
fn skyline(field: &Field, env: &Env) -> (Shape, Particles) {
    let mut f = Particles::new(field);
    let Palette { ink, accent, .. } = *env.palette;
    let snap = env.snap;
    let towers = Towers::new(field);
    let rise = 1.15 / f64::from(towers.levels);
    // Three weeks or less stand in one row; a longer stretch is a calendar.
    let row = field.length() < 21.0;
    let deepest = if row { 1 } else { 7 };
    // The city begins in the first active month; empty land before it says nothing.
    let opening = month_of(snap.days[0].date) - snap.start;
    let from = if row {
        field.first()
    } else {
        opening.num_days().max(0)
    };
    let date = |cal: i64| snap.start + chrono::TimeDelta::days(cal);
    let sunday = i64::from(date(from).weekday().num_days_from_sunday());
    let pad = if row { 0 } else { sunday } - from;
    let last = if row { field.last() + 1 } else { field.span };
    let weeks = (last + pad + deepest - 1) / deepest;
    let wide = weeks as f64;
    let cell = if row {
        (3.6 / wide).min(0.42)
    } else {
        (4.5 / wide).min(0.19)
    };
    let spot = |cal: i64| {
        let [week, day] = [(cal + pad) / deepest, (cal + pad) % deepest].map(|v| v as f64);
        let x = (week - (wide - 1.0) / 2.0) * cell;
        (x, (day - (deepest as f64 - 1.0) / 2.0) * cell * 1.12)
    };
    // Dots packed closer than they are wide would burn out.
    let calm = (26.0 / f64::from(towers.ring)).sqrt().min(1.0);
    for i in 0..field.len() {
        let cal = field.calendar[field.day[i] as usize];
        let (x, z) = spot(cal);
        let ([ex, ez], level, top) = towers.spot(field, i);
        let y = level * rise;
        let (color, light) = if top {
            (accent, 0.8)
        } else {
            (ink, 0.11 + 0.22 * unit(y / 0.7))
        };
        let at = [x + ex * cell * 0.62, y, z + ez * cell * 0.62];
        f.put(i, at, 0.0074, color, light * calm);
        let wait = unit((cal - field.first()) as f64 / field.length().max(1.0));
        f.delay[i] = (wait * 0.7 + field.seed(i)[0] * 0.2) as f32;
    }
    let half = wide / 2.0 * cell + cell * 0.2;
    let deep = if row { 0.62 } else { 4.0 } * cell * 1.12;
    let narrow = env.narrow();
    let dist = fit_distance(half * 1.13 + 0.05, 1.5, env.aspect());
    let mut shape = Shape::new(Beat::Skyline, move |t, _| {
        let yaw = -0.42 + 0.1 * (t * 0.16).sin();
        let shift = if narrow { [0.0, 0.05] } else { [0.06, 0.1] };
        let dist = dist * (1.0 - 0.05 * ease(t / 8.0));
        Camera::orbit(yaw, 0.4, dist, [0.0, 0.2, 0.0], 0.01, shift)
    });
    shape.mirror = 0.16;
    let top = |day: usize| {
        let (x, z) = spot(field.calendar[day]);
        [
            x,
            f64::from(field.counts[day].div_ceil(towers.ring)) * rise,
            z,
        ]
    };
    shape.towers = (0..snap.days.len()).map(top).collect();
    let at = |date| snap.days.iter().position(|day| day.date == date);
    shape.anchor(Mark::First, shape.towers[0], Side::Top, 1.6);
    let dearest = snap.cost.as_ref().map(|cost| cost.dearest.0);
    let dearest = dearest.filter(|date| *date != snap.peak.date);
    for (mark, day, after) in [
        (Mark::Peak, Some(snap.peak.date), 1.9),
        (Mark::Dearest, dearest, 2.1),
    ] {
        if let Some(day) = day.and_then(at) {
            shape.anchor(mark, shape.towers[day], Side::Top, after);
        }
    }
    shape.line([-half, 0.0, -deep], [half, 0.0, -deep], 0.16);
    shape.line([-half, 0.0, deep], [half, 0.0, deep], 0.3);
    let stride = (weeks + 7) / 8;
    for cal in from..(from + weeks * deepest).min(field.span) {
        let day = date(cal);
        if row {
            if (cal - from) % stride == 0 {
                let at = [spot(cal).0, 0.0, 0.95 * cell];
                shape.ticks.push((Tick::Day(day), at, 1.2));
            }
        } else if day.day() == 1 {
            let x = spot(cal).0 + cell;
            shape
                .ticks
                .push((Tick::Month(day), [x, 0.0, 5.4 * cell], 1.2));
            let x = x - cell / 2.0;
            shape.line([x, 0.0, -deep], [x, 0.0, deep + cell * 0.35], 0.14);
        }
    }
    (shape, f)
}

const LANES: Flow = Flow {
    near: 2.4,
    length: 17.0,
    speed: 1.9,
};

/// As many lanes as ran at once, streaming past.
fn agent(field: &Field, env: &Env) -> (Shape, Particles) {
    let mut f = Particles::new(field);
    let Palette { ink, accent, .. } = *env.palette;
    let ran = env.snap.agent.as_ref().map_or(0.0, |a| a.max_concurrent);
    let known = if ran > 1.0 {
        ran.min(96.0) as usize
    } else {
        12
    };
    // A handful of lanes are drawn as bundles, so they still fill the tunnel.
    let strands = ((15.0 / known as f64 + 0.5).floor() as usize).max(1);
    let lanes = known * strands;
    let mut random = Random(7);
    let dashes: Vec<Vec<(f64, f64)>> = (0..lanes)
        .map(|_| {
            let mut row = Vec::new();
            let mut z = random.next() * 1.5;
            while z < LANES.length {
                let length = 0.5 + random.next() * random.next() * 5.0;
                row.push((z, length.min(LANES.length - z)));
                z += length + 0.35 + random.next() * 1.4;
            }
            row
        })
        .collect();
    // Each lane carries one tool, as many lanes as its share, scattered around the tunnel.
    let mut shares: Vec<(u8, f64, f64)> = Vec::new();
    for &slot in &field.tool {
        let part = 1.0 / field.len() as f64;
        if let Some(share) = shares.iter_mut().find(|share| share.0 == slot) {
            share.2 += part;
        } else {
            shares.push((slot, 0.0, part));
        }
    }
    let mut before = 0.0;
    for share in &mut shares {
        share.1 = before;
        before += share.2;
    }
    let mut order: Vec<_> = (0..lanes).collect();
    for i in (1..lanes).rev() {
        order.swap(i, (random.next() * (i + 1) as f64) as usize);
    }
    for i in 0..field.len() {
        let [a, b, c, d] = field.seed(i);
        let own = shares.iter().find(|share| share.0 == field.tool[i]);
        let turn = own.map_or(0.0, |(_, before, part)| unit(before + a * part)) * lanes as f64;
        let lane = order[(turn as usize).min(lanes - 1)];
        let row = &dashes[lane];
        let (start, length) = row[((b * row.len() as f64) as usize).min(row.len() - 1)];
        let strand = ((lane % strands) as f64 + 0.5) / strands as f64;
        let theta = ((lane / strands) as f64 + strand * 0.6) / known as f64 * TAU;
        let along = c.powf(0.6);
        let spread = 0.02 * (1.35 - along);
        let radius = 1.0 + (((lane * 7) % 5) as f64 - 2.0) * 0.13;
        let at = [
            theta.cos() * radius + (d - 0.5) * spread,
            theta.sin() * radius + (turn % 1.0 - 0.5) * spread,
            LANES.near - LANES.length + start + length * along,
        ];
        let (size, light) = if along > 0.96 {
            (0.012, 1.3)
        } else {
            (0.0088, 0.14 + 0.62 * along * along)
        };
        f.put(i, at, size, mix(accent, ink, along * along), light);
        f.delay[i] = (b * 0.5) as f32;
    }
    let narrow = env.narrow();
    let mut shape = Shape::new(Beat::Agent, move |t, rush| {
        let calm = 1.0 - rush;
        let eye = [0.16 * (t * 0.21).sin(), 0.1 * (t * 0.17).cos()];
        Camera {
            eye: [eye[0] * calm, eye[1] * calm, 1.5],
            look: [0.12 * calm, 0.06 * calm, -6.0],
            roll: t * 0.035 + rush * 0.12,
            fov: FOV * (1.9 + 0.75 * rush),
            focus: 3.4,
            aperture: 0.007,
            shift: if narrow { [0.0, 0.12] } else { [0.16, 0.08] },
            fog: 0.12 - 0.05 * rush,
        }
    });
    shape.flow = Some(LANES);
    (shape, f)
}

/// One river, a band per tool.
fn tools(field: &Field, env: &Env) -> (Shape, Particles) {
    let mut f = Particles::new(field);
    let (snap, palette) = (env.snap, env.palette);
    let narrow = env.narrow();
    let curve = |tool: &super::Share| {
        let amount = |day: usize| snap.days[day].tools.get(&tool.name).copied();
        smoothed(field, |day| amount(day).unwrap_or(0.0), field.blur(4.5))
    };
    let bands: Vec<_> = snap.tools.iter().map(curve).collect();
    // The biggest band holds the middle; the rest alternate outwards.
    let mut order: Vec<_> = (0..bands.len() as i64).collect();
    order.sort_by_key(|&slot| if slot % 2 == 0 { slot } else { -slot });
    let total: Vec<f64> = (0..field.span as usize)
        .map(|x| bands.iter().map(|band| band[x]).sum())
        .collect();
    let scale = 1.42 / most(&total);
    let width = if narrow { 2.0 } else { 3.3 };
    let (place, months) = timeline(field, snap, width);
    let mut base = vec![vec![0.0; total.len()]; bands.len()];
    for (x, total) in total.iter().enumerate() {
        let mut y = -(total * scale) / 2.0;
        for &slot in &order {
            base[slot as usize][x] = y;
            y += bands[slot as usize][x] * scale;
        }
    }
    let end = field.last() as usize;
    for i in 0..field.len() {
        let [a, b, c, d] = field.seed(i);
        let cal = field.cal(i);
        let at = cal + (a + b - 1.0) * field.blur(1.6).max(0.9);
        let at = at.clamp(0.0, end as f64 + 0.5);
        let slot = field.tool[i] as usize;
        let Some(band) = bands.get(slot) else {
            let at = [place(at), (c - 0.5) * 2.0, -1.5 - d];
            f.put(i, at, 0.006, palette.ink, 0.05);
            continue;
        };
        let height = sample(band, at) * scale;
        let edge = (c - 0.5).abs() * 2.0;
        let depth = 0.08 + sample(&total, at) * scale * 0.5;
        let spot = [
            place(at),
            sample(&base[slot], at) + c * height,
            (d - 0.5) * depth * (1.0 - edge * edge * 0.7),
        ];
        f.put(
            i,
            spot,
            0.0064,
            palette.tool(slot as u8),
            0.2 + 0.3 * edge.powi(3),
        );
        let wait = unit((cal - field.first() as f64) / field.span as f64);
        f.delay[i] = (wait * 1.1 + b * 0.25) as f32;
    }
    // The names stand right of the river and keep their size, so all of it is centred.
    let half_width = width / 2.0 + 0.12;
    let share = (env.gutter / env.size[0].max(1.0)).min(0.5);
    let dist = fit_distance(half_width / (1.0 - share), 1.2, env.aspect());
    let shift = [-share, if narrow { 0.24 } else { 0.2 }];
    let mut shape = Shape::new(Beat::Tools, move |t, _| {
        let yaw = 0.15 * (t * 0.17).cos();
        Camera::orbit(yaw, 0.08, dist, [0.0; 3], 0.01, shift)
    });
    let named = snap.tools.iter().take(if narrow { 4 } else { 7 });
    for (slot, _) in named.take_while(|tool| tool.pct >= 0.5).enumerate() {
        let y = base[slot][end] + bands[slot][end] * scale / 2.0;
        let at = [width / 2.0 + 0.03, y, 0.0];
        shape.anchor(Mark::Tool(slot), at, Side::Right, 1.6 + slot as f64 * 0.1);
    }
    let floor = -0.92;
    let half = width / 2.0;
    shape.line([-half, floor, 0.0], [half, floor, 0.0], 0.2);
    for &(_, x) in &months {
        shape.line([x, floor, 0.0], [x, floor + 0.035, 0.0], 0.4);
    }
    shape.months(months, |x| [x, floor - 0.07, 0.0]);
    (shape, f)
}

/// A ridge per model, in the order they took over.
fn models(field: &Field, env: &Env) -> (Shape, Particles) {
    let mut f = Particles::new(field);
    let snap = env.snap;
    let Palette { ink, accent, .. } = *env.palette;
    let narrow = env.narrow();
    let rows = field.ridges;
    let ids = &field.models[..rows];
    let curve = |id: &String| {
        let amount = |day: usize| snap.days[day].models.get(id).copied();
        smoothed(field, |day| amount(day).unwrap_or(0.0), field.blur(3.2))
    };
    let mut curves: Vec<_> = ids.iter().map(curve).collect();
    // A square root keeps the early, smaller models tall enough to be seen.
    let highest = curves
        .iter()
        .map(|curve| most(curve))
        .fold(f64::MIN, f64::max);
    for v in curves.iter_mut().flatten() {
        *v = (*v / highest).sqrt() * 0.72;
    }
    let width = if narrow { 2.2 } else { 3.5 };
    let (place, months) = timeline(field, snap, width);
    let gap = (2.5 / rows.max(1) as f64).min(0.42);
    let depth = |row: usize| (row as f64 - (rows as f64 - 1.0) / 2.0) * gap;
    let leads: Vec<_> = snap
        .days
        .iter()
        .map(|day| {
            let month = month_of(day.date);
            let leader = snap.relay.leaders.iter().find(|(at, _)| *at == month);
            leader.and_then(|(_, leader)| ids.iter().position(|id| id == leader))
        })
        .collect();
    for i in 0..field.len() {
        let [a, b, c, d] = field.seed(i);
        let day = field.day[i] as usize;
        let cal = field.cal(i);
        let row = field.model[i] as usize;
        let at = cal + (a + b - 1.0) * field.blur(1.5).max(0.9);
        let at = at.clamp(0.0, field.last() as f64 + 0.5);
        if row >= rows {
            f.delay[i] = (c * 0.5) as f32;
            let at = [place(at), -0.012 * c, (d - 0.5) * gap * (rows as f64 + 1.2)];
            f.put(i, at, 0.005, ink, 0.07);
            continue;
        }
        let wait = unit((cal - field.first() as f64) / field.span as f64);
        f.delay[i] = (row as f64 * 0.13 + wait * 0.6 + b * 0.15) as f32;
        let height = sample(&curves[row], at);
        let crest = c > 0.66;
        let leads = leads[day] == Some(row);
        let up = if crest {
            1.0 - (1.0 - c) * 0.02
        } else {
            (c / 0.66).sqrt()
        };
        let light = match (crest, leads) {
            (true, true) => 0.85,
            (true, false) => 0.4,
            (false, true) => 0.24,
            (false, false) => 0.1,
        };
        f.put(
            i,
            [place(at), height * up, depth(row) + (d - 0.5) * 0.02],
            if crest { 0.0068 } else { 0.0056 },
            if leads { accent } else { ink },
            light,
        );
    }
    let half = width / 2.0;
    let dist = fit_distance(half + 0.3, 1.31, env.aspect()) * 1.12;
    let shift = if narrow { [0.0, 0.16] } else { [0.1, 0.13] };
    let mut shape = Shape::new(Beat::Models, move |t, _| {
        let yaw = 0.34 + 0.12 * (t * 0.16).sin();
        Camera::orbit(yaw, 0.4, dist, [0.0, 0.2, 0.0], 0.007, shift)
    });
    for (row, curve) in curves.iter().enumerate() {
        let top = most(curve);
        let day = curve.iter().position(|v| *v == top).unwrap_or(0) as f64;
        let at = [place(day), top + 0.02, depth(row)];
        shape.anchor(Mark::Model(row), at, Side::Top, 1.3 + row as f64 * 0.13);
        let z = depth(row);
        shape.line([-half, 0.0, z], [half, 0.0, z], 0.12);
    }
    let front = depth(rows - 1) + gap * 0.8;
    for &(_, x) in &months {
        shape.line([x, 0.0, depth(0)], [x, 0.0, front], 0.1);
    }
    shape.months(months, |x| [x, 0.0, front + 0.14]);
    (shape, f)
}

fn dial_angle(hour: f64) -> f64 {
    FRAC_PI_2 - hour / 24.0 * TAU
}

/// Sessions by the minute they began.
fn clock(field: &Field, env: &Env) -> (Shape, Particles) {
    let mut f = Particles::new(field);
    let Palette { ink, accent, .. } = *env.palette;
    if let Some(clock) = env.snap.clock.as_ref().filter(|_| env.revealed) {
        // Sparse clocks use wider bins, so a beam still means more than one session.
        let merge = match clock.count {
            1500.. => 1,
            300.. => 3,
            _ => 6,
        };
        let bins: Vec<u32> = clock
            .bins
            .chunks(merge)
            .map(|bins| bins.iter().sum())
            .collect();
        let size = (CLOCK_BINS / merge) as f64;
        let busiest = f64::from(bins.iter().copied().max().unwrap_or(1));
        let mut sum = 0;
        let edges: Vec<_> = bins
            .iter()
            .map(|count| {
                sum += count;
                f64::from(sum)
            })
            .collect();
        for i in 0..field.len() {
            let [a, b, c, d] = field.seed(i);
            // Even spacing over the running count deals every session the same share.
            let target = (i as f64 + a) / field.len() as f64 * clock.count as f64;
            let bin = edges.partition_point(|edge| *edge <= target);
            let bin = bin.min(bins.len() - 1);
            let hot = bin * 24 / bins.len() == clock.peak_hour;
            let place = (bin as f64 + 0.5 + (b - 0.5) * 0.56) / size;
            let theta = FRAC_PI_2 - place * TAU;
            let r = DIAL + 0.03 + c * 0.66 * (f64::from(bins[bin]) / busiest);
            let at = [theta.cos() * r, theta.sin() * r, (d - 0.5) * 0.06];
            let (color, light) = if hot { (accent, 0.34) } else { (ink, 0.15) };
            f.put(i, at, 0.0056, color, light + 0.12 * c);
            f.delay[i] = (bin as f64 / size * 0.9 + c * 0.25) as f32;
        }
    } else {
        for i in 0..field.len() {
            let [a, b, c, d] = field.seed(i);
            let theta = a * TAU;
            let tube = 0.016 * b.sqrt();
            let r = DIAL + (c * TAU).cos() * tube;
            let at = [theta.cos() * r, theta.sin() * r, (c * TAU).sin() * tube];
            f.put(i, at, 0.0052, ink, 0.07);
            f.delay[i] = (d * 0.5) as f32;
        }
    }
    let (dist, shift) = beside(env, 1.32, 1.42, DIAL + 0.7, 0.0);
    let mut shape = Shape::new(Beat::Clock, move |t, _| {
        let yaw = 0.06 * (t * 0.3).sin();
        Camera::orbit(yaw, 0.03, dist, [0.0; 3], 0.006, shift)
    });
    for hour in 0..24 {
        let theta = dial_angle(f64::from(hour));
        let on = |r: f64| [theta.cos() * r, theta.sin() * r, 0.0];
        let (inner, light) = if hour % 6 == 0 {
            shape.ticks.push((Tick::Hour(hour), on(DIAL * 0.84), 0.5));
            (0.925, 0.7)
        } else {
            (0.955, 0.3)
        };
        shape.line(on(DIAL * inner), on(DIAL * 0.985), light);
    }
    (shape, f)
}

/// The biggest day beside a typical one, everything else as sky.
fn peak(field: &Field, env: &Env) -> (Shape, Particles) {
    let mut f = Particles::new(field);
    let (snap, palette) = (env.snap, env.palette);
    let narrow = env.narrow();
    let peak = &snap.peak;
    let main = snap.days.iter().position(|day| day.date == peak.date);
    let main = main.unwrap_or(0);
    let off = |day: usize| (snap.days[day].tokens - peak.median).abs();
    let usual = (0..snap.days.len())
        .filter(|&day| day != main)
        .fold(None, |best, day| match best {
            Some(best) if off(day) >= off(best) => Some(best),
            _ => Some(day),
        })
        .unwrap_or(main);
    // Both globes carry their particles at one spacing, so area compares the days.
    let count = |day: usize| f64::from(field.counts[day].max(1));
    let share = (count(usual) / count(main)).sqrt();
    // Two days of a size both need room above the copy.
    let alike = if narrow {
        0.0
    } else {
        ease((share - 0.4) / 0.4)
    };
    let big = 0.94 - 0.24 * alike;
    let small = big * share;
    let [centre, other] = if narrow {
        let centre = [0.12, 0.0, 0.0];
        [centre, [centre[0] - big - small - 0.3, 0.3, 0.1]]
    } else {
        let centre = [0.34, 0.27 * alike, 0.0];
        let x = centre[0] - big - small - 0.4;
        [centre, [x, centre[1] + big - small - 0.12, 0.1]]
    };
    let grain = (0.5 * big * (4.0 * PI / count(main)).sqrt()).min(0.05);
    for i in 0..field.len() {
        let s = field.seed(i);
        let day = field.day[i] as usize;
        if day != main && day != usual {
            let p = on_sphere(s[0], s[1]).map(|v| v * (5.0 + s[2] * 7.0));
            f.put(i, p, 0.012, palette.ink, 0.3 * (0.3 + s[3]));
            f.delay[i] = (s[3] * 0.35) as f32;
            continue;
        }
        let (at, radius, color) = if day == main {
            (centre, big, palette.tool(field.tool[i]))
        } else {
            (other, small, palette.ink)
        };
        let p = even_sphere(field.rank[i], field.counts[day]);
        let light = if p[2] < -0.05 {
            0.045
        } else {
            0.16 + 0.95 * lit(p)
        };
        let at = std::array::from_fn(|k| at[k] + p[k] * radius);
        f.put(i, at, grain, color, light);
        f.delay[i] = (0.2 + (1.0 - p[1]) * 0.22 + s[3] * 0.12) as f32;
    }
    let dist = fit_distance(1.85, 1.42, env.aspect());
    let shift = if narrow { [0.06, 0.3] } else { [0.24, 0.03] };
    let mut shape = Shape::new(Beat::Peak, move |t, _| {
        let yaw = 0.16 * (t * 0.18).sin();
        Camera::orbit(yaw, 0.05, dist, [0.0; 3], 0.004, shift)
    });
    let over = |at: Point, radius| [at[0], at[1] + radius + 0.03, at[2]];
    shape.anchor(Mark::PeakDay, over(centre, big), Side::Top, 1.4);
    shape.anchor(Mark::UsualDay, over(other, small), Side::Top, 1.7);
    (shape, f)
}

/// Spheres by volume, pulled together until they nearly touch.
fn pack(radii: &[f64]) -> Vec<Point> {
    let mut spots: Vec<Point> = radii
        .iter()
        .enumerate()
        .map(|(i, r)| {
            if i == 0 {
                return [0.0; 3];
            }
            let theta = 0.7 + i as f64 * 2.399_963;
            let far = radii[0] + r + 0.5;
            [
                theta.cos() * far,
                theta.sin() * 0.72 * far,
                (theta * 2.0).sin() * 0.25,
            ]
        })
        .collect();
    for _ in 0..160 {
        for i in 1..spots.len() {
            spots[i] = spots[i].map(|v| v * 0.985);
            for j in (0..spots.len()).filter(|&j| j != i) {
                let away: Point = std::array::from_fn(|k| spots[i][k] - spots[j][k]);
                let length = length(away).max(1e-6);
                let short = radii[i] + radii[j] + 0.2 - length;
                if short > 0.0 {
                    spots[i] = std::array::from_fn(|k| spots[i][k] + away[k] / length * short);
                }
            }
        }
    }
    spots
}

pub(crate) fn length(v: Point) -> f64 {
    v[0].hypot(v[1]).hypot(v[2])
}

/// One planet each.
fn projects(field: &Field, env: &Env) -> (Shape, Particles) {
    let mut f = Particles::new(field);
    let Palette { ink, accent, .. } = *env.palette;
    let (top, tokens) = (env.snap.projects.as_ref()).map_or((&[][..], 1.0), |projects| {
        (&projects.top[..], projects.tokens)
    });
    let radii: Vec<_> = top
        .iter()
        .map(|project| (0.86 * (project.tokens / top[0].tokens).cbrt()).max(0.045))
        .collect();
    let spots = pack(&radii);
    let mut sum = 0.0;
    let edges: Vec<_> = top
        .iter()
        .map(|project| {
            sum += project.tokens / tokens;
            sum
        })
        .collect();
    let globes = || spots.iter().zip(&radii);
    let reach = globes()
        .map(|(s, r)| s[0].hypot(s[1]) + r)
        .fold(0.0, f64::max);
    // However much is left over, the belt stays a belt and never a glare.
    let rest = (1.0 - sum).clamp(0.01, 1.0);
    let belt = 0.2 + 0.5 * rest;
    let haze = 0.4 * (0.06 / rest).sqrt().min(1.0);
    let lead = edges.first().copied().unwrap_or(1.0);
    let body = (26_000.0 / (field.len() as f64 * lead).max(1.0)).sqrt();
    let body = body.clamp(1.0, 2.4);
    for i in 0..field.len() {
        let s = field.seed(i);
        let share = i as f64 * 0.618_033_988_7 % 1.0;
        let k = edges.partition_point(|edge| *edge <= share);
        f.delay[i] = (k as f64 * 0.08 + s[3] * 0.4) as f32;
        if k >= top.len() {
            // Everything else circles outside as one thin belt.
            let theta = s[0] * TAU;
            let r = reach + 0.24 + s[1] * belt;
            let at = [
                theta.cos() * r,
                theta.sin() * r * 0.2,
                theta.sin() * r * 0.95,
            ];
            f.put(i, at, 0.0085, ink, haze);
            continue;
        }
        let p = on_sphere(s[0], s[1]);
        let r = radii[k] * (0.985 + 0.03 * s[2]);
        let at = std::array::from_fn(|n| spots[k][n] + p[n] * r);
        let light = 0.03 + 0.62 * lit(p);
        if k == 0 {
            // Latitude rings: fixed bands read as a surface, not as fog.
            let band = if (p[1] * 26.0).sin() > 0.1 { 1.0 } else { 0.55 };
            f.put(i, at, 0.0066, ink, light * band * body);
        } else {
            f.put(i, at, 0.0095, accent, light * 1.6);
        }
    }
    let tall = globes().map(|(s, r)| s[1].abs() + r).fold(0.0, f64::max);
    let wide = if env.narrow() { 1.1 } else { 1.52 };
    let (dist, shift) = beside(env, (reach + 0.26 + belt) * wide, reach + 0.4, tall, 44.0);
    let mut shape = Shape::new(Beat::Projects, move |t, _| {
        let yaw = 0.16 * (t * 0.2).sin();
        Camera::orbit(yaw, 0.12, dist, [0.0; 3], 0.014, shift)
    });
    for (k, (spot, radius)) in globes().enumerate() {
        let (side, up) = if k > 0 && spot[1] < 0.0 {
            (Side::Bottom, -1.0)
        } else {
            (Side::Top, 1.0)
        };
        let at = [spot[0], spot[1] + (radius + 0.02) * up, spot[2]];
        shape.anchor(Mark::Project(k), at, side, 1.3 + k as f64 * 0.14);
    }
    (shape, f)
}

/// Smooth noise, 0 to 1.
fn cloud(x: f64, y: f64) -> f64 {
    let at = |i: f64, j: f64| {
        let n = (i * 127.1 + j * 311.7).sin() * 43758.5453;
        n - n.floor()
    };
    let (i, j) = (x.floor(), y.floor());
    let soft = |t: f64| t * t * (3.0 - 2.0 * t);
    let (u, v) = (soft(x - i), soft(y - j));
    lerp(
        lerp(at(i, j), at(i + 1.0, j), u),
        lerp(at(i, j + 1.0), at(i + 1.0, j + 1.0), u),
        v,
    )
}

/// The whole year as one sky, then only the stars the AI wrote.
fn output(field: &Field, env: &Env) -> (Shape, Particles) {
    let mut f = Particles::new(field);
    let Palette { ink, accent, .. } = *env.palette;
    let (narrow, aspect) = (env.narrow(), env.aspect());
    let dist = 5.0;
    // Stars are placed by where they are seen, so the sky fills any window. No star's place
    // depends on its kind: the lit ones are a fair sample of it.
    let mut random = Random(20_261);
    let (near, far) = (2.4_f64.powi(3), 8.0_f64.powi(3));
    let tilt: f64 = if narrow { -0.9 } else { -0.5 };
    let middle = if narrow {
        [0.0, 0.3]
    } else {
        [0.16 * aspect, 0.1]
    };
    let long = 1.3 * aspect.max(1.0);
    let wants = if narrow {
        [[-0.3, 0.66], [0.4, 0.44], [-0.45, 0.14], [0.2, 0.0]]
    } else {
        [[0.1, 0.62], [0.64, 0.5], [0.72, -0.34], [0.3, 0.0]]
    };
    // The star nearest to where each label is wanted.
    let mut named = [
        (Mark::CacheRead, Kind::Read),
        (Mark::CacheWrite, Kind::Write),
        (Mark::Fresh, Kind::Fresh),
        (Mark::Written, Kind::Output),
    ]
    .map(|(mark, kind)| (mark, kind, None::<usize>, f64::INFINITY));
    for i in 0..field.len() {
        let depth = (near + random.next() * (far - near)).cbrt();
        let seat = random.next();
        let bright = random.next().powi(9);
        let (spark, turn) = (random.next(), random.next());
        let mut x = random.next() * 2.0 - 1.0;
        let mut y = random.next() * 2.0 - 1.0;
        let mut z = depth;
        if seat < 0.1 {
            // Some all around, for whoever turns the sky.
            let p = on_sphere((x + 1.0) / 2.0, (y + 1.0) / 2.0).map(|v| v * 8.0);
            [x, y] = [p[0], p[1]];
            z = dist - p[2];
        } else {
            if seat < 0.62 {
                // A band across it, gathered into clouds with darker lanes between.
                let (mut along, mut spread) = (0.0, 0.0);
                for _ in 0..5 {
                    along = (random.next() * 2.0 - 1.0) * long;
                    spread = (random.next() + random.next() + random.next() - 1.5) * 0.62;
                    let thick = cloud(along * 2.1, spread * 3.4) * 0.65
                        + cloud(along * 5.3 + 9.0, spread * 8.7) * 0.35;
                    if thick > 0.3 + 0.4 * random.next() {
                        break;
                    }
                }
                let across = spread + 0.09 * (along * 1.7).sin();
                x = (middle[0] + along * tilt.cos() - across * tilt.sin()) / aspect;
                y = middle[1] + along * tilt.sin() + across * tilt.cos();
            } else {
                x *= 1.2;
                y *= 1.2;
            }
            if depth > 3.2 && depth < 6.5 {
                for ((_, kind, star, nearest), want) in named.iter_mut().zip(wants) {
                    let off = ((x - want[0]) * aspect).hypot(y - want[1]);
                    if *kind == field.kind[i] && off < *nearest {
                        *nearest = off;
                        *star = Some(i);
                    }
                }
            }
            x *= depth * half_view() * aspect;
            y *= depth * half_view();
        }
        let at = [x, y, dist - z];
        // The lit ones are seen at one size, near or far, so each of them counts.
        if env.revealed && field.kind[i] == Kind::Output {
            f.put(
                i,
                at,
                z * (0.0031 + 0.0013 * turn),
                accent,
                1.1 + 1.3 * spark,
            );
            f.delay[i] = (0.25 + turn * 1.5) as f32;
        } else {
            let light = if env.revealed {
                0.075 + 0.25 * bright
            } else {
                f.delay[i] = (turn * 0.35) as f32;
                0.13 + 1.7 * bright
            };
            f.put(i, at, 0.0042 + 0.0062 * bright, ink, light);
        }
    }
    let mut shape = Shape::new(Beat::Output, move |t, _| {
        let yaw = 0.035 * (t * 0.16).sin();
        let pitch = 0.012 * (t * 0.21).sin();
        Camera {
            focus: dist,
            ..Camera::orbit(yaw, pitch, dist - 0.03 * t, [0.0; 3], 0.0035, [0.0; 2])
        }
    });
    if env.revealed {
        for (mark, kind, star, _) in named {
            let Some(i) = star else { continue };
            let (size, light, after) = if kind == Kind::Output {
                (0.0058, 3.0, 1.2)
            } else {
                (0.0034, 1.6, 1.9)
            };
            f.pos[i][3] = ((dist - f64::from(f.pos[i][2])) * size) as f32;
            f.col[i][3] = light;
            f.delay[i] = 0.25;
            let [x, y, z, _] = f.pos[i].map(f64::from);
            shape.anchor(mark, [x, y, z], Side::Top, after);
        }
    }
    (shape, f)
}

/// What was paid at the foot of what it bought.
fn value(field: &Field, env: &Env) -> (Shape, Particles) {
    let mut f = Particles::new(field);
    let Palette { ink, accent, .. } = *env.palette;
    let multiple = env.snap.value.as_ref().map_or(1.0, |value| value.multiple);
    let n = field.len() as f64;
    // Every plate is one payment's worth. Past what one stack can hold they stand in several.
    let plates = multiple.ceil().max(1.0).min((n / 13.0).floor() - 1.0);
    let full = if plates > 60.0 {
        (plates + 1.0) / 44.0
    } else {
        1.0
    };
    let columns = full.sqrt().ceil();
    let rows = (full / columns).ceil();
    let stacks = columns * rows;
    let cell = if stacks > 1.0 { 1.75 } else { 1.15 } / columns;
    let wide = if stacks > 1.0 { cell * 0.7 } else { cell };
    let depth = wide * 0.74;
    let levels = ((plates + 1.0) / stacks).ceil();
    let step = (if stacks > 1.0 { 1.5 } else { 2.1 } / levels).min(0.062);
    let height = step * levels;
    let per_plate = n / (1.0 + multiple.min(plates));
    let round = |v: f64| (v + 0.5).floor().max(3.0);
    let across = round((per_plate * 1.35).sqrt());
    let deep = round(per_plate / across);
    // A plate shines as brightly with forty thousand dots as with four.
    let calm = (wide / across / 0.015).powf(1.7).min(1.0);
    // Stacks fill from the front right, where the paid plate lies.
    let foot = |stack: f64| {
        [
            ((columns - 1.0) / 2.0 - stack % columns) * cell,
            ((rows - 1.0) / 2.0 - (stack / columns).floor()) * cell * 0.86,
        ]
    };
    for i in 0..field.len() {
        let plate = (i as f64 / per_plate).floor().min(plates);
        let k = (i as f64 - plate * per_plate).floor();
        let u = (k % across) / (across - 1.0) - 0.5;
        let v = ((k / across).floor() % deep) / (deep - 1.0) - 0.5;
        let [x, z] = foot(plate % stacks);
        let y = (plate / stacks).floor() * step - height / 2.0;
        let (y, size, color, light) = if plate > 0.0 {
            let rim = u.abs().max(v.abs()) > 0.465;
            (y + step * 0.9, 0.006, ink, if rim { 0.62 } else { 0.14 })
        } else {
            (y, 0.009, accent, 1.2)
        };
        let at = [x + u * wide, y, z + v * depth];
        f.put(i, at, size, color, light * calm);
        let wait = (plate * 0.05 * (30.0 / plates).min(1.0)).min(1.5);
        f.delay[i] = (wait + field.seed(i)[0] * 0.12) as f32;
    }
    let [right, front] = foot(0.0);
    let corner = [right + wide / 2.0, front + depth / 2.0];
    let reach = corner[0].hypot(corner[1]) + 0.1;
    let width = (reach * 1.35).max(1.45);
    let half = height / 2.0;
    let (dist, mut shift) = beside(env, width, half + 0.5, half + 0.3, 0.0);
    // The figures stand at the right edge, so the plates make room for them.
    let room = 1.0 - env.gutter * 2.0 / env.size[0] - reach / (dist * half_view() * env.aspect());
    shift[0] = shift[0].min(room);
    let steep = if stacks > 1.0 { 0.42 } else { 0.3 };
    let mut shape = Shape::new(Beat::Value, move |t, _| {
        let pitch = lerp(0.02, steep, ease(t / 4.0));
        Camera::orbit(-0.62 + t * 0.05, pitch, dist, [0.0; 3], 0.012, shift)
    });
    let at = |y| [corner[0] + 0.02, y, corner[1]];
    shape.anchor(Mark::Paid, at(-half), Side::Right, 0.9);
    shape.anchor(Mark::Bought, at(half), Side::Right, 2.1);
    (shape, f)
}

/// Degrees between the rays of a fan.
const FAN_RAY: f64 = 1.7;

/// An eclipse whose corona is the year, one ray for every active day.
fn corona(field: &Field, env: &Env) -> Particles {
    let mut f = Particles::new(field);
    let palette = env.palette;
    let busiest = f64::from(field.counts.iter().copied().max().unwrap_or(1));
    let span = field.span as f64;
    // Each day shines from its own place in the year. Where that would be a sliver, or a
    // handful of threads, the light opens into a fan of finer rays and creeps along the limb,
    // dying away.
    let few = field.counts.len() as f64;
    let arc = (field.length() + 1.0) / span * 360.0;
    let fan = (56.0 * (-arc / 22.0).exp() - 1.0)
        .max(58.0 / few.powf(0.8) - 1.8)
        .max(0.0);
    let soft = fan / (fan + 1.0);
    let calm = (few * (1.0 + fan)).min((arc + 2.0 * fan) * 0.6) / 108.0;
    let calm = calm.clamp(0.12, 1.0).sqrt();
    let noise = |v: f64| {
        let n = (v * 127.1).sin() * 43758.5453;
        n - n.floor()
    };
    for i in 0..field.len() {
        let [a, b, c, d] = field.seed(i);
        let day = field.day[i] as usize;
        let aside = a + b - 1.0;
        let at = (field.cal(i) + 0.5) / span;
        let base = 0.1 + 0.86 * (f64::from(field.counts[day]) / busiest).powf(0.75);
        let mut turn = at + aside * 0.9 / span;
        let mut out = c.powf(1.7);
        let mut r = DISC + 0.006 + base * out;
        let mut light = (0.34 - 0.2 * out) * calm;
        if d < 0.14 * soft {
            let far = c.powf(1.8);
            turn = at + aside.signum() * 0.5 * far;
            out = 0.0;
            r = DISC + 0.004 + 0.014 * aside.abs();
            light = 0.42 * calm * (1.0 - far).powf(1.6);
        } else if fan > 0.0 {
            // Every day shares one set of rays, so neighbours lengthen them together.
            let ray = ((at * 360.0 + aside * fan) / FAN_RAY + 0.5).floor();
            let length =
                base * (1.0 - soft * aside.abs().powf(0.8)) * (1.0 - soft * 0.6 * noise(ray));
            let i = i as f64;
            let stray = (noise(i) + noise(i + 0.37) - 1.0) * 0.55 * (1.0 - 0.4 * out);
            turn = (ray + stray) * FAN_RAY / 360.0;
            r = DISC + 0.006 + length * out;
        }
        let theta = FRAC_PI_2 - turn * TAU;
        let color = mix(
            palette.ink,
            palette.tool(field.tool[i]),
            0.25 + 0.6 * unit(out * 1.6),
        );
        let at = [theta.cos() * r, theta.sin() * r, (d - 0.5) * 0.1 * out];
        f.put(i, at, 0.0062, color, light);
        let wait = (field.cal(i) - field.first() as f64) / span;
        f.delay[i] = (wait * 0.9 + c * 0.35) as f32;
    }
    f
}

/// Marks the disc where each month begins.
fn notches(shape: &mut Shape, field: &Field, snap: &Snapshot) {
    for cal in 0..field.span {
        if (snap.start + chrono::TimeDelta::days(cal)).day() == 1 {
            let theta = FRAC_PI_2 - cal as f64 / field.span as f64 * TAU;
            let on = |r: f64| [theta.cos() * DISC * r, theta.sin() * DISC * r, 0.0];
            shape.line(on(0.93), on(0.97), 0.5);
        }
    }
}

/// Alone in the middle of the stage, and `closer` after a while.
fn centred(env: &Env, closer: f64) -> impl Fn(f64, f64) -> Camera + use<> {
    let fit = fit_distance(1.6, 1.62, env.aspect());
    let up = if env.narrow() { 0.04 } else { -0.01 };
    move |t, _| {
        let yaw = 0.05 * (t * 0.3).sin();
        let dist = 1.1 - closer * ease(t / 3.4);
        Camera::orbit(yaw, 0.03, dist * fit, [0.0; 3], 0.008, [0.0, up])
    }
}

/// Every ray waits at its own place on the limb.
fn limb(field: &Field, env: &Env) -> (Shape, Particles) {
    let mut f = corona(field, env);
    let crowd = (20_000.0 / field.len() as f64).clamp(0.2, 1.0);
    for i in 0..field.len() {
        let [a, b, c, d] = field.seed(i);
        let [x, y, _, size] = f.pos[i].map(f64::from);
        let k = (DISC + 0.004 + 0.016 * a * b) / x.hypot(y);
        f.pos[i] = [x * k, y * k, 0.0, size].map(|v| v as f32);
        f.col[i][3] = (0.12 * crowd * (0.5 + c)) as f32;
        f.delay[i] = (d * 0.25) as f32;
    }
    let mut shape = Shape::new(Beat::Limb, centred(env, 0.0));
    shape.seconds = 1.9;
    notches(&mut shape, field, env.snap);
    (shape, f)
}

/// The year goes once around the disc, and the figure in it fills.
fn eclipse(field: &Field, env: &Env) -> (Shape, Particles) {
    let mut f = corona(field, env);
    for i in 0..field.len() {
        let wait = (field.cal(i) - field.first() as f64) / field.length().max(1.0);
        f.delay[i] = (wait * 1.7 + field.seed(i)[2] * 0.1) as f32;
    }
    let mut shape = Shape::new(Beat::Eclipse, centred(env, 0.1));
    shape.seconds = LIT + 2.4;
    notches(&mut shape, field, env.snap);
    (shape, f)
}

fn finale(field: &Field, env: &Env) -> (Shape, Particles) {
    let portrait = env.narrow();
    let (dist, shift) = if env.still {
        (fit_distance(1.6, 1.6, 1.0), [0.0; 2])
    } else if portrait {
        (fit_distance(1.8, 1.7, env.aspect()), [0.0, 0.27])
    } else {
        (fit_distance(1.6, 1.7, env.aspect()), [-0.25, -0.02])
    };
    let mut shape = Shape::new(Beat::Finale, move |t, _| {
        let yaw = 0.05 * (t * 0.3).sin();
        let pitch = 0.03 * (t * 0.24).cos();
        Camera::orbit(yaw, pitch, dist, [0.0; 3], 0.008, shift)
    });
    notches(&mut shape, field, env.snap);
    (shape, corona(field, env))
}

#[cfg(test)]
mod tests;
