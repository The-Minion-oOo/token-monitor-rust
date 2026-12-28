//! Draws one field of particles in flight between two pictures, on the graphics card and in the
//! app's own window.

use super::stage::{Matrix, OUTLINE, Out};
use super::{flat::Flat, shaders};
use crate::recap::formations::{Camera, Flow, Particles};
use eframe::egui::mutex::Mutex;
use eframe::egui::{Context, PaintCallback, Rect, Shape};
use eframe::egui_glow::{CallbackFn, ShaderVersion};
use eframe::glow::{self, HasContext, PixelPackData, PixelUnpackData};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const BLOOM_LEVELS: usize = 6;
const SMEAR_PARTS: i32 = 6;
/// Labels the picture makes room for, at most.
const PLATES: usize = 12;
static BENCHMARK_FLAT: AtomicBool = AtomicBool::new(false);

pub(in crate::windows) fn force_flat_for_benchmark() {
    BENCHMARK_FLAT.store(true, Ordering::Relaxed);
}

/// The moment to draw.
#[derive(Clone, Debug)]
pub(super) struct Frame {
    pub t: f64,
    pub flow_t: f64,
    pub swirl: f64,
    /// Set after a tunnel, whose lanes still run on.
    pub out: Option<Out>,
    /// How far the lanes have taken on the next colours.
    pub tint: f64,
    /// In pixels.
    pub size: [i32; 2],
    pub camera: Camera,
    /// Its place and its light.
    pub pointer: [f64; 3],
    pub light: bool,
    pub ink: [f64; 3],
    /// The middle and the half size of the room for the copy.
    pub quiet: [f64; 4],
    /// Where the picture fades at the top and at the bottom.
    pub edge: [f64; 2],
    pub gain: f64,
    pub glow: f64,
    pub min_px: f64,
    pub smear: f64,
    pub flow_rate: f64,
    pub line_fade: f64,
    pub mirror_fade: f64,
    /// Labels as the middle and the half size, with how much they show.
    pub plates: Vec<([f32; 4], f32)>,
}

/// Where the particles of a new picture start.
pub(super) enum From {
    /// They are in their places already.
    Place,
    /// From nothing, when the picture says from where.
    Origin,
    /// From where they are at this moment. After a tunnel they are turned about a point.
    Flight(Box<Frame>, Option<[f64; 3]>),
}

pub(super) enum Order {
    /// A new set of particles.
    Deal(Vec<[f32; 4]>),
    Aim {
        particles: Particles,
        lines: Vec<[f32; 4]>,
        flow: Option<Flow>,
        mirror: f64,
        from: From,
    },
    /// Lends a settled picture the colours of the next one.
    Tint(Vec<[f32; 4]>),
}

fn bytes<const N: usize>(data: &[[f32; N]]) -> &[u8] {
    // SAFETY: Any bytes of a slice of plain numbers can be read.
    unsafe { std::slice::from_raw_parts(data.as_ptr().cast(), size_of_val(data)) }
}

struct Field {
    count: i32,
    /// The place and the colour each particle left, twice: one is written from the other.
    from: [[glow::Buffer; 2]; 2],
    /// The place, the colour and the delay of the next picture.
    to: [glow::Buffer; 3],
    seed: glow::Buffer,
    side: usize,
    arrays: [glow::VertexArray; 2],
}

pub(in crate::windows) struct Target {
    pub(in crate::windows) texture: glow::Texture,
    pub(in crate::windows) frame: glow::Framebuffer,
    pub(in crate::windows) size: [i32; 2],
}

