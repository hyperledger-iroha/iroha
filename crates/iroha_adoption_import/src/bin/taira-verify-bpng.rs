//! Check already authenticated public app pins against the Taira importer.
//! Read a tab-separated route and one alias / retired I105 pair per row from
//! stdin. Only counts leave this process. The calling verifier authenticates
//! the signed originals before projecting these rows. No World is read here.
//! Remove this tool after the one-time adoption.

use std::io::{Read, stdin};

use iroha_adoption_import::bpng::{KinaRoute, check_runtime_pins};
use iroha_data_model::asset::{AssetBalancePolicy, AssetDefinitionId};

const MAX_BYTES: u64 = 16 * 1024;

fn check(input: &str) -> Option<(usize, usize)> {
    if input.len() as u64 > MAX_BYTES || input.contains('\r') {
        return None;
    }
    let mut lines = input.strip_suffix('\n')?.split('\n');
    let header: Vec<_> = lines.next()?.split('\t').collect();
    let [
        chain,
        network,
        prefix,
        definition,
        alias,
        registration,
        dataspace,
        lane,
        scale,
        "Global",
    ] = header.as_slice()
    else {
        return None;
    };
    let route = KinaRoute {
        definition: AssetDefinitionId::parse_address_literal(definition).ok()?,
        alias: (*alias).into(),
        registration: hex::decode(registration).ok()?.try_into().ok()?,
        dataspace: dataspace.parse().ok()?,
        lane: lane.parse().ok()?,
        scale: scale.parse().ok()?,
        policy: AssetBalancePolicy::Global,
    };
    let pairs = lines
        .map(|line| line.split_once('\t'))
        .collect::<Option<Vec<_>>>()?;
    let count = check_runtime_pins(
        chain,
        hex::decode(network).ok()?.try_into().ok()?,
        prefix.parse().ok()?,
        &route,
        &pairs,
    )
    .ok()?;
    Some((pairs.len(), count))
}

fn main() {
    let mut input = String::new();
    let result = stdin()
        .take(MAX_BYTES + 1)
        .read_to_string(&mut input)
        .ok()
        .and_then(|_| check(&input));
    match result {
        Some((aliases, subjects)) => println!("taira-bpng-pins-v1 {aliases} {subjects}"),
        None => {
            eprintln!("Taira import refused the runtime inputs");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_incomplete_or_oversized_input() {
        for value in ["", "x\ty\n", "a\rb\n", &"x".repeat(MAX_BYTES as usize + 1)] {
            assert_eq!(check(value), None);
        }
    }
}
