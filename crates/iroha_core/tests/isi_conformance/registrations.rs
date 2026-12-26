//! Native instructions, scoped tokens and successor observations for registry lifecycle vectors.
use super::*;
use iroha_data_model::{
    account::{OpaqueAccountId, rekey::AccountAlias},
    asset::AssetDefinitionAlias,
    nexus::UniversalAccountId,
};
use iroha_executor_data_model::permission::{
    account::{
        AccountAliasPermissionScope, CanDelegateAccountAliasResolution, CanManageAccountAlias,
        CanResolveAccountAlias, CanUnregisterAccount,
    },
    asset_definition::CanUnregisterAssetDefinition,
    domain::CanUnregisterDomain,
    nft::CanUnregisterNft,
};
use iroha_model_base::topology::DataSpaceId;

fn nft_in(d: u64, n: u64) -> NftId {
    NftId::new(model_domain(d), format!("n{n}").parse().expect("NFT name"))
}

/// The model encodes the domain permission as two length-prefixed sequences of Unicode scalars.
fn domain_scope(scope: &[u64]) -> DomainId {
    fn segment(input: &[u64]) -> (String, &[u64]) {
        let (n, rest) = input.split_first().expect("domain scope segment");
        let (chars, suffix) = rest.split_at(usize::try_from(*n).unwrap());
        (
            chars
                .iter()
                .map(|&c| char::from_u32(u32::try_from(c).unwrap()).unwrap())
                .collect(),
            suffix,
        )
    }
    let (name, tail) = segment(scope);
    let (space, tail) = segment(tail);
    assert!(tail.is_empty());
    DomainId::try_new(&name, &space).expect("model domain permission")
}

pub(super) fn permission(name: &str, scope: &[u64]) -> Option<Permission> {
    Some(match (name, scope) {
        ("CanDelegateAccountAliasResolution", [0, space]) => CanDelegateAccountAliasResolution {
            scope: AccountAliasPermissionScope::Dataspace(DataSpaceId::new(*space)),
        }
        .into(),
        ("CanManageAccountAlias", [0, space]) => CanManageAccountAlias {
            scope: AccountAliasPermissionScope::Dataspace(DataSpaceId::new(*space)),
        }
        .into(),
        ("CanResolveAccountAlias", [0, space]) => CanResolveAccountAlias {
            scope: AccountAliasPermissionScope::Dataspace(DataSpaceId::new(*space)),
        }
        .into(),
        ("CanManageAssetDefinitionAlias", [1, scope @ ..]) => {
            use iroha_executor_data_model::permission::asset_definition::{
                AssetDefinitionAliasPermissionScope, CanManageAssetDefinitionAlias,
            };
            CanManageAssetDefinitionAlias {
                scope: AssetDefinitionAliasPermissionScope::Domain(domain_scope(scope)),
            }
            .into()
        }
        ("CanUnregisterDomain", s) => CanUnregisterDomain {
            domain: domain_scope(s),
        }
        .into(),
        ("CanUnregisterAccount", [a]) => CanUnregisterAccount {
            account: account(*a),
        }
        .into(),
        ("CanUnregisterAssetDefinition", [d]) => CanUnregisterAssetDefinition {
            asset_definition: definition(*d),
        }
        .into(),
        ("CanUnregisterNft", [d, n]) => CanUnregisterNft {
            nft: nft_in(*d, *n),
        }
        .into(),
        _ => return None,
    })
}

fn pair(v: &Value) -> (&str, &str) {
    let [key, value] = v.as_array().expect("metadata pair").as_slice() else {
        panic!("expected metadata key and value")
    };
    (
        key.as_str().expect("metadata key"),
        value.as_str().expect("serialized metadata value"),
    )
}

fn metadata<'a>(pairs: impl IntoIterator<Item = &'a Value>) -> Metadata {
    let mut row = Metadata::default();
    for p in pairs {
        let (k, v) = pair(p);
        row.insert(
            k.parse::<Name>().expect("metadata key"),
            v.parse::<Json>().expect("JSON value"),
        );
    }
    row
}

fn uaid(n: u64) -> UniversalAccountId {
    UniversalAccountId::from_hash(Hash::new(n.to_be_bytes()))
}

fn opaque(n: u64) -> OpaqueAccountId {
    OpaqueAccountId::from_hash(Hash::new(n.to_be_bytes()))
}