impl Target {
    pub(in crate::windows) fn new(
        gl: &glow::Context,
        [width, height]: [i32; 2],
        format: u32,
        kind: u32,
    ) -> Result<Self, String> {
        // SAFETY: See `program`.
        unsafe {
            let texture = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                format as i32,
                width,
                height,
                0,
                glow::RGBA,
                kind,
                PixelUnpackData::Slice(None),
            );
            for (key, value) in [
                (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
                (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
                (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
            ] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, key, value as i32);
            }
            let frame = gl
                .create_framebuffer()
                .inspect_err(|_| gl.delete_texture(texture))?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(frame));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(texture),
                0,
            );
            let target = Self {
                texture,
                frame,
                size: [width, height],
            };
            if gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE {
                Ok(target)
            } else {
                target.delete(gl);
                Err("The graphics card can't keep a picture to draw on".into())
            }
        }
    }

    pub(in crate::windows) fn delete(&self, gl: &glow::Context) {
        // SAFETY: See `program`. Nothing else has these.
        unsafe {
            gl.delete_texture(self.texture);
            gl.delete_framebuffer(self.frame);
        }
    }
}

/// The buffers and programs of one window. They go when this does.
pub(super) struct Engine {
    gl: Arc<glow::Context>,
    capture: glow::Program,
    draw: glow::Program,
    line: glow::Program,
    down: glow::Program,
    up: glow::Program,
    last: glow::Program,
    empty: glow::VertexArray,
    field: Option<Field>,
    aimed: bool,
    flow: Option<Flow>,
    mirror: f64,
    lines: Option<(glow::Buffer, i32)>,
    targets: Vec<Target>,
}

/// Sets values of a program in use.
pub(in crate::windows) struct Values<'a>(
    pub(in crate::windows) &'a glow::Context,
    pub(in crate::windows) glow::Program,
);

impl Values<'_> {
    pub(in crate::windows) fn set<const N: usize>(&self, name: &str, value: [f64; N]) {
        self.list(name, &[value.map(|v| v as f32)]);
    }

    fn list<const N: usize>(&self, name: &str, values: &[[f32; N]]) {
        let Self(gl, program) = self;
        let flat = values.as_flattened();
        // SAFETY: The program is in use. A name it doesn't have is ignored.
        unsafe {
            let at = gl.get_uniform_location(*program, name);
            let at = at.as_ref();
            match N {
                1 => gl.uniform_1_f32_slice(at, flat),
                2 => gl.uniform_2_f32_slice(at, flat),
                3 => gl.uniform_3_f32_slice(at, flat),
                4 => gl.uniform_4_f32_slice(at, flat),
                _ => gl.uniform_matrix_4_f32_slice(at, false, flat),
            }
        }
    }

    pub(in crate::windows) fn texture(&self, name: &str, unit: u32, texture: glow::Texture) {
        // SAFETY: As above, with a texture of the same context.
        unsafe {
            self.0.active_texture(glow::TEXTURE0 + unit);
            self.0.bind_texture(glow::TEXTURE_2D, Some(texture));
            let at = self.0.get_uniform_location(self.1, name);
            self.0.uniform_1_i32(at.as_ref(), unit as i32);
        }
    }
}

// SAFETY: Every call in here happens on the thread and in the context that egui draws with,
// with buffers and programs made by the same context.
pub(in crate::windows) unsafe fn program(
    gl: &glow::Context,
    vertex: &[&str],
    pixel: &str,
    captures: bool,
) -> Result<glow::Program, String> {
    let version = if ShaderVersion::get(gl).is_embedded() {
        "#version 300 es\nprecision highp float;\n"
    } else {
        "#version 330\n"
    };
    unsafe {
        let program = gl.create_program()?;
        let sources = [
            (glow::VERTEX_SHADER, vertex.concat()),
            (glow::FRAGMENT_SHADER, pixel.to_owned()),
        ];
        for (kind, source) in sources {
            let shader = gl
                .create_shader(kind)
                .inspect_err(|_| gl.delete_program(program))?;
            gl.shader_source(shader, &format!("{version}{source}"));
            gl.compile_shader(shader);
            gl.attach_shader(program, shader);
            gl.delete_shader(shader);
        }
        if captures {
            let names = ["vPos", "vCol"];
            gl.transform_feedback_varyings(program, &names, glow::SEPARATE_ATTRIBS);
        }
        gl.link_program(program);
        if gl.get_program_link_status(program) {
            return Ok(program);
        }
        let log = gl.get_program_info_log(program);
        gl.delete_program(program);
        Err(log)
    }
}

