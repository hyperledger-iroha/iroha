//! Bounded, self-contained transport for the signed Parliament activation.
//! Only the expanded certificate can pass the original admission checks.

use std::collections::BTreeMap;

use super::{
    TAIRA_PARLIAMENT_BOOTSTRAP_MAX_CERTIFICATE_BYTES_V1 as LIMIT,
    TairaParliamentBootstrapCertificateV1 as Certificate, TairaParliamentBootstrapErrorV1 as Error,
    check_size, codec,
};
use crate::{
    isi::taira_parliament_bootstrap::ScheduleCompactTairaParliamentBootstrapV1 as Compact,
    runtime::{
        definition::{
            BindingV1, DefinitionDescriptorV1 as Definition, DefinitionId, DefinitionIds,
            EntrypointV1, MAX_DEFINITION_REFERENCES,
        },
        lifecycle::SelectionTransitionV1 as Step,
    },
};
use norito::core::WireLayout;

// Bound both the allocation for the dictionary and the work induced by reused lists.
// The outer carrier remains subject to ordinary transaction and instruction limits.
const PACKED_LIMIT: usize = 1024 * 1024;
const MAX_REFERENCES: usize = LIMIT / 32;
const TABLE_LIMIT: usize = u16::MAX as usize + 1;

#[derive(norito::codec::Encode, norito::codec::Decode, norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_data_model::runtime::taira_parliament_bootstrap::IndexedCertificateV1"
)]
struct IndexedCertificate {
    // This unsigned skeleton is private. Empty list slots and removed bindings
    // are restored before the plan is hashed, verified, executed or retained.
    skeleton: Certificate,
    ids: Vec<DefinitionId>,
    lists: Vec<Vec<u16>>,
    slots: Vec<u16>,
    bindings: Vec<IndexedBinding>,
}

#[derive(norito::codec::Encode, norito::codec::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::runtime::taira_parliament_bootstrap::IndexedBindingV1")]
struct IndexedBinding {
    position: u32,
    prefix: u8,
    suffix: String,
    interface: u16,
    implementation: u16,
}

// Catalog bindings arrive in wire-ID order. Share only a complete UTF-8
// prefix with the previous binding, even across intervening non-binding steps.
fn common_prefix(previous: &str, current: &str) -> u8 {
    let mut n = previous
        .bytes()
        .zip(current.bytes())
        .take(usize::from(u8::MAX))
        .take_while(|(a, b)| a == b)
        .count();
    while !current.is_char_boundary(n) {
        n -= 1;
    }
    n as u8
}

