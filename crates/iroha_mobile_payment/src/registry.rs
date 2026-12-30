//! Bounded, type-checked, nonreused mobile handles; no registry lock spans work or disposal.

use super::{
    context::{Operation, Session},
    outcomes::{Call, Inbox, LinkedReturn, Outcome, Receipt},
    receiver::Receiver,
};
use iroha_payment::workflow::WorkflowBytes;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, OnceLock},
};

const MAX_PER_KIND: usize = 64;
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Session,
    Operation,
    Call,
    Outcome,
    Receipt,
    Inbox,
    Receiver,
    Bytes,
    LinkedReturn,
}
#[derive(Clone)]
pub(super) enum Owner {
    Session(Arc<Session>),
    Operation(Arc<Operation>),
    Call(Arc<Call>),
    Outcome(Arc<Outcome>),
    Receipt(Arc<Receipt>),
    Inbox(Arc<Inbox>),
    Receiver(Arc<Receiver>),
    Bytes(WorkflowBytes),
    LinkedReturn(Arc<LinkedReturn>),
}
impl Owner {
    fn kind(&self) -> Kind {
        match self {
            Self::Session(_) => Kind::Session,
            Self::Operation(_) => Kind::Operation,
            Self::Call(_) => Kind::Call,
            Self::Outcome(_) => Kind::Outcome,
            Self::Receipt(_) => Kind::Receipt,
            Self::Inbox(_) => Kind::Inbox,
            Self::Receiver(_) => Kind::Receiver,
            Self::Bytes(_) => Kind::Bytes,
            Self::LinkedReturn(_) => Kind::LinkedReturn,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RegistryError {
    Closed,
    WrongKind,
    Full,
    Poisoned,
}
#[derive(Default)]
struct Registry {
    next: u64,
    entries: BTreeMap<u64, Owner>,
}
fn registry() -> &'static Mutex<Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Registry::default()))
}
pub(super) fn insert(owner: Owner) -> Result<u64, RegistryError> {
    let mut registry = registry().lock().map_err(|_| RegistryError::Poisoned)?;
    if registry
        .entries
        .values()
        .filter(|value| value.kind() == owner.kind())
        .count()
        >= MAX_PER_KIND
    {
        return Err(RegistryError::Full);
    }
    let id = registry
        .next
        .checked_add(1)
        .filter(|id| i64::try_from(*id).is_ok())
        .ok_or(RegistryError::Full)?;
    registry.next = id;
    registry.entries.insert(id, owner);
    Ok(id)
}
pub(super) fn get(id: u64, kind: Kind) -> Result<Owner, RegistryError> {
    let registry = registry().lock().map_err(|_| RegistryError::Poisoned)?;
    let owner = registry.entries.get(&id).ok_or(RegistryError::Closed)?;
    if owner.kind() != kind {
        return Err(RegistryError::WrongKind);
    }
    Ok(owner.clone())
}
pub(super) fn close(id: u64, kind: Kind) -> Result<(), RegistryError> {
    let owner = {
        let mut registry = registry().lock().map_err(|_| RegistryError::Poisoned)?;
        let owner = registry.entries.get(&id).ok_or(RegistryError::Closed)?;
        if owner.kind() != kind {
            return Err(RegistryError::WrongKind);
        }
        registry
            .entries
            .remove(&id)
            .expect("checked original owner")
    };
    drop(owner);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_allocation::AllocationBudget;
    #[test]
    fn wrong_type_stale_and_closed_handles_do_not_rebind_owned_bytes() {
        let pool = AllocationBudget::new(4096);
        let bytes = WorkflowBytes::copy_from(&[1, 2, 3], 3, &pool).unwrap();
        let first = insert(Owner::Bytes(bytes.clone())).unwrap();
        assert!(matches!(
            get(first, Kind::Receipt),
            Err(RegistryError::WrongKind)
        ));
        assert_eq!(close(first, Kind::Receipt), Err(RegistryError::WrongKind));
        let Owner::Bytes(retained) = get(first, Kind::Bytes).unwrap() else {
            panic!("original type changed")
        };
        close(first, Kind::Bytes).unwrap();
        assert!(matches!(
            get(first, Kind::Bytes),
            Err(RegistryError::Closed)
        ));
        assert_eq!(retained.as_ref(), &[1, 2, 3]);
        let second = insert(Owner::Bytes(bytes)).unwrap();
        assert!(second > first);
        close(second, Kind::Bytes).unwrap();
    }
}
