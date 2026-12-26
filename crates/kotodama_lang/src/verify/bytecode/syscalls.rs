//! Meaning of the host calls that compiled functions make.
//!
//! Numeric, state and ledger calls have exactly the meaning the source executor gives to the
//! operations they implement: the same functions compute both sides. A call that is not listed here
//! stops the function.

use super::{
    super::{
        builtins,
        state::declared_state,
        value::{Unsupported, Value},
    },
    executor::{End, Executor, Path, Stepped, Stop, checked_offset, trap, unsupported},
    layout::Layout,
    word::{Access, Handle, Space, WORD, Word},
};
use crate::{
    ast::BinaryOp,
    semantic::{CallTarget, CompilerIntrinsic, Type, TypedItem},
};
use iroha_data_model::smart_contract::manifest::ContractErrorTypeDescriptor;
use iroha_model_base::{name::Name, state_path::StatePath};
use iroha_primitives::numeric_abi::{DecimalValueV1, IntValueV1, QuantityValueV1};
use ivm_abi::{
    codec::{decode_canonical_norito, encode_canonical_norito},
    core_query::CoreQueryEntityTagV1,
    json::{JsonConstructionNodeV1, JsonConstructionSchemaV1},
    metadata::EmbeddedStateType,
    numeric::{NUMERIC_FAILURE_STATUS, NumericFaultV1},
    pointer_abi::PointerType,
    state_value::{
        StateValueAtomV1, StateValueKindV1, StateValueNodeV1, StateValueRecordV1,
        StateValueSchemaV1, state_value_schema_hash_v1,
    },
    syscalls,
};
use kotodama_surface::builtins::Builtin;
use kotodama_verify::{
    kernel::{self, Obligation},
    rational::{BigInt, Rational},
    term::{Arena, FormulaId, FormulaNode, Poly},
};

/// Largest value a number that is not constant is split into when it becomes a machine word: the
/// largest list capacity and page size.
const ENUMERATED: u64 = 64;

/// Whether a linear fact of the path over `value` alone is false when `value` is `candidate`.
fn excluded(arena: &Arena, path: &[FormulaId], value: &Poly, candidate: i64) -> bool {
    let shape = value.linear_part();
    let Some((first, unit)) = shape.monomials().next() else {
        return false;
    };
    let Some(inverse) = unit.recip() else {
        return false;
    };
    let mut pending = path.to_vec();
    while let Some(fact) = pending.pop() {
        let (atom, holds) = match arena.formula(fact) {
            FormulaNode::And(parts) => {
                pending.extend(parts.iter().copied());
                continue;
            }
            FormulaNode::Not(inner) => (*inner, false),
            _ => (fact, true),
        };
        let Some(constraint) = kernel::constraint(arena, atom, holds) else {
            continue;
        };
        let linear = constraint.poly.linear_part();
        let Some((_, coefficient)) = linear.monomials().find(|(monomial, _)| *monomial == first)
        else {
            continue;
        };
        // The fact is `factor * (value - c) + d ⋈ 0` exactly when its terms are those of `value`.
        let factor = coefficient * &inverse;
        if linear != shape.scale(&factor) {
            continue;
        }
        let offset = &Rational::from(candidate) - value.constant_part();
        let at = &(&factor * &offset) + constraint.poly.constant_part();
        let satisfied = if constraint.equality {
            at.is_zero()
        } else if constraint.strict {
            at.is_negative()
        } else {
            !at.is_positive()
        };
        if !satisfied {
            return true;
        }
    }
    false
}

/// The facts of a path about `value` alone: those whose atom is linear in the terms of `value`,
/// such as its bounds and the values a split left out. Any of a path's facts may be left out of a
/// proof that the path is unreachable.
fn about(arena: &Arena, path: &[FormulaId], value: &Poly) -> Vec<FormulaId> {
    let shape = value.linear_part();
    let Some((first, unit)) = shape.monomials().next() else {
        return Vec::new();
    };
    let Some(inverse) = unit.recip() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut pending = path.to_vec();
    while let Some(fact) = pending.pop() {
        let atom = match arena.formula(fact) {
            FormulaNode::And(parts) => {
                pending.extend(parts.iter().copied());
                continue;
            }
            FormulaNode::Not(inner) => *inner,
            _ => fact,
        };
        let Some(constraint) = kernel::constraint(arena, atom, true) else {
            continue;
        };
        let linear = constraint.poly.linear_part();
        let Some((_, coefficient)) = linear.monomials().find(|(monomial, _)| *monomial == first)
        else {
            continue;
        };
        if linear == shape.scale(&(coefficient * &inverse)) && !out.contains(&fact) {
            out.push(fact);
        }
    }
    out
}

/// One numeric host call.
enum Numeric {
    /// Checked arithmetic on two operands of these types, with this result.
    Arithmetic(BinaryOp, Type, Type, Type),
    Compare(BinaryOp, Type),
    Negate(Type),
    Convert(Type, Type),
    /// `int` operations that wrap modulo `2^512`.
    Wrap(BinaryOp),
    WrapNegate,
    Choose {
        smaller: bool,
    },
    Absolute,
    Mean,
    /// A named function of `int`s.
    Function(Builtin),
    DivCeil,
    /// Canonical decimal to a whole number, with an optional rounding mode.
    DecimalToInt(CompilerIntrinsic),
    /// Rounded division.
    Round(CompilerIntrinsic, Type, Type, Type),
    /// Rounded division of a product.
    MultiplyRound(CompilerIntrinsic, Type),
    FromWord {
        signed: bool,
    },
    ToWord {
        signed: bool,
    },
}

pub(super) fn is_numeric(number: u32) -> bool {
    numeric(number).is_some()
}

fn numeric(number: u32) -> Option<Numeric> {
    use BinaryOp as O;
    use Numeric as N;
    use Type as T;
    Some(match number {
        syscalls::SYSCALL_DECIMAL_TO_INT_TRUNC => {
            N::DecimalToInt(CompilerIntrinsic::DecimalToIntTrunc)
        }
        syscalls::SYSCALL_DECIMAL_TO_INT_ROUND => {
            N::DecimalToInt(CompilerIntrinsic::DecimalToIntRound)
        }
        syscalls::SYSCALL_INT_ADD => N::Arithmetic(O::Add, T::Int, T::Int, T::Int),
        syscalls::SYSCALL_INT_SUB => N::Arithmetic(O::Sub, T::Int, T::Int, T::Int),
        syscalls::SYSCALL_INT_MUL => N::Arithmetic(O::Mul, T::Int, T::Int, T::Int),
        syscalls::SYSCALL_INT_DIV => N::Arithmetic(O::Div, T::Int, T::Int, T::Int),
        syscalls::SYSCALL_INT_REM => N::Arithmetic(O::Mod, T::Int, T::Int, T::Int),
        syscalls::SYSCALL_INT_EQ => N::Compare(O::Eq, T::Int),
        syscalls::SYSCALL_INT_NE => N::Compare(O::Ne, T::Int),
        syscalls::SYSCALL_INT_LT => N::Compare(O::Lt, T::Int),
        syscalls::SYSCALL_INT_LE => N::Compare(O::Le, T::Int),
        syscalls::SYSCALL_INT_GT => N::Compare(O::Gt, T::Int),
        syscalls::SYSCALL_INT_GE => N::Compare(O::Ge, T::Int),
        syscalls::SYSCALL_INT_NEG => N::Negate(T::Int),
        syscalls::SYSCALL_INT_WRAP_ADD => N::Wrap(O::Add),
        syscalls::SYSCALL_INT_WRAP_SUB => N::Wrap(O::Sub),
        syscalls::SYSCALL_INT_WRAP_MUL => N::Wrap(O::Mul),
        syscalls::SYSCALL_INT_WRAP_NEG => N::WrapNegate,
        syscalls::SYSCALL_INT_MIN => N::Choose { smaller: true },
        syscalls::SYSCALL_INT_MAX => N::Choose { smaller: false },
        syscalls::SYSCALL_INT_ABS => N::Absolute,
        syscalls::SYSCALL_INT_MEAN => N::Mean,
        syscalls::SYSCALL_INT_ISQRT => N::Function(Builtin::Isqrt),
        syscalls::SYSCALL_INT_GCD => N::Function(Builtin::Gcd),
        syscalls::SYSCALL_INT_DIV_CEIL => N::DivCeil,
        syscalls::SYSCALL_INT_FROM_I64 => N::FromWord { signed: true },
        syscalls::SYSCALL_INT_FROM_U64 => N::FromWord { signed: false },
        syscalls::SYSCALL_INT_TO_I64 => N::ToWord { signed: true },
        syscalls::SYSCALL_INT_TO_U64 => N::ToWord { signed: false },
        syscalls::SYSCALL_DECIMAL_ADD => N::Arithmetic(O::Add, T::Decimal, T::Decimal, T::Decimal),
        syscalls::SYSCALL_DECIMAL_SUB => N::Arithmetic(O::Sub, T::Decimal, T::Decimal, T::Decimal),
        syscalls::SYSCALL_DECIMAL_MUL => N::Arithmetic(O::Mul, T::Decimal, T::Decimal, T::Decimal),
        syscalls::SYSCALL_DECIMAL_DIV_EXACT => {
            N::Arithmetic(O::Div, T::Decimal, T::Decimal, T::Decimal)
        }
        syscalls::SYSCALL_DECIMAL_EQ => N::Compare(O::Eq, T::Decimal),
        syscalls::SYSCALL_DECIMAL_NE => N::Compare(O::Ne, T::Decimal),
        syscalls::SYSCALL_DECIMAL_LT => N::Compare(O::Lt, T::Decimal),
        syscalls::SYSCALL_DECIMAL_LE => N::Compare(O::Le, T::Decimal),
        syscalls::SYSCALL_DECIMAL_GT => N::Compare(O::Gt, T::Decimal),
        syscalls::SYSCALL_DECIMAL_GE => N::Compare(O::Ge, T::Decimal),
        syscalls::SYSCALL_DECIMAL_NEG => N::Negate(T::Decimal),
        syscalls::SYSCALL_DECIMAL_FROM_INT => N::Convert(T::Int, T::Decimal),
        syscalls::SYSCALL_DECIMAL_TO_INT_EXACT => N::Convert(T::Decimal, T::Int),
        syscalls::SYSCALL_DECIMAL_DIV_ROUND => N::Round(
            CompilerIntrinsic::DecimalDivRound,
            T::Decimal,
            T::Decimal,
            T::Decimal,
        ),
        syscalls::SYSCALL_DECIMAL_MUL_DIV_ROUND => {
            N::MultiplyRound(CompilerIntrinsic::DecimalMulDivRound, T::Decimal)
        }
        syscalls::SYSCALL_QUANTITY_MUL_DIV_ROUND => {
            N::MultiplyRound(CompilerIntrinsic::QuantityMulDivRound, T::Quantity)
        }
        syscalls::SYSCALL_QUANTITY_ADD => {
            N::Arithmetic(O::Add, T::Quantity, T::Quantity, T::Quantity)
        }
        syscalls::SYSCALL_QUANTITY_SUB => {
            N::Arithmetic(O::Sub, T::Quantity, T::Quantity, T::Quantity)
        }
        syscalls::SYSCALL_QUANTITY_MUL_DECIMAL => {
            N::Arithmetic(O::Mul, T::Quantity, T::Decimal, T::Quantity)
        }
        syscalls::SYSCALL_QUANTITY_DIV_DECIMAL_EXACT => {
            N::Arithmetic(O::Div, T::Quantity, T::Decimal, T::Quantity)
        }
        syscalls::SYSCALL_QUANTITY_RATIO_EXACT => {
            N::Arithmetic(O::Div, T::Quantity, T::Quantity, T::Decimal)
        }
        syscalls::SYSCALL_QUANTITY_EQ => N::Compare(O::Eq, T::Quantity),
        syscalls::SYSCALL_QUANTITY_NE => N::Compare(O::Ne, T::Quantity),
        syscalls::SYSCALL_QUANTITY_LT => N::Compare(O::Lt, T::Quantity),
        syscalls::SYSCALL_QUANTITY_LE => N::Compare(O::Le, T::Quantity),
        syscalls::SYSCALL_QUANTITY_GT => N::Compare(O::Gt, T::Quantity),
        syscalls::SYSCALL_QUANTITY_GE => N::Compare(O::Ge, T::Quantity),
        syscalls::SYSCALL_QUANTITY_FROM_INT => N::Convert(T::Int, T::Quantity),
        syscalls::SYSCALL_QUANTITY_FROM_DECIMAL => N::Convert(T::Decimal, T::Quantity),
        syscalls::SYSCALL_QUANTITY_TO_DECIMAL => N::Convert(T::Quantity, T::Decimal),
        syscalls::SYSCALL_QUANTITY_DIV_DECIMAL_ROUND => N::Round(
            CompilerIntrinsic::QuantityDivRound,
            T::Quantity,
            T::Decimal,
            T::Quantity,
        ),
        syscalls::SYSCALL_QUANTITY_RATIO_ROUND => N::Round(
            CompilerIntrinsic::QuantityRatioRound,
            T::Quantity,
            T::Quantity,
            T::Decimal,
        ),
        _ => return None,
    })
}

