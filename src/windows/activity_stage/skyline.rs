use super::{Cell, Frame, Metric, Palette, currency, desktop_locale};
use crate::desktop_locale::Text;
use crate::desktop_look::{self, Look, icons, rows};
use crate::usage::Tool;
use crate::windows::dashboard_display_mode::PointerFrame;
use crate::windows::surface;
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Ui, Vec2};
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::Arc;

type Date = chrono::NaiveDate;

const PIVOT: f32 = 1.2;
const MIN_HEIGHT: f32 = 0.52;
const MAX_HEIGHT: f32 = 3.55;
const PAD_HEIGHT: f32 = 0.14;
const HALF_WIDTH: f32 = 0.39;
const MAX_PAN: Vec2 = egui::vec2(320.0, 200.0);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Camera {
    yaw: f32,
    pitch: f32,
    zoom: f32,
    pan: Vec2,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            yaw: 0.26,
            pitch: 0.54,
            zoom: 1.0,
            pan: Vec2::ZERO,
        }
    }
}

impl Camera {
    fn rotate(&mut self, delta: Vec2) {
        self.yaw = normalize_yaw(self.yaw + delta.x);
        self.pitch = (self.pitch + delta.y).clamp(0.22, 1.34);
    }

    pub(super) fn orbit(&mut self, delta: Vec2) -> Vec2 {
        let angle = delta * egui::vec2(-0.0055, 0.0048);
        self.rotate(angle);
        angle
    }

    pub(super) fn pan(&mut self, delta: Vec2, viewport: Vec2) {
        let zoom = self.zoom.max(1.0);
        let limit = (MAX_PAN * zoom)
            .round()
            .min((viewport * (0.42 + (zoom - 1.0) * 0.52)).round());
        self.pan = (self.pan + delta).clamp(-limit, limit);
    }

    pub(super) fn zoom_by(&mut self, delta: f32, viewport: Vec2) {
        self.zoom = (self.zoom + delta).clamp(0.65, 2.35);
        self.pan(Vec2::ZERO, viewport);
    }

