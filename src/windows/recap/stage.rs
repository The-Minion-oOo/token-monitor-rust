//! Time, camera and pointer around the particles. The stage never cuts: a new picture starts
//! from wherever the particles and the camera are.

use super::engine::{Frame, From, Order};
use crate::recap::formations::{
    Beat, Camera, Flow, Particles, Shape, ease, length, lerp, mix, unit,
};

type Point = [f64; 3];

const CAMERA_SECONDS: f64 = 2.5;
/// A tunnel is left by racing ahead, then out through its side and round to face it: seen from
/// there the lanes are a stream, which settles into the next picture.
const RUSH_SECONDS: f64 = 1.35;
/// By then every particle has reached its place, and lanes can change colour.
const SETTLED: f64 = 3.6;
const RUSH_SPEED: f64 = 13.0;
const SWING_SECONDS: f64 = 2.4;
/// What names the next picture waits this much longer for it to take shape.
const NAMED_LATE: f64 = 1.4;
/// How long one frame stays exposed at speed.
const SHUTTER: f64 = 0.035;
const SMEAR_FROM: f64 = 4.0;
/// The camera drifts, slows, and stops; a still picture draws no frames.
const DRIFT_SECONDS: f64 = 20.0;
const DRIFT_TAIL: f64 = 12.0;
/// The same after a pause.
const PAUSE_TAIL: f64 = 2.0;
const FINISHED: f64 = 1e6;
/// The Dashboard's header and the recap's own bar.
const HEADER: f64 = 48.0;
const BAR: f64 = 52.0;
/// A box so far below nothing that it touches no particle.
const NO_ROOM: [f64; 4] = [0.0, 0.0, -0.4, -0.4];

/// Places in the picture, column by column as the shaders read it.
#[derive(Clone, Copy)]
pub(super) struct Matrix(pub [f32; 16]);

impl Matrix {
    pub(super) fn new(cam: &Camera, aspect: f64) -> Self {
        let ahead: Point = std::array::from_fn(|i| cam.look[i] - cam.eye[i]);
        let far = length(ahead);
        let [fx, fy, fz] = ahead.map(|v| v / if far == 0.0 { 1.0 } else { far });
        // To the right of forward and up, then rolled around the view axis.
        let flat = fx.hypot(fz);
        let [rx, rz] = [-fz, fx].map(|v| v / if flat == 0.0 { 1.0 } else { flat });
        let up = [-rz * fy, rz * fx - rx * fz, rx * fy];
        let (s, c) = cam.roll.sin_cos();
        let right = [rx * c + up[0] * s, up[1] * s, rz * c + up[2] * s];
        let up = [up[0] * c - rx * s, up[1] * c, up[2] * c - rz * s];
        let f = 1.0 / (cam.fov / 2.0).tan();
        let [sx, sy] = cam.shift;
        let from_eye = |v: Point| -(0..3).map(|i| v[i] * cam.eye[i]).sum::<f64>();
        let (tr, tu, tf) = (from_eye(right), from_eye(up), from_eye([fx, fy, fz]));
        let kx = f / aspect;
        let column = |r: f64, u: f64, z: f64| [kx * r + sx * z, f * u + sy * z, z, z];
        let columns = [
            column(right[0], up[0], fx),
            column(right[1], up[1], fy),
            column(right[2], up[2], fz),
            [kx * tr + sx * tf, f * tu + sy * tf, tf - 0.04, tf],
        ];
        Self(std::array::from_fn(|i| columns[i / 4][i % 4] as f32))
    }

    /// Where a point is in a picture of this size, and how far away.
    pub(super) fn project(&self, p: Point, [width, height]: [f64; 2]) -> Point {
        let m = self.0.map(f64::from);
        let row = |i: usize| m[i] * p[0] + m[i + 4] * p[1] + m[i + 8] * p[2] + m[i + 12];
        let w = row(3);
        [
            (row(0) / w * 0.5 + 0.5) * width,
            (0.5 - row(1) / w * 0.5) * height,
            w,
        ]
    }
}