/// Host values that are fixed for the invocation: the builtin that reads them and its result type.
fn context(number: u32) -> Option<(Builtin, Type)> {
    Some(match number {
        syscalls::SYSCALL_GET_AUTHORITY => (Builtin::Authority, Type::AccountId),
        syscalls::SYSCALL_SYSVAR_AUTHORITY => (Builtin::SysvarAuthority, Type::AccountId),
        syscalls::SYSCALL_SYSVAR_CONTRACT_SUBJECT => (Builtin::ContractSubject, Type::AccountId),
        syscalls::SYSCALL_CURRENT_TIME_MS => (Builtin::TransactionTimeMs, Type::Int),
        syscalls::SYSCALL_SYSVAR_BLOCK_HEIGHT => (Builtin::BlockHeight, Type::Int),
        syscalls::SYSCALL_SYSVAR_BLOCK_TIME_MS => (Builtin::BlockTimeMs, Type::Int),
        syscalls::SYSCALL_SYSVAR_CHAIN_ID => (Builtin::ChainId, Type::Bytes),
        syscalls::SYSCALL_SYSVAR_CONTRACT_ADDRESS => (Builtin::ContractAddress, Type::Bytes),
        syscalls::SYSCALL_SYSVAR_ENTRYPOINT => (Builtin::Entrypoint, Type::Bytes),
        _ => return None,
    })
}

/// Host calls that only queue one instruction: the builtin they implement and its arguments.
fn queued(number: u32) -> Option<(Builtin, &'static [PointerType])> {
    use PointerType as P;
    Some(match number {
        syscalls::SYSCALL_SET_ACCOUNT_DETAIL => (
            Builtin::SetAccountMetadata,
            &[P::AccountId, P::Name, P::Json],
        ),
        syscalls::SYSCALL_NFT_SET_METADATA => {
            (Builtin::NftSetMetadata, &[P::NftId, P::Name, P::Json])
        }
        syscalls::SYSCALL_NFT_BURN_ASSET => (Builtin::NftBurnAsset, &[P::NftId]),
        syscalls::SYSCALL_REGISTER_DOMAIN => (Builtin::RegisterDomain, &[P::DomainId]),
        syscalls::SYSCALL_UNREGISTER_DOMAIN => (Builtin::UnregisterDomain, &[P::DomainId]),
        syscalls::SYSCALL_GRANT_ROLE => (Builtin::GrantRole, &[P::AccountId, P::Name]),
        syscalls::SYSCALL_REVOKE_ROLE => (Builtin::RevokeRole, &[P::AccountId, P::Name]),
        _ => return None,
    })
}

/// Functions from one byte string to another.
fn hash(number: u32) -> Option<Builtin> {
    Some(match number {
        syscalls::SYSCALL_SM3_HASH => Builtin::Sm3Hash,
        syscalls::SYSCALL_SHA256_HASH => Builtin::Sha256Hash,
        syscalls::SYSCALL_SHA3_HASH => Builtin::Sha3Hash,
        syscalls::SYSCALL_BLAKE2B256_HASH => Builtin::Blake2b256Hash,
        syscalls::SYSCALL_KECCAK256_HASH => Builtin::Keccak256Hash,
        syscalls::SYSCALL_IROHA_HASH => Builtin::IrohaHash,
        _ => return None,
    })
}

fn kind_of(ty: &Type) -> Stepped<PointerType> {
    super::layout::pointer_type(ty)
        .ok_or_else(|| Stop::Unsupported("a numeric type has no pointer".to_owned()))
}

/// Match the host's checked word alignment without overflowing region offsets.
fn allocation_bytes(size: u64) -> Stepped<i64> {
    let mask = WORD.unsigned_abs() - 1;
    match size
        .checked_add(mask)
        .and_then(|bytes| i64::try_from(bytes & !mask).ok())
    {
        Some(bytes) => Ok(bytes),
        None => trap("an allocation is too large"),
    }
}

