use super::*;

#[test]
fn only_a_reading_that_can_be_true_is_taken() {
    let good = json!({"deviceId": "laptop", "cpu": 12.5, "ram": 4.0, "total": 8.0, "rx": null});
    let (device, reading) = Reading::parse(&good).unwrap();
    assert_eq!(device, "laptop");
    assert_eq!(
        (reading.cpu, reading.ram, reading.total),
        (Some(12.5), 4.0, 8.0)
    );
    assert_eq!((reading.gpu, reading.received), (None, None));
    let with = |name: &str, value: Value| {
        let mut row = good.clone();
        row[name] = value;
        Reading::parse(&row)
    };
    for (name, value) in [
        ("deviceId", json!(" ")),
        ("deviceId", json!("a\nb")),
        ("deviceId", json!("x".repeat(201))),
        ("deviceId", json!(7)),
        ("cpu", json!(101)),
        ("gpu", json!(-1)),
        ("cpu", json!("5")),
        ("ram", json!(9.0)),
        ("ram", Value::Null),
        ("total", json!(0)),
        ("write", json!(1e300)),
        ("storage", json!(5)),
        ("storage", json!({"total": 0, "free": 0})),
        ("storage", json!({"total": 5, "free": 6})),
        ("storage", json!({"total": 5})),
    ] {
        assert!(with(name, value.clone()).is_none(), "{name}: {value}");
    }
}

#[test]
fn a_hub_passes_on_how_full_a_disk_is_and_nothing_else_about_it() {
    let row = json!({
        "deviceId": "laptop", "ram": 4, "total": 8,
        "storage": {"total": 2_000, "free": 500, "name": "C:"},
    });
    let (device, reading) = Reading::parse(&row).unwrap();
    assert_eq!(reading.get(Field::Storage), Some(75.0));
    let shared = reading.shared(&device).unwrap();
    assert_eq!(shared["storage"], json!({"total": 2_000.0, "free": 500.0}));
}

#[test]
fn a_hub_hears_no_names_and_nothing_about_the_graphics_cards() {
    let reading = Reading {
        at: 5,
        cpu: Some(1.0),
        ram: 2.0,
        total: 4.0,
        gpus: vec![Gpu {
            id: "a card".into(),
            ..Gpu::default()
        }],
        ..Reading::default()
    };
    let row = reading.shared("laptop").unwrap();
    let mut names: Vec<_> = row
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    names.sort_unstable();
    let known = [
        "cpu", "deviceId", "gpu", "ram", "read", "rx", "total", "tx", "write",
    ];
    assert_eq!(names, known);
    // Without memory there is nothing worth sharing.
    assert!(Reading::default().shared("laptop").is_none());
}

#[test]
fn what_only_counts_up_becomes_a_rate() {
    let total = |value| Some(Amount::Total(value));
    assert_eq!(Amount::since(total(300.0), total(100.0), 2.0), Some(100.0));
    // A counter that starts again says nothing until the next reading.
    assert_eq!(Amount::since(total(50.0), total(100.0), 2.0), None);
    assert_eq!(Amount::since(total(50.0), None, 2.0), None);
    assert_eq!(Amount::since(Some(Amount::Rate(7.0)), None, 0.0), Some(7.0));
}

/// Reads this computer. Only what every one of them tells is required.
#[test]
fn this_computer_can_be_read() {
    let mut sampler = Sampler::new();
    let first = sampler.sample(true);
    assert_eq!(first.cpu, None);
    sampler.processes();
    let end = Instant::now() + std::time::Duration::from_secs(60);
    let mut work = 0_u64;
    let second = loop {
        let until = Instant::now() + std::time::Duration::from_millis(400);
        while Instant::now() < until {
            work = work.wrapping_mul(31).wrapping_add(7);
        }
        let reading = sampler.sample(false);
        // A hosted computer can stand still, and then nothing was counted.
        if reading.cpu.is_some_and(|cpu| cpu > 0.0) {
            break reading;
        }
        assert!(Instant::now() < end, "{reading:?}");
    };
    assert!(work != 1 && second.cpu.is_some_and(|cpu| cpu <= 100.0));
    assert!(second.ram > 1e8 && second.ram < second.total);
    assert!(second.gpus.is_empty() && second.gpu.is_none() && second.read.is_none());
    let processes = sampler.processes();
    let own = processes.iter().find(|row| row.pid == std::process::id());
    let own = own.unwrap();
    assert!(own.cpu.unwrap() > 0.0 && own.ram.unwrap() > 1e6, "{own:?}");
    assert!(second.shared("here").is_some());
}

/// How much work the readings are. Run it by hand on a fast build.
#[test]
#[ignore = "It measures"]
fn a_reading_costs_little() {
    let mut sampler = Sampler::new();
    for io in [false, true] {
        let mut costs = Vec::new();
        for _ in 0..8 {
            let start = Instant::now();
            sampler.sample(io);
            costs.push(start.elapsed().as_micros());
            std::thread::sleep(std::time::Duration::from_millis(2000));
        }
        eprintln!("with disks and graphics {io}: {costs:?} µs");
    }
    let start = Instant::now();
    let count = sampler.processes().len();
    eprintln!("{count} processes: {} µs", start.elapsed().as_micros());
    eprintln!("{:#?}", sampler.sample(true));
}
