//! Typed lowering of trigger filters, callback bindings and metadata.
//!
//! This owner validates named event matchers and constructs one canonical
//! trigger declaration before the enclosing program admits its entrypoint.

use super::*;

/// Validate the event before any matcher, even when both are malformed.
fn lower_data_events(
    trigger_name: &str,
    filter: &TriggerStructuredDataFilter,
) -> Result<DataEventFilter, SemanticError> {
    let event = match &filter.event {
        TriggerDataEventKind::Any => None,
        TriggerDataEventKind::Named(kind) => Some(kind.as_str()),
    };
    let unsupported = |kind: &str| {
        sem_err(
            "E_TRIGGER_FILTER_UNSUPPORTED_EVENT",
            format!(
                "trigger `{trigger_name}` does not support `{kind}` event kind for `{}` data filter",
                filter.family.source_name()
            ),
        )
    };
    Ok(match filter.family {
        TriggerDataFamily::Peer => {
            let events = match event {
                None => PeerEventSet::all(),
                Some("added") => PeerEventSet::Added,
                Some("removed") => PeerEventSet::Removed,
                Some(kind) => return Err(unsupported(kind)),
            };
            DataEventFilter::Peer(PeerEventFilter::new().for_events(events))
        }
        TriggerDataFamily::Domain => {
            let events = match event {
                None => DomainEventSet::all(),
                Some("created") => DomainEventSet::Created,
                Some("deleted") => DomainEventSet::Deleted,
                Some("asset_definition") => DomainEventSet::AssetDefinition,
                Some("asset") => DomainEventSet::Asset,
                Some("nft") => DomainEventSet::AnyNft,
                Some("account") => DomainEventSet::Account,
                Some("account_linked") => DomainEventSet::AccountLinked,
                Some("account_unlinked") => DomainEventSet::AccountUnlinked,
                Some("metadata_inserted") => DomainEventSet::MetadataInserted,
                Some("metadata_removed") => DomainEventSet::MetadataRemoved,
                Some("owner_changed") => DomainEventSet::OwnerChanged,
                Some("kaigi_roster_summary") => DomainEventSet::KaigiRosterSummary,
                Some("kaigi_relay_registered") => DomainEventSet::KaigiRelayRegistered,
                Some("kaigi_relay_manifest_updated") => DomainEventSet::KaigiRelayManifestUpdated,
                Some("kaigi_usage_summary") => DomainEventSet::KaigiUsageSummary,
                Some("kaigi_relay_health_updated") => DomainEventSet::KaigiRelayHealthUpdated,
                Some("streaming_ticket_ready") => DomainEventSet::StreamingTicketReady,
                Some("streaming_ticket_revoked") => DomainEventSet::StreamingTicketRevoked,
                Some(kind) => return Err(unsupported(kind)),
            };
            DataEventFilter::Domain(DomainEventFilter::new().for_events(events))
        }
        TriggerDataFamily::Account => {
            let events = match event {
                None => AccountEventSet::all(),
                Some("created") => AccountEventSet::Created,
                Some("deleted") => AccountEventSet::Deleted,
                Some("permission_added") => AccountEventSet::PermissionAdded,
                Some("permission_removed") => AccountEventSet::PermissionRemoved,
                Some("role_granted") => AccountEventSet::RoleGranted,
                Some("role_revoked") => AccountEventSet::RoleRevoked,
                Some("metadata_inserted") => AccountEventSet::MetadataInserted,
                Some("metadata_removed") => AccountEventSet::MetadataRemoved,
                Some("repo") => AccountEventSet::AnyRepo,
                Some(kind) => return Err(unsupported(kind)),
            };
            DataEventFilter::Account(AccountEventFilter::new().for_events(events))
        }
        TriggerDataFamily::Asset => {
            let events = match event {
                None => AssetEventSet::all(),
                Some("created") => AssetEventSet::Created,
                Some("deleted") => AssetEventSet::Deleted,
                Some("added") => AssetEventSet::Added,
                Some("removed") => AssetEventSet::Removed,
                Some("transferred") => AssetEventSet::Transferred,
                Some("metadata_inserted") => AssetEventSet::MetadataInserted,
                Some("metadata_removed") => AssetEventSet::MetadataRemoved,
                Some(kind) => return Err(unsupported(kind)),
            };
            DataEventFilter::Asset(AssetEventFilter::new().for_events(events))
        }
        TriggerDataFamily::AssetDefinition => {
            let events = match event {
                None => AssetDefinitionEventSet::all(),
                Some("created") => AssetDefinitionEventSet::Created,
                Some("deleted") => AssetDefinitionEventSet::Deleted,
                Some("metadata_inserted") => AssetDefinitionEventSet::MetadataInserted,
                Some("metadata_removed") => AssetDefinitionEventSet::MetadataRemoved,
                Some("mintability_changed") => AssetDefinitionEventSet::MintabilityChanged,
                Some("mintability_changed_detailed") => {
                    AssetDefinitionEventSet::MintabilityChangedDetailed
                }
                Some("total_quantity_changed") => AssetDefinitionEventSet::TotalQuantityChanged,
                Some("owner_changed") => AssetDefinitionEventSet::OwnerChanged,
                Some(kind) => return Err(unsupported(kind)),
            };
            DataEventFilter::AssetDefinition(AssetDefinitionEventFilter::new().for_events(events))
        }
        TriggerDataFamily::Nft => {
            let events = match event {
                None => NftEventSet::all(),
                Some("created") => NftEventSet::Created,
                Some("deleted") => NftEventSet::Deleted,
                Some("metadata_inserted") => NftEventSet::MetadataInserted,
                Some("metadata_removed") => NftEventSet::MetadataRemoved,
                Some("owner_changed") => NftEventSet::OwnerChanged,
                Some(kind) => return Err(unsupported(kind)),
            };
            DataEventFilter::Nft(NftEventFilter::new().for_events(events))
        }
        TriggerDataFamily::Rwa => {
            let events = match event {
                None => RwaEventSet::all(),
                Some("created") => RwaEventSet::Created,
                Some("metadata_inserted") => RwaEventSet::MetadataInserted,
                Some("metadata_removed") => RwaEventSet::MetadataRemoved,
                Some("owner_changed") => RwaEventSet::OwnerChanged,
                Some("split") => RwaEventSet::Split,
                Some("merged") => RwaEventSet::Merged,
                Some("redeemed") => RwaEventSet::Redeemed,
                Some("frozen") => RwaEventSet::Frozen,
                Some("unfrozen") => RwaEventSet::Unfrozen,
                Some("held") => RwaEventSet::Held,
                Some("released") => RwaEventSet::Released,
                Some("force_transferred") => RwaEventSet::ForceTransferred,
                Some("controls_changed") => RwaEventSet::ControlsChanged,
                Some(kind) => return Err(unsupported(kind)),
            };
            DataEventFilter::Rwa(RwaEventFilter::new().for_events(events))
        }
        TriggerDataFamily::Trigger => {
            let events = match event {
                None => TriggerEventSet::all(),
                Some("created") => TriggerEventSet::Created,
                Some("deleted") => TriggerEventSet::Deleted,
                Some("extended") => TriggerEventSet::Extended,
                Some("shortened") => TriggerEventSet::Shortened,
                Some("metadata_inserted") => TriggerEventSet::MetadataInserted,
                Some("metadata_removed") => TriggerEventSet::MetadataRemoved,
                Some(kind) => return Err(unsupported(kind)),
            };
            DataEventFilter::Trigger(TriggerEventFilter::new().for_events(events))
        }
        TriggerDataFamily::Role => {
            let events = match event {
                None => RoleEventSet::all(),
                Some("created") => RoleEventSet::Created,
                Some("deleted") => RoleEventSet::Deleted,
                Some("permission_added") => RoleEventSet::PermissionAdded,
                Some("permission_removed") => RoleEventSet::PermissionRemoved,
                Some(kind) => return Err(unsupported(kind)),
            };
            DataEventFilter::Role(RoleEventFilter::new().for_events(events))
        }
        TriggerDataFamily::Configuration => {
            let events = match event {
                None => ConfigurationEventSet::all(),
                Some("changed") => ConfigurationEventSet::Changed,
                Some(kind) => return Err(unsupported(kind)),
            };
            DataEventFilter::Configuration(ConfigurationEventFilter::new().for_events(events))
        }
        TriggerDataFamily::Executor => {
            let events = match event {
                None => ExecutorEventSet::all(),
                Some("upgraded") => ExecutorEventSet::Upgraded,
                Some(kind) => return Err(unsupported(kind)),
            };
            DataEventFilter::Executor(ExecutorEventFilter::new().for_events(events))
        }
    })
}