impl Executor<'_, '_> {
    /// Execute one host call; `Some` ends the path.
    pub(super) fn syscall(&mut self, path: &mut Path, number: u32) -> Stepped<Option<End>> {
        if let Some(operation) = numeric(number) {
            self.numeric(path, operation)?;
            return Ok(None);
        }
        if let Some((builtin, ty)) = context(number) {
            self.context(path, builtin, &ty)?;
            return Ok(None);
        }
        if let Some(builtin) = hash(number) {
            let input = Value::Scalar(self.typed(path, 10, PointerType::Blob)?);
            let value = builtins::function(
                self.machine,
                &mut path.state,
                builtin,
                &[input],
                &Type::Bytes,
            )?;
            self.publish(path, PointerType::Blob, value.scalar()?.clone());
            return Ok(None);
        }
        if let Some((builtin, kinds)) = queued(number) {
            let values = self.scalars(path, kinds)?;
            builtins::queue_instruction(self.machine, &mut path.state, builtin, &values)?;
            return Ok(None);
        }
        match number {
            syscalls::SYSCALL_CALL_CONTRACT => self.nested_call(path)?,
            syscalls::SYSCALL_CORE_QUERY_GET => self.core_query_get(path)?,
            syscalls::SYSCALL_GET_PUBLIC_INPUT => {
                // Only this exact reserved Name is the invocation's trigger JSON.
                let Word::Handle(handle) = path.get(10)? else {
                    return unsupported("a public input name without a typed envelope");
                };
                let Handle::Literal {
                    kind: PointerType::Name,
                    payload,
                } = handle.as_ref()
                else {
                    return unsupported("a nonliteral public input name");
                };
                if !matches!(decode_canonical_norito::<Name>(payload), Ok(key) if key.as_ref() == "trigger_event_json")
                {
                    return unsupported("a public input other than the trigger event");
                }
                let value = builtins::function(
                    self.machine,
                    &mut path.state,
                    Builtin::TriggerEvent,
                    &[],
                    &Type::Json,
                )?;
                self.publish(path, PointerType::Json, value.scalar()?.clone());
            }
            syscalls::SYSCALL_JSON_GET_NAME | syscalls::SYSCALL_JSON_GET_INT => {
                let (op, payload) = if number == syscalls::SYSCALL_JSON_GET_NAME {
                    (Builtin::GetName, Type::Name)
                } else {
                    (Builtin::GetInt, Type::Int)
                };
                let args = self.scalars(path, &[PointerType::Json, PointerType::Name])?;
                self.option_read(path, op, &args, &Type::Option(Box::new(payload)))?;
            }
            syscalls::SYSCALL_REGISTER_ASSET => {
                use iroha_data_model::asset::definition::ivm_registration;
                let id = self.typed(path, 10, PointerType::AssetDefinitionId)?;
                let name = self.typed(path, 11, PointerType::Blob)?;
                let (&Word::Const(spec), &Word::Const(mintable)) = (path.get(12)?, path.get(13)?)
                else {
                    return unsupported("dynamic registration spec or mintability");
                };
                if ivm_registration::numeric_spec_from_word(spec).is_err()
                    || ivm_registration::mintable_from_word(mintable).is_err()
                {
                    return trap("invalid registration spec or mintability");
                }
                let domain = self.typed(path, 14, PointerType::DomainId)?;
                let word = |n: u64| Value::Scalar(Poly::constant(Rational::from(BigInt::from(n))));
                builtins::queue_instruction(
                    self.machine,
                    &mut path.state,
                    Builtin::RegisterAsset,
                    &[
                        Value::Scalar(id),
                        Value::Scalar(name),
                        word(spec),
                        word(mintable),
                        Value::Scalar(domain),
                    ],
                )?;
            }
            syscalls::SYSCALL_GRANT_PERMISSION | syscalls::SYSCALL_REVOKE_PERMISSION => {
                let builtin = if number == syscalls::SYSCALL_GRANT_PERMISSION {
                    Builtin::GrantPermission
                } else {
                    Builtin::RevokePermission
                };
                let account = self.typed(path, 10, PointerType::AccountId)?;
                let Word::Handle(handle) = path.get(11)? else {
                    return unsupported("a permission token without a typed envelope");
                };
                let ty = match envelope_kind(handle) {
                    Some(PointerType::Name) => Type::Name,
                    Some(PointerType::Json) => Type::Json,
                    _ => return unsupported("an unknown permission token encoding"),
                };
                let token = self.typed(path, 11, kind_of(&ty)?)?;
                builtins::queue_permission(
                    self.machine,
                    &mut path.state,
                    builtin,
                    &ty,
                    &[Value::Scalar(account), Value::Scalar(token)],
                )?;
            }
            syscalls::SYSCALL_SET_TRIGGER_ENABLED => {
                // The host queues one trigger metadata update. The name is
                // a typed pointer, but r11 is a word tested for nonzero.
                let name = self.typed(path, 10, PointerType::Name)?;
                let enabled = match path.get(11)? {
                    Word::Bool(formula) => *formula,
                    Word::Const(value) => self.machine.arena.boolean(*value != 0),
                    _ => return unsupported("the trigger enable flag is not a known Boolean"),
                };
                builtins::queue_instruction(
                    self.machine,
                    &mut path.state,
                    Builtin::SetTriggerEnabled,
                    &[Value::Scalar(name), Value::Bool(enabled)],
                )?;
            }
            syscalls::SYSCALL_STATE_GET => self.state_get(path)?,
            syscalls::SYSCALL_STATE_SET => self.state_set(path)?,
            syscalls::SYSCALL_STATE_DEL => self.state_del(path)?,
            syscalls::SYSCALL_STATE_HAS => self.state_has(path)?,
            syscalls::SYSCALL_STATE_SCAN => self.scan(path)?,
            syscalls::SYSCALL_STATE_MAP_KEY_AT => self.key_at(path)?,
            syscalls::SYSCALL_STATE_VALUE_ENCODE => self.value_encode(path)?,
            syscalls::SYSCALL_STATE_VALUE_DECODE => self.value_decode(path)?,
            syscalls::SYSCALL_BUILD_PATH_KEY_NORITO => self.map_path(path)?,
            syscalls::SYSCALL_STATE_PATH_FROM_NAME => {
                let name = self.name(path, 10)?;
                path.set(
                    10,
                    Word::handle(Handle::Path {
                        state: name,
                        key: None,
                    }),
                );
            }
            syscalls::SYSCALL_INPUT_PUBLISH_TLV => match path.get(10)? {
                // The published copy denotes the same value.
                Word::Const(0) | Word::Handle(_) => {}
                _ => return unsupported("something that is not a typed pointer is published"),
            },
            syscalls::SYSCALL_TLV_EQ => self.envelope_equality(path)?,
            syscalls::SYSCALL_ALLOC => {
                let Word::Const(bytes) = *path.get(10)? else {
                    return unsupported("an allocation of unknown size");
                };
                let bytes = allocation_bytes(bytes)?;
                let region = path.allocate(Access::Heap, bytes);
                path.set(10, Word::Address(Space::Region(region), 0));
            }
            // Diagnostics have no effect on the invocation.
            syscalls::SYSCALL_DEBUG_LOG => match path.get(10)? {
                Word::Const(0) | Word::Handle(_) => {}
                _ => return unsupported("a diagnostic that is not a typed pointer"),
            },
            syscalls::SYSCALL_DEBUG_PRINT => {}
            syscalls::SYSCALL_EMIT_CONTRACT_EVENT => self.event(path)?,
            syscalls::SYSCALL_JSON_BUILD => self.json(path)?,
            syscalls::SYSCALL_TLV_LEN => {
                // The length of every envelope can be read; only that of bytes has a model.
                let input = match path.get(10)?.clone() {
                    Word::Handle(handle) => match self.scalar(&handle, PointerType::Blob)? {
                        Some(value) => Value::Scalar(value),
                        None => return unsupported("the length of another envelope"),
                    },
                    _ => return unsupported("the length of something that is not an envelope"),
                };
                let length = builtins::function(
                    self.machine,
                    &mut path.state,
                    Builtin::BytesLen,
                    &[input],
                    &Type::Int,
                )?;
                path.set(10, Word::Number(length.scalar()?.clone()));
            }
            syscalls::SYSCALL_CONTRACT_ABORT => return Ok(Some(self.abort(path)?)),
            syscalls::SYSCALL_ABORT => return trap("the contract aborts"),
            syscalls::SYSCALL_TRANSFER_ASSET_SCOPED => {
                let mut values = self.scalars(
                    path,
                    &[
                        PointerType::AccountId,
                        PointerType::AccountId,
                        PointerType::AssetDefinitionId,
                        PointerType::Quantity,
                    ],
                )?;
                if *path.get(14)? != Word::Const(0) {
                    let space = self.typed(path, 14, PointerType::DataSpaceId)?;
                    values.push(Value::Scalar(space));
                }
                builtins::transfer(self.machine, &mut path.state, &values)?;
            }
            syscalls::SYSCALL_MINT_ASSET | syscalls::SYSCALL_BURN_ASSET => {
                let values = self.scalars(
                    path,
                    &[
                        PointerType::AccountId,
                        PointerType::AssetDefinitionId,
                        PointerType::Quantity,
                    ],
                )?;
                let mint = number == syscalls::SYSCALL_MINT_ASSET;
                builtins::supply(self.machine, &mut path.state, &values, mint)?;
            }
            syscalls::SYSCALL_NFT_TRANSFER_ASSET => {
                let values = self.scalars(
                    path,
                    &[
                        PointerType::AccountId,
                        PointerType::NftId,
                        PointerType::AccountId,
                    ],
                )?;
                builtins::nft_transfer(self.machine, &mut path.state, &values)?;
            }
            syscalls::SYSCALL_NFT_MINT_ASSET => {
                let values = self.scalars(path, &[PointerType::NftId, PointerType::AccountId])?;
                builtins::nft_mint(self.machine, &mut path.state, &values)?;
            }
            syscalls::SYSCALL_GET_ACCOUNT_BALANCE => {
                let values = self.scalars(
                    path,
                    &[PointerType::AccountId, PointerType::AssetDefinitionId],
                )?;
                let value = builtins::account_balance(
                    self.machine,
                    &mut path.state,
                    &values,
                    &Type::Quantity,
                )?;
                self.publish(path, PointerType::Quantity, value.scalar()?.clone());
            }
            _ => {
                let name = syscalls::syscall_name(number).unwrap_or("unknown");
                return unsupported(format!("host call {name} ({number:#x})"));
            }
        }
        Ok(None)
    }

    // ----- typed pointers -----------------------------------------------------------------------

    /// Value of a scalar handle of the expected type; `None` when its type is certainly refused.
    pub(super) fn scalar(&mut self, handle: &Handle, kind: PointerType) -> Stepped<Option<Poly>> {
        let bytes = |kind| matches!(kind, PointerType::Blob | PointerType::NoritoBytes);
        if let Some(found) = envelope_kind(handle)
            && found != kind
            && bytes(found)
            && bytes(kind)
        {
            // Both hold bytes, and some host calls accept either.
            return unsupported("one kind of byte envelope is used as the other");
        }
        Ok(match handle {
            Handle::Scalar { kind: found, value } => (*found == kind).then(|| value.clone()),
            Handle::Literal {
                kind: found,
                payload,
            } if *found == kind => Some(self.literal(kind, payload)?),
            Handle::Literal { .. } => None,
            Handle::Record { .. }
            | Handle::Path { .. }
            | Handle::Cursor { .. }
            | Handle::Page { .. } => {
                if kind == PointerType::NoritoBytes || kind == PointerType::Blob {
                    return unsupported(
                        "the bytes of a state record, path, cursor or page are used as a value",
                    );
                }
                None
            }
        })
    }