pub(super) fn instruction(kind: &str, args: &Value) -> Option<InstructionBox> {
    Some(match kind {
        "register_domain" => {
            Register::domain(Domain::new(model_domain(number(args, "domain")))).into()
        }
        "unregister_domain" => Unregister::domain(model_domain(number(args, "domain"))).into(),
        "register_nft" => {
            let content = field(args, "field");
            let fields = metadata((!content.is_null()).then_some(content));
            Register::nft(Nft::new(
                nft_in(number(args, "domain"), number(args, "nft")),
                fields,
            ))
            .into()
        }
        "unregister_nft" => {
            Unregister::nft(nft_in(number(args, "domain"), number(args, "nft"))).into()
        }
        "register_definition" => {
            let alias = field(args, "alias").as_str().map(|s| {
                AssetDefinitionAlias::from_components(s, Some("conformance"), "universal")
                    .expect("asset alias")
            });
            let def = AssetDefinition::new(
                definition(number(args, "id")),
                text(args, "name"),
                NumericSpec::fractional(2),
                AssetBalancePolicy::Global,
                field(args, "domainId").as_u64().map(model_domain),
            )
            .with_description(field(args, "description").as_str().map(str::to_string))
            .with_alias(alias);
            Register::asset_definition(def).into()
        }
        "unregister_definition" => {
            Unregister::asset_definition(definition(number(args, "definition"))).into()
        }
        "register_account" => {
            let label = field(args, "label").as_str().map(|s| {
                AccountAlias::domainless(s.parse().expect("account label"), DataSpaceId::UNIVERSAL)
            });
            let a = Account::new(account(number(args, "account")))
                .with_metadata(metadata(items(args, "metadata")))
                .with_label(label)
                .with_uaid(field(args, "uaid").as_u64().map(uaid))
                .with_opaque_ids(numbers(args, "opaqueIds").into_iter().map(opaque).collect());
            Register::account(a).into()
        }
        "unregister_account" => Unregister::account(account(number(args, "account"))).into(),
        _ => return None,
    })
}

pub(super) fn in_genesis(call: &Value) -> bool {
    call.as_object()
        .and_then(|o| o.get("register_domain"))
        .is_some_and(|a| {
            field(a, "genesis")
                .as_bool()
                .expect("model genesis context")
        })
}

/// The signed genesis protocol initializes the genesis signer's universal alias capabilities.
pub(super) fn genesis_supplies(case: &Value, grant: &Value) -> bool {
    in_genesis(field(case, "call"))
        && number(grant, "account") == number(case, "authority")
        && matches!(
            text(grant, "permission"),
            "CanDelegateAccountAliasResolution"
                | "CanManageAccountAlias"
                | "CanResolveAccountAlias"
        )
        && numbers(grant, "scope") == [0, 0]
}

/// Establish the control genesis's complete visible permission rows before comparing successors.
pub(super) fn check_control_grants(stx: &StateTransaction<'_, '_>, case: &Value) {
    let mut expected: Vec<_> = items(field(case, "setup"), "grants")
        .iter()
        .map(|g| format!("{}:{:?}", number(g, "account"), super::permission(g)))
        .collect();
    expected.sort();
    let accounts = numbers(field(case, "observed"), "accounts");
    assert_eq!(
        held(stx, &accounts),
        expected,
        "signed control genesis direct grants"
    );
}

/// Sign both the paired control and experimental genesis with the vector's authority.
pub(super) fn configure_genesis(config: &mut TestChainConfig, case: &Value, apply_call: bool) {
    let call = field(case, "call");
    if in_genesis(call) {
        let signer = number(case, "authority");
        config.genesis_key = KeyPair::from_seed(
            vec![0xc0, u8::try_from(signer).unwrap()],
            Algorithm::Ed25519,
        );
        account(signer)
            .bind_signer_key(config.genesis_key.public_key())
            .expect("the vector's authority is the genesis key's account");
        if apply_call {
            config.genesis_instructions.push(super::instruction(call));
        }
    }
}

fn owner_id(accounts: &[u64], owner: &AccountId) -> String {
    accounts
        .iter()
        .find(|&&n| account(n) == *owner)
        .map_or_else(|| owner.to_string(), ToString::to_string)
}