pub(super) const OUTLINE: usize = 48;

/// How low and how high a picture reaches along x, for a stream to run within.
#[derive(Clone, Debug)]
pub(super) struct Outline {
    pub edges: [[f32; 2]; OUTLINE],
    pub from: f32,
    pub width: f32,
}

impl Outline {
    /// Only a picture that runs along x itself has such an outline.
    fn of(shape: &Shape, particles: &Particles) -> Option<Self> {
        if !shape.beat.is_stream() {
            return None;
        }
        let step = (particles.pos.len() / 24_000).max(1);
        let seen = || {
            let all = particles.pos.iter().zip(&particles.col).step_by(step);
            all.filter(|(_, col)| col[3] > 0.02).map(|(pos, _)| pos)
        };
        let from = seen().map(|p| p[0]).fold(f32::INFINITY, f32::min);
        let to = seen().map(|p| p[0]).fold(f32::NEG_INFINITY, f32::max);
        let width = (to - from).max(1e-3);
        let mut edges = [[f32::INFINITY, f32::NEG_INFINITY]; OUTLINE];
        for [x, y, ..] in seen() {
            let k = ((x - from) / width * (OUTLINE - 1) as f32).round() as usize;
            edges[k] = [edges[k][0].min(*y), edges[k][1].max(*y)];
        }
        // Where the picture is empty it is as it was just before.
        let mut last = [0.0; 2];
        for edge in &mut edges {
            if edge[0] > edge[1] {
                *edge = last;
            }
            last = *edge;
        }
        Some(Self { edges, from, width })
    }
}

/// The lanes of a tunnel, turned to run along x behind the next picture.
#[derive(Clone, Debug)]
pub(super) struct Out {
    pub at: Point,
    pub outline: Option<Outline>,
    /// Their near end, length and speed.
    pub lanes: Point,
}

fn mix_camera(a: &Camera, b: &Camera, k: f64) -> Camera {
    Camera {
        eye: mix(a.eye, b.eye, k),
        look: mix(a.look, b.look, k),
        shift: mix(a.shift, b.shift, k),
        roll: lerp(a.roll, b.roll, k),
        fov: lerp(a.fov, b.fov, k),
        focus: lerp(a.focus, b.focus, k),
        aperture: lerp(a.aperture, b.aperture, k),
        fog: lerp(a.fog, b.fog, k),
    }
}

/// The speed through a tunnel, `x` of the way into the rush.
fn rush_speed(from: f64, x: f64) -> f64 {
    let steep = 3.2_f64;
    lerp(
        from,
        RUSH_SPEED,
        ((steep * unit(x)).exp() - 1.0) / (steep.exp() - 1.0),
    )
}

/// Which way a camera faces, and how far off it looks: yaw, pitch and distance.
fn facing(cam: &Camera) -> Point {
    let ahead: Point = std::array::from_fn(|i| cam.look[i] - cam.eye[i]);
    let far = length(ahead);
    [(-ahead[0]).atan2(-ahead[2]), (ahead[1] / far).asin(), far]
}

/// Where a tunnel lies once it is turned to run along x behind the next picture, with its near
/// end out of sight, and the camera turned with it.
fn turn_out(
    cam: &Camera,
    next: &Shape,
    particles: &Particles,
    flow: Flow,
    aspect: f64,
) -> (Out, Camera) {
    let goal = next.camera(0.0, 0.0);
    // Far enough ahead that the way there is forwards, with the far end still out of the picture.
    let [_, _, far] = facing(&goal);
    let reach = far * (goal.fov / 2.0).tan() * aspect * (1.0 + goal.shift[0]);
    let left = goal.eye[0] - goal.look[0] + reach;
    let ahead = (far * 1.6).min(flow.length - 1.5 - left);
    let at = [goal.eye[0] + ahead - cam.eye[2], goal.look[1], goal.look[2]];
    let turned = |p: Point| [p[2] + at[0], p[1] + at[1], at[2] - p[0]];
    let out = Out {
        at,
        outline: Outline::of(next, particles),
        lanes: [flow.near + at[0], flow.length, RUSH_SPEED],
    };
    let camera = Camera {
        eye: turned(cam.eye),
        look: turned(cam.look),
        ..*cam
    };
    (out, camera)
}

