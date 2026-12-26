//! Level 3: translation validation of emitted IVM bytecode (`specs/kotodama_verification.md`
//! section 9).
//!
//! The admitted artifact is executed symbolically from each public entry, with the same symbolic
//! arguments and durable state as the typed source, and the outcomes are compared by the proof
//! kernel. Nothing of the compiler's own bookkeeping is used, so a compiler defect shows up as a
//! difference instead of being believed.

mod boolean;
mod compare;
mod executor;
mod image;
mod layout;
mod private;
mod syscalls;
mod word;

use super::{
    VerificationOptions,
    exec::Machine,
    report::{self, ObligationStatus, UnitReport},
    state::State,
    value::{Modelled, Unsupported},
};
use crate::{
    ast::FunctionKind,
    semantic::{Type, TypedFunction, TypedItem, TypedProgram, resolve_struct_type},
};
use compare::Sides;
pub(super) use executor::PrivateFrame;
use executor::{Executor, Run};
use image::Image;
use iroha_data_model::smart_contract::manifest::{EntryPointKind, EntrypointAuthorizationV1};
use ivm_abi::{
    codec::encode_canonical_norito,
    metadata::{EmbeddedEntrypointDescriptor, EmbeddedStateType},
    pointer_abi::PointerType,
};
use kotodama_verify::term::{Poly, TermNode};
use layout::Layout;
use std::collections::BTreeSet;

/// Comparison of one artifact with its source.
pub(super) struct Validation {
    /// One unit per public function.
    pub(super) units: Vec<UnitReport>,
    /// Functions whose bytecode was proved to implement the source.
    pub(super) validated: usize,
    /// Public functions.
    pub(super) total: usize,
}

/// Compare every public function of an artifact with the typed source it was compiled from.
pub(super) fn validate(
    program: &TypedProgram,
    artifact: &[u8],
    effectful: &BTreeSet<String>,
    options: &VerificationOptions,
) -> Validation {
    let image = Image::load(artifact).map_err(Unsupported::new);
    let mut out = Validation {
        units: Vec::new(),
        validated: 0,
        total: 0,
    };
    for TypedItem::Function(function) in &program.items {
        if function.modifiers.is_test || function.modifiers.kind == FunctionKind::Private {
            continue;
        }
        out.total += 1;
        let mut unit = UnitReport::new(&function.name, "bytecode");
        let mut machine = Machine::new(program, effectful.clone());
        machine.execute_exactly();
        let outcome = image
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|image| compare(&mut machine, image, function, options, &mut unit));
        if let Err(reason) = outcome {
            let mut item = report::bytecode(program, function, reason.0);
            item.status = ObligationStatus::Unsupported;
            unit.push(item);
        }
        if unit.is_proved() {
            out.validated += 1;
        }
        out.units.push(unit);
    }
    if let Ok(image) = image {
        let mut source: BTreeSet<_> = out.units.iter().map(|u| u.name.clone()).collect();
        for descriptor in &image.interface.entrypoints {
            if !source.remove(&descriptor.name) {
                let mut unit = UnitReport::new(&descriptor.name, "bytecode");
                unit.push(report::unsupported(&Unsupported::new(
                    "the artifact exposes an additional or duplicate public entry",
                )));
                out.total += 1;
                out.units.push(unit);
            }
        }
    }
    out
}

/// Compare one function.
fn compare<'p>(
    machine: &mut Machine<'p>,
    image: &Image,
    function: &'p TypedFunction,
    options: &VerificationOptions,
    unit: &mut UnitReport,
) -> Modelled<()> {
    let (entry, run) = match prepare(machine, image, function)? {
        Ok(prepared) => prepared,
        Err(difference) => {
            let mut item = report::bytecode(
                machine.program,
                function,
                "the artifact declares the entry of the source".to_owned(),
            );
            item.status = ObligationStatus::Refuted;
            item.detail = Some(difference);
            unit.push(item);
            return Ok(());
        }
    };
    compare_prepared(machine, image, function, options, unit, &entry, &run)
}

fn compare_prepared<'p>(
    machine: &mut Machine<'p>,
    image: &Image,
    function: &'p TypedFunction,
    options: &VerificationOptions,
    unit: &mut UnitReport,
    entry: &State,
    run: &Run,
) -> Modelled<()> {
    // A summary is never a hypothesis of its own proof. Require its
    // independent comparison before emitting any dependent caller goals.
    if let Some((helper, target, frame)) = machine.private_proof()? {
        private::prove(machine, image, helper, target, frame, options, unit)?;
        if !unit.is_proved() {
            return Ok(());
        }
    }
    let mut sides = Sides::new(function, entry, run);
    for item in sides.reports(machine, options)? {
        unit.push(item);
    }
    Ok(())
}

