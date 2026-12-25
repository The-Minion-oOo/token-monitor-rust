use super::*;
use crate::recap::tests::{cases, same};
use serde_json::{Value, json};

/// The mean of each component, with a weight that depends on the particle's place in line.
fn sums<const N: usize>(data: &[[f32; N]]) -> Vec<f64> {
    let sum = |k: usize| {
        let parts = data.iter().enumerate();
        let sum: f64 = parts
            .map(|(i, v)| f64::from(v[k]) * (1 + i % 97) as f64)
            .sum();
        sum / data.len() as f64
    };
    (0..N).map(sum).collect()
}

fn picture(shape: &Shape, particles: &Particles, env: &Env) -> Value {
    let mut all = [sums(&particles.pos), sums(&particles.col)].concat();
    let delay: Vec<_> = particles.delay.iter().map(|&v| [v]).collect();
    all.extend(sums(&delay));
    for from in particles.origin.iter().flatten() {
        all.extend(sums(from));
    }
    let camera = |t, rush| {
        let c = shape.camera(t, rush);
        let rest = [c.roll, c.fov, c.focus, c.aperture, c.fog];
        [&c.eye[..], &c.look, &c.shift, &rest].concat()
    };
    let anchors = shape.anchors.iter().map(|anchor| {
        let mark = match anchor.mark {
            Mark::Tool(i) => format!("tool:{i}"),
            Mark::Model(i) => format!("model:{i}"),
            Mark::Project(i) => format!("project:{i}"),
            mark => {
                let name = format!("{mark:?}");
                name[..1].to_lowercase() + &name[1..]
            }
        };
        let side = format!("{:?}", anchor.side).to_lowercase();
        let [x, y, z] = anchor.at;
        json!([mark, x, y, z, side, anchor.after])
    });
    let ticks = shape.ticks.iter().map(|(tick, [x, y, z], _)| {
        let tick = match tick {
            Tick::Day(day) => json!(day),
            Tick::Month(month) => json!(month.format("%Y-%m").to_string()),
            Tick::Hour(hour) => json!(hour),
        };
        json!([tick, x, y, z])
    });
    let mut lines = vec![shape.lines.len() as f64];
    if !shape.lines.is_empty() {
        lines.extend(sums(&shape.lines));
    }
    json!({
        "size": env.size, "revealed": env.revealed, "sums": all,
        "cameras": [camera(0.0, 0.0), camera(5.5, 0.4)], "anchors": anchors.collect::<Vec<_>>(),
        "ticks": ticks.collect::<Vec<_>>(), "lines": lines, "mirror": shape.mirror,
        "seconds": shape.seconds,
    })
}

#[test]
fn every_picture_is_that_of_the_original() {
    let tool = |i: usize| {
        [
            (i * 37 % 10) as f64 / 10.0,
            (i * 53 % 10) as f64 / 10.0,
            0.5,
        ]
    };
    let palette = Palette {
        ink: [0.9, 0.92, 1.0],
        accent: [0.4, 0.7, 1.0],
        tools: (0..12).map(tool).collect(),
    };
    let glyph = [[-0.5, 0.1], [0.3, -0.2], [0.7, 0.25]];
    let mut drawn = 0;
    cases(|name, _, range, snapshot| {
        let (Some(snap), Some(pictures)) = (snapshot, range["pictures"].as_array()) else {
            return;
        };
        let field = Field::new(&snap);
        let dealt = |slots: Vec<f32>| {
            let slots: Vec<_> = slots.into_iter().map(|slot| [slot]).collect();
            sums(&slots)[0]
        };
        let slots = |slots: &[u8]| dealt(slots.iter().map(|&slot| slot.into()).collect());
        let kind = dealt(field.kind.iter().map(|&kind| kind as u8 as f32).collect());
        let deal = json!({"n": field.len(), "unit": field.unit, "models": field.models,
            "ridges": field.ridges, "deal": [slots(&field.tool), slots(&field.model), kind]});
        same(&deal, &range["field"], name, 1e-6);
        let mut expected = pictures.iter();
        for size in [[1280.0, 800.0], [600.0, 800.0]] {
            for &chapter in &snap.chapters {
                for &beat in Beat::of(chapter, &snap) {
                    let asks = matches!(beat, Beat::Clock | Beat::Output);
                    for revealed in [false, true].into_iter().take(1 + usize::from(asks)) {
                        let env = Env {
                            snap: &snap,
                            palette: &palette,
                            glyph: &glyph,
                            size,
                            gutter: 150.0,
                            revealed,
                            still: false,
                        };
                        let (shape, particles) = form(beat, &field, &env);
                        let name = format!("{name} {beat:?} {size:?} {revealed}");
                        let expected = expected.next().unwrap();
                        same(&picture(&shape, &particles, &env), expected, &name, 1e-5);
                        drawn += 1;
                    }
                }
            }
        }
        assert!(expected.next().is_none(), "{name}");
    });
    assert!(drawn > 0);
}