fn visit_lists(
    published: &mut [Definition],
    mut visit: impl FnMut(&mut DefinitionIds) -> Result<(), Error>,
) -> Result<(), Error> {
    for definition in published {
        match definition {
            Definition::Interface(interface) => visit(&mut interface.events)?,
            Definition::Implementation(owner) => {
                if let EntrypointV1::Instructions(ids) = &mut owner.entrypoint {
                    visit(ids)?;
                }
                for list in [
                    &mut owner.reads,
                    &mut owner.writes,
                    &mut owner.scans,
                    &mut owner.events,
                    &mut owner.permissions,
                    &mut owner.parameters,
                    &mut owner.invokes,
                ] {
                    visit(list)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn intern<T: Ord + Clone>(
    indices: &mut BTreeMap<T, u16>,
    table: &mut Vec<T>,
    item: T,
) -> Result<u16, Error> {
    if let Some(index) = indices.get(&item) {
        return Ok(*index);
    }
    let index = u16::try_from(table.len()).map_err(|_| Error::TooLarge)?;
    indices.insert(item.clone(), index);
    table.push(item);
    Ok(index)
}

fn charge(remaining: &mut usize, count: usize) -> Result<(), Error> {
    *remaining = remaining.checked_sub(count).ok_or(Error::TooLarge)?;
    Ok(())
}

impl IndexedCertificate {
    fn pack(mut skeleton: Certificate) -> Result<Self, Error> {
        let change = &mut skeleton.plan.change_set;
        let (mut ids, mut lists, mut slots, mut bindings) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let (mut by_id, mut by_list) = (BTreeMap::new(), BTreeMap::new());
        let mut remaining = MAX_REFERENCES;
        visit_lists(&mut change.publish, |items| {
            if items.len() > MAX_DEFINITION_REFERENCES {
                return Err(Error::TooLarge);
            }
            charge(&mut remaining, items.len())?;
            let indexed = items
                .iter()
                .map(|id| intern(&mut by_id, &mut ids, *id))
                .collect::<Result<Vec<_>, _>>()?;
            slots.push(intern(&mut by_list, &mut lists, indexed)?);
            *items = DefinitionIds::default();
            Ok(())
        })?;
        let mut previous = String::new();
        for (position, step) in std::mem::take(&mut change.transitions)
            .into_iter()
            .enumerate()
        {
            if let Step::Bind(binding) = step {
                let prefix = common_prefix(&previous, &binding.wire_id);
                previous = binding.wire_id;
                bindings.push(IndexedBinding {
                    position: u32::try_from(position).map_err(|_| Error::TooLarge)?,
                    prefix,
                    suffix: previous[usize::from(prefix)..].to_owned(),
                    interface: intern(&mut by_id, &mut ids, binding.interface)?,
                    implementation: intern(&mut by_id, &mut ids, binding.implementation)?,
                });
            } else {
                change.transitions.push(step);
            }
        }
        Ok(Self {
            skeleton,
            ids,
            lists,
            slots,
            bindings,
        })
    }

    fn encode_frame(&self) -> Result<Vec<u8>, Error> {
        let bytes = codec(|| norito::encode_canonical_with_layout(self, WireLayout::Dense))?;
        if bytes.len() > PACKED_LIMIT {
            return Err(Error::TooLarge);
        }
        Ok(bytes)
    }

    fn expand(self) -> Result<Certificate, Error> {
        let Self {
            mut skeleton,
            ids,
            lists,
            slots,
            bindings,
        } = self;
        if ids.len() > TABLE_LIMIT || lists.len() > TABLE_LIMIT {
            return Err(Error::TooLarge);
        }
        let resolve = |index: u16| {
            ids.get(usize::from(index))
                .copied()
                .ok_or(Error::Shape("unknown compact definition index"))
        };
        let mut unique_budget = MAX_REFERENCES;
        let available = lists
            .into_iter()
            .map(|list| {
                if list.len() > MAX_DEFINITION_REFERENCES {
                    return Err(Error::TooLarge);
                }
                charge(&mut unique_budget, list.len())?;
                list.into_iter()
                    .map(resolve)
                    .collect::<Result<DefinitionIds, _>>()
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let change = &mut skeleton.plan.change_set;
        let mut slots = slots.into_iter();
        let mut remaining = MAX_REFERENCES;
        visit_lists(&mut change.publish, |list| {
            if !list.is_empty() {
                return Err(Error::Shape("nonempty compact list slot"));
            }
            let value = slots
                .next()
                .and_then(|i| available.get(usize::from(i)))
                .ok_or(Error::Shape("invalid compact list reference"))?;
            charge(&mut remaining, value.len())?;
            list.clone_from(value);
            Ok(())
        })?;
        if slots.next().is_some() {
            return Err(Error::Shape("trailing compact list reference"));
        }

        // Merge by original position in a single pass. Never insert at a
        // caller-supplied offset or allocate according to that offset.
        let other = std::mem::take(&mut change.transitions);
        if other.iter().any(|item| matches!(item, Step::Bind(_))) {
            return Err(Error::Shape("unindexed compact binding"));
        }
        let mut wire = String::new();
        let mut name_budget = LIMIT;
        let mut other = other.into_iter();
        for binding in bindings {
            let prefix = usize::from(binding.prefix);
            if !wire.is_char_boundary(prefix) {
                return Err(Error::Shape("invalid compact wire prefix"));
            }
            charge(&mut name_budget, prefix)?;
            charge(&mut name_budget, binding.suffix.len())?;
            wire.truncate(prefix);
            wire.push_str(&binding.suffix);
            let pos = binding.position as usize;
            let gap = pos
                .checked_sub(change.transitions.len())
                .filter(|&n| n <= other.len())
                .ok_or(Error::Shape("invalid binding order"))?;
            change.transitions.extend(other.by_ref().take(gap));
            change.transitions.push(Step::Bind(BindingV1 {
                wire_id: wire.clone(),
                interface: resolve(binding.interface)?,
                implementation: resolve(binding.implementation)?,
            }));
        }
        change.transitions.extend(other);
        check_size(&skeleton)?;
        Ok(skeleton)
    }
}

impl Compact {
    /// Encode a complete signed V1 certificate with first-use dictionaries.
    ///
    /// # Errors
    /// Refuses invalid signatures, an oversized expansion or an unrepresentable table.
    pub fn from_certificate(certificate: Certificate) -> Result<Self, Error> {
        certificate.verify()?;
        Ok(Self {
            payload: IndexedCertificate::pack(certificate)?.encode_frame()?,
        })
    }

    /// Recover the original certificate without authenticating it. Admission must
    /// call the ordinary V1 certificate and deployment checks on the result.
    ///
    /// # Errors
    /// Rejects wrong layouts, noncanonical indexes, unused entries and excessive work.
    pub fn unpack_unverified(&self) -> Result<Certificate, Error> {
        if self.payload.len() > PACKED_LIMIT {
            return Err(Error::TooLarge);
        }
        let packed: IndexedCertificate =
            codec(|| norito::decode_canonical_with_layout(&self.payload, WireLayout::Dense))?;
        let cert = packed.expand()?;
        // This also rules out aliases, unused entries and reordered dictionaries.
        if IndexedCertificate::pack(cert.clone())?.encode_frame()? != self.payload {
            return Err(Error::Shape("noncanonical compact Parliament certificate"));
        }
        Ok(cert)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::isi::{
        InstructionBox, taira_parliament_bootstrap::ScheduleTairaParliamentBootstrapV1,
    };

    fn public_certificate() -> Certificate {
        let frame = include_bytes!("taira-2536-block-2282.nrt");
        let instruction: InstructionBox = norito::decode_canonical(frame).unwrap();
        instruction
            .as_any()
            .downcast_ref::<ScheduleTairaParliamentBootstrapV1>()
            .unwrap()
            .certificate
            .clone()
    }

    #[test]
    fn compact_public_history_preserves_every_signed_byte() {
        let original = public_certificate();
        let packed = Compact::from_certificate(original.clone()).unwrap();
        let boxed = InstructionBox::from(packed.clone());
        let json = norito::json::to_vec(&vec![boxed]).unwrap();
        let decoded: Vec<InstructionBox> = norito::json::from_slice(&json).unwrap();
        let again = decoded[0].as_any().downcast_ref::<Compact>().unwrap();
        assert_eq!(again, &packed);
        let restored = again.unpack_unverified().unwrap();
        assert_eq!(restored.to_bytes().unwrap(), original.to_bytes().unwrap());
        assert_eq!(
            restored.plan.signing_bytes().unwrap(),
            original.plan.signing_bytes().unwrap()
        );
        assert_eq!(restored.plan.id().unwrap(), original.plan.id().unwrap());
        assert_eq!(Compact::from_certificate(restored).unwrap(), packed);
        assert!(packed.payload.len() * 2 < original.to_bytes().unwrap().len());
    }

    #[test]
    fn compact_refuses_noncanonical_or_unbounded_references() {
        let reject = |edit: fn(&mut IndexedCertificate)| {
            let mut packed = IndexedCertificate::pack(public_certificate()).unwrap();
            edit(&mut packed);
            let input = Compact {
                payload: packed.encode_frame().unwrap(),
            };
            assert!(input.unpack_unverified().is_err());
        };
        reject(|p| p.ids.push(p.ids[0]));
        reject(|p| p.slots.push(0));
        reject(|p| p.slots.clear());
        reject(|p| p.slots[0] = u16::MAX);
        reject(|p| p.bindings[0].position = u32::MAX);
        reject(|p| p.bindings[0].prefix = 1);
        reject(|p| p.bindings[0].interface = u16::MAX);
        reject(|p| p.bindings.swap(0, 1));
        reject(|p| p.lists.push(Vec::new()));
        reject(|p| p.lists[0] = vec![0; MAX_DEFINITION_REFERENCES + 1]);
        reject(|p| {
            p.lists[0] = vec![0; MAX_DEFINITION_REFERENCES];
            p.slots.fill(0);
        });
        let mut remaining = MAX_REFERENCES;
        charge(&mut remaining, MAX_REFERENCES).unwrap();
        assert!(charge(&mut remaining, 1).is_err());
        let mut input = Compact::from_certificate(public_certificate()).unwrap();
        input.payload.push(0);
        assert!(input.unpack_unverified().is_err());
        input.payload = vec![0; PACKED_LIMIT + 1];
        assert!(matches!(input.unpack_unverified(), Err(Error::TooLarge)));
    }

    #[test]
    fn prefixes_stop_on_complete_characters_and_obey_the_bound() {
        assert_eq!(common_prefix("a.é", "a.ê"), 2);
        assert_eq!(common_prefix("同じ.1", "同じ.2"), 7);
        assert_eq!(common_prefix(&"x".repeat(300), &"x".repeat(300)), 255);
        assert_eq!(common_prefix("", "some"), 0);
    }

    #[test]
    fn compact_cannot_change_the_signed_context() {
        let original = public_certificate();
        let mut altered = original.clone();
        altered.signatures.swap(0, 1);
        assert!(Compact::from_certificate(altered).is_err());
        let mut packed = IndexedCertificate::pack(original).unwrap();
        packed.skeleton.plan.operation_id[0] ^= 1;
        let forged = Compact {
            payload: packed.encode_frame().unwrap(),
        };
        assert!(forged.unpack_unverified().unwrap().verify().is_err());
    }
}