/// Entry state of a function and everything its bytecode does from there, or how the artifact's
/// declaration differs from the source.
fn prepare<'p>(
    machine: &mut Machine<'p>,
    image: &Image,
    function: &'p TypedFunction,
) -> Modelled<Result<(State, Run), String>> {
    let descriptor = match declared(machine.program, image, function)? {
        Ok(descriptor) => descriptor,
        Err(difference) => return Ok(Err(difference)),
    };
    let in_source = |Unsupported(reason)| Unsupported::new(format!("source: {reason}"));
    let entry = match machine.exact_entry(function) {
        Err(reason) if Machine::enumeration_limit(&reason) => {
            let Some((helper, target)) = private::candidate(machine, image, function) else {
                return Err(in_source(reason));
            };
            machine
                .retry_private(function, helper, target)
                .map_err(in_source)?
        }
        result => result.map_err(in_source)?,
    };
    let run = run_entry(machine, image, function, descriptor.entry_pc, &entry)?;
    Ok(Ok((entry, run)))
}

fn run_entry(
    machine: &mut Machine<'_>,
    image: &Image,
    function: &TypedFunction,
    pc: u64,
    entry: &State,
) -> Modelled<Run> {
    let arguments = arguments(function, entry)?;
    // `hajimari` starts from an address without durable state; everything else from a complete one.
    let exists = function.modifiers.kind != FunctionKind::Hajimari;
    let present = entry
        .durable
        .scalars
        .keys()
        .map(|name| (name.clone(), exists))
        .collect();
    let identifiers = identifiers(machine);
    let mut executor = Executor::new(machine, image);
    executor.identifiers = identifiers;
    executor.run(pc, entry, &arguments, present)
}

fn arguments(function: &TypedFunction, entry: &State) -> Modelled<Vec<super::value::Value>> {
    function
        .params
        .iter()
        .map(|name| {
            entry
                .locals
                .get(name)
                .cloned()
                .ok_or_else(|| Unsupported::new(format!("parameter `{name}` has no value")))
        })
        .collect()
}

/// The artifact's descriptor of a function, or how it differs from the source.
fn declared<'a>(
    program: &TypedProgram,
    image: &'a Image,
    function: &TypedFunction,
) -> Modelled<Result<&'a EmbeddedEntrypointDescriptor, String>> {
    let Some(descriptor) = image
        .interface
        .entrypoints
        .iter()
        .find(|entry| entry.name == function.name)
    else {
        return Ok(Err("the artifact has no such entry".to_owned()));
    };
    let kind = match function.modifiers.kind {
        FunctionKind::Kotoage => EntryPointKind::Kotoage,
        FunctionKind::View => EntryPointKind::View,
        FunctionKind::Hajimari => EntryPointKind::Hajimari,
        FunctionKind::Kaizen => EntryPointKind::Kaizen,
        FunctionKind::Private => return Ok(Err("a private function is public".to_owned())),
    };
    if descriptor.kind != kind {
        return Ok(Err("the entry has another kind".to_owned()));
    }
    let authorized = match (&descriptor.authorization, function.modifiers.kind) {
        (
            EntrypointAuthorizationV1::RuntimeLifecycle,
            FunctionKind::Hajimari | FunctionKind::Kaizen,
        ) => true,
        (EntrypointAuthorizationV1::Anyone, FunctionKind::Kotoage | FunctionKind::View) => {
            function.modifiers.authorization.as_deref() == Some("anyone")
        }
        (
            EntrypointAuthorizationV1::Permission(name),
            FunctionKind::Kotoage | FunctionKind::View,
        ) => function.modifiers.authorization.as_deref() == Some(name.as_ref()),
        _ => false,
    };
    if !authorized {
        return Ok(Err("the entry has another authorization".to_owned()));
    }
    let schemas = |reason: String| Unsupported::new(reason);
    if descriptor.argument_schema
        != crate::ir::entrypoint_argument_schema(&function.param_types).map_err(schemas)?
    {
        return Ok(Err("the entry declares other arguments".to_owned()));
    }
    if descriptor.return_schema
        != crate::ir::entrypoint_return_schema(&function.name, function.ret_ty.as_ref())
            .map_err(schemas)?
    {
        return Ok(Err("the entry declares another result".to_owned()));
    }
    let triggers = program
        .triggers
        .iter()
        .filter(|trigger| trigger.call.entrypoint == function.name)
        .map(|trigger| {
            (
                &trigger.id,
                &trigger.repeats,
                &trigger.filter,
                &trigger.authority,
                &trigger.metadata,
            )
        });
    let declared_triggers = descriptor.triggers.iter().map(|trigger| {
        (
            &trigger.id,
            &trigger.repeats,
            &trigger.filter,
            &trigger.authority,
            &trigger.metadata,
        )
    });
    if !triggers.eq(declared_triggers) {
        return Ok(Err("the entry declares other triggers".to_owned()));
    }
    let Some(callable) = image
        .interface
        .callables
        .iter()
        .find(|callable| callable.entry_pc == descriptor.entry_pc)
    else {
        return Ok(Err("the entry is not a callable".to_owned()));
    };
    let source = function
        .param_types
        .iter()
        .map(|param| Layout::of_type(&param.ty))
        .collect::<Modelled<Vec<_>>>()?;
    if Layout::of_call(&callable.arguments.nodes)? != source {
        return Ok(Err("the entry takes other arguments".to_owned()));
    }
    let result = Layout::of_type(function.ret_ty.as_ref().unwrap_or(&Type::Unit))?;
    if Layout::of_call(&callable.results.nodes)? != [result] {
        return Ok(Err("the entry returns another type".to_owned()));
    }
    Ok(declared_state(program, image).map(|()| descriptor))
}