    pub(super) fn zoom(self) -> f32 {
        self.zoom
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
enum CameraMotion {
    #[default]
    Idle,
    Ease(Camera),
    Coast(Vec2),
}

impl CameraMotion {
    fn target(self, camera: Camera) -> Camera {
        match self {
            Self::Ease(target) => target,
            _ => camera,
        }
    }

    fn advance(&mut self, camera: &mut Camera, elapsed: f32, animate: bool) {
        match *self {
            Self::Idle => (),
            Self::Ease(target) => {
                let yaw = normalize_yaw(target.yaw - camera.yaw);
                let pitch = target.pitch - camera.pitch;
                let zoom = target.zoom - camera.zoom;
                let pan = target.pan - camera.pan;
                if animate
                    && (yaw.abs().max(pitch.abs()).max(zoom.abs()) > 0.0012
                        || pan.x.abs().max(pan.y.abs()) > 0.4)
                {
                    let ease = 1.0 - 0.8_f32.powf(elapsed);
                    camera.rotate(egui::vec2(yaw, pitch) * ease);
                    camera.zoom += zoom * ease;
                    let limit = (MAX_PAN * camera.zoom.max(1.0)).round();
                    camera.pan = (camera.pan + pan * ease).clamp(-limit, limit);
                } else {
                    *camera = target;
                    *self = Self::Idle;
                }
            }
            Self::Coast(velocity) => {
                if animate {
                    camera.rotate(velocity * elapsed);
                    let next = velocity * 0.84_f32.powf(elapsed);
                    if next.x.abs().max(next.y.abs()) > 0.0005 {
                        *self = Self::Coast(next);
                        return;
                    }
                }
                *self = Self::Idle;
            }
        }
    }
}

fn normalize_yaw(value: f32) -> f32 {
    (value + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}

#[derive(Clone, Copy)]
struct Lens {
    sin_yaw: f32,
    cos_yaw: f32,
    sin_pitch: f32,
    cos_pitch: f32,
    distance: f32,
}

impl Lens {
    fn new(camera: Camera, weeks: usize) -> Self {
        let (sin_yaw, cos_yaw) = camera.yaw.sin_cos();
        let (sin_pitch, cos_pitch) = camera.pitch.sin_cos();
        Self {
            sin_yaw,
            cos_yaw,
            sin_pitch,
            cos_pitch,
            distance: (weeks as f32 * 2.2).max(96.0),
        }
    }

    fn point(self, [week, elevation, day]: [f32; 3]) -> (Vec2, f32) {
        let x = week * self.cos_yaw - day * self.sin_yaw;
        let z = week * self.sin_yaw + day * self.cos_yaw;
        let y = elevation - PIVOT;
        let depth = self.distance - (y * self.sin_pitch + z * self.cos_pitch);
        let perspective = self.distance / depth.max(8.0);
        (
            egui::vec2(x, z * self.sin_pitch - y * self.cos_pitch) * perspective,
            depth,
        )
    }
}

pub(super) struct Projection {
    lens: Lens,
    origin: Pos2,
    scale: f32,
    weeks: f32,
}

impl Projection {
    pub(super) fn new(rect: Rect, weeks: usize, camera: Camera) -> Self {
        let fitted = Lens::new(Camera::default(), weeks);
        let edge = weeks as f32 / 2.0 + 0.5;
        let mut bound = Vec2::ZERO;
        for x in [-edge, edge] {
            for y in [0.0, MAX_HEIGHT] {
                for z in [-4.0, 4.0] {
                    bound = bound.max(fitted.point([x, y, z]).0.abs());
                }
            }
            bound = bound.max(fitted.point([x, 0.0, 5.2]).0.abs());
        }
        let horizontal_pad = (rect.width() * 0.04).min(20.0);
        let top_pad = (rect.height() * 0.06).min(14.0);
        let bottom_pad = (rect.height() * 0.11).min(30.0);
        let width = (rect.width() - horizontal_pad * 2.0).max(40.0);
        let height = (rect.height() - top_pad - bottom_pad).max(40.0);
        let scale = (width / (2.0 * bound.x.max(1e-6))).min(height / (2.0 * bound.y.max(1e-6)));
        Self {
            lens: Lens::new(camera, weeks),
            origin: egui::pos2(rect.center().x, rect.top() + top_pad + height * 0.5) + camera.pan,
            scale: scale * camera.zoom,
            weeks: weeks as f32,
        }
    }

    pub(super) fn point(&self, point: [f32; 3]) -> Pos2 {
        self.origin + self.lens.point(point).0 * self.scale
    }

    pub(super) fn month_position(&self, column: usize) -> Pos2 {
        let front = self.point([0.0, 0.0, 4.85]);
        let back = self.point([0.0, 0.0, -4.85]);
        let edge = if front.y >= back.y { 5.0 } else { -5.0 };
        self.point([column as f32 + 1.5 - self.weeks / 2.0, 0.0, edge])
    }

    pub(super) fn tower(&self, index: usize, height: f32) -> Tower {
        self.lifted_tower(index, height, 0.0)
    }

    fn lifted_tower(&self, index: usize, height: f32, lift: f32) -> Tower {
        let week = (index / 7) as f32 + 0.5 - self.weeks / 2.0;
        let day = (index % 7) as f32 - 3.0;
        let x0 = week - HALF_WIDTH;
        let x1 = week + HALF_WIDTH;
        let z0 = day - HALF_WIDTH;
        let z1 = day + HALF_WIDTH;
        let corners = [[x0, z0], [x1, z0], [x1, z1], [x0, z1]];
        let top = corners.map(|[x, z]| self.point([x, height + lift, z]));
        let bottom = corners.map(|[x, z]| self.point([x, 0.0, z]));
        let wall = |a, b| [top[a], top[b], bottom[b], bottom[a]];
        let z_side = if self.lens.cos_yaw >= 0.0 {
            wall(3, 2)
        } else {
            wall(0, 1)
        };
        let x_side = if self.lens.sin_yaw >= 0.0 {
            wall(1, 2)
        } else {
            wall(0, 3)
        };
        Tower {
            top,
            z_side,
            x_side,
            depth: self.lens.point([week, 0.0, day]).1,
            index,
            is_pad: height == PAD_HEIGHT,
        }
    }
}

pub(super) struct Tower {
    pub(super) top: [Pos2; 4],
    pub(super) z_side: [Pos2; 4],
    pub(super) x_side: [Pos2; 4],
    pub(super) depth: f32,
    pub(super) index: usize,
    pub(super) is_pad: bool,
}

impl Tower {
    pub(super) fn contains(&self, point: Pos2) -> bool {
        contains(&self.top, point)
            || (!self.is_pad && (contains(&self.x_side, point) || contains(&self.z_side, point)))
    }
}

fn contains(corners: &[Pos2; 4], point: Pos2) -> bool {
    let mut inside = false;
    for (a, b) in corners.iter().zip(corners.iter().cycle().skip(1)) {
        if (a.y > point.y) != (b.y > point.y)
            && point.x < a.x + (b.x - a.x) * (point.y - a.y) / (b.y - a.y)
        {
            inside = !inside;
        }
    }
    inside
}

pub(super) fn height(value: f64, max_visible: f64, level: usize) -> f32 {
    if value <= 0.0 && level == 0 {
        return PAD_HEIGHT;
    }
    let ratio = if value > 0.0 && max_visible > 0.0 {
        (value / max_visible).min(1.0) as f32
    } else {
        (level as f32 / 4.0).max(0.14)
    };
    MIN_HEIGHT + ratio.powf(0.65) * (MAX_HEIGHT - MIN_HEIGHT)
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Coloring {
    #[default]
    Heat,
    Tool,
}

#[derive(Clone, Copy)]
pub(in crate::windows) enum Control {
    Heat,
    TopTool,
    Orbit(f32, f32),
    Pan(f32, f32),
    Zoom(f32),
    Reset,
}

struct TowerData {
    height: f32,
    level: usize,
    tool: Option<Tool>,
}

struct Scene {
    frame: Arc<Frame>,
    metric: Metric,
    towers: Vec<TowerData>,
    months: Vec<(usize, Date)>,
    legend: Vec<Tool>,
    peak: Option<usize>,
}

impl Scene {
    fn new(frame: &Arc<Frame>, metric: Metric) -> Self {
        let value = |cell: &Cell| match metric {
            Metric::Tokens => cell.total.unwrap_or(0) as f64,
            Metric::Cost => cell.known_cost().unwrap_or(0.0),
        };
        let mut peak = None;
        let mut maximum = 0.0;
        for (index, amount) in frame.cells.iter().map(value).enumerate() {
            if amount > maximum {
                peak = Some(index);
                maximum = amount;
            }
        }
        let mut counts = BTreeMap::new();
        let mut months = Vec::new();
        let towers = frame
            .cells
            .iter()
            .enumerate()
            .map(|(index, cell)| {
                let level = frame.level(cell, metric);
                let tool = top_tool(cell);
                if let Some(tool) = tool {
                    *counts.entry(tool).or_insert(0_usize) += 1;
                }
                if chrono::Datelike::day(&cell.day) == 1 {
                    months.push((index / 7, cell.day));
                }
                TowerData {
                    height: height(value(cell), maximum, level),
                    level,
                    tool,
                }
            })
            .collect();
        let mut legend: Vec<_> = counts.into_iter().collect();
        legend.sort_by(|(a, left), (b, right)| {
            right
                .cmp(left)
                .then_with(|| tool_label(*a).cmp(tool_label(*b)))
        });
        Self {
            frame: frame.clone(),
            metric,
            towers,
            months,
            legend: legend.into_iter().take(5).map(|(tool, _)| tool).collect(),
            peak,
        }
    }
}

pub(super) fn top_tool(cell: &Cell) -> Option<Tool> {
    Tool::ALL
        .into_iter()
        .zip(cell.by_tool?)
        .filter(|(_, count)| *count > 0)
        .max_by(|(a, left), (b, right)| {
            left.cmp(right)
                .then_with(|| tool_label(*b).cmp(tool_label(*a)))
        })
        .map(|(tool, _)| tool)
}

fn tool_label(tool: Tool) -> &'static str {
    if tool == Tool::Claude {
        "Claude"
    } else {
        tool.name()
    }
}

struct Layout {
    rect: Rect,
    camera: Camera,
    projection: Projection,
    towers: Vec<Tower>,
    months: Vec<(Pos2, Date)>,
    painted: Option<Painted>,
}

impl Layout {
    fn new(rect: Rect, camera: Camera, scene: &Scene) -> Self {
        let projection = Projection::new(rect, scene.towers.len().div_ceil(7), camera);
        let mut towers: Vec<_> = scene
            .towers
            .iter()
            .enumerate()
            .map(|(index, day)| projection.tower(index, day.height))
            .collect();
        towers.sort_by(|a, b| b.depth.total_cmp(&a.depth));
        let mut months: Vec<_> = scene
            .months
            .iter()
            .map(|&(column, date)| (projection.month_position(column), date))
            .collect();
        months.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
        Self {
            rect,
            camera,
            projection,
            towers,
            months,
            painted: None,
        }
    }

    fn hit(&self, pos: Pos2, scene: &Scene, lifted: Option<usize>) -> Option<usize> {
        self.towers
            .iter()
            .rev()
            .find(|tower| {
                tower.contains(pos)
                    || (lifted == Some(tower.index) && self.lifted(tower, scene).contains(pos))
            })
            .map(|tower| tower.index)
    }

    fn lifted(&self, tower: &Tower, scene: &Scene) -> Tower {
        let lift = if tower.is_pad { 0.08 } else { 0.24 };
        self.projection
            .lifted_tower(tower.index, scene.towers[tower.index].height, lift)
    }
}

struct Painted {
    palette: Palette,
    color: Coloring,
    picked: Option<usize>,
    mesh: Arc<egui::Mesh>,
}

struct Drag {
    button: egui::PointerButton,
    origin: Pos2,
    last: Pos2,
    moved: bool,
    pan: bool,
    last_move: f64,
    velocity: Vec2,
}

#[derive(Default)]
pub(super) struct View {
    camera: Camera,
    motion: CameraMotion,
    last_motion_frame: Option<f64>,
    motion_preference: Option<(f64, bool)>,
    coloring: Coloring,
    drag: Option<Drag>,
    owns_wheel_scroll: bool,
    hide_hint: bool,
    picked: Option<usize>,
    scene: Option<Scene>,
    layout: Option<Layout>,
    pending: Vec<Control>,
    reported_motion: Option<MotionSample>,
    reported: Option<Presentation>,
}

impl View {
    pub(super) fn command(&mut self, command: Control) {
        self.pending.push(command);
    }

    pub(super) fn leave(&mut self) {
        self.drag = None;
        self.camera = self.motion.target(self.camera);
        self.stop_motion();
        self.owns_wheel_scroll = false;
        self.picked = None;
        self.pending.clear();
        self.reported_motion = None;
        self.reported = None;
    }

    pub(super) fn draw(
        &mut self,
        ui: &mut Ui,
        frame: &Arc<Frame>,
        metric: Metric,
        currency: currency::Display,
        palette: Palette,
        pointer: PointerFrame,
    ) -> Option<(Date, egui::Id)> {
        if frame.cells.is_empty() {
            return None;
        }
        let language = desktop_locale::language(ui);
        let (rect, canvas) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), 312.0),
            egui::Sense::click_and_drag(),
        );
        canvas.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Canvas,
                true,
                language.text(Text::DashboardSkylineKeys),
            )
        });
        if self
            .scene
            .as_ref()
            .is_none_or(|scene| !Arc::ptr_eq(frame, &scene.frame) || metric != scene.metric)
        {
            self.scene = Some(Scene::new(frame, metric));
            self.layout = None;
            self.picked = None;
        }
        let (moved, blocked) = self.update_camera(ui, &canvas, rect, pointer);
        let scene = self.scene.as_ref().expect("activity scene");
        if self
            .layout
            .as_ref()
            .is_none_or(|layout| layout.camera != self.camera || layout.rect != rect)
        {
            self.layout = Some(Layout::new(rect, self.camera, scene));
        }
        let layout = self.layout.as_mut().expect("activity layout");
        let pointer = canvas.hover_pos().or_else(|| canvas.interact_pointer_pos());
        let picked = (!blocked && (!moved || canvas.clicked()) && self.drag.is_none())
            .then_some(pointer)
            .flatten()
            .and_then(|pos| layout.hit(pos, scene, self.picked));
        self.picked = picked;

        let dark = palette.dark;
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        paint_deck(&painter, &layout.projection, picked, palette, dark);
        if layout.painted.as_ref().is_none_or(|paint| {
            paint.palette != palette || paint.color != self.coloring || paint.picked != picked
        }) {
            let mesh = paint_towers(layout, scene, picked, self.coloring, palette, dark);
            layout.painted = Some(Painted {
                palette,
                color: self.coloring,
                picked,
                mesh: Arc::new(mesh),
            });
        }
        painter.add(egui::Shape::mesh(
            layout.painted.as_ref().expect("tower mesh").mesh.clone(),
        ));
        let mut last = f32::NEG_INFINITY;
        for &(pos, date) in &layout.months {
            if pos.x - last >= 30.0 {
                let color = if picked.is_some_and(|index| {
                    use chrono::Datelike;
                    let hovered = frame.cells[index].day;
                    (hovered.year(), hovered.month()) == (date.year(), date.month())
                }) {
                    palette.text
                } else {
                    palette.secondary.gamma_multiply(0.72)
                };
                painter.text(
                    pos,
                    egui::Align2::CENTER_CENTER,
                    language.short_month(date),
                    desktop_look::font(ui, 10.0),
                    color,
                );
                last = pos.x;
            }
        }
        if self.coloring == Coloring::Tool {
            let mut left = rect.left() + 4.0;
            let top = rect.top() + 11.0;
            for &tool in &scene.legend {
                let color = palette.tool_color(tool);
                painter.circle_filled(egui::pos2(left + 3.0, top), 3.0, color);
                let label = painter.text(
                    egui::pos2(left + 10.0, top),
                    egui::Align2::LEFT_CENTER,
                    tool_label(tool),
                    desktop_look::font(ui, 10.0),
                    palette.text,
                );
                left = label.right() + 10.0;
            }
        }
        if !self.hide_hint {
            let color = palette.secondary.gamma_multiply(0.55);
            let hint = painter.layout_no_wrap(
                language.text(Text::DashboardSkylineHint).to_owned(),
                desktop_look::font(ui, 9.5),
                color,
            );
            // The view controls share this line.
            if hint.size().x + 190.0 <= rect.width() {
                let corner = rect.left_bottom() + egui::vec2(2.0, -5.0 - hint.size().y);
                painter.galley(corner, hint, color);
            }
        }
        if canvas.has_focus() {
            painter.rect_stroke(
                rect.shrink(1.0),
                2.0,
                Stroke::new(2.0, palette.accent),
                egui::StrokeKind::Inside,
            );
        }
        let hud = Rect::from_min_max(
            egui::pos2(rect.left(), rect.bottom() - 25.0),
            rect.right_bottom() - egui::vec2(2.0, 2.0),
        );
        let mut controls = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("skyline-controls")
                .max_rect(hud)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        controls.set_clip_rect(rect.intersect(ui.clip_rect()));
        controls.spacing_mut().item_spacing.x = 5.0;
        let name = language.text(Text::DashboardSkylineReset);
        if reset_button(&mut controls, name).clicked() {
            self.command(Control::Reset);
        }
        let colors = [
            (Coloring::Heat, language.text(Text::DashboardSkylineHeat)),
            (Coloring::Tool, language.text(Text::DashboardSkylineTopTool)),
        ];
        let mut coloring = self.coloring;
        if rows::segments(&mut controls, 9.5, &mut coloring, &colors) {
            self.command(match coloring {
                Coloring::Heat => Control::Heat,
                Coloring::Tool => Control::TopTool,
            });
        }
        if !self.pending.is_empty() {
            ui.ctx().request_repaint();
        }

        picked.and_then(|index| {
            let cell = &frame.cells[index];
            if canvas.clicked_by(egui::PointerButton::Primary)
                && !canvas.double_clicked()
                && cell.total.is_some()
            {
                self.hide_hint = true;
                Some((cell.day, canvas.id))
            } else {
                if canvas.hovered() {
                    egui::Tooltip::for_widget(&canvas)
                        .at_pointer()
                        .show(|ui| cell.tooltip(ui, currency));
                }
                None
            }
        })
    }

    fn reset(&mut self) {
        self.motion = CameraMotion::Ease(Camera::default());
        self.hide_hint = true;
    }

    fn stop_motion(&mut self) {
        self.motion = CameraMotion::Idle;
        self.last_motion_frame = None;
        self.motion_preference = None;
    }

    fn apply(&mut self, input: Control, size: Vec2) {
        match input {
            Control::Heat => self.coloring = Coloring::Heat,
            Control::TopTool => self.coloring = Coloring::Tool,
            Control::Orbit(x, y) => {
                self.camera = self.motion.target(self.camera);
                self.stop_motion();
                self.camera.orbit(egui::vec2(x, y));
            }
            Control::Pan(x, y) => {
                self.camera = self.motion.target(self.camera);
                self.stop_motion();
                self.camera.pan(egui::vec2(x, y), size);
            }
            Control::Zoom(delta) => {
                let mut target = self.motion.target(self.camera);
                target.zoom_by(delta, size);
                self.motion = CameraMotion::Ease(target);
            }
            Control::Reset => self.reset(),
        }
    }

    fn update_camera(
        &mut self,
        ui: &Ui,
        canvas: &egui::Response,
        rect: Rect,
        pointer: PointerFrame,
    ) -> (bool, bool) {
        use egui::{Event, Key, Modifiers, MouseWheelUnit, PointerButton};
        let before = (self.camera, self.coloring);
        let size = rect.size();
        let now = ui.input(|input| input.time);
        for input in std::mem::take(&mut self.pending) {
            self.apply(input, size);
        }

        let focused = canvas.has_focus();
        let mut blocked = pointer.restart_at.is_some();
        if blocked {
            self.drag = None;
        }
        let first_pass = ui.ctx().current_pass_index() == 0;
        let mut released = false;
        ui.input_mut(|input| {
            for (index, event) in input.events.iter().enumerate() {
                let pointer_input = first_pass && index >= pointer.restart_at.unwrap_or(0);
                match *event {
                    Event::PointerButton {
                        pos,
                        button,
                        pressed: true,
                        modifiers,
                    } if pointer_input
                        && self.drag.is_none()
                        && rect.contains(pos)
                        && (canvas.is_pointer_button_down_on() || canvas.contains_pointer())
                        && matches!(
                            button,
                            PointerButton::Primary
                                | PointerButton::Secondary
                                | PointerButton::Middle
                        ) =>
                    {
                        self.stop_motion();
                        self.drag = Some(Drag {
                            button,
                            origin: pos,
                            last: pos,
                            moved: false,
                            pan: button != PointerButton::Primary || modifiers.shift,
                            last_move: now,
                            velocity: Vec2::ZERO,
                        });
                    }
                    Event::PointerMoved(pos) if pointer_input && self.drag.is_some() => {
                        let drag = self.drag.as_mut().expect("camera drag");
                        let delta = pos - drag.last;
                        drag.last = pos;
                        drag.last_move = now;
                        drag.moved |= pos.distance(drag.origin) >= 4.0;
                        if drag.pan {
                            self.camera.pan(delta, size);
                        } else {
                            drag.velocity = self.camera.orbit(delta) * egui::vec2(0.42, 0.38);
                        }
                        self.hide_hint |= drag.moved;
                    }
                    Event::PointerButton {
                        button,
                        pressed: false,
                        ..
                    } if pointer_input
                        && self.drag.as_ref().is_some_and(|drag| drag.button == button) =>
                    {
                        let drag = self.drag.take().expect("camera drag");
                        blocked |= drag.moved || drag.pan;
                        if !drag.pan
                            && pointer.recent_release.unwrap_or_else(|| {
                                let age = now - drag.last_move;
                                // Events drained together have no ordering in frame time.
                                age > 0.0 && age <= 0.055
                            })
                            && drag.velocity.x.abs().max(drag.velocity.y.abs()) > 0.0005
                        {
                            self.motion = CameraMotion::Coast(drag.velocity);
                            released = true;
                        }
                    }
                    Event::PointerGone | Event::WindowFocused(false) => {
                        self.drag = None;
                        blocked = true;
                    }
                    Event::MouseWheel {
                        unit,
                        delta,
                        modifiers,
                        ..
                    } if delta != Vec2::ZERO => {
                        self.owns_wheel_scroll = if canvas.hovered() {
                            let coefficient = match unit {
                                MouseWheelUnit::Point => 1.0,
                                MouseWheelUnit::Line => 16.0,
                                MouseWheelUnit::Page => 120.0,
                            };
                            let mut camera = self.motion.target(self.camera);
                            let (interacted, accepted) =
                                wheel(&mut camera, delta, coefficient, modifiers, size);
                            if accepted {
                                self.camera = camera;
                                let zoom = modifiers.ctrl || modifiers.mac_cmd;
                                if !matches!(self.motion, CameraMotion::Coast(_)) || !zoom {
                                    self.stop_motion();
                                }
                                if !zoom && let Some(drag) = &mut self.drag {
                                    drag.velocity = Vec2::ZERO;
                                }
                            }
                            self.hide_hint |= interacted;
                            accepted
                        } else {
                            false
                        };
                    }
                    Event::Zoom(factor) if canvas.hovered() => {
                        if let CameraMotion::Ease(target) = self.motion {
                            self.camera = target;
                            self.stop_motion();
                        }
                        self.camera.zoom_by((factor - 1.0).clamp(-0.18, 0.18), size);
                    }
                    _ => {}
                }
            }
            if self.owns_wheel_scroll {
                self.owns_wheel_scroll = input.smooth_scroll_delta != Vec2::ZERO;
                input.smooth_scroll_delta = Vec2::ZERO;
            }
            if !focused
                || self.drag.is_some()
                || input.modifiers.alt
                || input.modifiers.ctrl
                || input.modifiers.command
            {
                return;
            }
            let mods = if input.modifiers.shift {
                Modifiers::SHIFT
            } else {
                Modifiers::NONE
            };
            for (key, x, y) in [
                (Key::ArrowLeft, -18.0, 0.0),
                (Key::ArrowRight, 18.0, 0.0),
                (Key::ArrowUp, 0.0, -18.0),
                (Key::ArrowDown, 0.0, 18.0),
            ] {
                if input.consume_key(mods, key) {
                    let movement = if mods.shift {
                        Control::Pan(x, y)
                    } else {
                        Control::Orbit(x, y)
                    };
                    self.apply(movement, size);
                }
            }
            if input.consume_key(mods, Key::Num0) {
                self.reset();
            } else if input.consume_key(mods, Key::Minus) {
                self.apply(Control::Zoom(-0.15), size);
            } else if input.consume_key(mods, Key::Plus) || input.consume_key(mods, Key::Equals) {
                self.apply(Control::Zoom(0.15), size);
            }
        });
        if canvas.double_clicked() {
            self.reset();
            blocked = true;
        }
        if self.drag.is_none() && self.motion != CameraMotion::Idle {
            if self
                .motion_preference
                .is_none_or(|(checked, _)| now - checked >= 2.0)
            {
                self.motion_preference = Some((now, surface::client_animations_enabled()));
            }
            let animate = self.motion_preference.is_some_and(|(_, allowed)| allowed);
            if !animate {
                self.motion.advance(&mut self.camera, 0.0, false);
            } else if first_pass && !released && self.last_motion_frame != Some(now) {
                let elapsed = self
                    .last_motion_frame
                    .map_or(16.0, |last| ((now - last) * 1000.0).clamp(4.0, 48.0) as f32);
                self.last_motion_frame = Some(now);
                self.motion
                    .advance(&mut self.camera, elapsed / 16.667, true);
            }
            if self.motion != CameraMotion::Idle {
                ui.ctx().request_repaint();
            } else {
                self.stop_motion();
            }
        }
        if self.drag.is_some() || canvas.hovered() {
            ui.ctx().set_cursor_icon(if self.drag.is_some() {
                egui::CursorIcon::Grabbing
            } else {
                egui::CursorIcon::Grab
            });
        }
        let moved = before != (self.camera, self.coloring);
        self.hide_hint |= moved;
        (moved, blocked)
    }

    pub(super) fn report(&mut self, metric: Metric, selected: Option<Date>) {
        let (Some(scene), Some(layout)) = (&self.scene, &self.layout) else {
            return;
        };
        let sample = MotionSample {
            yaw: self.camera.yaw,
            pitch: self.camera.pitch,
            zoom: self.camera.zoom,
            pan: [self.camera.pan.x, self.camera.pan.y],
            active: self.motion != CameraMotion::Idle,
        };
        if self.reported_motion != Some(sample) {
            super::emit_benchmark(super::BenchmarkEvent::DashboardSkylineMotion { sample });
            self.reported_motion = Some(sample);
        }
        if sample.active {
            return;
        }
        let first = scene.frame.cells.first().expect("activity cells").day;
        let days = scene
            .frame
            .cells
            .iter()
            .zip(&scene.towers)
            .filter_map(|(cell, tower)| {
                Some(Reading {
                    date: cell.day,
                    tokens: cell.total?,
                    usd: cell.known_cost(),
                    level: tower.level,
                    height: tower.height,
                    tool: tower.tool,
                })
            })
            .collect();
        let report = Presentation {
            first,
            through: scene.frame.date(),
            cells: scene.towers.len(),
            weeks: scene.towers.len().div_ceil(7),
            metric,
            coloring: self.coloring,
            yaw: self.camera.yaw,
            pitch: self.camera.pitch,
            zoom: self.camera.zoom,
            pan: [self.camera.pan.x, self.camera.pan.y],
            viewport: [layout.rect.width(), layout.rect.height()],
            selected,
            tool_legend: if self.coloring == Coloring::Tool {
                scene.legend.clone()
            } else {
                Vec::new()
            },
            days,
        };
        if self.reported.as_ref() != Some(&report) {
            super::emit_benchmark(super::BenchmarkEvent::DashboardSkyline {
                presentation: report.clone(),
            });
            self.reported = Some(report);
        }
    }
}