    /// Value of a literal envelope.
    fn literal(&mut self, kind: PointerType, payload: &[u8]) -> Stepped<Poly> {
        let whole = |text: String| {
            text.parse::<BigInt>()
                .map(|value| Poly::constant(Rational::from(value)))
                .map_err(|_| Stop::Unsupported("a numeric literal".to_owned()))
        };
        match kind {
            PointerType::Int => match IntValueV1::decode_frame(payload) {
                Ok(value) => whole(value.as_int().to_string()),
                Err(_) => trap("an integer literal is not canonical"),
            },
            PointerType::Decimal => match DecimalValueV1::decode_frame(payload) {
                Ok(value) => Ok(Poly::constant(builtins::decimal_units(
                    &value.as_numeric().to_string(),
                )?)),
                Err(_) => trap("a decimal literal is not canonical"),
            },
            PointerType::Quantity => match QuantityValueV1::decode_frame(payload) {
                Ok(value) => Ok(Poly::constant(builtins::decimal_units(
                    &value.as_quantity().to_string(),
                )?)),
                Err(_) => trap("a quantity literal is not canonical"),
            },
            PointerType::Blob => Ok(builtins::content_code(payload)),
            PointerType::Name => match decode_canonical_norito::<Name>(payload) {
                Ok(name) if name.as_ref().is_ascii() => {
                    Ok(builtins::content_code(name.as_ref().as_bytes()))
                }
                Ok(_) => self.identifier(kind, payload),
                Err(_) => trap("a name literal is not canonical"),
            },
            _ => self.identifier(kind, payload),
        }
    }

    /// An identifier literal that the source also contains.
    fn identifier(&self, kind: PointerType, payload: &[u8]) -> Stepped<Poly> {
        self.identifiers
            .iter()
            .find(|(found, bytes, _)| *found == kind && bytes == payload)
            .map(|(_, _, value)| value.clone())
            .ok_or_else(|| {
                Stop::Unsupported(
                    "an identifier literal that the source does not contain".to_owned(),
                )
            })
    }

    /// CALL_CONTRACT leaves r10..r15 unchanged and publishes the return
    /// record in the caller's output table. Require disjoint heap arguments
    /// and stack results, with the exact ABI from the imported artifact.
    fn nested_call(&mut self, path: &mut Path) -> Stepped<()> {
        let address = self.typed(path, 10, PointerType::Blob)?;
        let binding = self.literal_payload(path, 11, PointerType::NoritoBytes)?;
        let mut matched = None;
        for TypedItem::Function(function) in &self.machine.program.items {
            builtins::visit_calls(&function.body, &mut |target, _| {
                if let CallTarget::Contract(method) = target
                    && let Some(signature) = builtins::call_signature(method)
                    && signature.binding == binding
                {
                    matched = Some(signature);
                }
            });
        }
        let Some(signature) = matched else {
            return unsupported("a nested call without a matching imported flat method");
        };
        let mut values = vec![Value::Scalar(address)];
        if signature.arguments.is_empty() {
            self.zeros(path, &[12, 13])?;
        } else {
            let (Word::Address(Space::Region(region), 0), Word::Const(width)) =
                (path.get(12)?, path.get(13)?)
            else {
                return unsupported("a nested call requires a heap argument table");
            };
            let region = *region;
            if usize::try_from(*width).ok() != Some(signature.arguments.len())
                || path.regions[region].access != Access::Heap
            {
                return unsupported("a nested argument table has the wrong extent or ownership");
            }
            for (i, ty) in signature.arguments.iter().enumerate() {
                let layout = Layout::of_type(ty)?;
                let offset = i64::try_from(i)
                    .ok()
                    .and_then(|k| k.checked_mul(WORD))
                    .ok_or_else(|| {
                        Stop::Unsupported("a nested argument offset overflows".into())
                    })?;
                let word = self.load(path, Space::Region(region), offset)?;
                values.push(self.decode(path, &layout, &mut std::iter::once(word))?);
            }
        }
        let layout = Layout::of_type(&signature.result)?;
        let (Word::Address(Space::Stack, start), Word::Const(width)) =
            (path.get(14)?, path.get(15)?)
        else {
            return unsupported("a nested call needs an output table on the stack");
        };
        let start = *start;
        let bytes = i64::try_from(*width)
            .ok()
            .and_then(|w| w.checked_mul(WORD))
            .ok_or_else(|| Stop::Unsupported("a nested return size overflows".into()))?;
        let end = checked_offset(start, bytes)?;
        if usize::try_from(*width).ok() != Some(layout.width())
            || start % WORD != 0
            || !path
                .frames
                .last()
                .is_some_and(|frame| start >= frame.base && end <= frame.top)
        {
            return unsupported("the nested result does not fit the required active frame table");
        }
        let result = builtins::nested_call(self.machine, &mut path.state, &signature, &values)?;
        let mut words = Vec::new();
        self.encode(path, &layout, &result, &mut words)?;
        if words.len() != layout.width() {
            return unsupported("a nested call returned the wrong number of words");
        }
        for (offset, word) in (start..end).step_by(8).zip(words) {
            self.store(path, Space::Stack, offset, word)?;
        }
        Ok(())
    }

    /// A singular read uses the query snapshot, not the queued balance
    /// effects. Other entity tags have different key types and projections.
    fn core_query_get(&mut self, path: &mut Path) -> Stepped<()> {
        if path.get(10)? != &Word::Const(CoreQueryEntityTagV1::AssetDefinition.as_u64()) {
            return unsupported("a core query other than a singular asset definition");
        }
        let key = self.typed(path, 11, PointerType::AssetDefinitionId)?;
        self.option_read(
            path,
            Builtin::QueryGetAssetDefinition,
            &[Value::Scalar(key)],
            &builtins::asset_definition_result(),
        )
    }

    /// The host can refuse the input, return absence or allocate a present
    /// result. In particular, malformed JSON fields need not mean absence.
    fn option_read(
        &mut self,
        path: &mut Path,
        builtin: Builtin,
        args: &[Value],
        ty: &Type,
    ) -> Stepped<()> {
        let layout = Layout::of_type(ty)?;
        // A fork retries this same instruction. Retain the first acceptance
        // check and shape facts at their original prefix on both branches.
        let value = match path.pending_query.take() {
            Some(value) => value,
            None => Box::new(builtins::function(
                self.machine,
                &mut path.state,
                builtin,
                args,
                ty,
            )?),
        };
        let mut words = Vec::new();
        let encoded = if builtin == Builtin::QueryGetAssetDefinition {
            self.encode_definition(path, &layout, &value, &mut words)
        } else {
            self.encode(path, &layout, &value, &mut words)
        };
        if let Err(stop) = encoded {
            if matches!(stop, Stop::Fork(_)) {
                path.pending_query = Some(value);
            }
            return Err(stop);
        }
        let [handle] = words.as_slice() else {
            return unsupported("an optional read must return one handle");
        };
        path.set(10, handle.clone());
        Ok(())
    }

    /// Value of the typed pointer in a register.
    fn typed(&mut self, path: &Path, register: usize, kind: PointerType) -> Stepped<Poly> {
        match path.get(register)?.clone() {
            Word::Handle(handle) => match self.scalar(&handle, kind)? {
                Some(value) => Ok(value),
                None => trap("a pointer has another type"),
            },
            word => not_a_pointer(&word, "a typed pointer"),
        }
    }

    /// Values of the typed pointers in the argument registers.
    fn scalars(&mut self, path: &Path, kinds: &[PointerType]) -> Stepped<Vec<Value>> {
        kinds
            .iter()
            .enumerate()
            .map(|(index, kind)| Ok(Value::Scalar(self.typed(path, 10 + index, *kind)?)))
            .collect()
    }

    fn publish(&self, path: &mut Path, kind: PointerType, value: Poly) {
        path.set(10, Word::scalar(kind, value));
    }

    /// Payload of the literal envelope in a register.
    fn literal_payload(&self, path: &Path, register: usize, kind: PointerType) -> Stepped<Vec<u8>> {
        match path.get(register)? {
            Word::Handle(handle) => match handle.as_ref() {
                Handle::Literal {
                    kind: found,
                    payload,
                } if *found == kind => Ok(payload.clone()),
                Handle::Literal { .. } | Handle::Scalar { .. } => {
                    trap("a pointer has another type")
                }
                _ => unsupported("a state record or path is used as a schema"),
            },
            word => not_a_pointer(word, "a typed pointer"),
        }
    }

    fn name(&self, path: &Path, register: usize) -> Stepped<String> {
        let payload = self.literal_payload(path, register, PointerType::Name)?;
        match decode_canonical_norito::<Name>(&payload) {
            Ok(name) => Ok(name.as_ref().to_owned()),
            Err(_) => trap("a name is not canonical"),
        }
    }

    fn schema(&self, path: &Path, register: usize) -> Stepped<StateValueSchemaV1> {
        let payload = self.literal_payload(path, register, PointerType::NoritoBytes)?;
        match norito::decode_canonical::<StateValueSchemaV1>(&payload) {
            Ok(schema) if schema.validate() => Ok(schema),
            _ => trap("a state schema is not canonical"),
        }
    }

    /// Require registers to be zero.
    fn zeros(&self, path: &Path, registers: &[usize]) -> Stepped<()> {
        for register in registers {
            match path.get(*register)? {
                Word::Const(0) => {}
                Word::Const(_) | Word::Address(..) | Word::Handle(_) => {
                    return trap("a reserved register is not zero");
                }
                _ => return unsupported("a reserved register is not known"),
            }
        }
        Ok(())
    }

    /// Require the arithmetic failure mode that traps.
    fn trapping(&self, path: &Path, reserved: &[usize]) -> Stepped<()> {
        self.zeros(path, reserved)?;
        match path.get(14)? {
            Word::Const(0) => Ok(()),
            Word::Const(1) => unsupported("a recoverable numeric operation"),
            Word::Const(_) => trap("an unknown numeric failure mode"),
            _ => unsupported("the numeric failure mode is not known"),
        }
    }

    // ----- numbers ------------------------------------------------------------------------------