/// Out through the side first and round last, so the camera never backs away.
fn swing(a: &Camera, b: &Camera, t: f64) -> Camera {
    let u = unit(t / SWING_SECONDS);
    if u >= 1.0 {
        return *b;
    }
    let round = ease((u - 0.03) / 0.91);
    let [yaw, pitch, far] = mix(facing(a), facing(b), round);
    let along = [ease(u / 0.85), ease(u), ease(u / 0.6)];
    let eye: Point = std::array::from_fn(|i| lerp(a.eye[i], b.eye[i], along[i]));
    let look = [
        eye[0] - yaw.sin() * pitch.cos() * far,
        eye[1] + pitch.sin() * far,
        eye[2] - yaw.cos() * pitch.cos() * far,
    ];
    Camera {
        eye,
        look,
        ..mix_camera(a, b, round)
    }
}

/// Circles a camera around what it looks at.
fn turn(cam: Camera, yaw: f64, pitch: f64) -> Camera {
    let away: Point = std::array::from_fn(|i| cam.eye[i] - cam.look[i]);
    let r = length(away);
    let y = away[0].atan2(away[2]) + yaw;
    let p = ((away[1] / r).asin() + pitch).clamp(-1.35, 1.35);
    let away = [y.sin() * p.cos() * r, p.sin() * r, y.cos() * p.cos() * r];
    Camera {
        eye: std::array::from_fn(|i| cam.look[i] + away[i]),
        ..cam
    }
}

/// Set while racing out of a tunnel: what comes after it, and how far along.
struct Rush {
    next: Option<(Shape, Particles)>,
    x: f64,
    from: f64,
    tinted: bool,
}

/// The camera leans after the pointer; the light stays right under it.
#[derive(Default)]
struct Pointer {
    at: Option<[f64; 2]>,
    last: [f64; 2],
    on: f64,
    lean: [f64; 2],
}

#[derive(Default)]
struct Spin {
    /// Yaw and pitch, and how fast they change.
    at: [f64; 2],
    speed: [f64; 2],
    held: bool,
}

/// What a frame shows besides the particles.
#[derive(Clone, Copy)]
pub(super) struct View {
    /// The seconds the picture has been on, and how many more its labels wait.
    pub t: f64,
    pub late: f64,
    pub size: [f64; 2],
    pub matrix: Matrix,
}

impl View {
    pub(super) fn project(&self, p: Point) -> Point {
        self.matrix.project(p, self.size)
    }
}

pub(super) struct Stage {
    /// What the graphics card is still to be told.
    pub orders: Vec<Order>,
    shape: Option<Shape>,
    from_camera: Option<Camera>,
    rush: Option<Rush>,
    /// The lanes just left, until something else is on.
    out: Option<Out>,
    speed: f64,
    t: f64,
    flow_t: f64,
    /// Hairlines outlast a picture when the next one is the same picture further on.
    line_t: f64,
    size: [f64; 2],
    quality: f64,
    costs: Vec<f64>,
    /// The last frame asked for the next one at once.
    moving: bool,
    pub light: bool,
    pub ink: [f64; 3],
    /// The room kept clear for the copy, and the room it is on its way to.
    quiet: [f64; 4],
    quiet_to: [f64; 4],
    pointer: Pointer,
    spin: Spin,
    /// Without motion every picture is a finished one.
    pub still: bool,
    /// Set by Pause: when in the picture that was.
    paused: Option<f64>,
    /// The room above and below where the picture fades.
    pub edge: [f64; 2],
    /// Every frame is drawn in full, however long it takes.
    pub steady: bool,
}