fn wheel(
    camera: &mut Camera,
    delta: Vec2,
    units: f32,
    modifiers: egui::Modifiers,
    size: Vec2,
) -> (bool, bool) {
    if modifiers.ctrl || modifiers.mac_cmd {
        let coefficient = if modifiers.mac_cmd { 0.0038 } else { 0.01 };
        camera.zoom_by((delta.y * coefficient).clamp(-0.18, 0.18), size);
        return (delta.y != 0.0, true);
    }
    let offset = delta * units;
    let zoomed = camera.zoom() > 1.02;
    if !zoomed && !modifiers.shift && offset.x.abs() <= offset.y.abs() {
        return (false, false);
    }
    let shift_axis = modifiers.shift && offset.x == 0.0;
    let x = if shift_axis { offset.y } else { offset.x };
    let y = if zoomed && !shift_axis { offset.y } else { 0.0 };
    camera.pan(egui::vec2(x, y), size);
    (offset != Vec2::ZERO, true)
}

fn paint_deck(
    painter: &egui::Painter,
    projection: &Projection,
    picked: Option<usize>,
    palette: Palette,
    dark: bool,
) {
    let floor = |x, z| projection.point([x, 0.0, z]);
    let edge = projection.weeks * 0.5 + 0.5;
    let deck = [
        floor(-edge, -4.0),
        floor(edge, -4.0),
        floor(edge, 4.0),
        floor(-edge, 4.0),
    ];
    let base = if dark {
        Color32::WHITE.gamma_multiply(0.022)
    } else {
        Color32::from_rgb(18, 24, 38).gamma_multiply(0.028)
    };
    painter.add(egui::Shape::convex_polygon(
        deck.to_vec(),
        base,
        Stroke::new(
            0.7,
            palette
                .secondary
                .gamma_multiply(if dark { 0.09 } else { 0.12 }),
        ),
    ));
    for week in (0..=projection.weeks as usize).step_by(4) {
        let x = week as f32 - projection.weeks / 2.0;
        painter.line_segment(
            [floor(x, -3.5), floor(x, 3.5)],
            Stroke::new(
                0.6,
                palette
                    .secondary
                    .gamma_multiply(if dark { 0.045 } else { 0.07 }),
            ),
        );
    }
    if let Some(index) = picked {
        let x = (index / 7) as f32 + 0.5 - projection.weeks * 0.5;
        let z = (index % 7) as f32 - 3.0;
        let edge = projection.weeks / 2.0;
        for strip in [
            [
                floor(-edge, z - 0.42),
                floor(edge, z - 0.42),
                floor(edge, z + 0.42),
                floor(-edge, z + 0.42),
            ],
            [
                floor(x - 0.42, -3.5),
                floor(x + 0.42, -3.5),
                floor(x + 0.42, 3.5),
                floor(x - 0.42, 3.5),
            ],
        ] {
            painter.add(egui::Shape::convex_polygon(
                strip.to_vec(),
                palette.heat[2].gamma_multiply(0.12),
                Stroke::NONE,
            ));
        }
    }
}