    fn number_result(&self, path: &mut Path, ty: &Type, value: Poly) -> Stepped<()> {
        self.publish(path, kind_of(ty)?, value);
        // The status register reports success.
        path.set(11, Word::Const(0));
        Ok(())
    }

    fn numeric(&mut self, path: &mut Path, operation: Numeric) -> Stepped<()> {
        match operation {
            Numeric::Arithmetic(op, left, right, result) => {
                let a = self.typed(path, 10, kind_of(&left)?)?;
                let b = self.typed(path, 11, kind_of(&right)?)?;
                self.trapping(path, &[12, 13])?;
                let value = self.machine.arithmetic(
                    &mut path.state,
                    op,
                    (&left, a),
                    (&right, b),
                    &result,
                )?;
                self.number_result(path, &result, value)
            }
            Numeric::Compare(op, ty) => {
                let a = self.typed(path, 10, kind_of(&ty)?)?;
                let b = self.typed(path, 11, kind_of(&ty)?)?;
                let arena = &mut self.machine.arena;
                let formula = match op {
                    BinaryOp::Eq => arena.eq(&a, &b),
                    BinaryOp::Ne => {
                        let same = arena.eq(&a, &b);
                        arena.not(same)
                    }
                    BinaryOp::Lt => arena.lt(&a, &b),
                    BinaryOp::Le => arena.le(&a, &b),
                    BinaryOp::Gt => arena.lt(&b, &a),
                    _ => arena.le(&b, &a),
                };
                let word = self.truth(formula);
                path.set(10, word);
                Ok(())
            }
            Numeric::Negate(ty) => {
                let value = self.typed(path, 10, kind_of(&ty)?)?.neg();
                self.trapping(path, &[11, 12, 13])?;
                self.machine
                    .domain(&mut path.state, &ty, &value, "negation");
                self.number_result(path, &ty, value)
            }
            Numeric::Convert(from, to) => {
                let value = Value::Scalar(self.typed(path, 10, kind_of(&from)?)?);
                if matches!((&from, &to), (Type::Decimal | Type::Int, Type::Quantity))
                    && path.get(14)? == &Word::Const(NUMERIC_FAILURE_STATUS)
                {
                    self.zeros(path, &[11, 12, 13])?;
                    // ABI V1 uses a zero pointer and a nonzero status for a
                    // negative canonical input. This path does not trap.
                    let units = self.machine.to_units(&from, value.scalar()?);
                    let valid = self.machine.arena.le(&Poly::zero(), &units);
                    if self.decide(path, valid)? {
                        return self.number_result(path, &to, units);
                    }
                    path.set(10, Word::Const(0));
                    path.set(11, Word::Const(NumericFaultV1::NegativeQuantity.tag()));
                    return Ok(());
                }
                // Conversions that cannot fail take no failure mode.
                if !matches!(
                    (&from, &to),
                    (Type::Int, Type::Decimal) | (Type::Quantity, Type::Decimal)
                ) {
                    self.trapping(path, &[11, 12, 13])?;
                }
                let value = self.machine.cast(&mut path.state, &from, &to, &value)?;
                self.number_result(path, &to, value.scalar()?.clone())
            }
            Numeric::Wrap(op) => {
                let a = self.typed(path, 10, PointerType::Int)?;
                let b = self.typed(path, 11, PointerType::Int)?;
                let exact = match op {
                    BinaryOp::Add => a.add(&b),
                    BinaryOp::Sub => a.sub(&b),
                    _ => a.mul(&b),
                };
                let value = builtins::wrap(self.machine, &mut path.state, exact);
                self.number_result(path, &Type::Int, value.scalar()?.clone())
            }
            Numeric::WrapNegate => {
                let exact = self.typed(path, 10, PointerType::Int)?.neg();
                let value = builtins::wrap(self.machine, &mut path.state, exact);
                self.number_result(path, &Type::Int, value.scalar()?.clone())
            }
            Numeric::Choose { smaller } => {
                let a = self.typed(path, 10, PointerType::Int)?;
                let b = self.typed(path, 11, PointerType::Int)?;
                self.trapping(path, &[12, 13])?;
                let value = builtins::select(self.machine, &a, &b, smaller);
                self.number_result(path, &Type::Int, value)
            }
            Numeric::Absolute => {
                let a = self.typed(path, 10, PointerType::Int)?;
                self.trapping(path, &[11, 12, 13])?;
                let value = builtins::select(self.machine, &a, &a.neg(), false);
                self.machine
                    .domain(&mut path.state, &Type::Int, &value, "absolute value");
                self.number_result(path, &Type::Int, value)
            }
            Numeric::Mean => {
                let a = self.typed(path, 10, PointerType::Int)?;
                let b = self.typed(path, 11, PointerType::Int)?;
                self.trapping(path, &[12, 13])?;
                let half = self.machine.arena.div(a.add(&b), Poly::int(2));
                self.number_result(path, &Type::Int, Poly::term(half))
            }
            Numeric::DivCeil => {
                let a = self.typed(path, 10, PointerType::Int)?;
                let b = self.typed(path, 11, PointerType::Int)?;
                self.trapping(path, &[12, 13])?;
                builtins::nonzero(self.machine, &mut path.state, &b);
                let values = [Value::Scalar(a), Value::Scalar(b)];
                let value =
                    self.machine
                        .opaque(&mut path.state, "div_ceil", &values, &Type::Int)?;
                self.number_result(path, &Type::Int, value.scalar()?.clone())
            }
            Numeric::DecimalToInt(intrinsic) => {
                let mut values = vec![Value::Scalar(self.typed(path, 10, PointerType::Decimal)?)];
                if intrinsic == CompilerIntrinsic::DecimalToIntRound {
                    self.zeros(path, &[11, 12])?;
                    let mode = rounding_mode(path, 13)?;
                    if !matches!(mode.as_constant(), Some(c) if c.is_integer() && matches!(u8::try_from(c.numer()), Ok(0..=6)))
                    {
                        return unsupported(
                            "a nonconstant or invalid decimal-to-int rounding mode",
                        );
                    }
                    values.push(Value::Scalar(mode));
                }
                let value = builtins::rounded(
                    self.machine,
                    &mut path.state,
                    intrinsic,
                    &values,
                    &Type::Int,
                )?;
                self.number_result(path, &Type::Int, value.scalar()?.clone())
            }
            Numeric::Function(builtin) => {
                let mut values = vec![Value::Scalar(self.typed(path, 10, PointerType::Int)?)];
                if builtin == Builtin::Isqrt {
                    self.trapping(path, &[11, 12, 13])?;
                } else {
                    values.push(Value::Scalar(self.typed(path, 11, PointerType::Int)?));
                    self.trapping(path, &[12, 13])?;
                }
                let value = builtins::function(
                    self.machine,
                    &mut path.state,
                    builtin,
                    &values,
                    &Type::Int,
                )?;
                self.number_result(path, &Type::Int, value.scalar()?.clone())
            }
            Numeric::Round(intrinsic, left, right, result) => {
                let a = self.typed(path, 10, kind_of(&left)?)?;
                let b = self.typed(path, 11, kind_of(&right)?)?;
                let scale = self.typed(path, 12, PointerType::Int)?;
                let mode = rounding_mode(path, 13)?;
                self.trapping(path, &[])?;
                let values = [a, b, scale, mode].map(Value::Scalar);
                let value =
                    builtins::rounded(self.machine, &mut path.state, intrinsic, &values, &result)?;
                self.number_result(path, &result, value.scalar()?.clone())
            }
            Numeric::MultiplyRound(intrinsic, ty) => {
                let value = self.typed(path, 10, kind_of(&ty)?)?;
                let multiplier = self.typed(path, 11, PointerType::Decimal)?;
                let divisor = self.typed(path, 12, PointerType::Decimal)?;
                let scale = self.typed(path, 13, PointerType::Int)?;
                let mode = rounding_mode(path, 14)?;
                self.zeros(path, &[15])?;
                let values = [value, multiplier, divisor, scale, mode].map(Value::Scalar);
                let value =
                    builtins::rounded(self.machine, &mut path.state, intrinsic, &values, &ty)?;
                self.number_result(path, &ty, value.scalar()?.clone())
            }
            Numeric::FromWord { signed } => {
                let value = match path.get(10)? {
                    Word::Const(word) if signed => Poly::int(word.cast_signed()),
                    Word::Const(word) => Poly::constant(Rational::from(BigInt::from(*word))),
                    Word::Number(value) => value.clone(),
                    Word::Unsigned(value) if !signed => value.clone(),
                    Word::Bool(formula) => {
                        let formula = *formula;
                        self.machine.arena.ite(formula, Poly::int(1), Poly::zero())
                    }
                    _ => return unsupported("an address is converted to a number"),
                };
                self.number_result(path, &Type::Int, value)
            }
            Numeric::ToWord { signed } => {
                let value = self.typed(path, 10, PointerType::Int)?;
                self.trapping(path, &[11, 12, 13])?;
                let Some(constant) = value.as_constant().map(|value| value.numer().clone()) else {
                    let word = self.enumerated(path, &value, ENUMERATED)?;
                    path.set(10, Word::Const(word));
                    path.set(11, Word::Const(0));
                    return Ok(());
                };
                let word = if signed {
                    i64::try_from(&constant).map(i64::cast_unsigned).ok()
                } else {
                    u64::try_from(&constant).ok()
                };
                let Some(word) = word else {
                    return trap("a number does not fit a machine word");
                };
                path.set(10, Word::Const(word));
                path.set(11, Word::Const(0));
                Ok(())
            }
        }
    }

