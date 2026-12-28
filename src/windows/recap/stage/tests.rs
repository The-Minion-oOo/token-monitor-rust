use super::*;
use crate::recap::formations::{Env, Field, Palette, form};
use crate::recap::{Options, Snapshot};
use crate::windows::recap::data;

const SIZE: [f64; 2] = [1280.0, 820.0];

fn camera(eye: Point) -> Camera {
    Camera {
        eye,
        look: [0.0; 3],
        shift: [0.0; 2],
        roll: 0.0,
        fov: std::f64::consts::FRAC_PI_2,
        focus: 1.0,
        aperture: 0.0,
        fog: 0.0,
    }
}

/// The pictures of a year in a window of this size.
pub(in crate::windows::recap) fn pictures(
    size: [f64; 2],
    beats: &[Beat],
) -> (Field, Vec<(Shape, Particles)>) {
    let frame = data::year(1);
    let options = Options {
        today: frame.data.key.today,
        range: None,
        sessions: frame.data.sessions(),
        values: &|_| None,
        notes: &frame.data.notes,
    };
    let snap = Snapshot::new(frame.data.history(), &options).unwrap();
    let field = Field::new(&snap);
    let palette = Palette {
        ink: [0.9; 3],
        accent: [0.4, 0.7, 0.9],
        tools: vec![[0.5; 3]; snap.tools.len()],
    };
    let env = Env {
        snap: &snap,
        palette: &palette,
        glyph: &[],
        size,
        gutter: 120.0,
        revealed: true,
        still: false,
    };
    let pictures = beats.iter().map(|&beat| form(beat, &field, &env)).collect();
    (field, pictures)
}

/// Moves on in steps of 40 ms, and returns whether there is more to come.
fn run(stage: &mut Stage, seconds: f64) -> bool {
    let steps = (seconds / 0.04).round() as usize;
    (0..steps).map(|_| stage.tick(0.04)).last().unwrap()
}

#[test]
fn the_camera_and_the_labels_agree_with_plain_geometry() {
    let cam = camera([0.0, 0.0, 4.0]);
    let at = |cam: &Camera, p: Point| {
        let [x, y, far] = Matrix::new(cam, 2.0).project(p, [800.0, 400.0]);
        [x.round(), y.round(), (far * 100.0).round() / 100.0]
    };
    assert_eq!(at(&cam, [0.0; 3]), [400.0, 200.0, 4.0]);
    // Four units away a right angle shows four units up, and one unit is 50 of 200 pixels.
    assert_eq!(at(&cam, [0.0, 1.0, 0.0]), [400.0, 150.0, 4.0]);
    assert_eq!(at(&cam, [1.0, 0.0, 0.0]), [450.0, 200.0, 4.0]);
    assert_eq!(at(&cam, [0.0, 0.0, 2.0]), [400.0, 200.0, 2.0]);
    assert!(at(&cam, [0.0, 0.0, 5.0])[2] < 0.0);
    let shifted = Camera {
        shift: [0.5, 0.25],
        ..cam
    };
    assert_eq!(at(&shifted, [0.0; 3]), [600.0, 150.0, 4.0]);
    let turned = turn(cam, std::f64::consts::FRAC_PI_2, 0.0);
    assert!((turned.eye[0] - 4.0).abs() < 1e-9 && turned.eye[2].abs() < 1e-9);
    assert!(turn(cam, 0.0, 9.0).eye[1] < 4.0);
}

#[test]
fn a_tunnel_is_left_forwards_and_out_through_its_side() {
    let beats = [
        Beat::Agent,
        Beat::Tools,
        Beat::Models,
        Beat::Clock,
        Beat::Projects,
        Beat::Finale,
    ];
    for size @ [width, height] in [[1280.0, 820.0], [620.0, 900.0], [2200.0, 900.0]] {
        let aspect = width / height;
        let (_, mut pictures) = pictures(size, &beats);
        let (tunnel, _) = pictures.remove(0);
        let flow = tunnel.flow.unwrap();
        let watched = flow.speed * Shape::pace(9.0);
        let mut speed = watched;
        for step in 1..=20 {
            let next = rush_speed(watched, f64::from(step) / 20.0);
            assert!(next > speed);
            speed = next;
        }
        assert!((speed - RUSH_SPEED).abs() < 1e-9);
        let leaving = tunnel.camera(6.0, 1.0);
        for (next, particles) in &pictures {
            let goal = next.camera(0.0, 0.0);
            let (out, camera) = turn_out(&leaving, next, particles, flow, aspect);
            let see = |cam: &Camera, p: Point| Matrix::new(cam, aspect).project(p, size);
            for p in [[1.0, 0.2, -3.0], [-0.4, 0.9, 0.0], [0.7, -0.7, -12.0]] {
                let turned = [p[2] + out.at[0], p[1] + out.at[1], out.at[2] - p[0]];
                let (before, after) = (see(&leaving, p), see(&camera, turned));
                let apart = (before[0] - after[0]).hypot(before[1] - after[1]);
                assert!(apart < 0.5, "turning the tunnel shows");
            }
            let mut was = swing(&camera, &goal, 0.0);
            let mut back = 0.0;
            for step in 1..=49 {
                let now = swing(&camera, &goal, f64::from(step) * 0.05);
                let [_, _, far] = facing(&was);
                let along = (0..3).map(|i| (now.eye[i] - was.eye[i]) * (was.look[i] - was.eye[i]));
                back -= (along.sum::<f64>() / far).min(0.0) / far;
                was = now;
            }
            assert!(back < 0.06, "backs away by {back}");
            assert!(length(std::array::from_fn(|i| was.eye[i] - goal.eye[i])) < 1e-9);
            // Both ends of the stream are out of the picture.
            for x in [out.lanes[0], out.lanes[0] - out.lanes[1]] {
                let [x, _, far] = see(&goal, [x, goal.look[1], goal.look[2]]);
                assert!(far < 0.0 || x < 0.0 || x > width, "an end shows");
            }
        }
    }
}