/// Every event, permission and durable state of the source is declared, and nothing else is.
fn declared_state(program: &TypedProgram, image: &Image) -> Result<(), String> {
    if image.interface.events != program.events {
        return Err("the artifact declares other events".to_owned());
    }
    if image.interface.permissions != program.permissions {
        return Err("the artifact declares other permissions".to_owned());
    }
    if image.interface.error_types != program.error_types {
        return Err("the artifact declares other error types".to_owned());
    }
    if image.interface.states.len() != program.states.len() {
        return Err("the artifact declares other durable state".to_owned());
    }
    for state in &program.states {
        let found = image
            .interface
            .states
            .iter()
            .find(|found| found.name == state.name)
            .ok_or_else(|| format!("`{}` is not declared", state.name))?;
        let same = |ty: &Type, embedded: &EmbeddedStateType| {
            let source = crate::abi_schema::state_value_schema(ty);
            source.is_some()
                && source == ivm_abi::state_value::state_value_schema_for_embedded_type_v1(embedded)
        };
        let agrees = match (resolve_struct_type(&state.ty), &found.ty) {
            (Type::StateMap(key, value), EmbeddedStateType::StateMap { key: k, value: v }) => {
                same(&key, k) && same(&value, v)
            }
            (Type::StateMap(..), _) | (_, EmbeddedStateType::StateMap { .. }) => false,
            (ty, embedded) => same(&ty, embedded),
        };
        if !agrees {
            return Err(format!("`{}` is declared with another type", state.name));
        }
    }
    Ok(())
}

/// Canonical payload of every identifier literal the source has met.
fn identifiers(machine: &Machine<'_>) -> Vec<(PointerType, Vec<u8>, Poly)> {
    machine
        .arena
        .free_constants()
        .filter_map(|term| {
            let TermNode::Var { name, .. } = machine.arena.term(term) else {
                return None;
            };
            let (constructor, text) = name.strip_suffix("\")")?.split_once("(\"")?;
            let (kind, payload) = identifier_payload(constructor, text)?;
            Some((kind, payload, Poly::term(term)))
        })
        .collect()
}

/// Canonical payload of one identifier literal.
fn identifier_payload(constructor: &str, text: &str) -> Option<(PointerType, Vec<u8>)> {
    use iroha_data_model::{
        account::AccountId,
        asset::id::{AssetDefinitionId, AssetId},
        nft::NftId,
    };
    use iroha_model_base::{domain::DomainId, name::Name, topology::DataSpaceId};
    use iroha_primitives::json::Json;
    Some(match constructor {
        "account_id" => (
            PointerType::AccountId,
            encode_canonical_norito(&AccountId::parse_encoded(text).ok()?).ok()?,
        ),
        "asset_definition" => (
            PointerType::AssetDefinitionId,
            encode_canonical_norito(&text.parse::<AssetDefinitionId>().ok()?).ok()?,
        ),
        "asset_id" => (
            PointerType::AssetId,
            encode_canonical_norito(&text.parse::<AssetId>().ok()?).ok()?,
        ),
        "nft_id" => (
            PointerType::NftId,
            encode_canonical_norito(&text.parse::<NftId>().ok()?).ok()?,
        ),
        "name" => (
            PointerType::Name,
            encode_canonical_norito(&text.parse::<Name>().ok()?).ok()?,
        ),
        "domain" | "domain_id" => (
            PointerType::DomainId,
            encode_canonical_norito(&DomainId::parse_fully_qualified(text).ok()?).ok()?,
        ),
        "json" => (
            PointerType::Json,
            encode_canonical_norito(&Json::from_str_norito(text).ok()?).ok()?,
        ),
        "dataspace_id" => (
            PointerType::DataSpaceId,
            encode_canonical_norito(&DataSpaceId::new(text.parse().ok()?)).ok()?,
        ),
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
