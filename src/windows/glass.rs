//! The page behind a panel, blurred as through frosted glass.
//!
//! It copies what egui has drawn so far, so it costs nothing while the window rests.

use super::recap::engine::{Target, Values, program};
use eframe::egui::mutex::Mutex;
use eframe::egui::{Color32, Context, PaintCallback, Rect, Shape};
use eframe::egui_glow::CallbackFn;
use eframe::glow::{self, HasContext};
use std::sync::Arc;

/// How far the blur of the page reaches, in points. CSS gives it the same way.
const BLUR: f32 = 6.0;
/// The same in the small copy. The shader below fits it.
const SPREAD: f32 = 3.0;
/// The page this far around the panel, in points, shines into it.
const AROUND: f32 = 14.0;

const CORNERS: &str = "
out vec2 uv; void main() { uv = vec2(gl_VertexID & 1, gl_VertexID >> 1); gl_Position = vec4(uv * 2. - 1., 0., 1.); }
";
const SOFTEN: &str = "
in vec2 uv; uniform sampler2D uTex; uniform vec2 uStep; out vec4 o;
void main() {
  float whole = 0.; o = vec4(0.);
  for (int i = -9; i <= 9; i++) {
    float part = exp(float(-i * i) / 18.);
    o += texture(uTex, uv + uStep * float(i)) * part; whole += part;
  }
  o /= whole;
}
";
/// The first pass takes the page away under the rounded shape, and the second adds the glass.
const SHOW: &str = "
in vec2 uv; uniform sampler2D uTex; uniform vec2 uSize; uniform vec2 uAround; uniform float uRadius; uniform vec4 uTint; uniform vec4 uLight; uniform vec2 uShine; uniform float uPass; uniform float uFade; out vec4 o;
void main() {
  vec2 q = abs(uv - .5) * uSize - uSize * .5 + uRadius;
  float shape = clamp(.5 - length(max(q, 0.)) + uRadius, 0., 1.);
  vec4 page = texture(uTex, uv * (1. - 2. * uAround) + uAround);
  vec4 glass = page * (1. - uTint.a) + uTint;
  float shine = mix(uShine.y, uShine.x, uv.y);
  glass = glass * (1. - shine) + uLight * shine;
  o = (uPass < .5 ? vec4(1.) : glass) * shape * uFade;
}
";

/// The colors of the glass over the blurred page.
#[derive(Clone, Copy, Debug)]
pub(super) struct Glass {
    /// How much of the page this covers is its opacity.
    pub(super) tint: Color32,
    /// Lies over the glass, with this strength at its top and its bottom.
    pub(super) light: Color32,
    pub(super) shine: [f32; 2],
    pub(super) radius: f32,
    /// 1 once it is all there.
    pub(super) fade: f32,
}

struct Lens {
    gl: Arc<glow::Context>,
    soften: glow::Program,
    show: glow::Program,
    corners: glow::VertexArray,
    copies: Option<[Target; 2]>,
}

impl Lens {
    fn new(gl: &Arc<glow::Context>) -> Result<Self, String> {
        let version = gl.version();
        if (version.major, version.minor) < if version.is_embedded { (3, 0) } else { (3, 3) } {
            return Err("OpenGL is too old to blur the page".into());
        }
        // SAFETY: egui draws with this context right now.
        unsafe {
            Ok(Self {
                soften: program(gl, &[CORNERS], SOFTEN, false)?,
                show: program(gl, &[CORNERS], SHOW, false)?,
                corners: gl.create_vertex_array()?,
                copies: None,
                gl: Arc::clone(gl),
            })
        }
    }

    fn copies(
        &mut self,
        size: [i32; 2],
    ) -> Result<[(glow::Texture, glow::Framebuffer); 2], String> {
        if self
            .copies
            .as_ref()
            .is_none_or(|[copy, _]| copy.size != size)
        {
            self.forget();
            let copy = || Target::new(&self.gl, size, glow::RGBA8, glow::UNSIGNED_BYTE);
            self.copies = Some([copy()?, copy()?]);
        }
        let copies = self.copies.as_ref().expect("two copies");
        Ok(copies.each_ref().map(|copy| (copy.texture, copy.frame)))
    }

    fn forget(&mut self) {
        for copy in self.copies.take().into_iter().flatten() {
            copy.delete(&self.gl);
        }
    }

    /// How far the copy reaches around an area, and its size, in pixels.
    fn whole([_, _, width, height]: [i32; 4], scale: f32) -> (i32, [i32; 2]) {
        let around = (AROUND * scale) as i32;
        (around, [width, height].map(|side| side + 2 * around))
    }