    /// The value of a number that is not constant, one path per value.
    ///
    /// Addresses are concrete, so a number that becomes a machine word, such as a list position
    /// or length, is split into the values `0..=largest`. The path where it is none of them is
    /// kept only when the kernel proves that its facts are contradictory; the comparison proves it
    /// again and reports the certificate.
    pub(super) fn enumerated(&mut self, path: &Path, value: &Poly, largest: u64) -> Stepped<u64> {
        let mut undecided = None;
        for candidate in 0..=largest {
            let number = i64::try_from(candidate).unwrap_or(i64::MAX);
            if excluded(&self.machine.arena, &path.state.path, value, number) {
                continue;
            }
            let here = self.machine.arena.eq(value, &Poly::int(number));
            match self.decided(path, here) {
                Some(true) => return Ok(candidate),
                Some(false) => {}
                None => {
                    undecided.get_or_insert(here);
                }
            }
        }
        if let Some(here) = undecided {
            return Err(Stop::Fork(here));
        }
        // The facts about the number alone usually suffice, and other facts, such as what a page
        // says about its whole map, only lengthen the search.
        let falsity = self.machine.arena.falsity();
        let about = about(&self.machine.arena, &path.state.path, value);
        for facts in [about, path.state.path.clone()] {
            let obligation = Obligation {
                assumptions: facts.clone(),
                goal: falsity,
            };
            let verdict = kotodama_verify::prove(
                &mut self.machine.arena,
                &obligation,
                super::compare::LIMITS,
            );
            if let kotodama_verify::Verdict::Proved(_) = verdict {
                return Err(Stop::Unreachable {
                    reason: format!("a number that becomes a machine word is in 0..={largest}"),
                    facts,
                });
            }
        }
        unsupported("a number that is not constant becomes a machine word")
    }

    fn context(&mut self, path: &mut Path, builtin: Builtin, ty: &Type) -> Stepped<()> {
        let label = builtin.source_name();
        let value = self.machine.opaque(&mut path.state, label, &[], ty)?;
        let value = value.scalar()?.clone();
        if *ty == Type::Int {
            let nonnegative = self.machine.arena.le(&Poly::zero(), &value);
            path.state.path.push(nonnegative);
            path.set(10, Word::Unsigned(value));
        } else {
            self.publish(path, kind_of(ty)?, value);
        }
        Ok(())
    }

    // ----- durable state ------------------------------------------------------------------------

    /// Durable path in a register: a declared scalar, or a key of a declared map.
    fn durable(&mut self, path: &Path, register: usize) -> Stepped<(String, Option<Vec<Poly>>)> {
        let (state, key) = self.located(path, register)?;
        let declared = path.state.durable.maps.contains_key(&state);
        let scalar = path.state.durable.scalars.contains_key(&state);
        match (declared, scalar, &key) {
            (true, _, Some(_)) | (false, true, None) => Ok((state, key)),
            (true, _, None) | (false, true, Some(_)) => trap("a path does not fit its declaration"),
            (false, false, _) => trap("a path names no declared state"),
        }
    }

    /// The state a path in a register names, and the map key if it names one.
    fn located(&self, path: &Path, register: usize) -> Stepped<(String, Option<Vec<Poly>>)> {
        Ok(match path.get(register)? {
            Word::Handle(handle) => match handle.as_ref() {
                Handle::Path { state, key } => (state.clone(), key.clone()),
                Handle::Literal {
                    kind: PointerType::NoritoBytes,
                    payload,
                } => match decode_canonical_norito::<StatePath>(payload) {
                    Ok(literal) if literal.as_ref().contains('/') => {
                        return unsupported("a literal path of a map entry");
                    }
                    Ok(literal) => (literal.as_ref().to_owned(), None),
                    Err(_) => return trap("a state path is not canonical"),
                },
                Handle::Literal { .. } | Handle::Scalar { .. } => {
                    return trap("a state path has another type");
                }
                Handle::Record { .. } | Handle::Cursor { .. } | Handle::Page { .. } => {
                    return unsupported("a state record, cursor or page is used as a path");
                }
            },
            word => return not_a_pointer(word, "a state path"),
        })
    }

    /// Source type of a durable value.
    fn declared(&self, state: &str) -> Stepped<Type> {
        let mut found = None;
        declared_state(self.machine.program, &mut |name, ty| {
            if name == state {
                found = Some(match ty {
                    Type::StateMap(_, value) => (**value).clone(),
                    ty => ty.clone(),
                });
            }
            Ok(())
        })?;
        found.ok_or_else(|| Stop::Unsupported(format!("`{state}` is not declared")))
    }

    fn declared_schema(&self, state: &str) -> Stepped<StateValueSchemaV1> {
        let ty = self.declared(state)?;
        crate::abi_schema::state_value_schema(&ty)
            .ok_or_else(|| Stop::Unsupported(format!("`{state}` has no state schema")))
    }

    /// Only combine canonical scalar envelopes of the same pointer type.
    /// Other representations retain both alternatives until a register read.
    pub(super) fn select_scalar(
        &mut self,
        yes: FormulaId,
        left: &Word,
        right: &Word,
    ) -> Option<Word> {
        let (Word::Handle(a), Word::Handle(b)) = (left, right) else {
            return None;
        };
        let kind = envelope_kind(a)?;
        // A transfer destination can select between two account
        // envelopes. Never fold opaque handles or mix pointer kinds.
        let account = self.machine.join_effects
            && kind == PointerType::AccountId
            && matches!(a.as_ref(), Handle::Scalar { .. })
            && matches!(b.as_ref(), Handle::Scalar { .. });
        if !account
            && !matches!(
                kind,
                PointerType::Int | PointerType::Quantity | PointerType::Decimal
            )
        {
            return None;
        }
        let x = self.scalar(a, kind).ok()??;
        let y = self.scalar(b, kind).ok()??;
        Some(Word::scalar(kind, self.machine.arena.ite(yes, x, y)))
    }

    fn state_get(&mut self, path: &mut Path) -> Stepped<()> {
        let (state, key) = self.durable(path, 10)?;
        let schema = self.declared_schema(&state)?;
        let value = match key {
            None => path
                .present
                .get(&state)
                .copied()
                .unwrap_or(false)
                .then(|| path.state.durable.scalars[&state].clone()),
            Some(key) => {
                let mut facts = Vec::new();
                let map = path.state.durable.maps[&state].clone();
                let (present, value) = map.get(&mut self.machine.arena, &key, &mut facts)?;
                remember(path, facts);
                self.decide(path, present)?.then_some(value)
            }
        };
        let word = match value {
            Some(value) => Word::handle(Handle::Record { schema, value }),
            None => Word::Const(0),
        };
        path.set(10, word);
        Ok(())
    }

    fn state_set(&mut self, path: &mut Path) -> Stepped<()> {
        let (state, key) = self.durable(path, 10)?;
        let schema = self.declared_schema(&state)?;
        let value = self.record(path, 11, &schema)?;
        match key {
            None => {
                path.present.insert(state.clone(), true);
                path.state.durable.scalars.insert(state, value);
            }
            Some(key) => {
                let updated =
                    path.state.durable.maps[&state].set(&mut self.machine.arena, &key, &value)?;
                path.state.durable.maps.insert(state, updated);
            }
        }
        Ok(())
    }

    fn state_del(&mut self, path: &mut Path) -> Stepped<()> {
        let (state, key) = self.durable(path, 10)?;
        match key {
            None => {
                path.present.insert(state, false);
            }
            Some(key) => {
                let removed = path.state.durable.maps[&state].remove(&mut self.machine.arena, &key);
                path.state.durable.maps.insert(state, removed);
            }
        }
        Ok(())
    }

    fn state_has(&mut self, path: &mut Path) -> Stepped<()> {
        let (state, key) = self.durable(path, 10)?;
        let word = match key {
            None => Word::Const(u64::from(
                path.present.get(&state).copied().unwrap_or(false),
            )),
            Some(key) => {
                let mut facts = Vec::new();
                let present = path.state.durable.maps[&state].contains(
                    &mut self.machine.arena,
                    &key,
                    &mut facts,
                );
                remember(path, facts);
                self.truth(present)
            }
        };
        path.set(10, word);
        Ok(())
    }

    // ----- scans --------------------------------------------------------------------------------

    /// A bounded scan of a declared map: the page the source reads, with the host's checks of the
    /// limit, the reserved registers and the continuation. Its length and whether it continues are
    /// decided first, one path each; how many positions it examined is not modelled.
    fn scan(&mut self, path: &mut Path) -> Stepped<()> {
        let (state, key) = self.located(path, 10)?;
        if key.is_some() || !path.state.durable.maps.contains_key(&state) {
            return trap("a scan names no declared map");
        }
        let Word::Const(limit) = *path.get(12)? else {
            return unsupported("a page limit is not constant");
        };
        let Some(limit) = u8::try_from(limit)
            .ok()
            .filter(|limit| (1..=64).contains(limit))
        else {
            return trap("a page limit is outside 1..=64");
        };
        self.zeros(path, &[13, 14, 15])?;
        let cursor_key = self.cursor_key(&state)?;
        let after = match path.get(11)? {
            Word::Const(0) => None,
            Word::Handle(handle) => match handle.as_ref() {
                Handle::Cursor { key, value } if *key == cursor_key => Some(value.clone()),
                Handle::Cursor { .. } => {
                    return trap("a continuation is one of another key schema");
                }
                Handle::Scalar { kind, .. } | Handle::Literal { kind, .. }
                    if *kind != PointerType::NoritoBytes =>
                {
                    return trap("a continuation has another pointer type");
                }
                _ => return unsupported("bytes not known to be a continuation are used as one"),
            },
            word => return not_a_pointer(word, "a continuation"),
        };
        let map = path.state.durable.maps[&state].clone();
        let (page, facts) = self.machine.scan(&map, &state, after.as_ref(), limit)?;
        remember(path, facts);
        let Value::Product(parts) = &page else {
            return unsupported("a page of unexpected shape");
        };
        let [
            Value::List { len, items },
            Value::Option {
                some: continues,
                payload: cursor,
            },
        ] = parts.as_slice()
        else {
            return unsupported("a page of unexpected shape");
        };
        let len = self.length(path, len, limit)?;
        let continues = self.decide(path, *continues)?;
        // Every decision is made, so the check is recorded once on each path.
        if let Some(after) = &after {
            self.machine
                .accept_continuation(&mut path.state, &state, after);
        }
        let keys = items
            .iter()
            .map(|item| match item {
                Value::Product(pair) if pair.len() == 2 => Ok(pair[0].clone()),
                _ => unsupported("a page item that is not a key and a value"),
            })
            .collect::<Stepped<Vec<_>>>()?;
        let next = if continues {
            Word::handle(Handle::Cursor {
                key: cursor_key,
                value: cursor.scalar()?.clone(),
            })
        } else {
            Word::Const(0)
        };
        path.set(10, Word::handle(Handle::Page { state, len, keys }));
        path.set(11, next);
        path.set(12, Word::Const(u64::try_from(len).unwrap_or(u64::MAX)));
        path.set(13, Word::Unspecified);
        Ok(())
    }

