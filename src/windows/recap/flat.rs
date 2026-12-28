//! A bounded particle picture when the recap shaders cannot run.

use super::engine::{Frame, From, Order};
use super::stage::Matrix;
use crate::recap::formations::Flow;
use eframe::egui::{Color32, Mesh, Rect, Shape, Stroke, pos2, vec2};
use std::sync::Arc;

const DOT_BUDGET: usize = 14_000;
const LARGE_PARTICLE: f32 = 0.014;

#[derive(Clone, Copy)]
struct Particle {
    place: [f32; 4],
    color: [f32; 4],
}

struct Dot {
    index: usize,
    from: Particle,
    to: Particle,
    tint: [f32; 4],
    delay: f32,
    pace: f32,
}

#[derive(Default)]
pub(super) struct Flat {
    seed: Vec<[f32; 4]>,
    dots: Vec<Dot>,
    lines: Vec<[f32; 4]>,
    flow: Option<Flow>,
    stride: usize,
}

impl Flat {
    pub(super) fn follow(&mut self, order: Order) {
        match order {
            Order::Deal(seed) => {
                self.stride = seed.len().div_ceil(DOT_BUDGET).max(1);
                self.seed = seed;
                self.dots.clear();
                self.lines.clear();
                self.flow = None;
            }
            Order::Aim {
                particles,
                lines,
                flow,
                from,
                ..
            } => {
                let count = particles
                    .pos
                    .len()
                    .min(particles.col.len())
                    .min(self.seed.len());
                let stride = self.stride.max(1);
                let indices = (0..count).step_by(stride).map(|first| {
                    let group = &particles.pos[first..(first + stride).min(count)];
                    let offset = group
                        .iter()
                        .position(|p| p[3] > LARGE_PARTICLE)
                        .unwrap_or_else(|| {
                            ((self.seed[first][1] * group.len() as f32) as usize)
                                .min(group.len() - 1)
                        });
                    first + offset
                });
                let dots = indices
                    .map(|index| {
                        let to = Particle {
                            place: particles.pos[index],
                            color: particles.col[index],
                        };
                        let start = match &from {
                            From::Flight(frame, turn) => self
                                .dots
                                .binary_search_by_key(&index, |dot| dot.index)
                                .ok()
                                .map(|at| {
                                    let mut start = self.particle(&self.dots[at], frame);
                                    if let Some([x, y, z]) = turn {
                                        let [a, b, c, size] = start.place;
                                        start.place =
                                            [c + *x as f32, b + *y as f32, *z as f32 - a, size];
                                    }
                                    start
                                })
                                .unwrap_or(to),
                            From::Origin => {
                                particles
                                    .origin
                                    .as_ref()
                                    .map_or(to, |[place, color]| Particle {
                                        place: place.get(index).copied().unwrap_or(to.place),
                                        color: color.get(index).copied().unwrap_or(to.color),
                                    })
                            }
                            From::Place => to,
                        };
                        Dot {
                            index,
                            from: start,
                            to,
                            tint: to.color,
                            delay: particles.delay.get(index).copied().unwrap_or_default(),
                            pace: self.seed[index][0],
                        }
                    })
                    .collect();
                self.dots = dots;
                self.lines = lines;
                self.flow = flow;
            }
            Order::Tint(colors) => {
                for dot in &mut self.dots {
                    dot.tint = colors.get(dot.index).copied().unwrap_or(dot.to.color);
                }
            }
        }
    }

    fn particle(&self, dot: &Dot, frame: &Frame) -> Particle {
        let fly =
            (frame.t - f64::from(dot.delay) * 0.95) / (1.90 * (0.82 + 0.36 * f64::from(dot.pace)));
        let life = 1.0 - (1.0 - fly.clamp(0.0, 1.0)).powf(1.8);
        let blend = (life * life * life * (life * (life * 6.0 - 15.0) + 10.0)) as f32;
        let mix = |a: [f32; 4], b: [f32; 4], share: f32| {
            std::array::from_fn(|i| a[i] + (b[i] - a[i]) * share)
        };
        let mut target = dot.to.place;
        if let Some(flow) = self.flow.filter(|flow| flow.length > 0.0) {
            let pace = 0.75
                + 0.5 * (f64::from(target[0]) * 7.3 + f64::from(target[1]) * 3.1).rem_euclid(1.0);
            let z = f64::from(target[2]) + frame.flow_t * flow.speed * pace - flow.near;
            target[2] = (flow.near - flow.length + z.rem_euclid(flow.length)) as f32;
        }
        let mut color = mix(dot.from.color, dot.to.color, blend);
        if frame.tint > 0.0 {
            let tint = mix(color, dot.tint, frame.tint.clamp(0.0, 1.0) as f32);
            color[..3].copy_from_slice(&tint[..3]);
        }
        Particle {
            place: mix(dot.from.place, target, blend),
            color,
        }
    }

