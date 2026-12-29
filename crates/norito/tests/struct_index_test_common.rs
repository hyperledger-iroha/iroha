//! Shared JSON structural-index fixtures for architecture parity tests.

#[cfg(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", feature = "simd-accel")
))]
pub fn base_docs() -> [&'static str; 8] {
    [
        r#"{}"#,
        r#"{"a":1}"#,
        r#"{"arr":[1,2,3],"o":{}}"#,
        r#"{"s":"x"}"#,
        r#"{"s":"a\"b"}"#,
        r#"{"s":"c\\\\d"}"#,
        r#"{"s":"\u0041"}"#,
        r#"{"nested":{"x":[{"y":"z"}]}}"#,
    ]
}

#[cfg(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", feature = "simd-accel")
))]
pub fn crafted_docs(width: usize) -> [String; 3] {
    [
        pad_to_align(r#"{"k":"a\\\"b"}"#, r#"\""#, width - 1, width),
        pad_to_align(r#"{"k":"c\\\"d"}"#, r#"\""#, 0, width),
        pad_to_align(r#"{"k":"e\\\\\\\"f"}"#, r#"\""#, width - 1, width),
    ]
}

pub fn random_doc(seed: u64, kib: usize) -> String {
    let mut rng = seed;
    let patterns = [
        r#"{"k":"a\"b"}"#,
        r#"{"k":"\u0041"}"#,
        r#"{"arr":[1,2,3]}"#,
        r#"{"o":{}}"#,
        r#"{"s":"\\\\"}"#,
    ];
    let mut document = String::with_capacity(kib * 1024 + 2);
    document.push('[');
    let mut first = true;
    let mut written = 1usize;
    while written + 64 + 2 < kib * 1024 {
        rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
        let pattern = patterns[(rng >> 33) as usize % patterns.len()];
        let padding = (rng >> 5) as usize % 16;
        if !first {
            document.push(',');
            written += 1;
        }
        first = false;
        document.extend(std::iter::repeat_n(' ', padding));
        document.push_str(pattern);
        written += padding + pattern.len();
    }
    document.push(']');
    document
}

#[cfg(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", feature = "simd-accel")
))]
fn pad_to_align(doc: &str, target: &str, lane: usize, width: usize) -> String {
    let position = doc
        .as_bytes()
        .windows(target.len())
        .position(|window| window == target.as_bytes())
        .expect("substring present");
    let padding = (width + lane % width - position % width) % width;
    let mut padded = String::with_capacity(padding + doc.len());
    padded.extend(std::iter::repeat_n(' ', padding));
    padded.push_str(doc);
    padded
}