    /// The key at a position of a page, as a state record of its map's key schema, or null after
    /// the page's last key.
    fn key_at(&mut self, path: &mut Path) -> Stepped<()> {
        let page = match path.get(10)? {
            Word::Handle(handle) => match handle.as_ref() {
                Handle::Page { state, len, keys } => (state.clone(), *len, keys.clone()),
                _ => return unsupported("bytes not known to be a page are read as one"),
            },
            word => return not_a_pointer(word, "a page"),
        };
        let (state, len, keys) = page;
        if self.name(path, 11)? != state {
            return unsupported("a page is read as one of another map");
        }
        let Word::Const(index) = *path.get(12)? else {
            return unsupported("a page position is not constant");
        };
        let key = usize::try_from(index)
            .ok()
            .filter(|index| *index < len)
            .and_then(|index| keys.get(index));
        let word = match key {
            Some(key) => {
                let ty = path.state.durable.maps[&state].key.clone();
                let Some(schema) = crate::abi_schema::state_value_schema(&ty) else {
                    return unsupported("a map key has no schema");
                };
                Word::handle(Handle::Record {
                    schema,
                    value: key.clone(),
                })
            }
            None => Word::Const(0),
        };
        path.set(10, word);
        Ok(())
    }

    /// Hash of the key schema of a declared map of the artifact, which its continuations carry.
    fn cursor_key(&self, state: &str) -> Stepped<[u8; 32]> {
        let declared = self
            .image
            .interface
            .states
            .iter()
            .find(|declared| declared.name == state)
            .map(|declared| &declared.ty);
        let Some(EmbeddedStateType::StateMap { key, .. }) = declared else {
            return unsupported(format!("`{state}` is not a map the artifact declares"));
        };
        let schema = ivm_abi::state_value::state_map_key_schema_v1(key)
            .map_err(|_| Stop::Unsupported("a map key has no key schema".to_owned()))?;
        Ok(super::layout::cursor_key(&schema)?)
    }

    /// The state record in a register, which must have this schema.
    fn record(
        &mut self,
        path: &Path,
        register: usize,
        expected: &StateValueSchemaV1,
    ) -> Stepped<Value> {
        match path.get(register)? {
            Word::Handle(handle) => match handle.as_ref() {
                Handle::Record { schema, value } => {
                    if schema == expected {
                        Ok(value.clone())
                    } else {
                        trap("a state record has another schema")
                    }
                }
                Handle::Literal {
                    kind: PointerType::NoritoBytes,
                    payload,
                } => self.literal_record(&payload.clone(), expected),
                Handle::Scalar { .. } | Handle::Literal { .. } => {
                    trap("a state record has another type")
                }
                Handle::Path { .. } | Handle::Cursor { .. } | Handle::Page { .. } => {
                    unsupported("a state path, cursor or page is used as a record")
                }
            },
            word => not_a_pointer(word, "a state record"),
        }
    }

    /// Value of a literal state record.
    fn literal_record(&mut self, payload: &[u8], expected: &StateValueSchemaV1) -> Stepped<Value> {
        let Ok(schema) = encode_canonical_norito(expected) else {
            return unsupported("a state schema has no canonical encoding");
        };
        let record = match norito::decode_canonical::<StateValueRecordV1>(payload) {
            Ok(record) if record.schema_hash == state_value_schema_hash_v1(&schema) => record,
            _ => return trap("a state record is not canonical or has another schema"),
        };
        if !expected.validate_atoms(&record.atoms) {
            return trap("a state record does not fit its schema");
        }
        let layout = Layout::of_state(&expected.nodes)?;
        let mut atoms = record.atoms.iter();
        let value = self.atoms(&layout, &mut atoms)?;
        if atoms.next().is_some() {
            return unsupported("a state record has trailing values");
        }
        Ok(value)
    }

    /// Value of the next atoms of a literal record.
    fn atoms(
        &mut self,
        layout: &Layout,
        atoms: &mut dyn Iterator<Item = &StateValueAtomV1>,
    ) -> Stepped<Value> {
        if let Layout::Product(fields) = layout {
            return Ok(Value::Product(
                fields
                    .iter()
                    .map(|field| self.atoms(field, atoms))
                    .collect::<Stepped<_>>()?,
            ));
        }
        if *layout == (Layout::Unit { product: true }) {
            return Ok(Value::Product(Vec::new()));
        }
        Ok(match (layout, atoms.next()) {
            (Layout::Unit { .. }, Some(StateValueAtomV1::Unit)) => Value::Unit,
            (Layout::Bool, Some(StateValueAtomV1::Bool(value))) => {
                Value::Bool(self.machine.arena.boolean(*value))
            }
            (
                Layout::Code(_),
                Some(StateValueAtomV1::ErrorCode(code) | StateValueAtomV1::EnumCode(code)),
            ) => Value::Scalar(Poly::int(i64::from(*code))),
            (Layout::Pointer(kind), Some(StateValueAtomV1::Pointer(envelope))) => {
                let Ok(envelope) = ivm_abi::pointer_abi::validate_tlv_bytes(envelope) else {
                    return trap("a stored pointer is not canonical");
                };
                if envelope.type_id != *kind {
                    return trap("a stored pointer has another type");
                }
                Value::Scalar(self.literal(*kind, envelope.payload)?)
            }
            (Layout::Option(some), Some(StateValueAtomV1::Tag(tag))) => Value::Option {
                some: self.machine.arena.boolean(*tag),
                payload: Box::new(if *tag {
                    self.atoms(some, atoms)?
                } else {
                    some.placeholder(&mut self.machine.arena)
                }),
            },
            (Layout::List { element, capacity }, Some(StateValueAtomV1::List(stored))) => {
                if stored.len() > usize::from(*capacity) {
                    return trap("a stored list is longer than its capacity");
                }
                let mut items = Vec::with_capacity(usize::from(*capacity));
                for item in stored {
                    let mut slot = item.iter();
                    items.push(self.atoms(element, &mut slot)?);
                    if slot.next().is_some() {
                        return unsupported("a stored list element has trailing values");
                    }
                }
                for _ in stored.len()..usize::from(*capacity) {
                    items.push(element.placeholder(&mut self.machine.arena));
                }
                let len = i64::try_from(stored.len())
                    .map_err(|_| Stop::Unsupported("a stored list is too long".to_owned()))?;
                Value::List {
                    len: Poly::int(len),
                    items,
                }
            }
            (Layout::Result(ok, error), Some(StateValueAtomV1::Tag(tag))) => {
                let (value, error) = if *tag {
                    (
                        self.atoms(ok, atoms)?,
                        error.placeholder(&mut self.machine.arena),
                    )
                } else {
                    (
                        ok.placeholder(&mut self.machine.arena),
                        self.atoms(error, atoms)?,
                    )
                };
                Value::Result {
                    ok: self.machine.arena.boolean(*tag),
                    value: Box::new(value),
                    error: Box::new(error),
                }
            }
            _ => return unsupported("a state record of unknown shape"),
        })
    }

    fn value_encode(&mut self, path: &mut Path) -> Stepped<()> {
        let schema = self.schema(path, 10)?;
        let layout = Layout::of_state(&schema.nodes)?;
        let Word::Const(count) = *path.get(12)? else {
            return unsupported("the width of a state value is not constant");
        };
        let width = layout.width();
        if usize::try_from(count).ok() != Some(width) {
            return trap("a state value has another width");
        }
        let Word::Address(space, start) = *path.get(11)? else {
            return unsupported("a value table is not an address");
        };
        let words = self.table(path, space, start, width)?;
        let value = self.decode(path, &layout, &mut words.into_iter())?;
        path.set(10, Word::handle(Handle::Record { schema, value }));
        Ok(())
    }

    fn value_decode(&mut self, path: &mut Path) -> Stepped<()> {
        let schema = self.schema(path, 10)?;
        let layout = Layout::of_state(&schema.nodes)?;
        let value = self.record(path, 11, &schema)?;
        let mut words = Vec::new();
        self.encode(path, &layout, &value, &mut words)?;
        // The table is the payload of a host-owned envelope whose first word is its header.
        let bytes = i64::try_from(words.len() + 1)
            .map_err(|_| Stop::Unsupported("a value table is too large".to_owned()))?
            * WORD;
        let region = path.allocate(Access::ReadOnly, bytes);
        for (index, word) in (1_i64..).zip(words) {
            path.regions[region].words.insert(index * WORD, word);
        }
        path.set(10, Word::Address(Space::Region(region), 0));
        Ok(())
    }