fn lower_structured_data_filter(
    trigger_name: &str,
    filter: &TriggerStructuredDataFilter,
) -> Result<DataEventFilter, SemanticError> {
    use DataEventFilter as Filter;

    let mut result = lower_data_events(trigger_name, filter)?;
    let family = filter.family.source_name();
    for (index, matcher) in filter.matchers.iter().enumerate() {
        let key = matcher.key.as_str();
        // At most four distinct keys are accepted. Check only earlier keys
        // so an invalid first value takes precedence over a later duplicate.
        if filter.matchers[..index]
            .iter()
            .any(|prior| prior.key == key)
        {
            return Err(sem_err(
                "E_TRIGGER_FILTER_DUPLICATE_MATCHER",
                format!(
                    "trigger `{trigger_name}` has duplicate `{key}` matcher in `{family}` data filter"
                ),
            ));
        }
        let raw = matcher.value.as_str();
        let invalid = |err: &dyn std::fmt::Display| {
            // Transfer roles have distinct keys but share the account literal syntax.
            let literal = match key {
                "source_account" | "destination_account" => "account",
                _ => key,
            };
            sem_err(
                "E_TRIGGER_FILTER_INVALID_LITERAL",
                format!(
                    "trigger `{trigger_name}` has invalid `{literal}` matcher literal `{raw}` in `{family}` data filter: {err}"
                ),
            )
        };
        let account = || AccountId::parse_encoded(raw).map_err(|e| invalid(&e));
        result = match (result, key) {
            (Filter::Peer(f), "peer") => {
                Filter::Peer(f.for_peer(raw.parse::<PeerId>().map_err(|e| invalid(&e))?))
            }
            (Filter::Domain(f), "domain") => {
                let id = DomainId::parse_fully_qualified(raw).map_err(|e| invalid(&e))?;
                Filter::Domain(f.for_domain(id))
            }
            (Filter::Account(f), "account") => Filter::Account(f.for_account(account()?)),
            (Filter::Asset(f), "asset") => {
                Filter::Asset(f.for_asset(raw.parse::<AssetId>().map_err(|e| invalid(&e))?))
            }
            (Filter::Asset(f), "asset_definition") => {
                let id = raw.parse::<AssetDefinitionId>().map_err(|e| invalid(&e))?;
                Filter::Asset(f.for_asset_definition(id))
            }
            (Filter::Asset(f), "source_account") => {
                Filter::Asset(f.for_transfer_source_account(account()?))
            }
            (Filter::Asset(f), "destination_account") => {
                Filter::Asset(f.for_transfer_destination_account(account()?))
            }
            (Filter::AssetDefinition(f), "asset_definition") => {
                let id = raw.parse::<AssetDefinitionId>().map_err(|e| invalid(&e))?;
                Filter::AssetDefinition(f.for_asset_definition(id))
            }
            (Filter::Nft(f), "nft") => {
                Filter::Nft(f.for_nft(raw.parse::<NftId>().map_err(|e| invalid(&e))?))
            }
            (Filter::Rwa(f), "rwa") => {
                Filter::Rwa(f.for_rwa(raw.parse::<RwaId>().map_err(|e| invalid(&e))?))
            }
            (Filter::Trigger(f), "trigger") => {
                Filter::Trigger(f.for_trigger(raw.parse::<TriggerId>().map_err(|e| invalid(&e))?))
            }
            (Filter::Role(f), "role") => {
                Filter::Role(f.for_role(raw.parse::<RoleId>().map_err(|e| invalid(&e))?))
            }
            _ => {
                return Err(sem_err(
                    "E_TRIGGER_FILTER_UNSUPPORTED_MATCHER",
                    format!(
                        "trigger `{trigger_name}` does not support `{key}` matcher in `{family}` data filter"
                    ),
                ));
            }
        };
    }
    Ok(result)
}