impl Engine {
    fn new(gl: Arc<glow::Context>) -> Result<Self, String> {
        let version = gl.version();
        if (version.major, version.minor) < if version.is_embedded { (3, 0) } else { (3, 3) } {
            return Err("OpenGL is too old for the recap".into());
        }
        // SAFETY: See `program`.
        unsafe {
            let mut programs = Vec::new();
            let mut make = |vertex: &[&str], pixel: &str, captures| {
                program(&gl, vertex, pixel, captures).inspect(|program| programs.push(*program))
            };
            let engine = (|| {
                Ok(Self {
                    capture: make(
                        &[shaders::FLIGHT, shaders::CAPTURE_VERTEX],
                        "void main() {}",
                        true,
                    )?,
                    draw: make(
                        &[shaders::FLIGHT, shaders::DRAW_VERTEX],
                        shaders::DRAW_PIXEL,
                        false,
                    )?,
                    line: make(&[shaders::LINE_VERTEX], shaders::LINE_PIXEL, false)?,
                    down: make(&[shaders::QUAD_VERTEX], shaders::DOWN_PIXEL, false)?,
                    up: make(&[shaders::QUAD_VERTEX], shaders::UP_PIXEL, false)?,
                    last: make(&[shaders::QUAD_VERTEX], shaders::FINAL_PIXEL, false)?,
                    empty: gl.create_vertex_array()?,
                    field: None,
                    aimed: false,
                    flow: None,
                    mirror: 0.0,
                    lines: None,
                    targets: Vec::new(),
                    gl: Arc::clone(&gl),
                })
            })();
            if engine.is_err() {
                for program in programs {
                    gl.delete_program(program);
                }
            }
            engine
        }
    }

    fn buffer(&self, data: &[u8], usage: u32) -> Result<glow::Buffer, String> {
        // SAFETY: See `program`.
        unsafe {
            let buffer = self.gl.create_buffer()?;
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
            self.gl
                .buffer_data_u8_slice(glow::ARRAY_BUFFER, data, usage);
            Ok(buffer)
        }
    }

