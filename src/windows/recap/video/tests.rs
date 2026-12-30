use super::*;
use crate::desktop_look::install_sans;
use crate::windows::recap::data::year;
use eframe::egui::{Event, Modifiers, PointerButton};

fn wish(ratio: Ratio) -> Wish {
    Wish {
        frame: year(1_000_000),
        range: Range::Rolling,
        hide_names: false,
        hide_cost: false,
        light: false,
        ratio,
    }
}

/// Plays a story without a graphics card. Returns the chapters with the second each began,
/// when it ended, and every word that was drawn.
fn play(wish: &Wish) -> (Vec<(Chapter, f64)>, f64, String) {
    let ctx = Context::default();
    install_sans(&ctx);
    let (pixels, scale) = size(wish.ratio);
    let rect = pixels.map(|side| side as f32 / scale);
    let rect = Rect::from_min_size(Pos2::ZERO, rect.into());
    let mut page = reel(wish);
    let (mut chapters, mut words, mut told) = (Vec::new(), String::new(), 0.0);
    for index in 0..MOST_FRAMES {
        let time = f64::from(index) / f64::from(FPS);
        let input = RawInput {
            screen_rect: Some(rect),
            time: Some(time),
            ..RawInput::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let back = ui.painter().add(Shape::Noop);
            page.show(ui, &wish.frame, back);
        });
        output.textures_delta.clear();
        if index % 30 == 0 {
            for shape in &output.shapes {
                gather(&shape.shape, &mut words);
            }
        }
        if chapters
            .last()
            .is_none_or(|(last, _)| *last != page.chapter())
        {
            chapters.push((page.chapter(), time));
        }
        let reel = page.reel.as_ref().unwrap();
        assert!((told..=1.0).contains(&reel.told));
        told = reel.told;
        if reel.over {
            return (chapters, time, words);
        }
    }
    panic!("The story has no end");
}

fn gather(shape: &Shape, words: &mut String) {
    match shape {
        Shape::Text(text) => {
            words.push_str(text.galley.text());
            words.push('\n');
        }
        Shape::Vec(shapes) => shapes.iter().for_each(|shape| gather(shape, words)),
        _ => (),
    }
}

#[test]
fn a_video_tells_all_chapters_by_itself_and_ends() {
    let (chapters, end, words) = play(&wish(Ratio::Wide));
    let order: Vec<_> = chapters.iter().map(|(chapter, _)| *chapter).collect();
    assert!(order.is_sorted() && order.len() > 6, "{order:?}");
    assert_eq!(order.first(), Some(&Chapter::Open));
    assert_eq!(order.last(), Some(&Chapter::Finale));
    assert!(order.contains(&Chapter::Clock) && order.contains(&Chapter::Models));
    assert!((30.0..90.0).contains(&end), "{end}");
    assert!((chapters[1].1 - 3.6).abs() < 0.1, "{chapters:?}");
    assert!(words.contains("Token Monitor") && words.contains('$'));
    // Nothing in it can be pressed.
    for name in ["Begin", "Reveal", "Save image", "Save video", "4:5"] {
        assert!(!words.lines().any(|line| line == name), "{name}");
    }
}

#[test]
fn a_video_leaves_out_what_the_card_leaves_out() {
    let wish = Wish {
        hide_cost: true,
        hide_names: true,
        light: true,
        ..wish(Ratio::Tall)
    };
    let (chapters, _, words) = play(&wish);
    assert!(!words.contains('$'), "{words}");
    assert!(
        chapters
            .iter()
            .all(|(chapter, _)| *chapter != Chapter::Value)
    );
    let sessions = wish.frame.data.sessions().iter();
    let mut projects = sessions.map(|session| session.project.as_str());
    assert!(!projects.any(|project| !project.is_empty() && words.contains(project)));
}

#[test]
fn colours_become_those_of_video() {
    let picture = |color: [u8; 4]| color.repeat(4);
    let mut planes = Vec::new();
    for (color, [y, u, v]) in [
        ([255, 255, 255, 255], [235, 128, 128]),
        ([0, 0, 0, 255], [16, 128, 128]),
        ([255, 0, 0, 255], [63, 102, 240]),
        ([0, 255, 0, 255], [173, 42, 26]),
        ([0, 0, 255, 255], [32, 240, 118]),
    ] {
        to_planes(&picture(color), [2, 2], &mut planes);
        assert_eq!(planes, [y, y, y, y, u, v], "{color:?}");
    }
    // The lowest row comes first from the graphics card.
    let picture = [[255; 8], [0; 8]].concat();
    to_planes(&picture, [2, 2], &mut planes);
    assert_eq!(planes[..4], [16, 16, 235, 235]);
}