pub(super) fn analyze_trigger(
    context: &SemanticContext,
    trigger: &TriggerDecl,
) -> Result<TypedTrigger, SemanticError> {
    let name =
        <Name as std::str::FromStr>::from_str(&trigger.name).map_err(|err| SemanticError {
            code: "E_TRIGGER_INVALID_NAME",
            message: format!("invalid trigger name `{}`: {}", trigger.name, err),
        })?;
    let id = TriggerId::new(name);
    let entry = &trigger.call.entrypoint;
    if entry.contains("::") {
        return Err(SemanticError {
            code: "E_TRIGGER_TARGET_NAMESPACE",
            message: "trigger callbacks must name a local kotoage function; namespaced callbacks require an authenticated seiyaku interface".into(),
        });
    }
    let modifiers = context
        .function_modifiers
        .borrow()
        .get(entry)
        .cloned()
        .ok_or_else(|| SemanticError {
            code: "K2002",
            message: format!(
                "trigger `{}` targets unknown `kotoage`/`言挙げ` function `{entry}`",
                trigger.name
            ),
        })?;
    if modifiers.kind == FunctionKind::View {
        return Err(SemanticError {
            code: "E_TRIGGER_VIEW_TARGET",
            message: format!(
                "trigger `{}` cannot target read-only `view fn` function `{entry}`",
                trigger.name
            ),
        });
    }
    if modifiers.kind != FunctionKind::Kotoage {
        return Err(SemanticError {
            code: "E_TRIGGER_TARGET_KIND",
            message: format!(
                "trigger `{}` must call a `kotoage`/`言挙げ` function `{entry}`",
                trigger.name
            ),
        });
    }
    let has_parameters = !context
        .function_params
        .borrow()
        .get(entry)
        .expect("declared trigger callback has a signature")
        .is_empty();
    if !matches!(trigger.filter, TriggerFilter::Execute { .. }) && has_parameters {
        return Err(SemanticError {
            code: "E_TRIGGER_CALLBACK_PARAMETERS",
            message: format!(
                "trigger `{}` requires `{entry}()` without parameters; time, data, and pipeline events do not provide a typed callback argument record; read event data with `context::trigger_event()`",
                trigger.name
            ),
        });
    }
    let filter = match &trigger.filter {
        TriggerFilter::Time(time) => {
            let execution = match time {
                TriggerTimeFilter::PreCommit => ExecutionTime::PreCommit,
                TriggerTimeFilter::Schedule {
                    start_ms,
                    period_ms,
                } => {
                    let start_ms = schedule_milliseconds(context, start_ms, "start_ms", false)?;
                    let period_ms = period_ms
                        .as_ref()
                        .map(|value| schedule_milliseconds(context, value, "period_ms", true))
                        .transpose()?;
                    ExecutionTime::Schedule(Schedule {
                        start_ms,
                        period_ms,
                    })
                }
            };
            EventFilterBox::Time(TimeEventFilter(execution))
        }
        TriggerFilter::Execute { trigger_id } => {
            let target =
                <Name as std::str::FromStr>::from_str(trigger_id).map_err(|err| SemanticError {
                    code: "E_TRIGGER_INVALID_ID",
                    message: format!("invalid execute trigger id `{trigger_id}`: {err}"),
                })?;
            let id = TriggerId::new(target);
            EventFilterBox::ExecuteTrigger(ExecuteTriggerEventFilter::new().for_trigger(id))
        }
        TriggerFilter::Data(data) => {
            let filter = match data {
                TriggerDataFilter::Any => DataEventFilter::Any,
                TriggerDataFilter::Structured(filter) => {
                    lower_structured_data_filter(&trigger.name, filter)?
                }
            };
            EventFilterBox::Data(filter)
        }
        TriggerFilter::Pipeline(pipeline) => {
            let filter = match pipeline {
                TriggerPipelineFilter::TransactionApproved => PipelineEventFilterBox::Transaction(
                    TransactionEventFilter::new().for_status(TransactionStatus::Approved),
                ),
                TriggerPipelineFilter::BlockApproved => PipelineEventFilterBox::Block(
                    BlockEventFilter::new().for_status(BlockStatus::Approved),
                ),
            };
            EventFilterBox::Pipeline(filter)
        }
    };
    let repeats = match trigger
        .repeats
        .clone()
        .unwrap_or(TriggerRepeats::Indefinitely)
    {
        TriggerRepeats::Indefinitely => Repeats::Indefinitely,
        TriggerRepeats::Exactly(count) => Repeats::Exactly(count),
    };
    let authority = match &trigger.authority {
        Some(raw) => Some(AccountId::parse_encoded(raw).map_err(|err| SemanticError {
            code: "E_TRIGGER_INVALID_AUTHORITY",
            message: format!("invalid trigger authority `{raw}`: {err}"),
        })?),
        None => None,
    };
    let metadata = trigger_metadata_from_entries(&trigger.metadata)?;
    Ok(TypedTrigger {
        id,
        call: trigger.call.clone(),
        filter,
        repeats,
        authority,
        metadata,
    })
}
fn schedule_milliseconds(
    context: &SemanticContext,
    expression: &Expr,
    label: &str,
    nonzero: bool,
) -> Result<u64, SemanticError> {
    let evaluated = static_integer_constant(context, expression).map_err(|_| SemanticError {
        code: "E_TRIGGER_SCHEDULE_CONSTANT",
        message: format!(
            "schedule `{label}` must be a compile-time int constant expression in milliseconds"
        ),
    });
    let result = evaluated.and_then(|typed| {
        let ExprKind::IntLiteral(value) = typed.kind() else {
            unreachable!("constant integer evaluator")
        };
        value
            .try_to_u64()
            .filter(|value| !nonzero || *value != 0)
            .ok_or_else(|| SemanticError {
                code: if nonzero {
                    "E_TRIGGER_SCHEDULE_PERIOD"
                } else {
                    "E_TRIGGER_SCHEDULE_START"
                },
                message: format!(
                    "schedule `{label}` must be in {}..=18446744073709551615 milliseconds",
                    u8::from(nonzero)
                ),
            })
    });
    if result.is_err() {
        context.capture_diagnostic(context.expression_source(expression), None);
    }
    result
}
fn trigger_metadata_from_entries(
    entries: &[TriggerMetadataEntry],
) -> Result<Metadata, SemanticError> {
    let mut metadata = Metadata::default();
    for entry in entries {
        let key =
            <Name as std::str::FromStr>::from_str(&entry.key).map_err(|err| SemanticError {
                code: "E_TRIGGER_INVALID_METADATA_KEY",
                message: format!("invalid trigger metadata key `{}`: {err}", entry.key),
            })?;
        let json = json_from_expr(&entry.value)?;
        if metadata.insert(key, json).is_some() {
            return Err(SemanticError {
                code: "K2001",
                message: format!("duplicate trigger metadata key `{}`", entry.key),
            });
        }
    }
    Ok(metadata)
}