    fn marks(&self, frame: &Frame, mut dot: impl FnMut([f32; 3], [u8; 3], f32)) {
        let size = frame.size.map(f64::from);
        let [width, height] = size;
        if width < 1.0 || height < 1.0 {
            return;
        }
        let aspect = width / height;
        let camera = Matrix::new(&frame.camera, aspect);
        let lens = height / 2.0 / (frame.camera.fov / 2.0).tan();
        let grow = (self.stride as f64).sqrt();
        let [qx, qy, qw, qh] = frame.quiet;
        for sample in &self.dots {
            let Particle {
                place: [x, y, z, radius],
                color,
            } = self.particle(sample, frame);
            let [x, y, depth] = camera.project([x, y, z].map(f64::from), size);
            if depth < 0.1 || !x.is_finite() || !y.is_finite() || radius <= 0.0 {
                continue;
            }
            let grow = if sample.to.place[3] > LARGE_PARTICLE {
                1.0
            } else {
                grow
            };
            let breadth = (f64::from(radius) * lens / depth * grow).clamp(1.0, 14.0);
            if x < -breadth || y < -breadth || x > width + breadth || y > height + breadth {
                continue;
            }
            let (u, v) = (x / width, 1.0 - y / height);
            let past_x = ((u * 2.0 - 1.0 - qx).abs() - qw).max(0.0) * aspect;
            let past_y = ((v * 2.0 - 1.0 - qy).abs() - qh).max(0.0);
            let quiet = (0.1 + past_x.hypot(past_y) * 3.0).min(1.0);
            let plates = frame
                .plates
                .iter()
                .fold(1.0, |alpha, ([x, y, w, h], show)| {
                    let covers = (u - f64::from(*x)).abs() < f64::from(*w)
                        && (v - f64::from(*y)).abs() < f64::from(*h);
                    if covers {
                        alpha * (1.0 - 0.84 * f64::from(*show))
                    } else {
                        alpha
                    }
                });
            let alpha =
                (f64::from(color[3]) * 0.95 * (-depth * frame.camera.fog).exp() * quiet * plates)
                    .min(1.0);
            if alpha >= 0.02 {
                let [r, g, b, _] = color.map(|value| (value * 255.0).round() as u8);
                dot(
                    [x as f32, y as f32, breadth as f32],
                    [r, g, b],
                    alpha as f32,
                );
            }
        }
    }

    fn segments(&self, frame: &Frame, mut draw: impl FnMut([f64; 2], [f64; 2], [u8; 3], f32)) {
        let size = frame.size.map(f64::from);
        if frame.line_fade <= 0.0 || size[0] < 1.0 || size[1] < 1.0 {
            return;
        }
        let camera = Matrix::new(&frame.camera, size[0] / size[1]);
        let ink = frame.ink.map(|value| (value * 255.0).round() as u8);
        for line in self.lines.as_chunks::<2>().0 {
            let [a, b] = line.map(|[x, y, z, _]| camera.project([x, y, z].map(f64::from), size));
            if [a, b]
                .iter()
                .any(|p| p[2] < 0.05 || !p.iter().all(|n| n.is_finite()))
            {
                continue;
            }
            let alpha = (f64::from(line[0][3]) * frame.line_fade).clamp(0.0, 1.0) as f32;
            if let Some((start, end)) = clip([a[0], a[1]], [b[0], b[1]], size) {
                draw(start, end, ink, alpha);
            }
        }
    }

    pub(super) fn picture(&self, rect: Rect, frame: &Frame) -> Shape {
        let mut mesh = Mesh::default();
        let [width, height] = frame.size.map(|side| side.max(1) as f32);
        let scale = vec2(rect.width() / width, rect.height() / height);
        self.marks(frame, |[x, y, breadth], [r, g, b], a| {
            let center = rect.min + vec2(x * scale.x, y * scale.y);
            let size = vec2(breadth * scale.x, breadth * scale.y);
            let color = if frame.light {
                Color32::from_rgba_unmultiplied(r, g, b, (a * 255.0).round() as u8)
            } else {
                let [r, g, b] = [r, g, b].map(|value| (f32::from(value) * a).round() as u8);
                Color32::from_rgb_additive(r, g, b)
            };
            mesh.add_colored_rect(Rect::from_center_size(center, size), color);
        });
        let mut shapes = vec![Shape::Mesh(Arc::new(mesh))];
        self.segments(frame, |a, b, [red, green, blue], alpha| {
            let color =
                Color32::from_rgba_unmultiplied(red, green, blue, (alpha * 255.0).round() as u8);
            let map = |[x, y]: [f64; 2]| rect.min + vec2(x as f32 * scale.x, y as f32 * scale.y);
            shapes.push(Shape::line_segment(
                [map(a), map(b)],
                Stroke::new(1.0, color),
            ));
        });
        Shape::Vec(shapes)
    }