impl Stage {
    pub(super) fn new() -> Self {
        Self {
            orders: Vec::new(),
            shape: None,
            from_camera: None,
            rush: None,
            out: None,
            speed: 0.0,
            t: 0.0,
            flow_t: 0.0,
            line_t: 0.0,
            size: [0.0; 2],
            quality: 1.0,
            costs: Vec::new(),
            moving: false,
            light: false,
            ink: [0.88, 0.92, 1.0],
            quiet: NO_ROOM,
            quiet_to: NO_ROOM,
            pointer: Pointer::default(),
            spin: Spin::default(),
            still: false,
            paused: None,
            edge: [HEADER, BAR],
            steady: false,
        }
    }

    fn aspect(&self) -> f64 {
        self.size[0] / self.size[1].max(1.0)
    }

    pub(super) fn size(&self) -> [f64; 2] {
        self.size
    }

    /// Whether the size is another one.
    pub(super) fn resize(&mut self, size: [f64; 2]) -> bool {
        std::mem::replace(&mut self.size, size) != size
    }

    pub(super) fn time(&self) -> f64 {
        if self.rush.is_some() { 0.0 } else { self.t }
    }

    /// When the camera starts to slow down, and for how long.
    fn rest(&self) -> (f64, f64) {
        match self.paused {
            Some(at) if at.max(SETTLED) < DRIFT_SECONDS => (at.max(SETTLED), PAUSE_TAIL),
            _ => (DRIFT_SECONDS, DRIFT_TAIL),
        }
    }

    /// How far the camera has drifted.
    fn drift(&self) -> f64 {
        let (from, tail) = self.rest();
        if self.t <= from {
            return self.t;
        }
        let u = unit((self.t - from) / tail);
        from + tail / 2.0 * (2.0 * u - u * u)
    }

    /// Brings the picture to rest soon, or lets the next one drift again.
    pub(super) fn pause(&mut self, on: bool) {
        if !on {
            self.paused = None;
        } else if self.paused.is_none() {
            self.paused = Some(self.t);
        }
    }

    fn camera(&self, shape: &Shape) -> Camera {
        let rush = self.rush.as_ref().map_or(0.0, |rush| ease(rush.x));
        let goal = shape.camera(if self.still { 3.0 } else { self.drift() }, rush);
        let cam = match (&self.from_camera, &self.out) {
            (Some(from), Some(_)) => swing(from, &goal, self.t),
            (Some(from), None) => {
                let k = ease(1.0 - (1.0 - unit(self.t / CAMERA_SECONDS)).powf(1.6));
                mix_camera(from, &goal, k)
            }
            _ => goal,
        };
        let free = if shape.flow.is_some() || shape.beat == Beat::Avenue {
            0.35
        } else {
            1.0
        };
        let ([yaw, pitch], [x, y]) = (self.spin.at, self.pointer.lean);
        turn(cam, (yaw - x * 0.07) * free, (pitch + y * 0.045) * free)
    }