#[test]
fn the_race_out_of_a_tunnel_comes_first_and_can_be_cut_short() {
    let beats = [
        Beat::Agent,
        Beat::Tools,
        Beat::Agent,
        Beat::Tools,
        Beat::Tools,
    ];
    let (field, pictures) = pictures(SIZE, &beats);
    let mut pictures = pictures.into_iter();
    let mut next = || pictures.next().unwrap();
    let mut stage = Stage::new();
    stage.resize(SIZE);
    stage.set_field(field.seed);
    assert_eq!(stage.show(next(), false, false), 0.0);
    run(&mut stage, 2.0);
    let wait = stage.show(next(), false, true);
    assert!((1.0..2.0).contains(&wait));
    // The names belong to what comes, which hasn't begun yet.
    assert_eq!(stage.shape().unwrap().beat, Beat::Tools);
    run(&mut stage, wait - 0.3);
    assert_eq!(stage.time(), 0.0);
    run(&mut stage, 0.8);
    assert!((0.2..0.8).contains(&stage.time()));

    stage.show(next(), false, false);
    run(&mut stage, 2.0);
    stage.show(next(), false, true);
    run(&mut stage, 0.4);
    assert_eq!(stage.show(next(), false, true), 0.0);
    run(&mut stage, 0.2);
    assert!(stage.time() > 0.1);
}

#[test]
fn a_picture_comes_to_rest_and_an_empty_stage_asks_for_nothing() {
    let (field, pictures) = pictures(SIZE, &[Beat::Tools, Beat::Finale]);
    let mut pictures = pictures.into_iter();
    let mut stage = Stage::new();
    stage.resize(SIZE);
    stage.set_field(field.seed);
    assert!(!stage.tick(0.04));
    stage.show(pictures.next().unwrap(), false, false);
    assert!(run(&mut stage, DRIFT_SECONDS));
    let drifted = stage.drift();
    assert!(!run(&mut stage, DRIFT_TAIL + 0.1));
    assert!(stage.drift() > drifted);
    // The pointer wakes it for as long as something follows it.
    stage.point(Some([200.0, 100.0]));
    assert!(stage.tick(0.04));
    assert!(!run(&mut stage, 4.0));
    // After Pause the camera stops soon, wherever it was.
    stage.show(pictures.next().unwrap(), false, false);
    assert!(run(&mut stage, 6.0));
    stage.pause(true);
    let from = stage.drift();
    assert!(run(&mut stage, 1.0));
    assert!(!run(&mut stage, PAUSE_TAIL));
    assert!(stage.drift() - from < PAUSE_TAIL);
    stage.clear();
    assert!(!stage.tick(0.04) && stage.view().is_none());
}

#[test]
fn without_motion_a_picture_is_a_finished_one() {
    let (field, mut pictures) = pictures(SIZE, &[Beat::Agent, Beat::Tools]);
    let mut stage = Stage::new();
    stage.still = true;
    stage.resize(SIZE);
    stage.set_field(field.seed);
    let tools = pictures.pop().unwrap();
    stage.show(pictures.pop().unwrap(), false, false);
    assert!(!stage.tick(0.04));
    // Nor does it race out of the tunnel.
    assert_eq!(stage.show(tools, false, true), 0.0);
    assert!(stage.time() >= FINISHED && stage.rush.is_none());
}

#[test]
fn only_slow_frames_in_a_row_cost_detail() {
    let (field, mut pictures) = pictures(SIZE, &[Beat::Finale]);
    let mut stage = Stage::new();
    stage.set_field(field.seed);
    stage.resize(SIZE);
    stage.still = true;
    stage.show(pictures.remove(0), false, false);
    for _ in 0..40 {
        assert!(!stage.tick(0.25));
    }
    assert_eq!(stage.quality, 1.0);
    stage.still = false;
    while stage.tick(0.01) {}
    for _ in 0..30 {
        assert!(!stage.tick(2.0));
    }
    assert_eq!(stage.quality, 1.0);
    // The pointer brings the picture back to life for a moment.
    for _ in 0..30 {
        for at in [Some([200.0, 300.0]), None] {
            stage.point(at);
            stage.tick(2.0);
            while stage.tick(0.01) {}
        }
    }
    assert_eq!(stage.quality, 1.0);
    stage.hold(true);
    for _ in 0..50 {
        assert!(stage.tick(0.05));
    }
    assert!(stage.quality < 1.0);
}
