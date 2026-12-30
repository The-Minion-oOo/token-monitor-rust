use super::*;

#[test]
fn amounts_are_short_and_have_their_unit() {
    let long = |field, value| amount(field, Some(value), false);
    let short = |field, value| amount(field, Some(value), true);
    assert_eq!(long(Field::Cpu, 43.6), "44%");
    let gib = 1_073_741_824.0;
    assert_eq!(long(Field::Ram, 19.355 * gib), "19.36 GiB");
    assert_eq!(long(Field::Ram, 4.3 * gib), "4.3 GiB");
    assert_eq!(long(Field::Ram, 2.0 * gib), "2 GiB");
    assert_eq!(short(Field::Ram, 19.355 * gib), "19.4G");
    assert_eq!(long(Field::Ram, 10.0 * 1_048_576.0), "10 MiB");
    assert_eq!(long(Field::Received, 0.0), "0 B/s");
    assert_eq!(long(Field::Received, 844.4), "844 B/s");
    assert_eq!(long(Field::Sent, 2200.0), "2.2 KB/s");
    assert_eq!(long(Field::Sent, 48_000.0), "48 KB/s");
    assert_eq!(long(Field::Read, 6.84e6), "6.8 MB/s");
    assert_eq!(short(Field::Read, 6.84e6), "6.8M");
    assert_eq!(short(Field::Read, 512.0), "512B");
    assert_eq!(amount(Field::Gpu, None, false), "—");
}