const CRYSTAL_OPACITY: [[f32; 6]; 4] = [
    [0.48, 0.30, 0.32, 0.14, 0.20, 0.08],
    [0.78, 0.54, 0.56, 0.28, 0.38, 0.18],
    [0.96, 0.80, 0.78, 0.44, 0.56, 0.30],
    [1.00, 0.92, 0.90, 0.58, 0.68, 0.38],
];

fn paint_towers(
    layout: &Layout,
    scene: &Scene,
    picked: Option<usize>,
    coloring: Coloring,
    palette: Palette,
    dark: bool,
) -> egui::Mesh {
    let mut mesh = egui::Mesh::default();
    for tower in &layout.towers {
        let hover = picked == Some(tower.index);
        let dimmed = picked.is_some() && !hover;
        let raised;
        let view = if hover {
            raised = layout.lifted(tower, scene);
            &raised
        } else {
            tower
        };
        if view.is_pad {
            let base = if dark {
                Color32::WHITE
            } else {
                Color32::from_rgb(100, 115, 135)
            };
            let opacity = if dimmed { 0.32 } else { 1.0 };
            let faces = if dark {
                [0.024, 0.015, 0.045]
            } else {
                [0.045, 0.028, 0.085]
            };
            for (face, alpha) in [view.z_side, view.x_side, view.top].into_iter().zip(faces) {
                quad(&mut mesh, face, [base.gamma_multiply(alpha * opacity); 4]);
            }
            let outline = if hover {
                0.45
            } else if dark {
                0.06
            } else {
                0.08
            };
            rim(
                &mut mesh,
                &view.top,
                palette.secondary.gamma_multiply(outline * opacity),
                if hover { 0.9 } else { 0.4 },
            );
            continue;
        }
        let day = &scene.towers[tower.index];
        let level = day.level.clamp(1, 4);
        let tool = (coloring == Coloring::Tool).then_some(day.tool).flatten();
        let base = tool.map_or(palette.heat[level - 1], |tool| {
            palette
                .tool_color(tool)
                .lerp_to_gamma(Color32::WHITE, [0.0, 0.0, 0.06, 0.16][level - 1])
        });
        let opacity = if dimmed { 0.38 } else { 1.0 };
        let [ta, tb, za, zb, xa, xb] = CRYSTAL_OPACITY[level - 1];
        let shade = |amount: f32, alpha: f32| {
            let rgb = base.lerp_to_gamma(Color32::BLACK, 1.0 - amount);
            rgb.gamma_multiply(alpha * opacity)
        };
        let dark_z = shade(0.88, zb);
        let light_z = shade(0.94, za);
        let dark_x = shade(0.72, xb);
        let light_x = shade(0.78, xa);
        quad(&mut mesh, view.z_side, [light_z, light_z, dark_z, dark_z]);
        quad(&mut mesh, view.x_side, [light_x, light_x, dark_x, dark_x]);
        let bright = base.lerp_to_gamma(Color32::WHITE, if tool.is_some() { 0.22 } else { 0.18 });
        let hover_extra = if hover { 0.1 } else { 0.0 };
        let bright = if hover {
            bright.lerp_to_gamma(Color32::WHITE, 0.28)
        } else {
            bright
        };
        let light = bright.gamma_multiply((ta + hover_extra).min(1.0) * opacity);
        let dark = base.gamma_multiply((tb + hover_extra).min(1.0) * opacity);
        let mid = light.lerp_to_gamma(dark, 0.5);
        quad(&mut mesh, view.top, [light, mid, dark, mid]);
        if hover {
            rim(&mut mesh, &view.top, bright.gamma_multiply(0.9), 1.0);
        } else if level >= 3 || scene.peak == Some(tower.index) {
            let high = if level == 4 || scene.peak == Some(tower.index) {
                0.72
            } else {
                0.48
            };
            let line = Color32::WHITE.gamma_multiply(high * opacity);
            segment(&mut mesh, view.z_side[0], view.z_side[1], line, 0.65);
            segment(&mut mesh, view.x_side[0], view.x_side[1], line, 0.65);
        }
    }
    mesh
}