    fn fill(&self, buffer: glow::Buffer, data: &[u8]) {
        // SAFETY: See `program`. The data is as long as the buffer.
        unsafe {
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
            self.gl
                .buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, data);
        }
    }

    fn deal(&mut self, seed: &[[f32; 4]]) -> Result<(), String> {
        self.drop_field();
        let gl = Arc::clone(&self.gl);
        let blank = vec![[0.0_f32; 4]; seed.len()];
        let empty = |usage| self.buffer(bytes(&blank), usage);
        let pair = || Ok::<_, String>([empty(glow::DYNAMIC_COPY)?, empty(glow::DYNAMIC_COPY)?]);
        let from = [pair()?, pair()?];
        let to = [
            empty(glow::DYNAMIC_DRAW)?,
            empty(glow::DYNAMIC_DRAW)?,
            self.buffer(&bytes(&blank)[..seed.len() * 4], glow::DYNAMIC_DRAW)?,
        ];
        let seeds = self.buffer(bytes(seed), glow::STATIC_DRAW)?;
        let array = |[place, color]: [glow::Buffer; 2]| {
            // SAFETY: See `program`. Each part has an entry for every particle.
            unsafe {
                let array = gl.create_vertex_array()?;
                gl.bind_vertex_array(Some(array));
                let parts = [place, color, to[0], to[1], to[2], seeds];
                for (i, part) in (0..).zip(parts) {
                    gl.bind_buffer(glow::ARRAY_BUFFER, Some(part));
                    gl.enable_vertex_attrib_array(i);
                    let size = if i == 4 { 1 } else { 4 };
                    gl.vertex_attrib_pointer_f32(i, size, glow::FLOAT, false, 0, 0);
                }
                gl.bind_vertex_array(None);
                Ok::<_, String>(array)
            }
        };
        self.field = Some(Field {
            count: seed.len() as i32,
            arrays: [array(from[0])?, array(from[1])?],
            from,
            to,
            seed: seeds,
            side: 0,
        });
        self.aimed = false;
        Ok(())
    }

    /// What decides where the particles are at a moment.
    fn flight(&self, program: glow::Program, frame: &Frame) -> Values<'_> {
        let values = Values(&self.gl, program);
        values.set("uT", [frame.t]);
        values.set("uSwirl", [frame.swirl]);
        values.set("uOut", frame.out.as_ref().map_or([0.0; 3], |out| out.lanes));
        if let Some(out) = &frame.out {
            values.set("uAt", out.at);
            let outline = out.outline.as_ref();
            let edges = outline.map_or(&[[0.0; 2]; OUTLINE], |outline| &outline.edges);
            values.list("uEdges", edges);
            let span = outline.map_or([0.0; 2], |outline| [outline.from, outline.width]);
            values.list("uSpan", &[span]);
        }
        values.set("uTint", [frame.tint]);
        values.set("uFlowT", [frame.flow_t]);
        let flow = self.flow.map(|flow| [flow.near, flow.length, flow.speed]);
        values.set("uFlow", flow.unwrap_or_default());
        values
    }

    /// Sets off for a new picture from wherever every particle is right now.
    fn aim(&mut self, particles: &Particles, from: &From) {
        let Some(field) = &self.field else {
            return;
        };
        let gl = &self.gl;
        let mut side = field.side;
        match from {
            From::Flight(frame, turn) if self.aimed => {
                let [place, color] = field.from[1 - side];
                // SAFETY: See `program`. The other side is only written here.
                unsafe {
                    gl.use_program(Some(self.capture));
                    let values = self.flight(self.capture, frame);
                    let [x, y, z] = turn.unwrap_or_default();
                    values.set("uTurn", [x, y, z, f64::from(u8::from(turn.is_some()))]);
                    gl.bind_vertex_array(Some(field.arrays[side]));
                    gl.bind_buffer(glow::ARRAY_BUFFER, None);
                    gl.bind_buffer_base(glow::TRANSFORM_FEEDBACK_BUFFER, 0, Some(place));
                    gl.bind_buffer_base(glow::TRANSFORM_FEEDBACK_BUFFER, 1, Some(color));
                    gl.enable(glow::RASTERIZER_DISCARD);
                    gl.begin_transform_feedback(glow::POINTS);
                    gl.draw_arrays(glow::POINTS, 0, field.count);
                    gl.end_transform_feedback();
                    gl.disable(glow::RASTERIZER_DISCARD);
                    gl.bind_buffer_base(glow::TRANSFORM_FEEDBACK_BUFFER, 0, None);
                    gl.bind_buffer_base(glow::TRANSFORM_FEEDBACK_BUFFER, 1, None);
                    gl.bind_vertex_array(None);
                }
                side = 1 - side;
            }
            _ => {
                let origin = particles
                    .origin
                    .as_ref()
                    .filter(|_| !matches!(from, From::Place));
                let [places, colors] =
                    origin.map_or([&particles.pos, &particles.col], |[pos, col]| [pos, col]);
                let [place, color] = field.from[side];
                self.fill(place, bytes(places));
                self.fill(color, bytes(colors));
            }
        }
        self.fill(field.to[0], bytes(&particles.pos));
        self.fill(field.to[1], bytes(&particles.col));
        self.fill(field.to[2], bytes(particles.delay.as_chunks::<1>().0));
        if let Some(field) = &mut self.field {
            field.side = side;
        }
        self.aimed = true;
    }

    fn follow(&mut self, order: &Order) -> Result<(), String> {
        match order {
            Order::Deal(seed) => self.deal(seed)?,
            Order::Aim {
                particles,
                lines,
                flow,
                mirror,
                from,
            } => {
                self.aim(particles, from);
                self.flow = *flow;
                self.mirror = *mirror;
                if let Some((buffer, _)) = self.lines.take() {
                    // SAFETY: See `program`. Nothing else has this buffer.
                    unsafe { self.gl.delete_buffer(buffer) };
                }
                if !lines.is_empty() {
                    let buffer = self.buffer(bytes(lines), glow::STATIC_DRAW)?;
                    self.lines = Some((buffer, lines.len() as i32));
                }
            }
            Order::Tint(colors) => {
                if let Some(field) = &self.field {
                    self.fill(field.from[field.side][1], bytes(colors));
                }
            }
        }
        Ok(())
    }

    fn make_targets(&mut self, mut size: [i32; 2]) -> Result<(), String> {
        if (self.targets.first()).is_some_and(|target| target.size == size) {
            return Ok(());
        }
        for target in std::mem::take(&mut self.targets) {
            target.delete(&self.gl);
        }
        while self.targets.len() <= BLOOM_LEVELS && size.iter().all(|&side| side > 2) {
            let target = Target::new(&self.gl, size, glow::RGBA16F, glow::HALF_FLOAT)?;
            self.targets.push(target);
            size = size.map(|side| (side + 1) / 2);
        }
        Ok(())
    }

    /// Draws a moment into `screen`, at a place given as left, bottom, width and height.
    fn render(
        &mut self,
        frame: &Frame,
        screen: Option<glow::Framebuffer>,
        [left, bottom, width, height]: [i32; 4],
    ) -> Result<(), String> {
        if !self.aimed {
            return Ok(());
        }
        self.make_targets(frame.size)?;
        let (Some(field), Some(first)) = (&self.field, self.targets.first()) else {
            return Ok(());
        };
        let gl = &*self.gl;
        let view = frame.size.map(f64::from);
        let cam = &frame.camera;
        let matrix = [Matrix::new(cam, view[0] / view[1]).0];
        // SAFETY: See `program`. egui restores its own state after a callback.
        unsafe {
            if !gl.version().is_embedded {
                gl.enable(glow::PROGRAM_POINT_SIZE);
                if gl.get_parameter_i32(glow::CONTEXT_PROFILE_MASK)
                    & glow::CONTEXT_CORE_PROFILE_BIT as i32
                    == 0
                {
                    // Without a core profile, points have no inner places unless asked for.
                    const POINT_SPRITE: u32 = 0x8861;
                    gl.enable(POINT_SPRITE);
                }
            }
            gl.disable(glow::SCISSOR_TEST);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(first.frame));
            gl.viewport(0, 0, frame.size[0], frame.size[1]);
            gl.clear_color(0.0, 0.0, 0.0, 0.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE);
            if let Some((buffer, count)) = self.lines.filter(|_| frame.line_fade > 0.0) {
                gl.use_program(Some(self.line));
                let values = Values(gl, self.line);
                values.list("uCam", &matrix);
                values.set("uFade", [frame.line_fade]);
                values.set("uInk", frame.ink);
                values.set("uView", view);
                values.set("uQuiet", frame.quiet);
                gl.bind_vertex_array(Some(self.empty));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
                gl.enable_vertex_attrib_array(0);
                gl.vertex_attrib_pointer_f32(0, 4, glow::FLOAT, false, 0, 0);
                gl.draw_arrays(glow::LINES, 0, count);
                gl.disable_vertex_attrib_array(0);
            }

            gl.use_program(Some(self.draw));
            let values = self.flight(self.draw, frame);
            values.list("uCam", &matrix);
            values.set("uView", view);
            let lens = view[1] / 2.0 / (cam.fov / 2.0).tan();
            values.set("uLens", [lens, cam.focus, cam.aperture, cam.fog]);
            let [x, y, near] = frame.pointer;
            values.set("uPointer", [x, y, near, 0.0]);
            values.set("uQuiet", frame.quiet);
            values.set("uEdge", frame.edge);
            values.set("uMinPx", [frame.min_px]);
            values.set("uMirror", [0.0]);
            gl.bind_vertex_array(Some(field.arrays[field.side]));
            // At speed, a frame also shows where everything was a moment ago.
            let parts = if frame.smear > 0.002 { SMEAR_PARTS } else { 1 };
            let share = if parts > 1 {
                1.5 / f64::from(parts)
            } else {
                1.0
            };
            values.set("uPart", [share]);
            for part in (0..parts).rev() {
                let ago = frame.smear * f64::from(part) / f64::from((parts - 1).max(1));
                values.set("uT", [frame.t - ago]);
                values.set("uFlowT", [frame.flow_t - ago * frame.flow_rate]);
                gl.draw_arrays(glow::POINTS, 0, field.count);
            }
            let mirror = self.mirror * frame.mirror_fade;
            if mirror > 0.01 {
                values.set("uMirror", [mirror]);
                gl.draw_arrays(glow::POINTS, 0, field.count);
            }

            gl.bind_vertex_array(Some(self.empty));
            let onto = |program, target: &Target, source: &Target| {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(target.frame));
                gl.viewport(0, 0, target.size[0], target.size[1]);
                gl.use_program(Some(program));
                let values = Values(gl, program);
                values.texture("uTex", 0, source.texture);
                values.set("uPx", source.size.map(|side| 1.0 / f64::from(side)));
                values.set("uGain", [0.9]);
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
            };
            gl.disable(glow::BLEND);
            for pair in self.targets.windows(2) {
                onto(self.down, &pair[1], &pair[0]);
            }
            gl.enable(glow::BLEND);
            for pair in self.targets[1..].windows(2).rev() {
                onto(self.up, &pair[0], &pair[1]);
            }

            gl.bind_framebuffer(glow::FRAMEBUFFER, screen);
            gl.viewport(left, bottom, width, height);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.enable(glow::SCISSOR_TEST);
            gl.use_program(Some(self.last));
            let values = Values(gl, self.last);
            values.texture("uTex", 0, first.texture);
            let bloom = self.targets.get(1).unwrap_or(first);
            values.texture("uBloom", 1, bloom.texture);
            values.set("uLight", [f64::from(u8::from(frame.light))]);
            values.set("uGain", [frame.gain]);
            values.set("uGlow", [frame.glow]);
            values.set("uAspect", [view[0] / view[1]]);
            let mut plates = frame.plates.clone();
            plates.resize(PLATES, ([0.0; 4], 0.0));
            let (rooms, on): (Vec<_>, Vec<_>) =
                plates.into_iter().map(|(at, on)| (at, [on])).unzip();
            values.list("uPlate", &rooms);
            values.list("uPlateOn", &on);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_vertex_array(None);
        }
        Ok(())
    }

    /// One finished picture as rows of premultiplied pixels, from the top.
    fn still(&mut self, frame: &Frame) -> Result<Vec<u8>, String> {
        let [width, height] = frame.size;
        let sheet = Target::new(&self.gl, frame.size, glow::RGBA8, glow::UNSIGNED_BYTE)?;
        let row = width as usize * 4;
        let mut pixels = vec![0; row * height as usize];
        // SAFETY: See `program`. The rows fill the pixels exactly.
        let drawn = unsafe {
            self.gl.disable(glow::SCISSOR_TEST);
            self.gl.viewport(0, 0, width, height);
            self.gl.clear_color(0.0, 0.0, 0.0, 0.0);
            self.gl.clear(glow::COLOR_BUFFER_BIT);
            self.gl.scissor(0, 0, width, height);
            let drawn = self.render(frame, Some(sheet.frame), [0, 0, width, height]);
            self.gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
            self.gl.read_pixels(
                0,
                0,
                width,
                height,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                PixelPackData::Slice(Some(&mut pixels)),
            );
            drawn
        };
        sheet.delete(&self.gl);
        drawn?;
        let rows = pixels.chunks_exact(row).rev();
        Ok(rows.flatten().copied().collect())
    }

    fn drop_field(&mut self) {
        let Some(field) = self.field.take() else {
            return;
        };
        let buffers = field.from.as_flattened().iter().chain(&field.to);
        // SAFETY: See `program`. Nothing else has these.
        unsafe {
            for buffer in buffers.chain([&field.seed]) {
                self.gl.delete_buffer(*buffer);
            }
            for array in field.arrays {
                self.gl.delete_vertex_array(array);
            }
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.drop_field();
        for target in std::mem::take(&mut self.targets) {
            target.delete(&self.gl);
        }
        // SAFETY: See `program`. Nothing else has these.
        unsafe {
            if let Some((buffer, _)) = self.lines {
                self.gl.delete_buffer(buffer);
            }
            self.gl.delete_vertex_array(self.empty);
            for program in [
                self.capture,
                self.draw,
                self.line,
                self.down,
                self.up,
                self.last,
            ] {
                self.gl.delete_program(program);
            }
        }
    }
}