    /// The moment as the graphics card draws it, at `scale` pixels per point.
    pub(super) fn frame(&self, scale: f64, plates: Vec<([f32; 4], f32)>) -> Option<Frame> {
        let shape = self.shape.as_ref()?;
        let scale = scale.min(2.0) * self.quality;
        let flare = if self.rush.is_some() {
            0.0
        } else {
            shape.flare(self.t)
        };
        let pixels = |v: f64| (v * scale).round().max(2.0) as i32;
        let [x, y] = self.pointer.last;
        let gain = if self.light { 1.45 } else { 1.15 };
        let glow = if self.light { 0.05 } else { 0.16 };
        let tinted = self.rush.as_ref().filter(|rush| rush.tinted);
        // Several draws a frame, so only where frames have been easy so far.
        let smears = self.speed > SMEAR_FROM && self.quality == 1.0;
        Some(Frame {
            t: self.t,
            flow_t: self.flow_t,
            swirl: 0.34,
            out: self.out.clone(),
            tint: tinted.map_or(0.0, |rush| ease(rush.x / 0.85)),
            size: self.size.map(pixels),
            camera: self.camera(shape),
            pointer: [x, y, self.pointer.on],
            light: self.light,
            ink: self.ink,
            quiet: self.quiet,
            edge: self.edge.map(|edge| edge * 2.0 / self.size[1]),
            gain: gain * (1.0 + flare * 0.9),
            glow: glow * (1.0 + flare),
            min_px: 1.15 * (scale * 0.8).max(1.0),
            smear: if smears {
                (1.0 - SMEAR_FROM / self.speed) * SHUTTER
            } else {
                0.0
            },
            flow_rate: shape.flow.map_or(0.0, |flow| self.speed / flow.speed),
            line_fade: ease((self.line_t - 0.7) / 1.4),
            mirror_fade: ease((self.t - 0.8) / 1.6),
            plates,
        })
    }

    pub(super) fn view(&self) -> Option<View> {
        let shape = self.shape.as_ref()?;
        Some(View {
            t: self.time(),
            late: if self.out.is_some() { NAMED_LATE } else { 0.0 },
            size: self.size,
            matrix: Matrix::new(&self.camera(shape), self.aspect()),
        })
    }

    /// The picture that is on, or the one a tunnel is about to open on.
    pub(super) fn shape(&self) -> Option<&Shape> {
        let next = self.rush.as_ref().and_then(|rush| rush.next.as_ref());
        next.map(|(shape, _)| shape).or(self.shape.as_ref())
    }

    /// Moves on by the seconds since the last frame. Returns whether there is more to come.
    pub(super) fn tick(&mut self, elapsed: f64) -> bool {
        let Some(flow) = self.shape.as_ref().map(|shape| shape.flow) else {
            return false;
        };
        let dt = elapsed.min(0.05);
        self.t += dt;
        self.line_t += dt;
        self.quiet = mix(self.quiet, self.quiet_to, 1.0 - (-dt * 7.0).exp());
        let (from, tail) = self.rest();
        let calm = unit(1.0 - (self.t - from) / tail);
        if let (Some(rush), Some(flow)) = (&mut self.rush, flow) {
            rush.x += dt / RUSH_SECONDS;
            self.speed = rush_speed(rush.from, rush.x);
            self.flow_t += dt * self.speed / flow.speed;
            if rush.x >= 1.0
                && let Some(next) = rush.next.take()
            {
                self.arrive(next);
            }
        } else if let Some(flow) = flow {
            self.speed = flow.speed * Shape::pace(self.t) * calm;
            self.flow_t += dt * self.speed / flow.speed;
        } else {
            let slower = unit(self.t / SWING_SECONDS).powi(2);
            self.speed = if self.out.is_some() {
                RUSH_SPEED * (1.0 - slower)
            } else {
                0.0
            };
        }
        let pointer = &mut self.pointer;
        let want = f64::from(u8::from(pointer.at.is_some()));
        let goal = pointer.at.unwrap_or_default();
        pointer.on += (want - pointer.on) * (dt * 7.0).min(1.0);
        pointer.lean = mix(pointer.lean, goal, (dt * 5.0).min(1.0));
        let spin = &mut self.spin;
        if !spin.held {
            let drag = (-dt * 3.2).exp();
            for (at, speed) in spin.at.iter_mut().zip(&mut spin.speed) {
                *at += *speed * dt;
                *speed *= drag;
            }
        }
        let away =
            |a: &[f64], b: &[f64], most: f64| a.iter().zip(b).any(|(a, b)| (a - b).abs() > most);
        let moves = calm > 0.0
            || self.rush.is_some()
            || away(&self.quiet, &self.quiet_to, 0.004)
            || spin.held
            || away(&spin.speed, &[0.0; 2], 0.002)
            || (want - pointer.on).abs() > 0.01
            || away(&pointer.lean, &goal, 0.001);
        // After a rest the time since the last frame says nothing about the machine.
        if std::mem::replace(&mut self.moving, moves && !self.still) {
            self.weigh(elapsed);
        }
        self.moving
    }