fn quad(mesh: &mut egui::Mesh, points: [Pos2; 4], colors: [Color32; 4]) {
    let first = mesh.vertices.len() as u32;
    for (point, color) in points.into_iter().zip(colors) {
        mesh.colored_vertex(point, color);
    }
    mesh.add_triangle(first, first + 1, first + 2);
    mesh.add_triangle(first, first + 2, first + 3);
}

fn segment(mesh: &mut egui::Mesh, a: Pos2, b: Pos2, color: Color32, width: f32) {
    let perpendicular = (b - a).rot90().normalized() * (width * 0.5);
    quad(
        mesh,
        [
            a + perpendicular,
            b + perpendicular,
            b - perpendicular,
            a - perpendicular,
        ],
        [color; 4],
    );
}

fn rim(mesh: &mut egui::Mesh, points: &[Pos2; 4], color: Color32, width: f32) {
    for (&a, &b) in points.iter().zip(points.iter().cycle().skip(1)) {
        segment(mesh, a, b, color, width);
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Reading {
    date: Date,
    tokens: u128,
    usd: Option<f64>,
    level: usize,
    height: f32,
    tool: Option<Tool>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(in crate::windows) struct Presentation {
    first: Date,
    through: Date,
    cells: usize,
    weeks: usize,
    metric: Metric,
    coloring: Coloring,
    yaw: f32,
    pitch: f32,
    zoom: f32,
    pan: [f32; 2],
    viewport: [f32; 2],
    selected: Option<Date>,
    tool_legend: Vec<Tool>,
    days: Vec<Reading>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub(in crate::windows) struct MotionSample {
    yaw: f32,
    pitch: f32,
    zoom: f32,
    pan: [f32; 2],
    active: bool,
}

fn reset_button(ui: &mut Ui, name: &str) -> egui::Response {
    let (rect, reset) = ui.allocate_exact_size(Vec2::splat(22.0), egui::Sense::click());
    reset.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    let look = Look::of(ui);
    let lit = reset.hovered() || reset.has_focus();
    let (shade, color) = if lit {
        (0.1, look.text)
    } else {
        (0.045, look.muted)
    };
    let edge = if reset.has_focus() {
        look.accent
    } else {
        look.line(0.085)
    };
    crate::desktop_look::bordered(ui.painter(), rect, 7, look.overlay(shade), (1.0, edge));
    icons::paint(ui.painter(), icons::RESET, rect.shrink(6.0), color);
    reset.on_hover_text(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::ChartDay;

    #[test]
    fn reference_points_and_orbit_use_the_same_projection() {
        let viewport = Rect::from_min_size(Pos2::ZERO, egui::vec2(692.0, 310.0));
        let mut camera = Camera::default();
        let project = Projection::new(viewport, 53, camera);
        let corner = project.point([11.5, MAX_HEIGHT, 2.5]);
        assert!(corner.distance(egui::pos2(474.09976, 156.13306)) < 0.001);
        let edge = project.point([-26.39, PAD_HEIGHT, -3.39]);
        assert!(edge.distance(egui::pos2(80.57225, 101.05948)) < 0.001);
        let tower = project.tower(209, MAX_HEIGHT);
        let center = tower.top[0].lerp(tower.top[2], 0.5);
        assert!(tower.contains(center));
        assert_eq!(tower.index, 209);
        assert!(tower.depth > 0.0);
        camera.orbit(egui::vec2(32.0, 20.0));
        assert!((camera.yaw - 0.084).abs() < 1e-6);
        assert!((camera.pitch - 0.636).abs() < 1e-6);
    }

    #[test]
    fn reference_camera_motion_eases_coasts_and_obeys_reduced_motion() {
        let tick = 16.0 / 16.667;
        let mut camera = Camera {
            yaw: 0.084,
            pitch: 0.636,
            zoom: 1.15,
            pan: egui::vec2(18.0, 0.0),
        };
        let mut motion = CameraMotion::Ease(Camera::default());
        motion.advance(&mut camera, tick, true);
        assert!((camera.yaw - 0.117937).abs() < 1e-6);
        assert!((camera.pitch - 0.617489).abs() < 1e-6);
        assert!((camera.zoom - 1.121076).abs() < 1e-6);
        assert!((camera.pan.x - 14.529169).abs() < 1e-5);
        for _ in 0..40 {
            motion.advance(&mut camera, 1.0, true);
        }
        assert_eq!(camera, Camera::default());
        assert!(motion == CameraMotion::Idle);

        let angle = camera.orbit(egui::vec2(32.0, 20.0));
        motion = CameraMotion::Coast(angle * egui::vec2(0.42, 0.38));
        motion.advance(&mut camera, tick, true);
        assert!((camera.yaw - 0.013038).abs() < 1e-6);
        assert!((camera.pitch - 0.671020).abs() < 1e-6);
        let after_orbit = camera;
        motion.advance(&mut camera, tick, false);
        assert_eq!(camera, after_orbit);
        assert!(motion == CameraMotion::Idle);
        motion = CameraMotion::Ease(Camera::default());
        motion.advance(&mut camera, tick, false);
        assert_eq!(camera, Camera::default());
        assert!(motion == CameraMotion::Idle);

        camera.yaw = 3.1;
        motion = CameraMotion::Ease(Camera {
            yaw: -3.1,
            ..camera
        });
        motion.advance(&mut camera, tick, true);
        assert!(camera.yaw > 3.1, "yaw must cross the nearby wrap point");
    }

    #[test]
    fn heights_use_the_visible_maximum() {
        assert_eq!(height(0.0, 8.0, 0), PAD_HEIGHT);
        assert_eq!(height(400.0, 400.0, 3), MAX_HEIGHT);
        assert!((height(1.0, 8.0, 1) - 1.304213).abs() < 1e-5);
        assert!((height(100.0, 400.0, 1) - 1.750562).abs() < 1e-5);
    }

    #[test]
    fn pointer_picks_a_recorded_tower_and_keeps_the_mode_of_an_active_drag() {
        use egui::{Event, Modifiers, PointerButton, RawInput};
        use std::cell::Cell;

        let today = Date::from_ymd_opt(2026, 12, 15).unwrap();
        let days = super::super::home_activity_start(today)
            .iter_days()
            .take_while(|date| *date <= today)
            .map(|date| ChartDay {
                other_tokens: 0,
                date,
                tokens: (date == today)
                    .then(|| Tool::ALL.map(|tool| if tool == Tool::Codex { 260 } else { 0 })),
            })
            .collect();
        let frame = Arc::new(Frame::new(
            today,
            days,
            None,
            &Default::default(),
            None,
            None,
        ));
        let ctx = egui::Context::default();
        let directory = tempfile::tempdir().unwrap();
        let currency = currency::Settings::open(directory.path()).display();
        let mut view = View::default();
        let time = Cell::new(0.0);
        let render = |view: &mut View, events| {
            let mut selected = None;
            time.set(time.get() + 0.016);
            view.motion_preference.get_or_insert((time.get(), true));
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(900.0, 400.0))),
                time: Some(time.get()),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                selected = view.draw(
                    ui,
                    &frame,
                    Metric::Tokens,
                    currency,
                    Palette::workspace(ui),
                    PointerFrame::default(),
                );
            });
            output.textures_delta.clear();
            selected
        };
        let pointer = |pos, pressed, modifiers| Event::PointerButton {
            pos,
            pressed,
            modifiers,
            button: PointerButton::Primary,
        };
        assert_eq!(render(&mut view, Vec::new()), None);
        let before = view
            .layout
            .as_ref()
            .unwrap()
            .painted
            .as_ref()
            .unwrap()
            .mesh
            .clone();
        assert_eq!(render(&mut view, Vec::new()), None);
        assert!(Arc::ptr_eq(
            &before,
            &view.layout.as_ref().unwrap().painted.as_ref().unwrap().mesh
        ));

        let layout = view.layout.as_ref().unwrap();
        let tower = layout
            .towers
            .iter()
            .find(|tower| tower.index == frame.cells.len() - 1)
            .unwrap();
        let point = tower.top[0].lerp(tower.top[2], 0.5);
        assert!(layout.rect.contains(point));
        render(&mut view, vec![Event::PointerMoved(point)]);
        render(&mut view, vec![pointer(point, true, Modifiers::NONE)]);
        assert_eq!(
            render(&mut view, vec![pointer(point, false, Modifiers::NONE)]).map(|(day, _)| day),
            Some(today)
        );

        let canvas = view.layout.as_ref().unwrap().rect;
        let start = egui::pos2(canvas.left() + 35.0, canvas.top() + 35.0);
        render(&mut view, vec![Event::PointerMoved(start)]);
        render(&mut view, vec![pointer(start, true, Modifiers::SHIFT)]);
        let end = start + egui::vec2(32.0, 20.0);
        render(&mut view, vec![Event::PointerMoved(end)]);
        assert_eq!(
            render(&mut view, vec![pointer(end, false, Modifiers::NONE)]),
            None
        );
        assert_eq!(view.camera.pan, egui::vec2(32.0, 20.0));
        assert_eq!(view.camera.yaw, Camera::default().yaw);
        assert!(view.motion == CameraMotion::Idle);

        render(&mut view, vec![Event::PointerMoved(start)]);
        render(&mut view, vec![pointer(start, true, Modifiers::NONE)]);
        render(&mut view, vec![Event::PointerMoved(end)]);
        time.set(time.get() + 0.060);
        assert_eq!(
            render(&mut view, vec![pointer(end, false, Modifiers::NONE)]),
            None
        );
        assert!(view.motion == CameraMotion::Idle);

        render(&mut view, vec![Event::PointerMoved(start)]);
        render(&mut view, vec![pointer(start, true, Modifiers::NONE)]);
        render(&mut view, vec![Event::PointerMoved(end)]);
        let released = view.camera;
        assert_eq!(
            render(&mut view, vec![pointer(end, false, Modifiers::NONE)]),
            None
        );
        assert!(matches!(view.motion, CameraMotion::Coast(_)));
        assert_eq!(view.camera, released);
        render(&mut view, Vec::new());
        assert!(view.camera.yaw < released.yaw);
        assert!(view.camera.pitch > released.pitch);
        for _ in 0..50 {
            render(&mut view, Vec::new());
        }
        let settled = view.camera;
        assert!(view.motion == CameraMotion::Idle);
        render(&mut view, Vec::new());
        assert_eq!(view.camera, settled);

        time.set(time.get() + 0.200);
        view.command(Control::Reset);
        render(&mut view, Vec::new());
        let expected_yaw = settled.yaw
            + normalize_yaw(Camera::default().yaw - settled.yaw)
                * (1.0 - 0.8_f32.powf(16.0 / 16.667));
        assert!((view.camera.yaw - expected_yaw).abs() < 1e-6);
    }

    #[test]
    fn coasting_after_a_batched_move_and_release_uses_native_timing() {
        use egui::{Event, Modifiers, PointerButton, RawInput};

        let start = egui::pos2(20.0, 20.0);
        let end = start + egui::vec2(32.0, 20.0);
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(900.0, 400.0));
        let mut expected = Camera::default();
        expected.orbit(end - start);
        for recent in [Some(true), Some(false), None] {
            let mut view = View {
                drag: Some(Drag {
                    button: PointerButton::Primary,
                    origin: start,
                    last: start,
                    moved: false,
                    pan: false,
                    last_move: 0.95,
                    velocity: Vec2::ZERO,
                }),
                motion_preference: Some((1.0, true)),
                ..View::default()
            };
            let events = vec![
                Event::PointerMoved(end),
                Event::PointerButton {
                    pos: end,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ];
            let input = RawInput {
                screen_rect: Some(rect),
                time: Some(1.0),
                events,
                ..RawInput::default()
            };
            let mut output = egui::Context::default().run_ui(input, |ui| {
                let pass = ui.ctx().current_pass_index();
                let canvas = ui.allocate_rect(rect, egui::Sense::click_and_drag());
                view.update_camera(
                    ui,
                    &canvas,
                    rect,
                    PointerFrame {
                        recent_release: if pass == 0 { recent } else { None },
                        restart_at: None,
                    },
                );
                if pass == 0 {
                    ui.ctx()
                        .request_discard("test the release frame on a second pass");
                }
            });
            output.textures_delta.clear();
            assert_eq!(view.camera, expected);
            assert!(view.drag.is_none());
            assert_eq!(
                matches!(view.motion, CameraMotion::Coast(_)),
                recent == Some(true)
            );
            if recent == Some(true) {
                view.motion.advance(&mut view.camera, 16.0 / 16.667, true);
                assert!((view.camera.yaw - 0.013038219).abs() < 1e-5);
                assert!((view.camera.pitch - 0.6710201).abs() < 1e-5);
                for _ in 1..29 {
                    view.motion.advance(&mut view.camera, 1.0, true);
                }
                assert!(view.motion == CameraMotion::Idle);
                assert!((view.camera.yaw - (-0.3747958)).abs() < 1e-5);
                assert!((view.camera.pitch - 0.8624187).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn ordinary_wheel_scroll_stays_with_the_dashboard_until_zoomed() {
        let size = egui::vec2(692.0, 312.0);
        let mut camera = Camera::default();
        let vertical = egui::vec2(0.0, 48.0);
        assert_eq!(
            wheel(&mut camera, vertical, 1.0, egui::Modifiers::NONE, size),
            (false, false)
        );
        assert_eq!(camera, Camera::default());
        assert_eq!(
            wheel(&mut camera, vertical, 1.0, egui::Modifiers::CTRL, size),
            (true, true)
        );
        assert!((camera.zoom - 1.18).abs() < 1e-6);
        assert_eq!(
            wheel(&mut camera, vertical, 1.0, egui::Modifiers::NONE, size),
            (true, true)
        );
        assert_eq!(camera.pan.y, 48.0);
    }

    #[test]
    fn hovering_near_a_pads_edge_does_not_drop_the_hit_when_it_lifts() {
        let date = Date::from_ymd_opt(2026, 12, 15).unwrap();
        let data = Arc::new(Frame::new(
            date,
            vec![ChartDay {
                date,
                tokens: None,
                other_tokens: 0,
            }],
            None,
            &Default::default(),
            None,
            None,
        ));
        let scene = Scene::new(&data, Metric::Tokens);
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(692.0, 312.0));
        let layout = Layout::new(rect, Camera::default(), &scene);
        let pad = &layout.towers[0];
        let center = pad.top[0].lerp(pad.top[2], 0.5);
        let lower = pad
            .top
            .into_iter()
            .max_by(|a, b| a.y.total_cmp(&b.y))
            .unwrap();
        let point = lower.lerp(center, 0.05);
        assert!(pad.contains(point));
        assert!(!layout.lifted(pad, &scene).contains(point));
        assert_eq!(layout.hit(point, &scene, Some(0)), Some(0));
    }

    #[test]
    fn the_dashboard_does_not_consume_the_tail_of_a_wheel_routed_to_the_skyline() {
        use egui::{Event, Modifiers, MouseWheelSource, MouseWheelUnit, RawInput, TouchPhase};

        let date = Date::from_ymd_opt(2026, 12, 15).unwrap();
        let frame = Arc::new(Frame::new(
            date,
            vec![ChartDay {
                date,
                tokens: None,
                other_tokens: 0,
            }],
            None,
            &Default::default(),
            None,
            None,
        ));
        let ctx = egui::Context::default();
        let directory = tempfile::tempdir().unwrap();
        let currency = currency::Settings::open(directory.path()).display();
        let mut view = View::default();
        let render = |view: &mut View, events| {
            let mut offset = Vec2::ZERO;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(900.0, 420.0))),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                offset = egui::ScrollArea::vertical()
                    .show(ui, |ui| {
                        view.draw(
                            ui,
                            &frame,
                            Metric::Tokens,
                            currency,
                            Palette::workspace(ui),
                            PointerFrame::default(),
                        );
                        ui.add_space(800.0);
                    })
                    .state
                    .clamped_offset();
            });
            output.textures_delta.clear();
            offset
        };
        let wheel_event = || Event::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: egui::vec2(0.0, -2.0),
            phase: TouchPhase::Move,
            source: MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        };
        view.command(Control::Zoom(0.15));
        let origin = render(&mut view, Vec::new());
        let point = view.layout.as_ref().unwrap().rect.center();
        render(&mut view, vec![Event::PointerMoved(point)]);
        assert_eq!(render(&mut view, vec![wheel_event()]), origin);
        assert_eq!(view.camera.pan.y, -32.0);
        for _ in 0..8 {
            assert_eq!(render(&mut view, Vec::new()), origin);
        }
        let below = view.layout.as_ref().unwrap().rect.center_bottom() + egui::vec2(0.0, 12.0);
        render(&mut view, vec![Event::PointerMoved(below)]);
        assert!(render(&mut view, vec![wheel_event()]).y > origin.y);
        assert_eq!(view.camera.pan.y, -32.0);
    }
}