/// A finished picture to be made beside the one on screen.
pub(super) struct Still {
    pub seed: Vec<[f32; 4]>,
    pub order: Order,
    pub frame: Frame,
}

#[derive(Default)]
enum Card {
    #[default]
    None,
    Asked(Box<Still>),
    Made(Result<Vec<u8>, String>),
}

#[derive(Default)]
struct Shared {
    engine: Option<Engine>,
    flat: Option<Flat>,
    orders: Vec<Order>,
    card: Card,
    redraw_scene: bool,
}

impl Shared {
    /// Answers whoever waits for a card.
    #[cfg(test)]
    fn refuse(&mut self, error: String) {
        if matches!(self.card, Card::Asked(_)) {
            self.card = Card::Made(Err(error));
        }
    }

    fn fallback(&mut self) {
        // Before initialization fails the original formations are still queued. A later
        // failure needs the current formation again, without resetting the story.
        self.redraw_scene = self.engine.take().is_some() || self.orders.is_empty();
        self.flat = Some(Flat::default());
    }

    fn requested_card(&mut self) -> Option<Box<Still>> {
        if !matches!(self.card, Card::Asked(_)) {
            return None;
        }
        match std::mem::take(&mut self.card) {
            Card::Asked(still) => Some(still),
            _ => None,
        }
    }