    pub(super) fn still(&self, frame: &Frame) -> Result<Vec<u8>, String> {
        let [width, height] = frame.size;
        if width <= 0 || height <= 0 {
            return Err("Recap card has no drawing area.".into());
        }
        let len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|len| len.checked_mul(4))
            .ok_or("Recap card is too large.")?;
        let mut pixels = vec![0; len];
        self.marks(frame, |[x, y, breadth], rgb, alpha| {
            let radius = breadth / 2.0;
            let left = ((x - radius).floor() as i32).max(0);
            let top = ((y - radius).floor() as i32).max(0);
            let right = ((x + radius).ceil() as i32).min(width);
            let bottom = ((y + radius).ceil() as i32).min(height);
            for py in top..bottom {
                for px in left..right {
                    let offset = pos2(px as f32 + 0.5, py as f32 + 0.5) - pos2(x, y);
                    let cover = if breadth >= 4.0 {
                        (radius + 0.5 - offset.length()).clamp(0.0, 1.0)
                    } else {
                        let overlap = |distance: f32| {
                            (radius.min(distance + 0.5) - (-radius).max(distance - 0.5)).max(0.0)
                        };
                        overlap(offset.x) * overlap(offset.y)
                    };
                    let at = (py as usize * width as usize + px as usize) * 4;
                    stamp(&mut pixels[at..at + 4], rgb, alpha * cover, frame.light);
                }
            }
        });
        self.segments(frame, |a, b, ink, alpha| {
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let steps = dx.abs().max(dy.abs()).ceil().max(1.0) as usize;
            let mut previous = None;
            for step in 0..=steps {
                let along = step as f64 / steps as f64;
                let x = ((a[0] + along * dx) as usize).min(width as usize - 1);
                let y = ((a[1] + along * dy) as usize).min(height as usize - 1);
                let at = (y * width as usize + x) * 4;
                if previous.replace(at) != Some(at) {
                    stamp(&mut pixels[at..at + 4], ink, alpha, true);
                }
            }
        });
        Ok(pixels)
    }
}

// Clip first so very close projections never make the card rasterizer walk off-screen.
fn clip(a: [f64; 2], b: [f64; 2], size: [f64; 2]) -> Option<([f64; 2], [f64; 2])> {
    let delta = [b[0] - a[0], b[1] - a[1]];
    let (mut start, mut end) = (0.0_f64, 1.0_f64);
    for axis in 0..2 {
        if delta[axis] == 0.0 {
            if !(0.0..=size[axis]).contains(&a[axis]) {
                return None;
            }
            continue;
        }
        let enter = -a[axis] / delta[axis];
        let exit = (size[axis] - a[axis]) / delta[axis];
        start = start.max(enter.min(exit));
        end = end.min(enter.max(exit));
    }
    if start > end {
        return None;
    }
    let point = |t: f64| std::array::from_fn(|i| (a[i] + delta[i] * t).clamp(0.0, size[i]));
    Some((point(start), point(end)))
}

fn stamp(pixel: &mut [u8], rgb: [u8; 3], alpha: f32, light: bool) {
    let kept = if light { 1.0 - alpha } else { 1.0 };
    for (value, color) in pixel[..3].iter_mut().zip(rgb) {
        *value = (f32::from(*value) * kept + f32::from(color) * alpha).round() as u8;
    }
    pixel[3] = (f32::from(pixel[3]) * kept + 255.0 * alpha).round() as u8;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_layers_use_premultiplied_pixels() {
        for (light, overlap) in [(true, [2, 0, 128, 129]), (false, [3, 0, 128, 131])] {
            let mut pixel = [0; 4];
            stamp(&mut pixel, [255, 0, 0], 0.01, light);
            assert_eq!(pixel, [3, 0, 0, 3]);
            stamp(&mut pixel, [0, 0, 255], 0.5, light);
            assert_eq!(pixel, overlap);
        }
    }

    #[test]
    fn card_segments_clip_to_visible_pixels() {
        assert_eq!(
            clip([-1000.0, 4.0], [1000.0, 4.0], [10.0, 8.0]),
            Some(([0.0, 4.0], [10.0, 4.0]))
        );
        assert_eq!(clip([-5.0, -1.0], [15.0, -1.0], [10.0, 8.0]), None);
    }
}