/// The other pages of the story say how far a video is, and can stop it.
#[test]
fn the_bar_shows_a_video_that_is_being_made() {
    let ctx = Context::default();
    install_sans(&ctx);
    let frame = year(1_000_000);
    let mut page = Page::default();
    let mut time = 0.0;
    let mut draw = |page: &mut Page, events: Vec<Event>| {
        time += 0.2;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1180.0, 760.0))),
            time: Some(time),
            events,
            ..RawInput::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            page.follow_video(ui);
            let back = ui.painter().add(Shape::Noop);
            page.show(ui, &frame, back);
        });
        output.textures_delta.clear();
        let shapes = output.shapes.into_iter().map(|shape| shape.shape);
        let find = |words: &str| {
            shapes.clone().find_map(|shape| match shape {
                Shape::Text(text) if text.galley.text() == words => {
                    Some(text.pos + text.galley.size() / 2.0)
                }
                _ => None,
            })
        };
        [find("42%"), find(FAILURE)]
    };
    assert_eq!(draw(&mut page, Vec::new()), [None, None]);
    let make = |page: &mut Page| {
        let (sender, recording) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        page.video.job = Some(Job {
            told: Arc::new(AtomicU32::new(421)),
            stop: Arc::clone(&stop),
            recording,
            name: String::new(),
        });
        (sender, stop)
    };
    let (_sender, stop) = make(&mut page);
    let [at, _] = draw(&mut page, Vec::new());
    let press = |pressed| Event::PointerButton {
        pos: at.unwrap(),
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    draw(&mut page, vec![Event::PointerMoved(at.unwrap())]);
    draw(&mut page, vec![press(true)]);
    draw(&mut page, vec![press(false)]);
    assert!(stop.load(Ordering::Relaxed));
    assert_eq!(draw(&mut page, Vec::new()), [None, None]);

    // An error stays for some seconds.
    let (sender, _) = make(&mut page);
    sender.send(Err("a test".to_owned())).ok().unwrap();
    assert!(matches!(draw(&mut page, Vec::new()), [None, Some(_)]));
    for _ in 0..30 {
        draw(&mut page, Vec::new());
    }
    assert_eq!(draw(&mut page, Vec::new()), [None, None]);
}

/// Every Mac has the encoder. Other systems may lack it, and then say so.
#[test]
fn the_encoder_of_the_system_makes_a_file() {
    let size = [1080, 1350];
    let made = (|| {
        let recording = Recording::new(encoder::kind()?).map_err(|error| error.to_string())?;
        let mut encoder = encoder::Encoder::new(&recording.path, size)?;
        let mut planes = Vec::new();
        for frame in 0..20_u8 {
            let color = [frame * 12, 90, 200 - frame * 5, 255];
            to_planes(&color.repeat(1080 * 1350), size, &mut planes);
            encoder.add(&planes)?;
        }
        encoder.finish()?;
        Ok::<_, String>(fs::read(&recording.path).unwrap())
    })();
    match made {
        Ok(video) => assert!(video.len() > 1000 && (&video[4..8] == b"ftyp" || video[0] == 0x1a)),
        Err(error) if cfg!(target_os = "macos") => panic!("{error}"),
        Err(_) => (),
    }
}

/// Needs a graphics card and the encoder of the system. `RECAP_VIDEO_FOLDER` keeps the videos.
#[test]
#[ignore = "It needs a graphics card"]
fn a_video_of_each_format_is_made() {
    let folder = std::env::var_os("RECAP_VIDEO_FOLDER").map(PathBuf::from);
    for (ratio, light) in [
        (Ratio::Wide, false),
        (Ratio::Tall, true),
        (Ratio::Square, false),
    ] {
        let ctx = Context::default();
        install_sans(&ctx);
        let mut output = ctx.run_ui(RawInput::default(), |_| ());
        output.textures_delta.clear();
        let wish = Wish {
            light,
            ..wish(ratio)
        };
        let began = std::time::Instant::now();
        let recording = record(&fonts::copy(&ctx), wish, |_| true).unwrap();
        let video = fs::read(&recording.path).unwrap();
        eprintln!(
            "{}: {:.1} s, {} bytes",
            ratio.name(),
            began.elapsed().as_secs_f64(),
            video.len()
        );
        assert!(video.len() > 1_000_000);
        if let Some(folder) = &folder {
            let name = format!(
                "{}.{}",
                ratio.name().replace(':', "x"),
                recording.kind.extension
            );
            fs::write(folder.join(name), video).unwrap();
        }
        let path = recording.path.clone();
        drop(recording);
        assert!(!path.exists());
    }
}