    /// Blurs a copy of what is on `screen` now. `area` is a place on it in pixels from its bottom
    /// left.
    fn take(
        &mut self,
        screen: Option<glow::Framebuffer>,
        area: [i32; 4],
        scale: f32,
    ) -> Result<(), String> {
        let [x, y, width, height] = area;
        if width <= 0 || height <= 0 {
            return Ok(());
        }
        let shrink = BLUR * scale / SPREAD;
        let (around, whole) = Self::whole(area, scale);
        let small = whole.map(|side| (side as f32 / shrink).ceil() as i32);
        let copies = self.copies(small)?;
        let gl = &self.gl;
        // SAFETY: As in `new`, with textures and programs of the same context. egui sets its own
        // state again after a callback.
        unsafe {
            gl.disable(glow::SCISSOR_TEST);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, screen);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(copies[0].1));
            let [left, bottom] = [x - around, y - around];
            let [right, top] = [left + whole[0], bottom + whole[1]];
            let copied = glow::COLOR_BUFFER_BIT;
            gl.blit_framebuffer(
                left,
                bottom,
                right,
                top,
                0,
                0,
                small[0],
                small[1],
                copied,
                glow::LINEAR,
            );
            gl.bind_vertex_array(Some(self.corners));
            gl.disable(glow::BLEND);
            gl.viewport(0, 0, small[0], small[1]);
            gl.use_program(Some(self.soften));
            let values = Values(gl, self.soften);
            let steps = [
                [1.0 / f64::from(small[0]), 0.0],
                [0.0, 1.0 / f64::from(small[1])],
            ];
            for (index, step) in steps.into_iter().enumerate() {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(copies[1 - index].1));
                values.texture("uTex", 0, copies[index].0);
                values.set("uStep", step);
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            }
        }
        Ok(())
    }

    /// Draws the copy under the glass in the same area.
    fn show(&self, screen: Option<glow::Framebuffer>, area: [i32; 4], scale: f32, glass: Glass) {
        let [x, y, width, height] = area;
        let Some([copy, _]) = &self.copies else {
            return;
        };
        if width <= 0 || height <= 0 {
            return;
        }
        let (around, whole) = Self::whole(area, scale);
        let gl = &self.gl;
        // SAFETY: As above.
        unsafe {
            gl.disable(glow::SCISSOR_TEST);
            gl.bind_vertex_array(Some(self.corners));
            gl.bind_framebuffer(glow::FRAMEBUFFER, screen);
            gl.viewport(x, y, width, height);
            gl.enable(glow::BLEND);
            gl.use_program(Some(self.show));
            let values = Values(gl, self.show);
            values.texture("uTex", 0, copy.texture);
            values.set("uFade", [f64::from(glass.fade)]);
            values.set("uSize", [f64::from(width), f64::from(height)]);
            values.set(
                "uAround",
                whole.map(|side| f64::from(around) / f64::from(side)),
            );
            values.set("uRadius", [f64::from(glass.radius * scale)]);
            // The page has colors as they are shown, multiplied by their opacity.
            let color = |color: Color32| color.to_array().map(|part| f64::from(part) / 255.0);
            values.set("uTint", color(glass.tint));
            values.set("uLight", color(glass.light));
            values.set("uShine", glass.shine.map(f64::from));
            for (pass, source, rest) in [
                (0.0, glow::ZERO, glow::ONE_MINUS_SRC_ALPHA),
                (1.0, glow::ONE, glow::ONE),
            ] {
                values.set("uPass", [pass]);
                gl.blend_func(source, rest);
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            }
        }
    }
}

impl Drop for Lens {
    fn drop(&mut self) {
        self.forget();
        // SAFETY: Nothing else has these.
        unsafe {
            self.gl.delete_program(self.soften);
            self.gl.delete_program(self.show);
            self.gl.delete_vertex_array(self.corners);
        }
    }
}

#[derive(Default)]
enum State {
    #[default]
    New,
    Ready(Lens),
    /// The graphics card can't do it.
    Failed,
}

#[derive(Clone, Copy)]
enum Step {
    Take,
    Show(Glass),
}

/// Blurs the page behind one panel at a time. What it keeps on the graphics card goes when this
/// does.
#[derive(Clone, Default)]
pub(super) struct Pane(Arc<Mutex<State>>);

impl Pane {
    /// `glass` over the page in `rect`, or `None` once the graphics card has failed to draw it.
    pub(super) fn paint(&self, ctx: &Context, rect: Rect, glass: Glass) -> Option<Shape> {
        let steps = self.around(ctx, rect, glass)?;
        Some(Shape::Vec(steps.into()))
    }

    /// The same in two steps, for a shadow that goes between them. The first draws nothing.
    pub(super) fn around(&self, ctx: &Context, rect: Rect, glass: Glass) -> Option<[Shape; 2]> {
        if matches!(*self.0.lock(), State::Failed) {
            return None;
        }
        Some([Step::Take, Step::Show(glass)].map(|step| self.step(ctx, rect, step)))
    }

    fn step(&self, ctx: &Context, rect: Rect, step: Step) -> Shape {
        let (state, ctx) = (Arc::clone(&self.0), ctx.clone());
        let draw = CallbackFn::new(move |info, painter| {
            let mut state = state.lock();
            let gl = painter.gl();
            // SAFETY: egui draws with this context right now.
            let screen = unsafe { gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING) };
            if matches!(*state, State::New) {
                *state = Lens::new(gl).map_or(State::Failed, State::Ready);
            }
            if let State::Ready(lens) = &mut *state {
                let at = info.viewport_in_pixels();
                let at = [at.left_px, at.from_bottom_px, at.width_px, at.height_px];
                let scale = info.pixels_per_point;
                match step {
                    Step::Take if lens.take(screen, at, scale).is_err() => *state = State::Failed,
                    Step::Take => {}
                    Step::Show(glass) => lens.show(screen, at, scale, glass),
                }
            }
            if matches!(*state, State::Failed) {
                ctx.request_repaint();
            }
            // SAFETY: As above.
            unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, screen) };
        });
        Shape::Callback(PaintCallback {
            rect,
            callback: Arc::new(draw),
        })
    }
}