    /// Sustained slow frames trade detail for motion, never the other way round. One long gap
    /// is a window that was covered; most of them long is a slow machine.
    fn weigh(&mut self, elapsed: f64) {
        if self.steady {
            return;
        }
        if self.speed <= SMEAR_FROM {
            self.costs.push(elapsed);
        }
        let costs = &mut self.costs;
        if costs.len() >= 45 || (costs.len() >= 6 && costs.iter().sum::<f64>() > 1.0) {
            costs.sort_by(f64::total_cmp);
            if costs[costs.len() * 3 / 5] > 0.027 && self.quality > 0.5 {
                self.quality *= 0.8;
            }
            costs.clear();
        }
    }

    /// Out of the tunnel and on to what comes after it.
    fn arrive(&mut self, next: (Shape, Particles)) {
        let leaving = self.shape.as_ref().and_then(|shape| {
            let camera = self.camera(shape);
            Some(turn_out(
                &camera,
                &next.0,
                &next.1,
                shape.flow?,
                self.aspect(),
            ))
        });
        let frame = self.frame(1.0, Vec::new());
        if let (Some((out, camera)), Some(frame)) = (leaving, frame) {
            let from = From::Flight(Box::new(frame), Some(out.at));
            self.out = Some(out);
            self.from_camera = Some(camera);
            self.set(next, from);
        }
        self.rush = None;
        self.line_t = -NAMED_LATE;
        self.settle();
    }

    fn settle(&mut self) {
        self.spin = Spin::default();
        self.t = 0.0;
        self.paused = self.paused.map(|_| 0.0);
    }

    fn set(&mut self, (mut shape, particles): (Shape, Particles), from: From) {
        self.orders.push(aim(&mut shape, particles, from));
        self.shape = Some(shape);
    }

    /// Starts over with a new set of particles.
    pub(super) fn set_field(&mut self, seed: Vec<[f32; 4]>) {
        self.clear();
        self.orders.push(Order::Deal(seed));
    }

    pub(super) fn clear(&mut self) {
        self.orders.clear();
        self.shape = None;
        self.rush = None;
    }

    /// Where the copy sits, as left, top, right and bottom.
    pub(super) fn set_quiet(&mut self, copy: Option<[f64; 4]>) {
        let was = self.quiet_to;
        let [width, height] = self.size;
        self.quiet_to = match copy {
            Some([left, top, right, bottom]) if width > 0.0 => [
                (left + right) / width - 1.0,
                1.0 - (top + bottom) / height,
                (right - left) / width,
                (bottom - top) / height,
            ],
            _ => [was[0], was[1], NO_ROOM[2], NO_ROOM[3]],
        };
        // Room opens where the words will be, not on the way there from elsewhere.
        if was[2] < 0.0 {
            self.quiet[..2].copy_from_slice(&self.quiet_to[..2]);
        }
        if self.still {
            self.quiet = self.quiet_to;
        }
    }

