//! Standalone host for the unmodified numeric movement authority and route selectors.
//! The Python runner inserts each source item or contiguous statement range at its marker.
//! Rows supply read outcomes, including the two world snapshots, through the same call sites.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{self, BufRead};

type AccountId = u64;
type AssetDefinitionId = u64;
const DEFINITION: AssetDefinitionId = 7;
type Input = [u64; 22];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DataSpaceId(u64);
impl DataSpaceId {
    const UNIVERSAL: Self = Self(0);

    fn as_u64(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AssetBalanceScope {
    Global,
    Dataspace(DataSpaceId),
}

impl AssetBalanceScope {
    fn decode(n: u64) -> Self {
        match n {
            0 => Self::Global,
            _ => Self::Dataspace(DataSpaceId(n - 1)),
        }
    }

    fn code(self) -> u64 {
        match self {
            Self::Global => 0,
            Self::Dataspace(d) => d.as_u64() + 1,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AssetId(AssetDefinitionId, AccountId, AssetBalanceScope);
impl AssetId {
    fn with_scope(
        definition: AssetDefinitionId,
        account: AccountId,
        scope: AssetBalanceScope,
    ) -> Self {
        Self(definition, account, scope)
    }

    fn definition(&self) -> &AssetDefinitionId {
        &self.0
    }

    fn account(&self) -> &AccountId {
        &self.1
    }

    fn scope(&self) -> &AssetBalanceScope {
        &self.2
    }
}

impl std::fmt::Display for AssetId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

enum AssetBalancePolicy {
    Global,
    DataspaceRestricted,
}

#[derive(Clone, Copy)]
struct Definition(u64);
impl Definition {
    fn balance_scope_policy(self) -> AssetBalancePolicy {
        match self.0 {
            1 => AssetBalancePolicy::Global,
            2 | 3 => AssetBalancePolicy::DataspaceRestricted,
            _ => unreachable!(),
        }
    }
}

#[derive(Debug)]
enum Error {
    InvariantViolation(String),
    Refused,
}
use Error as InstructionExecutionError;

#[derive(PartialEq, Eq)]
enum Permission {
    Holding(AssetId),
    Definition(AssetDefinitionId),
}

mod iroha_executor_data_model {
    pub mod permission {
        pub mod asset {
            use crate::{AssetDefinitionId, AssetId, Permission};

            pub struct CanTransferAsset {
                pub asset: AssetId,
            }
            pub struct CanTransferAssetWithDefinition {
                pub asset_definition: AssetDefinitionId,
            }
            impl From<CanTransferAsset> for Permission {
                fn from(token: CanTransferAsset) -> Self {
                    Self::Holding(token.asset)
                }
            }
            impl From<CanTransferAssetWithDefinition> for Permission {
                fn from(token: CanTransferAssetWithDefinition) -> Self {
                    Self::Definition(token.asset_definition)
                }
            }
        }
    }
}

struct Role(Vec<Permission>);
impl Role {
    fn permissions(&self) -> std::slice::Iter<'_, Permission> {
        self.0.iter()
    }
}

struct World {
    definition: Definition,
    current_dataspace_id: Option<DataSpaceId>,
    subject: AccountId,
    custody: bool,
    direct: Vec<Permission>,
    roles: BTreeMap<u64, Role>,
}

mod state {
    use super::*;

    pub(super) fn stored_asset_definition(
        world: &World,
        id: &AssetDefinitionId,
    ) -> Result<Definition, Error> {
        (world.definition.0 != 0 && *id == DEFINITION)
            .then_some(world.definition)
            .ok_or(Error::Refused)
    }
}
use state::stored_asset_definition;

impl World {
    fn snapshot(row: &Input, post: bool) -> Self {
        let stage = usize::from(post);
        let grant = row[18 + stage];
        let ambient = row[6 + 6 * stage];
        let mut world = Self {
            definition: Definition(row[5 + 6 * stage]),
            current_dataspace_id: ambient.checked_sub(1).map(DataSpaceId),
            subject: if row[0] == 3 { row[2] } else { row[1] },
            custody: row[20 + stage] != 0,
            direct: vec![],
            roles: BTreeMap::new(),
        };
        if grant != 0 {
            let permission = match grant {
                1 | 2 => Permission::Definition(DEFINITION),
                n => Permission::Holding(AssetId(
                    DEFINITION,
                    row[3],
                    AssetBalanceScope::decode((n - 3) / 2),
                )),
            };
            if grant % 2 == 1 {
                world.direct.push(permission);
            } else {
                world.roles.insert(1, Role(vec![permission]));
            }
        }
        world
    }

    fn account_permissions_iter(&self, actor: &AccountId) -> Result<&[Permission], Error> {
        (*actor == self.subject)
            .then_some(&self.direct[..])
            .ok_or(Error::Refused)
    }

    fn account_roles_iter(&self, actor: &AccountId) -> impl Iterator<Item = &u64> {
        let present = *actor == self.subject;
        self.roles.keys().filter(move |_| present)
    }

    fn confined_asset_home(&self, definition: Definition) -> Result<Option<DataSpaceId>, Error> {
        Ok((definition.0 == 3).then_some(DataSpaceId(1)))
    }

    // @extract confined
    // @extract scope
    // @extract hinted
    // @extract current
}

struct StateTransaction<'a, 'b> {
    row: &'a Input,
    calls: &'b RefCell<Vec<[u64; 3]>>,
    world: World,
    post: bool,
}

mod executor {
    use super::*;

    pub(super) fn is_initial_genesis_context(tx: &StateTransaction<'_, '_>) -> bool {
        tx.row[17] != 0
    }
}

mod smartcontracts {
    pub mod isi {
        use super::super::*;

        #[derive(Clone, Copy, PartialEq, Eq)]
        // @extract mode
        // @extract debit
        // @extract policy
        struct NumericAssetMovementAuthorization {
            debit: NumericMovementDebitAuthorization,
        }

        impl NumericAssetMovementAuthorization {
            // @extract authorize
        }

        fn ensure_not_private_fee_custody(
            world: &World,
            _source: &AssetId,
            credit: bool,
        ) -> Result<(), Error> {
            assert!(!credit);
            if world.custody {
                Err(Error::Refused)
            } else {
                Ok(())
            }
        }

        // Keep the visibility and signature of the original checker. Its callers
        // bind the recording wrapper, which delegates every invocation to it.
        mod original {
            use super::*;
            // @extract check
        }

        fn ensure_user_numeric_asset_source_authority(
            tx: &StateTransaction<'_, '_>,
            actor: &AccountId,
            source: &AssetId,
        ) -> Result<(), Error> {
            assert_eq!(
                (*source.account(), *source.definition()),
                (tx.row[3], DEFINITION)
            );
            tx.calls
                .borrow_mut()
                .push([*actor, source.scope().code(), tx.post as u64]);
            original::ensure_user_numeric_asset_source_authority(tx, actor, source)
        }

        fn ensure_global_asset_write_on_authoritative_route(
            tx: &StateTransaction<'_, '_>,
            _definition: &AssetDefinitionId,
            _operation: &str,
        ) -> Result<(), Error> {
            let pass = tx.row[if tx.post { 14 } else { 9 }];
            (pass != 0).then_some(()).ok_or(Error::Refused)
        }

        fn transfer_source_dataspace_hint(
            tx: &StateTransaction<'_, '_>,
            _source: &AssetId,
        ) -> Result<Option<DataSpaceId>, Error> {
            match tx.row[if tx.post { 13 } else { 7 }] {
                0 => Err(Error::Refused),
                1 => Ok(None),
                n => Ok(Some(DataSpaceId(n - 2))),
            }
        }

        fn transfer_destination_dataspace_for_source(
            _tx: &StateTransaction<'_, '_>,
            source: AssetBalanceScope,
            _destination: &AssetId,
        ) -> Result<Option<DataSpaceId>, Error> {
            Ok(match source {
                AssetBalanceScope::Global => None,
                AssetBalanceScope::Dataspace(d) => Some(d),
            })
        }

        fn validate_committed_public_balance_scope(
            tx: &StateTransaction<'_, '_>,
            _definition: &AssetDefinitionId,
            _scope: AssetBalanceScope,
            _operation: &str,
        ) -> Result<(), Error> {
            (tx.row[16] != 0).then_some(()).ok_or(Error::Refused)
        }

        // @extract resolve

        // Destination, numeric and custody policy checks beyond source selection
        // are projected to success here. The full source and destination scope
        // resolver runs under the supplied second world.
        fn ensure_numeric_asset_transfer_policies_with_scope(
            tx: &mut StateTransaction<'_, '_>,
            source: &AssetId,
            destination: &AssetId,
            _amount: &u64,
            _source_policy: (),
            mode: NumericAssetTransferScopePolicy,
            retained: Option<AssetId>,
        ) -> Result<(AssetId, AssetId), Error> {
            resolve_numeric_asset_transfer_scope(tx, source, destination, mode, retained)
        }

        pub(crate) fn leg(
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<AssetId, Error> {
            let row = state_transaction.row;
            let authority = &row[2];
            let requested = AssetBalanceScope::decode(row[4]);
            let event_source_id = AssetId(DEFINITION, row[3], requested);
            let scope_policy = if row[15] == 0 {
                NumericAssetTransferScopePolicy::Ambient
            } else {
                NumericAssetTransferScopePolicy::ExplicitBilateral
            };
            let event_destination_id = AssetId(
                DEFINITION,
                91,
                if row[15] == 0 {
                    AssetBalanceScope::Global
                } else {
                    requested
                },
            );
            let amount = 1;
            let source_policy = ();
            let authorization = NumericAssetMovementAuthorization {
                debit: match row[0] {
                    0 => NumericMovementDebitAuthorization::ExactUser(row[1]),
                    1 => NumericMovementDebitAuthorization::InitialGenesisBootstrap(row[1]),
                    _ => NumericMovementDebitAuthorization::Protocol,
                },
            };
            let authority_policy = match row[0] {
                0..=2 => authorization.authority_policy(state_transaction, &event_source_id)?,
                3 => NumericAssetTransferAuthorityPolicy::UserSource,
                4 => NumericAssetTransferAuthorityPolicy::ProtocolAuthorized,
                _ => unreachable!(),
            };
            if row[8] == 0 {
                return Err(Error::Refused);
            }

            // @extract selection

            // This input summarizes source controls and destination admission.
            let created = match row[10] {
                0 => return Err(Error::Refused),
                1 => false,
                2 => true,
                _ => unreachable!(),
            };
            state_transaction.post = true;
            state_transaction.world = World::snapshot(row, true);

            // @extract final

            assert_eq!(*destination_id.definition(), DEFINITION);
            assert_eq!(
                (*source_id.account(), *source_id.definition()),
                (row[3], DEFINITION)
            );
            Ok(source_id)
        }
    }
}

fn main() {
    for line in io::stdin().lock().lines() {
        let row: Input = line
            .expect("read selector row")
            .split_whitespace()
            .map(|n| n.parse().expect("natural field"))
            .collect::<Vec<_>>()
            .try_into()
            .expect("22 selector fields");
        let calls = RefCell::new(vec![]);
        let mut tx = StateTransaction {
            row: &row,
            calls: &calls,
            world: World::snapshot(&row, false),
            post: false,
        };
        let result = match smartcontracts::isi::leg(&mut tx) {
            Ok(id) => 1 + id.scope().code(),
            Err(Error::Refused) => 0,
            Err(Error::InvariantViolation(reason)) => {
                assert!(!reason.is_empty());
                0
            }
        };
        let mut trace = calls.into_inner();
        assert!(trace.len() <= 3);
        trace.resize(3, [0; 3]);
        print!("{result}");
        for [actor, scope, post] in trace {
            print!(" {actor} {scope} {post}");
        }
        println!();
    }
}