    fn follow(&mut self, gl: &Arc<glow::Context>) -> Result<(), String> {
        if self.engine.is_none() {
            self.engine = Some(Engine::new(Arc::clone(gl))?);
        }
        if let Some(engine) = &mut self.engine {
            for order in self.orders.drain(..) {
                engine.follow(&order)?;
            }
        }
        Ok(())
    }
}

/// The picture in a window. What it keeps on the graphics card goes when this does.
#[derive(Clone)]
pub(super) struct Canvas(Arc<Mutex<Shared>>);

impl Default for Canvas {
    fn default() -> Self {
        let flat = BENCHMARK_FLAT.load(Ordering::Relaxed).then(Flat::default);
        Self(Arc::new(Mutex::new(Shared {
            flat,
            ..Shared::default()
        })))
    }
}

impl Canvas {
    pub(super) fn needs_scene(&self) -> bool {
        std::mem::take(&mut self.0.lock().redraw_scene)
    }

    pub(super) fn paint(
        &self,
        ctx: &Context,
        rect: Rect,
        orders: &mut Vec<Order>,
        frame: Frame,
    ) -> Shape {
        {
            let mut shared = self.0.lock();
            shared.orders.append(orders);
            if shared.flat.is_some() {
                if let Some(still) = shared.requested_card() {
                    shared.card = Card::Made(still.make_flat());
                }
                let Shared { flat, orders, .. } = &mut *shared;
                let flat = flat.as_mut().unwrap();
                for order in orders.drain(..) {
                    flat.follow(order);
                }
                return flat.picture(rect, &frame);
            }
        }
        let shared = Arc::clone(&self.0);
        let ctx = ctx.clone();
        let draw = CallbackFn::new(move |info, painter| {
            let mut shared = shared.lock();
            if shared.flat.is_some() {
                return;
            }
            let gl = painter.gl();
            // SAFETY: egui draws with this context right now.
            let screen = unsafe { gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING) };
            let at = info.viewport_in_pixels();
            let at = [at.left_px, at.from_bottom_px, at.width_px, at.height_px];
            let mut drawn = shared.follow(gl);
            if let (Ok(()), Some(engine)) = (&drawn, &mut shared.engine) {
                drawn = engine.render(&frame, screen, at);
            }
            if drawn.is_err() {
                shared.fallback();
                ctx.request_repaint();
            } else if let Some(still) = shared.requested_card() {
                shared.card = Card::Made(still.make(gl));
            }
            // SAFETY: As above.
            unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, screen) };
        });
        Shape::Callback(PaintCallback {
            rect,
            callback: Arc::new(draw),
        })
    }

    /// Asks for a picture that the next frame makes.
    pub(super) fn ask(&self, still: Still) {
        self.0.lock().card = Card::Asked(Box::new(still));
    }

    #[cfg(test)]
    pub(super) fn refuse(&self) {
        self.0.lock().refuse(String::new());
    }

    /// The pixels asked for, once they are there.
    pub(super) fn take(&self) -> Option<Result<Vec<u8>, String>> {
        let card = &mut self.0.lock().card;
        match std::mem::take(card) {
            Card::Made(made) => Some(made),
            other => {
                *card = other;
                None
            }
        }
    }
}

