//! Compare one read-only helper independently of its bounded caller.
//! Layout matching only selects a proof to try. The helper's instructions,
//! exits, arithmetic, returned fields and private ABI are all checked.

use super::{
    Executor, FunctionKind, Image, Layout, Machine, Modelled, PrivateFrame, Sides, Type,
    TypedFunction, TypedItem, UnitReport, Unsupported, VerificationOptions, arguments, identifiers,
};

fn numeric(ty: &Type) -> bool {
    matches!(ty, Type::Int | Type::Quantity | Type::Decimal)
}

/// A single numeric tuple helper and one non-public callable with
/// matching input and result trees. Ambiguity disables the retry.
pub(super) fn candidate<'p>(
    machine: &Machine<'p>,
    image: &Image,
    parent: &TypedFunction,
) -> Option<(&'p TypedFunction, usize)> {
    if !matches!(
        parent.modifiers.kind,
        FunctionKind::Kotoage | FunctionKind::View
    ) {
        return None;
    }
    let mut candidate = None;
    for TypedItem::Function(helper) in &machine.program.items {
        if helper.modifiers.kind != FunctionKind::Private
            || helper.modifiers.is_test
            || helper.param_types.is_empty()
            || !helper
                .param_types
                .iter()
                .all(|p| !p.is_state && numeric(&p.ty))
            || !machine.read_only(helper)
        {
            continue;
        }
        let Some(ty @ Type::Tuple(fields)) = helper.ret_ty.as_ref() else {
            continue;
        };
        if fields.is_empty() || !fields.iter().all(numeric) {
            continue;
        }
        let inputs = helper
            .param_types
            .iter()
            .map(|p| Layout::of_type(&p.ty))
            .collect::<Modelled<Vec<_>>>()
            .ok()?;
        let output = Layout::of_type(ty).ok()?;
        for callable in &image.interface.callables {
            if image
                .interface
                .entrypoints
                .iter()
                .any(|p| p.entry_pc == callable.entry_pc)
                || Layout::of_call(&callable.arguments.nodes).ok()? != inputs
                || Layout::of_call(&callable.results.nodes).ok()?.as_slice()
                    != std::slice::from_ref(&output)
            {
                continue;
            }
            let target = image.index(callable.entry_pc)?;
            if candidate.is_some()
                || image
                    .interface
                    .callables
                    .iter()
                    .filter(|other| image.index(other.entry_pc) == Some(target))
                    .count()
                    != 1
            {
                return None;
            }
            candidate = Some((helper, target));
        }
    }
    candidate
}

pub(super) fn prove<'p>(
    parent: &Machine<'p>,
    image: &Image,
    helper: &'p TypedFunction,
    target: usize,
    frame: PrivateFrame,
    options: &VerificationOptions,
    unit: &mut UnitReport,
) -> Modelled<()> {
    let pc = image
        .interface
        .callables
        .iter()
        .find(|callable| image.index(callable.entry_pc) == Some(target))
        .ok_or_else(|| Unsupported::new("missing private entry"))?
        .entry_pc;
    let mut machine = parent.fresh_machine();
    let entry = machine.exact_entry(helper)?;
    // The helper sees arbitrary typed inputs and a complete arbitrary
    // state. No caller path assumptions, assertions or summaries carry over.
    let args = arguments(helper, &entry)?;
    let present = entry
        .durable
        .scalars
        .keys()
        .map(|k| (k.clone(), true))
        .collect();
    let ids = identifiers(&machine);
    machine.join_effects = true;
    machine.join_deletes = true;
    let mut executor = Executor::new(&mut machine, image);
    executor.identifiers = ids;
    let run = executor.run_private(pc, &entry, &args, present, frame)?;
    let mut sides = Sides::new(helper, &entry, &run);
    let name = format!(
        "{}_{}_bytecode_private_{}",
        machine.program.unit.name, unit.name, helper.name
    );
    let reports = sides.named_reports(&mut machine, options, &name)?;
    if reports.is_empty() {
        return Err(Unsupported::new("no private comparison obligations"));
    }
    for mut item in reports {
        item.title = format!("private `{}`: {}", helper.name, item.title);
        unit.push(item);
    }
    Ok(())
}
