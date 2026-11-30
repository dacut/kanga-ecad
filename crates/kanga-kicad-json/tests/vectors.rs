//! Checks float formatting against nlohmann::json, the library KiCad uses. See
//! `data/gen_json_vectors.cpp` for how the vectors were generated.

use kanga_kicad_json::format_float;

#[test]
fn matches_nlohmann() {
    let mut failures = Vec::new();
    let mut count = 0;

    for line in include_str!("data/json_vectors.txt").lines() {
        let (bits, expected) = line.split_once(' ').expect("malformed vector line");
        let value = f64::from_bits(u64::from_str_radix(bits, 16).expect("hex bits"));
        let actual = format_float(value);
        count += 1;

        if actual != expected {
            failures.push(format!("{value:e}: expected {expected}, got {actual}"));
        }
    }

    assert!(count > 4000, "only {count} vectors");
    assert!(
        failures.is_empty(),
        "{} of {count} mismatches:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