impl Still {
    fn make_flat(self) -> Result<Vec<u8>, String> {
        let mut flat = Flat::default();
        flat.follow(Order::Deal(self.seed));
        flat.follow(self.order);
        flat.still(&self.frame)
    }

    fn make(self, gl: &Arc<glow::Context>) -> Result<Vec<u8>, String> {
        let picture = (|| {
            let mut engine = Engine::new(Arc::clone(gl))?;
            engine.deal(&self.seed)?;
            engine.follow(&self.order)?;
            engine.still(&self.frame)
        })();
        picture.or_else(|_| self.make_flat())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unavailable_renderer_keeps_orders_until_the_flat_view_uses_them() {
        use super::super::stage::{aim, still, tests::pictures};
        use crate::recap::formations::Beat;

        let (field, mut formations) = pictures([128.0; 2], &[Beat::Finale]);
        let (mut figure, particles) = formations.pop().unwrap();
        let frame = still(&figure, 128, false, [1.0; 3]);
        let mut shared = Shared::default();
        shared.orders.push(Order::Deal(field.seed.clone()));
        shared.orders.push(aim(&mut figure, particles, From::Place));
        shared.fallback();
        assert!(shared.flat.is_some() && !shared.redraw_scene);
        let canvas = Canvas(Arc::new(Mutex::new(shared)));
        let ctx = Context::default();
        let rect = Rect::from_min_size(Default::default(), eframe::egui::vec2(128.0, 128.0));
        let Shape::Vec(shapes) = canvas.paint(&ctx, rect, &mut Vec::new(), frame.clone()) else {
            panic!("Expected the flat particle view.");
        };
        let [Shape::Mesh(mesh), ..] = shapes.as_slice() else {
            panic!("Expected flat particle geometry.");
        };
        assert!(!mesh.vertices.is_empty());
        assert!(canvas.0.lock().orders.is_empty());
        let (field, mut formations) = pictures([128.0; 2], &[Beat::Finale]);
        let (mut figure, particles) = formations.pop().unwrap();
        let notches = figure.lines.clone();
        let mut line_art = Flat::default();
        line_art.follow(aim(&mut figure, Default::default(), From::Place));
        figure.lines = notches;
        let order = aim(&mut figure, particles, From::Place);
        let lines = line_art.still(&frame).unwrap();
        assert!(lines.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0));

        canvas.ask(Still {
            seed: field.seed,
            frame: frame.clone(),
            order,
        });
        let _ = canvas.paint(&ctx, rect, &mut Vec::new(), frame);
        let result = canvas.take().unwrap().unwrap();
        assert_eq!(result.len(), 128 * 128 * 4);
        let pixels = result.as_chunks::<4>().0;
        assert!(pixels.iter().any(|pixel| pixel[3] > 0));
        assert!(
            pixels
                .iter()
                .all(|[r, g, b, a]| [r, g, b].into_iter().all(|c| c <= a))
        );
    }
}