    fn map_path(&mut self, path: &mut Path) -> Stepped<()> {
        let state = self.name(path, 10)?;
        let Some(map) = path.state.durable.maps.get(&state) else {
            return trap("a map path names no declared map");
        };
        let Some(schema) = crate::abi_schema::state_value_schema(&map.key) else {
            return unsupported("a map key has no schema");
        };
        let value = self.record(path, 11, &schema)?;
        let mut key = Vec::new();
        value
            .key(&mut self.machine.arena, &mut key)
            .map_err(|Unsupported(reason)| Stop::Unsupported(reason))?;
        path.set(
            10,
            Word::handle(Handle::Path {
                state,
                key: Some(key),
            }),
        );
        Ok(())
    }

    // ----- other --------------------------------------------------------------------------------

    /// Equality of two envelopes.
    fn envelope_equality(&mut self, path: &mut Path) -> Stepped<()> {
        let word = match (path.get(10)?.clone(), path.get(11)?.clone()) {
            (Word::Const(0), Word::Const(0)) => Word::Const(1),
            (Word::Const(0), Word::Handle(_)) | (Word::Handle(_), Word::Const(0)) => Word::Const(0),
            (Word::Handle(a), Word::Handle(b)) => {
                let (Some(left), Some(right)) = (envelope_kind(&a), envelope_kind(&b)) else {
                    return unsupported(
                        "the bytes of a state record, path, cursor or page are compared",
                    );
                };
                if left == right {
                    let (Some(a), Some(b)) = (self.scalar(&a, left)?, self.scalar(&b, right)?)
                    else {
                        return unsupported("envelopes without a value are compared");
                    };
                    let same = self.machine.arena.eq(&a, &b);
                    self.truth(same)
                } else {
                    Word::Const(0)
                }
            }
            _ => return unsupported("something that is not a typed pointer is compared"),
        };
        path.set(10, word);
        Ok(())
    }

    /// Emission of a declared event, queued with the instructions.
    fn event(&mut self, path: &mut Path) -> Stepped<()> {
        let Word::Const(ordinal) = *path.get(10)? else {
            return unsupported("the event is not constant");
        };
        let event = usize::try_from(ordinal)
            .ok()
            .and_then(|ordinal| self.image.interface.events.get(ordinal));
        let Some(event) = event else {
            return trap("the event is not declared");
        };
        let layout = Layout::of_entry(&event.payload_type.nodes)?;
        let (Word::Address(space, start), Word::Const(count)) = (path.get(11)?, path.get(12)?)
        else {
            return unsupported("an event record is not a table");
        };
        let (space, start) = (*space, *start);
        if usize::try_from(*count).ok() != Some(layout.width()) {
            return trap("an event record has another width");
        }
        let words = self.table(path, space, start, layout.width())?;
        let value = self.decode(path, &layout, &mut words.into_iter())?;
        let Ok(ordinal) = i64::try_from(ordinal) else {
            return trap("the event is not declared");
        };
        let mut leaves = vec![Poly::int(ordinal)];
        value.leaves(&mut self.machine.arena, &mut leaves)?;
        path.state
            .durable
            .ledger
            .queue(&mut self.machine.arena, "event", &leaves);
        Ok(())
    }

    /// Construction of a JSON value.
    fn json(&mut self, path: &mut Path) -> Stepped<()> {
        let payload = self.literal_payload(path, 10, PointerType::NoritoBytes)?;
        let schema = match decode_canonical_norito::<JsonConstructionSchemaV1>(&payload) {
            Ok(schema) if schema.validate() => schema,
            _ => return trap("a JSON schema is not canonical"),
        };
        let (Word::Address(space, start), Word::Const(count)) = (path.get(11)?, path.get(12)?)
        else {
            return unsupported("a JSON record is not a table");
        };
        let (space, start) = (*space, *start);
        let width = schema.word_count().unwrap_or(0);
        if usize::try_from(*count).ok() != Some(width) {
            return trap("a JSON record has another width");
        }
        let words = self.table(path, space, start, width)?;
        let mut nodes = schema.nodes.iter();
        let (value, _) = self.json_node(path, &mut nodes, &mut words.into_iter())?;
        self.publish(path, PointerType::Json, value.scalar()?.clone());
        Ok(())
    }

    /// Value and shape of one node of a JSON construction.
    fn json_node(
        &mut self,
        path: &mut Path,
        nodes: &mut dyn Iterator<Item = &JsonConstructionNodeV1>,
        words: &mut dyn Iterator<Item = Word>,
    ) -> Stepped<(Value, String)> {
        let (kind, count) = match nodes.next() {
            Some(JsonConstructionNodeV1::Value { schema }) => {
                let layout = Layout::of_state(&schema.nodes)?;
                let value = self.decode(path, &layout, words)?;
                return Ok((value, builtins::schema_label(&schema.nodes)));
            }
            Some(JsonConstructionNodeV1::Object { keys }) => {
                (format!("json_object:{}", keys.join("\u{1f}")), keys.len())
            }
            Some(JsonConstructionNodeV1::Array { arity }) => {
                ("json_array".to_owned(), usize::from(*arity))
            }
            None => return unsupported("a JSON schema is incomplete"),
        };
        let mut values = Vec::new();
        let mut shapes = Vec::new();
        for _ in 0..count {
            let (value, shape) = self.json_node(path, nodes, words)?;
            values.push(value);
            shapes.push(shape);
        }
        let label = builtins::with_types(&kind, &shapes);
        let value = builtins::json(self.machine, &mut path.state, &label, &values)?;
        let shape = builtins::schema_label(&[StateValueNodeV1::Leaf(StateValueKindV1::Json)]);
        Ok((value, shape))
    }

    /// Consecutive words of a guest table.
    fn table(&self, path: &Path, space: Space, start: i64, width: usize) -> Stepped<Vec<Word>> {
        (0..width)
            .map(|index| {
                let offset = i64::try_from(index)
                    .ok()
                    .and_then(|index| index.checked_mul(WORD))
                    .ok_or_else(|| Stop::Unsupported("a value table is too large".to_owned()))?;
                let word = self.load(path, space, checked_offset(start, offset)?)?;
                path.observed(&word).cloned()
            })
            .collect()
    }

    /// Rejection with a nominal error.
    fn abort(&mut self, path: &mut Path) -> Stepped<End> {
        self.zeros(path, &[12, 13, 14, 15])?;
        let payload = self.literal_payload(path, 10, PointerType::NoritoBytes)?;
        let Ok(descriptor) = decode_canonical_norito::<ContractErrorTypeDescriptor>(&payload)
        else {
            return trap("an error descriptor is not canonical");
        };
        if !descriptor.validate() || !self.image.interface.error_types.contains(&descriptor) {
            return trap("an error type is not declared");
        }
        let code = match path.get(11)? {
            Word::Const(code) => Poly::constant(Rational::from(BigInt::from(*code))),
            Word::Number(code) => code.clone(),
            _ => return unsupported("the error code is not a number"),
        };
        let cases = descriptor
            .variants
            .iter()
            .map(|variant| {
                self.machine
                    .arena
                    .eq(&code, &Poly::int(i64::from(variant.code)))
            })
            .collect();
        let known = self.machine.arena.or(cases);
        if !self.decide(path, known)? {
            return trap("an error code is not declared");
        }
        Ok(End::Reject {
            path: path.state.path.clone(),
            identity: descriptor.identity,
            code,
            at: path.at,
        })
    }
}

/// Code of a rounding mode.
fn rounding_mode(path: &Path, register: usize) -> Stepped<Poly> {
    match path.get(register)? {
        Word::Const(mode @ 0..=6) => Ok(Poly::int(mode.cast_signed())),
        Word::Const(_) => trap("an unknown rounding mode"),
        Word::Number(mode) => Ok(mode.clone()),
        _ => unsupported("the rounding mode is not a number"),
    }
}

/// A word that should be a typed pointer and is not. Only zero is certainly no pointer.
fn not_a_pointer<T>(word: &Word, what: &str) -> Stepped<T> {
    match word {
        Word::Const(0) => trap(format!("{what} is null")),
        Word::Const(_) => unsupported(format!("{what} is a constant address")),
        _ => unsupported(format!("{what} is not known")),
    }
}

/// Pointer type of an envelope with a scalar value.
fn envelope_kind(handle: &Handle) -> Option<PointerType> {
    match handle {
        Handle::Scalar { kind, .. } | Handle::Literal { kind, .. } => Some(*kind),
        Handle::Record { .. }
        | Handle::Path { .. }
        | Handle::Cursor { .. }
        | Handle::Page { .. } => None,
    }
}

/// Add facts a path does not have yet.
fn remember(path: &mut Path, facts: Vec<kotodama_verify::term::FormulaId>) {
    for fact in facts {
        if !path.state.path.contains(&fact) {
            path.state.path.push(fact);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocation_alignment_is_checked_before_signed_conversion() {
        for (request, expected) in [(0, 0), (1, 8), (8, 8), (9, 16)] {
            assert_eq!(allocation_bytes(request).ok(), Some(expected));
        }
        let last = i64::MAX - (WORD - 1);
        assert_eq!(allocation_bytes(last.unsigned_abs()).ok(), Some(last));
        for size in [last.unsigned_abs() + 1, i64::MAX.unsigned_abs(), u64::MAX] {
            assert!(matches!(allocation_bytes(size), Err(Stop::Trap(_))));
        }
    }

    #[test]
    fn every_modelled_number_is_a_registered_host_call() {
        for number in 0..=0x0001_0200 {
            let modelled =
                numeric(number).is_some() || context(number).is_some() || hash(number).is_some();
            if modelled {
                assert!(syscalls::syscall_name(number).is_some(), "{number:#x}");
            }
        }
        assert!(numeric(syscalls::SYSCALL_INT_ADD).is_some());
        assert!(numeric(syscalls::SYSCALL_STATE_GET).is_none());
    }
}