fn entities(stx: &StateTransaction<'_, '_>, call: &Value, accounts: &[u64]) -> Vec<String> {
    let Some((kind, args)) = call.as_object().and_then(|o| o.iter().next()) else {
        return Vec::new();
    };
    match kind.as_str() {
        "register_nft" | "unregister_nft" => {
            let d = number(args, "domain");
            let n = number(args, "nft");
            let id = nft_in(d, n);
            let mut rows: Vec<_> = accounts
                .iter()
                .filter(|&&a| {
                    stx.world
                        .nfts_by_owner()
                        .get(&(account(a), id.clone()))
                        .is_some()
                })
                .map(|a| format!("nft {n} owner-index={a}"))
                .collect();
            if stx
                .world
                .nfts_by_domain()
                .get(&(model_domain(d), id))
                .is_some()
            {
                rows.push(format!("nft {n} domain-index={d}"));
            }
            rows
        }
        "register_definition" | "unregister_definition" => {
            let d = number(
                args,
                if kind == "register_definition" {
                    "id"
                } else {
                    "definition"
                },
            );
            let id = definition(d);
            let mut rows: Vec<_> = stx
                .world
                .asset_definition(&id)
                .ok()
                .map(|r| {
                    format!(
                        "definition {d} owner={} name={} description={} scale={} domain={}",
                        owner_id(accounts, r.owned_by()),
                        r.name(),
                        r.description().as_deref().unwrap_or("-"),
                        r.spec().scale().unwrap_or(0),
                        r.owning_domain()
                            .as_ref()
                            .map_or("-", |domain| domain.name().as_ref())
                    )
                })
                .into_iter()
                .collect();
            if let Some(b) = stx.world.asset_definition_alias_bindings().get(&id) {
                rows.push(format!(
                    "alias {d} name={} domain={} space={} bound={}",
                    b.alias.name_segment(),
                    b.alias.domain_segment().unwrap_or("-"),
                    b.alias.dataspace_segment(),
                    b.bound_at_ms
                ));
            }
            if kind == "register_definition"
                && let Some(alias) = field(args, "alias").as_str()
            {
                let alias =
                    AssetDefinitionAlias::from_components(alias, Some("conformance"), "universal")
                        .expect("model definition alias");
                if let Some(target) = stx.world.asset_definition_aliases().get(&alias) {
                    let target = if *target == id {
                        d.to_string()
                    } else {
                        target.to_string()
                    };
                    rows.push(format!("alias target={target}"));
                }
            }
            rows
        }
        "register_domain" => {
            let d = number(args, "domain");
            iroha_core::sns::active_domain_owner(
                &stx.world,
                &model_domain(d),
                stx.block_unix_timestamp_ms(),
            )
            .expect("SNS domain lease")
            .map(|a| format!("lease {d} owner={}", owner_id(accounts, &a)))
            .into_iter()
            .collect()
        }
        "register_account" => {
            let id = number(args, "account");
            let account_id = account(id);
            let Some(a) = stx.world.account(&account_id).ok() else {
                return Vec::new();
            };
            let requested = field(args, "uaid").as_u64();
            let actual = a.uaid().map_or_else(
                || "-".into(),
                |u| {
                    if let Some(n) = requested.filter(|&n| uaid(n) == *u) {
                        n.to_string()
                    } else {
                        u.to_string()
                    }
                },
            );
            let candidates = numbers(args, "opaqueIds");
            let opaque_ids = a
                .opaque_ids()
                .iter()
                .map(|v| {
                    candidates
                        .iter()
                        .find(|&&n| opaque(n) == *v)
                        .map_or_else(|| v.to_string(), ToString::to_string)
                })
                .collect::<Vec<_>>()
                .join(",");
            let mut rows = vec![format!("account {id} uaid={actual} opaque={opaque_ids}")];
            if let Some(n) = requested {
                if let Some(owner) = stx.world.uaid_accounts().get(&uaid(n)) {
                    rows.push(format!("uaid {n} owner={}", owner_id(accounts, owner)));
                }
                for k in candidates {
                    if let Some(u) = stx.world.opaque_uaids().get(&opaque(k)) {
                        let value = if *u == uaid(n) {
                            n.to_string()
                        } else {
                            u.to_string()
                        };
                        rows.push(format!("opaque {k} uaid={value}"));
                    }
                }
            }
            rows
        }
        _ => Vec::new(),
    }
}

pub(super) fn observe(stx: &StateTransaction<'_, '_>, observed: &Value) -> String {
    let accounts = numbers(observed, "accounts");
    let domains: Vec<_> = numbers(observed, "domains")
        .into_iter()
        .filter_map(|n| {
            stx.world
                .domain(&model_domain(n))
                .ok()
                .map(|d| format!("{n}:{}", owner_id(&accounts, d.owned_by())))
        })
        .collect();
    let owners: Vec<_> = numbers(observed, "definitions")
        .into_iter()
        .filter_map(|n| {
            stx.world
                .asset_definition(&definition(n))
                .ok()
                .map(|d| format!("{n}:{}", owner_id(&accounts, d.owned_by())))
        })
        .collect();
    let entities = entities(stx, field(observed, "registry_call"), &accounts);
    format!("domains {domains:?} definition owners {owners:?} entities {entities:?}")
}

pub(super) fn expected(ok: &Value) -> String {
    let strings = |name| {
        items(ok, name)
            .iter()
            .map(|v| v.as_str().expect("registry observation"))
            .collect::<Vec<_>>()
    };
    format!(
        "domains {:?} definition owners {:?} entities {:?}",
        strings("domains"),
        strings("definition_owners"),
        strings("registry_entities")
    )
}