    /// Flies to a picture. `hold` swaps it under the running shot instead: the same chapter
    /// redrawn for a new size, theme or figure. `onward` leaves a tunnel by its far end first.
    /// Returns the seconds until the flight begins.
    pub(super) fn show(&mut self, next: (Shape, Particles), hold: bool, onward: bool) -> f64 {
        if let Some(rush) = self.rush.as_mut().filter(|_| !self.still) {
            // Asked for something else already: that is what the tunnel opens on.
            if hold {
                if rush.tinted {
                    self.orders.push(Order::Tint(next.1.col.clone()));
                }
                rush.next = Some(next);
            } else {
                self.arrive(next);
            }
            return 0.0;
        }
        let in_tunnel = self
            .shape
            .as_ref()
            .is_some_and(|shape| shape.flow.is_some());
        if onward && in_tunnel && !hold && !self.still && self.t > 1.2 {
            let tinted = self.t > SETTLED;
            if tinted {
                self.orders.push(Order::Tint(next.1.col.clone()));
            }
            self.rush = Some(Rush {
                next: Some(next),
                x: 0.0,
                from: self.speed,
                tinted,
            });
            return RUSH_SECONDS;
        }
        // Taken while the shot is still what it was: it may be coming out of a tunnel.
        let leaves = !self.still && !hold;
        let leaving = self.shape.as_ref().filter(|_| leaves).and_then(|shape| {
            let frame = self.frame(1.0, Vec::new())?;
            Some((self.camera(shape), Box::new(frame)))
        });
        self.rush = None;
        self.out = None;
        let cast = |shape: &Shape| shape.beat.same_cast(next.0.beat);
        if !hold {
            if !self.shape.as_ref().is_some_and(cast) {
                self.line_t = 0.0;
            }
            self.settle();
        }
        let from = match leaving {
            Some((camera, frame)) => {
                self.from_camera = Some(camera);
                From::Flight(frame, None)
            }
            None => {
                self.from_camera = None;
                if leaves { From::Origin } else { From::Place }
            }
        };
        if self.still {
            self.t = FINISHED;
            self.line_t = FINISHED;
        }
        self.set(next, from);
        0.0
    }

    /// The pointer over the picture, or away from it.
    pub(super) fn point(&mut self, at: Option<[f64; 2]>) {
        let [width, height] = self.size;
        self.pointer.at = at.map(|[x, y]| [x / width * 2.0 - 1.0, 1.0 - y / height * 2.0]);
        if let Some(at) = self.pointer.at {
            self.pointer.last = at;
        }
    }

    pub(super) fn hold(&mut self, on: bool) {
        self.spin.held = on;
        if on {
            self.spin.speed = [0.0; 2];
        }
    }

    pub(super) fn drag(&mut self, by: [f64; 2], dt: f64) {
        let by = [-by[0] * 0.0052, by[1] * 0.0042];
        let spin = &mut self.spin;
        spin.at = [spin.at[0] + by[0], (spin.at[1] + by[1]).clamp(-1.1, 1.1)];
        spin.speed = mix(spin.speed, by.map(|v| v / dt.max(0.008)), 0.35);
    }
}

/// Puts particles where `shape` has them.
pub(super) fn aim(shape: &mut Shape, particles: Particles, from: From) -> Order {
    Order::Aim {
        particles,
        lines: std::mem::take(&mut shape.lines),
        flow: shape.flow,
        mirror: shape.mirror,
        from,
    }
}

/// One finished picture at an exact size, for the card.
pub(super) fn still(shape: &Shape, size: i32, light: bool, ink: [f64; 3]) -> Frame {
    Frame {
        t: FINISHED,
        flow_t: 0.0,
        swirl: 0.0,
        out: None,
        tint: 0.0,
        size: [size; 2],
        camera: shape.camera(0.0, 0.0),
        pointer: [0.0; 3],
        light,
        ink,
        quiet: [0.0, 0.0, -9.0, -9.0],
        edge: [-1.0; 2],
        gain: if light { 1.45 } else { 1.15 },
        glow: if light { 0.05 } else { 0.16 },
        min_px: 1.3,
        smear: 0.0,
        flow_rate: 0.0,
        line_fade: 1.0,
        mirror_fade: 1.0,
        plates: Vec::new(),
    }
}

#[cfg(test)]
pub(super) mod tests;
