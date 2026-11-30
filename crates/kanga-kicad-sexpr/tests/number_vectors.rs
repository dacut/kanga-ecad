//! Checks number formatting against reference output from the `{fmt}` library KiCad uses. See
//! `data/gen_number_vectors.cpp` for how the vectors were generated.

use kanga_kicad_sexpr::number::{format_double, format_internal_units};

#[test]
fn matches_kicad() {
    let vectors = include_str!("data/number_vectors.txt");
    let mut failures = Vec::new();
    let mut count = 0;

    for line in vectors.lines() {
        let fields: Vec<_> = line.split(' ').collect();

        let (input, expected, actual) = match fields[..] {
            ["d", bits, expected] => {
                let value = f64::from_bits(u64::from_str_radix(bits, 16).unwrap());
                (format!("{value:e}"), expected, format_double(value).unwrap())
            }

            ["u", iu, scale, expected] => {
                let iu: i32 = iu.parse().unwrap();
                let scale: f64 = scale.parse().unwrap();
                (format!("{iu} / {scale}"), expected, format_internal_units(iu, scale).unwrap())
            }

            _ => panic!("malformed vector line: {line:?}"),
        };

        count += 1;

        if actual != expected {
            failures.push(format!("{input}: expected {expected}, got {actual}"));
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
