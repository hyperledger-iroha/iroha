//! Build the single public entry and literal directory used by the stock test guests.
use ivm::IvmProfileId;

pub(super) fn with_literals(template: &[u8], literals: &[&[u8]]) -> super::Result<Vec<u8>> {
    let meta = ivm::ProgramMetadata::parse_for_profile(template, IvmProfileId::BASELINE_ABI_V1)?;
    let mut interface = meta
        .contract_interface
        .ok_or("expected a contract interface")?;
    let mut entry = interface
        .entrypoints
        .iter()
        .find(|entry| entry.name == "run")
        .ok_or("expected the public run selector")?
        .clone();
    let mut callable = interface
        .callables
        .iter()
        .find(|callable| callable.entry_pc == entry.entry_pc)
        .ok_or("missing run callable")?
        .clone();
    // The witness replaces the template bytecode with a single public Unit entry.
    // Compiler templates may contain startup code before the callable implementation.
    entry.entry_pc = 0;
    callable.entry_pc = 0;
    callable.frame_bytes = 0;
    interface.entrypoints = vec![entry];
    interface.callables = vec![callable];
    let mut out = template[..meta.header_len].to_vec();
    out.extend(interface.encode_section());
    let start = 16 + 8 * literals.len();
    let bytes: usize = literals.iter().map(|item| item.len()).sum();
    let pad = (4 - (out.len() - meta.header_len + start + bytes) % 4) % 4;
    out.extend_from_slice(b"LTLB");
    for n in [literals.len(), pad, bytes] {
        out.extend_from_slice(&u32::try_from(n)?.to_le_bytes());
    }
    let mut at = start;
    for literal in literals {
        out.extend_from_slice(&u64::try_from(at)?.to_le_bytes());
        at += literal.len();
    }
    for literal in literals {
        out.extend_from_slice(literal);
    }
    out.resize(out.len() + pad, 0);
    Ok(out)
}
