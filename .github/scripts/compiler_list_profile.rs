use kotodama_lang::{compiler::benchmark::SourcePhase, measure_resident};
use std::hint::black_box;
use std::time::Instant;

fn profile<I, O>(name: &str, setup: impl Fn() -> I, step: impl Fn(I) -> O) {
    let mut durations = Vec::new();
    for i in 0..330 {
        let input = setup();
        let start = Instant::now();
        let output = black_box(step(input));
        let time = start.elapsed().as_nanos();
        if i >= 30 { durations.push(time); }
        drop(output);
    }
    durations.sort_unstable();
    println!("{name} p10={} median={} p90={} ns", durations[30],durations[150],durations[270]);
}
fn main() {
    let resolved = SourcePhase::new(Default::default(), bounded_list_source(), Some("bench/bounded_list.ko".to_owned())).parse().unwrap().resolve().unwrap();
    let typed = resolved.clone().type_effect().unwrap();
    for round in 0..5 {
        println!("round {round}");
        profile("handoff", || 0_usize, |v| measure_resident(||black_box(v)));
        profile("semantic-caller", || resolved.clone(), |v| v.type_effect().unwrap());
        profile("lower-caller", || typed.clone(), |v| v.lower_ir().unwrap());
        measure_resident(|| {
            profile("semantic-resident", || resolved.clone(), |v| v.type_effect().unwrap());
            profile("lower-resident", || typed.clone(), |v| v.lower_ir().unwrap());
        });
    }
}
