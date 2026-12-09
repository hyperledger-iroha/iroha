//! Registered ownership-transfer calls and their owner-index and Musubi successors.
use super::*;

pub(super) fn instruction(kind: &str, args: &Value) -> Option<InstructionBox> {
    let src = || account(number(args, "source"));
    let dst = || account(number(args, "destination"));
    Some(match kind {
        "transfer_domain" => {
            Transfer::domain(src(), model_domain(number(args, "domain")), dst()).into()
        }
        "transfer_definition" => {
            Transfer::asset_definition(src(), definition(number(args, "definition")), dst()).into()
        }
        _ => return None,
    })
}

pub(super) fn seed(stx: &mut StateTransaction<'_, '_>, setup: &Value) {
    for row in items(setup, "ownership_generations") {
        let [domain, generation] = row.as_array().expect("generation tuple").as_slice() else {
            panic!("expected domain and generation");
        };
        stx.world.musubi_domain_ownership_generations_mut().insert(
            model_domain(domain.as_u64().expect("domain number")),
            generation.as_u64().expect("generation is a u64"),
        );
    }
}

pub(super) fn observe(stx: &StateTransaction<'_, '_>, observed: &Value) -> Vec<String> {
    if field(observed, "ownership").as_bool() != Some(true) {
        return Vec::new();
    }
    let domains = numbers(observed, "domains");
    let defs = numbers(observed, "definitions");
    let mut rows = Vec::new();
    for &d in &domains {
        if let Some(generation) = stx
            .world
            .musubi_domain_ownership_generations()
            .get(&model_domain(d))
        {
            rows.push(format!("generation {d}={generation}"));
        }
    }
    for a in numbers(observed, "accounts") {
        for &d in &domains {
            if stx
                .world
                .domains_by_owner()
                .get(&(account(a), model_domain(d)))
                .is_some()
            {
                rows.push(format!("domain {d} owner-index={a}"));
            }
        }
        for &d in &defs {
            if stx
                .world
                .asset_definitions_by_owner()
                .get(&(account(a), definition(d)))
                .is_some()
            {
                rows.push(format!("definition {d} owner-index={a}"));
            }
        }
    }
    rows
}
