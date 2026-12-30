//! Exact reference arithmetic of the production DLMM pool swap.
//!
//! [`PoolState`] models the financial state transitions of the Kotodama
//! DLMM pool. [`ladder_swap_v1`] supplies division witnesses for the private
//! single-LP swap relation. Each private visit retains its original division
//! kinds, order and rounding modes. Their encodings are described on
//! [`DivisionKind`] and in `specs/private_swap.md`.
//!
//! # Numeric model
//!
//! The contract computes with Kotodama V1 `quantity` and `decimal` values
//! (`specs/kotodama_numeric_v1.md`): a value is an integer mantissa times
//! `10^-scale` with `0 <= scale <= 28`. Plain `/` must be exact, and
//! `div_round`/`mul_div_round` form the exact mathematical quotient and round
//! exactly once at the requested scale. Floor and ceiling of a rational number do
//! not depend on how the rational is written, so this crate represents every
//! value as an exact integer numerator over a power of ten ([`ExactDecimal`],
//! [`BinPrice`]) and never uses floating point. Numerators are [`U512`], a
//! minimal fixed-width 512-bit unsigned integer with checked arithmetic (the
//! width of the contract's mantissa domain); nothing wraps.
//!
//! Ledger amounts are `u128` integers in asset minor units: the decimal quantity
//! times `10^scale` of the asset (`0 <= scale <= 28`). Pool parameters that the
//! contract stores as asset-independent `quantity` values (the two minimum
//! reserves and the per-bin liquidity cap) are [`Quantity`] values with their own
//! scale, because the contract compares the same cap against both assets.
//!
//! # Division witnesses
//!
//! A [`DivisionWitness`] records `dividend`, `divisor`, the truncated `quotient`,
//! the `remainder` and the rounded `result`. It satisfies
//! `dividend = quotient * divisor + remainder` with `0 <= remainder < divisor`,
//! and `result = quotient` for [`Rounding::Floor`] while
//! `result = quotient + (remainder != 0)` for [`Rounding::Ceil`]. The dividend
//! and divisor use this crate's fixed representations (listed on each
//! [`DivisionKind`]); the VM may use a different canonical scale for the same
//! operands, which yields the same rounded result.
//!
//! # Bit lengths of intermediates
//!
//! For a single trading visit with amounts and reserves `< 2^128`, asset and quantity scales
//! `<= 28`, `|bin id| <= 200_000`, `0 < bin step <= 100_000` and
//! geometric power `<= 20000`, and `0 <= fee_pips < 10^6`, the maximum bit lengths of every witness component
//! are given by [`DivisionKind::max_dividend_bits`],
//! [`DivisionKind::max_divisor_bits`] and [`DivisionKind::max_result_bits`]:
//!
//! | kind | dividend | divisor | result |
//! | --- | ---: | ---: | ---: |
//! | `BinPrice` | 113 | 35 | 94 |
//! | `ImpactRatio` | 148 | 108 | 69 |
//! | `ImpactBps` | 83 | 40 | 42 |
//! | `GrossLimitToInputScale` | 222 | 94 | 128 |
//! | `NetFromGross`, `FeePaidNet` | 241 | 20 | 222 |
//! | `OutputFromNet` | 408 | 187 | 236 |
//! | `NetForAvailable` | 408 | 187 | 236 |
//! | `GrossFromNet` | 256 | 20 | 256 |
//! | `GrossToInputScale` | 256 | 94 | 256 |
//! | `OutputToOutputScale` | 222 | 94 | 128 |
//!
//! The quotient and remainder never exceed the dividend and divisor lengths
//! respectively. The bounds are derived on [`DivisionKind::max_dividend_bits`]
//! and checked at the extreme parameter corners by the unit tests. Every
//! intermediate fits inside 512 bits (the contract's signed 512-bit mantissa
//! domain has the same width). Within the bounds the only place this crate can
//! overflow on a private ladder is a `u128` ledger total (a reserve plus the input, or the summed
//! output), reported as [`SwapError::Overflow`], never wrapped; inputs beyond
//! the bounds (for example a hand-built [`ExactDecimal`]) also report
//! [`SwapError::Overflow`].
//!
//! The transparent pool indexes bins on deposit, keeps separate fee pots and
//! per-position claims, and admits bounded partial fills. Its model is
//! [`PoolState`]. Requests, payouts and each bin's total custody are bounded
//! to u128 native atoms in this model. Reserves and fee pots split this
//! custody at scale 28. The Kotodama contract supports larger quantities.
//! [`ladder_swap_v1`] uses the same geometric prices and moves in the same
//! direction. Its dense single-LP inventory compounds gross input. When the
//! forward output exactly equals inventory, the private rule charges the
//! full input. The transparent pool uses the inverse ceiling to find the
//! minimum payable gross input for the exhausted bin.

use std::{cmp::Ordering, fmt};

mod uint;

pub use uint::U512;

/// Maximum decimal scale of a Kotodama V1 `decimal`/`quantity`.
pub const MAX_SCALE: u8 = 28;
/// Scale at which the contract rounds its fee, net and gross intermediates.
pub const INTERMEDIATE_SCALE: u32 = 28;
/// Maximum number of indexed bins (`ensure_bin_indexed`, `range(64)` loops).
pub const MAX_INDEXED_BINS: usize = 64;
/// Maximum absolute bin id (`assert_valid_bin_id`).
pub const MAX_ABS_BIN_ID: u32 = 200_000;
/// Maximum bin step (`assert_valid_bin_step`).
pub const MAX_BIN_STEP: u32 = 100_000;
/// Denominator of fees and bin steps (`fee_multiplier`, `bin_price`).
pub const PIPS_DENOMINATOR: u32 = 1_000_000;
/// Scale of the price-impact ratio (`price_impact_bps`).
pub const IMPACT_RATIO_SCALE: u32 = 12;

fn overflow<T>(value: Option<T>) -> Result<T, SwapError> {
    value.ok_or(SwapError::Overflow)
}

fn pow10(exponent: u32) -> Result<U512, SwapError> {
    overflow(U512::checked_pow10(exponent))
}

fn mul(left: &U512, right: &U512) -> Result<U512, SwapError> {
    overflow(left.checked_mul(right))
}

fn num(value: impl Into<U512>) -> U512 {
    value.into()
}

/// Errors on the swap path.
///
/// Contract rejection codes and numeric model errors are listed by [`SwapError::contract_code`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SwapError {
    /// Contract code 2: fee outside `0..1_000_000` pips.
    InvalidFeePips,
    /// Contract code 3: bin step outside `1..=100_000`.
    InvalidBinStep,
    /// Contract code 4: bin id outside the id or geometric power bound.
    InvalidBinId,
    /// Contract code 6: `max_bins_per_swap` outside `1..=64`.
    InvalidMaxBinsPerSwap,
    /// Contract code 7: a non-zero bin cap below the base minimum reserve.
    BinCapBelowBaseFloor,
    /// Contract code 8: a non-zero bin cap below the quote minimum reserve.
    BinCapBelowQuoteFloor,
    /// Contract code 11: more than 64 indexed bins.
    TooManyBins,
    /// Contract code 12: the bin index is not strictly increasing.
    BinIndexCorrupt,
    /// Contract code 13: there is no indexed bin at or beyond the active bin in the walk direction.
    NoExecutableLiquidity,
    /// Contract code 29: the walk charged no input.
    InsufficientInputUsed,
    /// Contract code 30: full fill was required and not all input was used.
    PartialFill,
    /// Contract code 31: the output is below the requested minimum.
    Slippage,
    /// Contract code 36: an input amount not representable at the asset scale, or
    /// a zero input to `swap_exact_in_quote_public`.
    InvalidAmount,
    /// Contract code 40: an asset scale above 28.
    InvalidAssetPrecision,
    /// The deposit has zero value or mints no shares.
    ZeroLiquidity,
    /// The deposit exceeds the tradable base cap.
    BaseReserveCap,
    /// The deposit exceeds the tradable quote cap.
    QuoteReserveCap,
    /// The position is unknown.
    PositionNotFound,
    /// A position is already bound to another bin.
    PositionBinMismatch,
    /// The share burn must be positive.
    InvalidShares,
    /// The share burn exceeds the position balance.
    InsufficientPositionShares,
    /// The deposit mints fewer shares than requested.
    InsufficientSharesOut,
    /// A share redemption pays no whole asset atoms.
    ZeroRemoval,
    /// The deposit places base below active or quote above active.
    WrongSide,
    /// Crate only (no contract code): a [`Quantity`] whose scale exceeds 28.
    QuantityOutOfDomain,
    /// Crate only (no contract code): a `u128` ledger total overflowed. The
    /// contract's 512-bit quantities would not overflow here.
    Overflow,
    /// Crate only (no contract code): an internal accounting invariant failed.
    OutcomeMismatch,
}

impl SwapError {
    /// The contract's `DlmmPoolError` code, or `None` for crate-only errors.
    pub const fn contract_code(self) -> Option<u32> {
        Some(match self {
            Self::InvalidFeePips => 2,
            Self::InvalidBinStep => 3,
            Self::InvalidBinId => 4,
            Self::InvalidMaxBinsPerSwap => 6,
            Self::BinCapBelowBaseFloor => 7,
            Self::BinCapBelowQuoteFloor => 8,
            Self::TooManyBins => 11,
            Self::BinIndexCorrupt => 12,
            Self::NoExecutableLiquidity => 13,
            Self::ZeroLiquidity => 14,
            Self::BaseReserveCap => 15,
            Self::QuoteReserveCap => 16,
            Self::PositionNotFound => 17,
            Self::PositionBinMismatch => 19,
            Self::InvalidShares => 20,
            Self::InsufficientPositionShares => 21,
            Self::InsufficientSharesOut => 22,
            Self::ZeroRemoval => 23,
            Self::WrongSide => 43,
            Self::InsufficientInputUsed => 29,
            Self::PartialFill => 30,
            Self::Slippage => 31,
            Self::InvalidAmount => 36,
            Self::InvalidAssetPrecision => 40,
            Self::QuantityOutOfDomain | Self::Overflow | Self::OutcomeMismatch => return None,
        })
    }
}

impl fmt::Display for SwapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.contract_code() {
            Some(code) => write!(f, "{self:?} (DlmmPoolError {code})"),
            None => write!(f, "{self:?}"),
        }
    }
}

impl std::error::Error for SwapError {}

/// An asset-independent Kotodama `quantity`: `mantissa * 10^-scale`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Quantity {
    /// Non-negative integer mantissa.
    pub mantissa: u128,
    /// Decimal scale, `0..=28`.
    pub scale: u8,
}

impl Quantity {
    /// Zero.
    pub const ZERO: Self = Self {
        mantissa: 0,
        scale: 0,
    };

    /// A quantity `mantissa * 10^-scale`.
    pub const fn new(mantissa: u128, scale: u8) -> Self {
        Self { mantissa, scale }
    }

    /// Whether the value is zero.
    pub const fn is_zero(self) -> bool {
        self.mantissa == 0
    }
}

/// Convert a contract quantity to minor units of an asset with `asset_scale`.
///
/// Mirrors `require(floor_asset_amount(amount, scale) == amount, InvalidAmount)`
/// in `swap_direction`: a value with a non-zero digit beyond the asset scale is
/// [`SwapError::InvalidAmount`].
///
/// # Errors
///
/// [`SwapError::InvalidAssetPrecision`] for `asset_scale > 28`,
/// [`SwapError::QuantityOutOfDomain`] for a quantity scale above 28,
/// [`SwapError::InvalidAmount`] for an unrepresentable value and
/// [`SwapError::Overflow`] when the minor units exceed `u128`.
pub fn quantity_to_minor_units(quantity: Quantity, asset_scale: u8) -> Result<u128, SwapError> {
    if asset_scale > MAX_SCALE {
        return Err(SwapError::InvalidAssetPrecision);
    }
    if quantity.scale > MAX_SCALE {
        return Err(SwapError::QuantityOutOfDomain);
    }
    if quantity.scale <= asset_scale {
        let factor = 10u128.pow(u32::from(asset_scale - quantity.scale));
        quantity
            .mantissa
            .checked_mul(factor)
            .ok_or(SwapError::Overflow)
    } else {
        let factor = 10u128.pow(u32::from(quantity.scale - asset_scale));
        if quantity.mantissa % factor == 0 {
            Ok(quantity.mantissa / factor)
        } else {
            Err(SwapError::InvalidAmount)
        }
    }
}

/// An exact non-negative decimal `mantissa * 10^-scale` with a 512-bit mantissa.
///
/// The derived equality compares representations; use
/// [`ExactDecimal::cmp_value`] to compare values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ExactDecimal {
    /// Integer mantissa.
    pub mantissa: U512,
    /// Decimal scale.
    pub scale: u32,
}

impl ExactDecimal {
    /// The value `mantissa * 10^-scale`.
    pub const fn new(mantissa: U512, scale: u32) -> Self {
        Self { mantissa, scale }
    }

    /// An amount in minor units of an asset with `scale`.
    pub const fn from_minor_units(units: u128, scale: u8) -> Self {
        Self::new(U512::from_u128(units), scale as u32)
    }

    /// The value of a [`Quantity`].
    pub const fn from_quantity(quantity: Quantity) -> Self {
        Self::from_minor_units(quantity.mantissa, quantity.scale)
    }

    /// Whether the value is zero.
    pub fn is_zero(&self) -> bool {
        self.mantissa.is_zero()
    }

    /// The mantissa of the same value at a scale not below `self.scale`, or
    /// `None` below `self.scale` or above 512 bits.
    pub fn mantissa_at_scale(&self, scale: u32) -> Option<U512> {
        let shift = scale.checked_sub(self.scale)?;
        self.mantissa.checked_mul(&U512::checked_pow10(shift)?)
    }

    /// Compare two values exactly (never overflows: a side that cannot be
    /// aligned within 512 bits is the larger one).
    pub fn cmp_value(&self, other: &Self) -> Ordering {
        if self.scale >= other.scale {
            match other.mantissa_at_scale(self.scale) {
                Some(right) => self.mantissa.cmp(&right),
                None if other.is_zero() => self.mantissa.cmp(&U512::ZERO),
                None => Ordering::Less,
            }
        } else {
            other.cmp_value(self).reverse()
        }
    }

    /// `self - other` at the larger of the two scales, or `None` if negative or
    /// not representable in 512 bits.
    pub fn checked_sub(&self, other: &Self) -> Option<Self> {
        let scale = self.scale.max(other.scale);
        let left = self.mantissa_at_scale(scale)?;
        let right = other.mantissa_at_scale(scale)?;
        Some(Self::new(left.checked_sub(&right)?, scale))
    }

    /// The smaller value; `self` on equality (contract `min_quantity`).
    #[must_use]
    pub fn min_value(self, other: Self) -> Self {
        if self.cmp_value(&other) == Ordering::Greater {
            other
        } else {
            self
        }
    }
}

/// Rounding direction of a rounded division.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Rounding {
    /// Toward negative infinity (`Rounding::floor`).
    Floor,
    /// Toward positive infinity (`Rounding::ceil`).
    Ceil,
}

/// The contract operation a [`DivisionWitness`] belongs to, with the exact
/// dividend and divisor this crate records.
///
/// Notation: `G` gross input in input minor units, `s_in`/`s_out` input/output
/// asset scales, `f` fee pips, `M = 10^6 - f`, `P / 10^sp` the bin price
/// ([`BinPrice`]), `N`, `NN`, `GG` 28-scale mantissas, `A / 10^a` the available
/// output reserve.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DivisionKind {
    /// Final reciprocal rounding for a negative id: publicly computed scale-29 reciprocal / 10.
    BinPrice,
    /// `price_impact_bps` ratio: `|C - S| * 10^12 / S` with both prices at scale
    /// 28, ceil, scale 12.
    ImpactRatio,
    /// `price_impact_bps` integer: `R * 10^4 / 10^12`, ceil.
    ImpactBps,
    /// `floor_asset_amount(gross_limit, s_in)`: the gross limit mantissa over
    /// `10^(scale - s_in)` (or scaled up with divisor 1), floor.
    GrossLimitToInputScale,
    /// `fee_adjusted_amount` inside `swap_output_from_gross`:
    /// `G * M * 10^(28 - s_in) / 10^6`, floor, scale 28.
    NetFromGross,
    /// Output of `swap_output_from_gross`, floor at `s_out`. Base input:
    /// `N * P / 10^(56 - s_out)`; quote input: `N * 10^s_out / P`.
    OutputFromNet,
    /// `swap_net_for_available`, ceil, scale 28. Base input:
    /// `A * 10^(56 - a) / P`; quote input: `A * P / 10^a`.
    NetForAvailable,
    /// `gross_from_net`: `NN * 10^6 / M`, ceil, scale 28.
    GrossFromNet,
    /// `ceil_asset_amount(gross, s_in)`: `GG / 10^(28 - s_in)`, ceil.
    GrossToInputScale,
    /// `floor_asset_amount(min(output, available), s_out)`, floor.
    OutputToOutputScale,
    /// `fee_adjusted_amount` inside `fee_paid_amount` for a filled bin; same
    /// operands as [`DivisionKind::NetFromGross`] on the gross actually used.
    FeePaidNet,
}

impl DivisionKind {
    /// Maximum dividend bit length under the documented bounds.
    ///
    /// A scale-28 price is between 10^28 / 20000 and 20000 * 10^28
    /// (at most 108 bits). The input mantissa at scale 28 is below 2^222.
    /// Cancelling public powers of ten in the forward and inverse price
    /// divisions keeps the witness operands inside the published widths.
    pub const fn max_dividend_bits(self) -> u32 {
        match self {
            // public reciprocal at scale 29, at most 10^29
            Self::BinPrice => 113,
            // (20_000 * 10^28) * 10^12
            Self::ImpactRatio => 148,
            // (20_000 / 5e-5 * 10^12) * 10^4
            Self::ImpactBps => 83,
            // an amount below 2^128 at scale 28
            Self::GrossLimitToInputScale | Self::OutputToOutputScale => 222,
            // 2^128 * 10^6 * 10^28
            Self::NetFromGross | Self::FeePaidNet => 241,
            // (2^128 * 10^28) * 10^28 * 10^28
            Self::OutputFromNet | Self::NetForAvailable => 408,
            // (2^128 * 20_000 * 10^28) * 10^6
            Self::GrossFromNet | Self::GrossToInputScale => 256,
        }
    }

    /// Maximum divisor bit length under the documented bounds.
    pub const fn max_divisor_bits(self) -> u32 {
        match self {
            // public reciprocal rounding divisor 10
            Self::BinPrice => 35,
            // a price at scale 28
            Self::ImpactRatio => 108,
            // 10^12
            Self::ImpactBps => 40,
            // 10^28
            Self::GrossLimitToInputScale | Self::GrossToInputScale | Self::OutputToOutputScale => {
                94
            }
            // 10^6
            Self::NetFromGross | Self::FeePaidNet | Self::GrossFromNet => 20,
            // 10^56
            Self::OutputFromNet | Self::NetForAvailable => 187,
        }
    }

    /// Maximum rounded-result bit length under the documented bounds.
    pub const fn max_result_bits(self) -> u32 {
        match self {
            // below 10^28
            Self::BinPrice => 94,
            // 20_000 / 5e-5 * 10^12
            Self::ImpactRatio => 69,
            // 20_000 / 5e-5 * 10^4
            Self::ImpactBps => 42,
            // at most the amount
            Self::GrossLimitToInputScale | Self::OutputToOutputScale => 128,
            // 2^128 * 10^28
            Self::NetFromGross | Self::FeePaidNet => 222,
            // 2^128 * 20_000 * 10^28
            Self::OutputFromNet | Self::NetForAvailable => 236,
            // 2^128 * 20_000 * 10^28 * 10^6
            Self::GrossFromNet | Self::GrossToInputScale => 256,
        }
    }
}

/// One rounding division the contract performs, with its full proof witness.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DivisionWitness {
    /// Contract operation.
    pub kind: DivisionKind,
    /// Rounding direction.
    pub rounding: Rounding,
    /// Dividend.
    pub dividend: U512,
    /// Divisor, never zero.
    pub divisor: U512,
    /// Truncated quotient: `dividend = quotient * divisor + remainder`.
    pub quotient: U512,
    /// Remainder, `0 <= remainder < divisor`.
    pub remainder: U512,
    /// Rounded result: `quotient`, plus one for [`Rounding::Ceil`] with a
    /// non-zero remainder.
    pub result: U512,
}

impl DivisionWitness {
    /// Perform one rounded division and record it; `None` for a zero divisor.
    pub fn compute(
        kind: DivisionKind,
        rounding: Rounding,
        dividend: U512,
        divisor: U512,
    ) -> Option<Self> {
        let (quotient, remainder) = dividend.div_rem(&divisor)?;
        let result = if rounding == Rounding::Ceil && !remainder.is_zero() {
            // A non-zero remainder implies divisor >= 2, so quotient < 2^511.
            quotient.checked_add(&U512::ONE)?
        } else {
            quotient
        };
        Some(Self {
            kind,
            rounding,
            dividend,
            divisor,
            quotient,
            remainder,
            result,
        })
    }

    /// Re-check the witness identities.
    pub fn verify(&self) -> bool {
        if self.divisor.is_zero() || self.remainder >= self.divisor {
            return false;
        }
        let recomposed = self
            .quotient
            .checked_mul(&self.divisor)
            .and_then(|product| product.checked_add(&self.remainder));
        if recomposed != Some(self.dividend) {
            return false;
        }
        let expected = if self.rounding == Rounding::Ceil && !self.remainder.is_zero() {
            self.quotient.checked_add(&U512::ONE)
        } else {
            Some(self.quotient)
        };
        expected == Some(self.result)
    }
}

/// Internal: a division whose divisor is non-zero by construction; a zero
/// divisor is reported as [`SwapError::Overflow`] rather than a panic.
fn divide(
    kind: DivisionKind,
    rounding: Rounding,
    dividend: U512,
    divisor: U512,
) -> Result<DivisionWitness, SwapError> {
    overflow(DivisionWitness::compute(kind, rounding, dividend, divisor))
}

/// Round an exact decimal to `scale` (the contract's `div_round(1.0, scale, mode)`).
///
/// Returns the mantissa at `scale` and the witness.
///
/// # Errors
///
/// [`SwapError::Overflow`] when the value cannot be represented at `scale`
/// within 512 bits.
pub fn round_to_scale(
    kind: DivisionKind,
    value: &ExactDecimal,
    scale: u32,
    rounding: Rounding,
) -> Result<(U512, DivisionWitness), SwapError> {
    let (dividend, divisor) = if value.scale >= scale {
        (value.mantissa, pow10(value.scale - scale)?)
    } else {
        (
            mul(&value.mantissa, &pow10(scale - value.scale)?)?,
            U512::ONE,
        )
    };
    let witness = divide(kind, rounding, dividend, divisor)?;
    Ok((witness.result, witness))
}

/// Swap direction: which asset the trader pays in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    /// The trader pays base and receives quote (`base_input == 1`).
    BaseIn,
    /// The trader pays quote and receives base (`base_input == 0`).
    QuoteIn,
}

impl Direction {
    /// Scale of the input asset.
    pub const fn input_scale(self, config: &PoolConfig) -> u8 {
        match self {
            Self::BaseIn => config.base_scale,
            Self::QuoteIn => config.quote_scale,
        }
    }

    /// Scale of the output asset.
    pub const fn output_scale(self, config: &PoolConfig) -> u8 {
        match self {
            Self::BaseIn => config.quote_scale,
            Self::QuoteIn => config.base_scale,
        }
    }

    /// Minimum reserve of the output side (`floor_out`).
    pub const fn output_floor(self, config: &PoolConfig) -> Quantity {
        match self {
            Self::BaseIn => config.min_reserve_quote,
            Self::QuoteIn => config.min_reserve_base,
        }
    }
}

/// Pool parameters (`hajimari` arguments plus the native asset scales).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PoolConfig {
    /// Fee in pips of the gross input, `0..1_000_000` (`FeePips`).
    pub fee_pips: u32,
    /// Bin step in pips, `1..=100_000` (`BinStep`).
    pub bin_step: u32,
    /// Native scale of the base asset, `0..=28` (`asset_scale`).
    pub base_scale: u8,
    /// Native scale of the quote asset, `0..=28` (`asset_scale`).
    pub quote_scale: u8,
    /// Base reserve that a swap never pays out (`MinReserveBase`).
    pub min_reserve_base: Quantity,
    /// Quote reserve that a swap never pays out (`MinReserveQuote`).
    pub min_reserve_quote: Quantity,
    /// Maximum bins one swap visits, `1..=64` (`MaxBinsPerSwap`).
    pub max_bins_per_swap: u32,
    /// Price-impact cap in basis points; `0` disables it (`ImpactCapBps`).
    pub impact_cap_bps: u64,
    /// Per-bin cap of the input-side reserve; zero disables it (`BinLiquidityCap`).
    /// The same value bounds base and quote reserves.
    pub bin_liquidity_cap: Quantity,
}

impl PoolConfig {
    /// Validate as `hajimari` and the swap path do.
    ///
    /// # Errors
    ///
    /// The contract error for the first violated bound, in the order fee, step,
    /// max bins, cap floors, then crate checks on scales.
    pub fn validate(&self) -> Result<(), SwapError> {
        self.validate_at(0).map(|_| ())
    }

    fn validate_at(&self, active: i32) -> Result<BinPrice, SwapError> {
        fee_multiplier(self.fee_pips)?;
        let price = bin_price(active, self.bin_step)?;
        if self.max_bins_per_swap == 0 || self.max_bins_per_swap > MAX_INDEXED_BINS as u32 {
            return Err(SwapError::InvalidMaxBinsPerSwap);
        }
        for quantity in [
            self.min_reserve_base,
            self.min_reserve_quote,
            self.bin_liquidity_cap,
        ] {
            if quantity.scale > MAX_SCALE {
                return Err(SwapError::QuantityOutOfDomain);
            }
        }
        if !self.bin_liquidity_cap.is_zero() {
            let cap = ExactDecimal::from_quantity(self.bin_liquidity_cap);
            if cap.cmp_value(&ExactDecimal::from_quantity(self.min_reserve_base)) == Ordering::Less
            {
                return Err(SwapError::BinCapBelowBaseFloor);
            }
            if cap.cmp_value(&ExactDecimal::from_quantity(self.min_reserve_quote)) == Ordering::Less
            {
                return Err(SwapError::BinCapBelowQuoteFloor);
            }
        }
        if self.base_scale > MAX_SCALE || self.quote_scale > MAX_SCALE {
            return Err(SwapError::InvalidAssetPrecision);
        }
        Ok(price)
    }
}

/// `fee_multiplier`: the exact ratio `(10^6 - fee_pips) / 10^6` as
/// `(numerator, denominator)`.
///
/// # Errors
///
/// [`SwapError::InvalidFeePips`] for `fee_pips >= 10^6`.
pub fn fee_multiplier(fee_pips: u32) -> Result<(u32, u32), SwapError> {
    if fee_pips >= PIPS_DENOMINATOR {
        return Err(SwapError::InvalidFeePips);
    }
    Ok((PIPS_DENOMINATOR - fee_pips, PIPS_DENOMINATOR))
}

fn check_bin_id(bin_id: i32) -> Result<(), SwapError> {
    if bin_id.unsigned_abs() > MAX_ABS_BIN_ID {
        return Err(SwapError::InvalidBinId);
    }
    Ok(())
}

/// An exact bin price `numerator / 10^scale` (quote per base).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BinPrice {
    /// Bin id.
    pub bin_id: i32,
    /// Numerator.
    pub numerator: U512,
    /// Decimal scale of the denominator, always 28.
    pub scale: u32,
    /// Last reciprocal rounding step for a negative id.
    pub witness: Option<DivisionWitness>,
}

impl BinPrice {
    /// Denominator `10^scale`.
    pub fn denominator(&self) -> U512 {
        U512::checked_pow10(self.scale).unwrap_or(U512::ZERO)
    }

    /// Numerator over `10^28` (at most `20_000 * 10^28`, 108 bits).
    pub fn numerator_at_28(&self) -> U512 {
        let factor = U512::checked_pow10(INTERMEDIATE_SCALE - self.scale).unwrap_or(U512::ONE);
        self.numerator.checked_mul(&factor).unwrap_or(U512::ZERO)
    }
}

/// Geometric quote-per-base price with floor28 after each multiply and square.
///
/// # Errors
///
/// Rejects an out-of-range step, bin id or power above 20000.
pub fn bin_price(bin_id: i32, bin_step: u32) -> Result<BinPrice, SwapError> {
    check_bin_id(bin_id)?;
    if !(1..=MAX_BIN_STEP).contains(&bin_step) {
        return Err(SwapError::InvalidBinStep);
    }
    let d = U512::from_u128(10u128.pow(28));
    let limit = U512::from_u128(20_000 * 10u128.pow(28));
    let product = |x: U512, y: U512| {
        let value = overflow(mul(&x, &y)?.div_rem(&d))?.0;
        if value > limit {
            Err(SwapError::InvalidBinId)
        } else {
            Ok(value)
        }
    };
    let mut n = bin_id.unsigned_abs();
    let mut power = d;
    let mut acc = U512::from_u128(u128::from(PIPS_DENOMINATOR + bin_step) * 10u128.pow(22));
    while n > 0 {
        if n & 1 == 1 {
            power = product(power, acc)?;
        }
        n >>= 1;
        if n > 0 {
            acc = product(acc, acc)?;
        }
    }
    // Only the public price depends on this division. Factor the final
    // rounding as floor(floor(10^57 / power) / 10) to keep the same single
    // bounded BinPrice witness. Verifiers derive the first operand publicly.
    let witness = if bin_id < 0 {
        let reciprocal_29 = overflow(pow10(57)?.div_rem(&power))?.0;
        Some(divide(
            DivisionKind::BinPrice,
            Rounding::Floor,
            reciprocal_29,
            num(10u32),
        )?)
    } else {
        None
    };
    Ok(BinPrice {
        bin_id,
        numerator: witness.map_or(power, |w| w.result),
        scale: INTERMEDIATE_SCALE,
        witness,
    })
}

/// `price_impact_bps`: `ceil(ceil_12(|current - start| / start) * 10^4)`.
///
/// Returns the basis points and the two witnesses.
///
/// # Errors
///
/// [`SwapError::Overflow`] only for prices outside the range [`bin_price`]
/// produces.
pub fn price_impact_bps(
    start: &BinPrice,
    current: &BinPrice,
) -> Result<(U512, [DivisionWitness; 2]), SwapError> {
    let start_28 = start.numerator_at_28();
    let current_28 = current.numerator_at_28();
    let delta = if current_28 >= start_28 {
        current_28.checked_sub(&start_28)
    } else {
        start_28.checked_sub(&current_28)
    };
    let ratio = divide(
        DivisionKind::ImpactRatio,
        Rounding::Ceil,
        mul(&overflow(delta)?, &pow10(IMPACT_RATIO_SCALE)?)?,
        start_28,
    )?;
    let bps = divide(
        DivisionKind::ImpactBps,
        Rounding::Ceil,
        mul(&ratio.result, &num(10_000u32))?,
        pow10(IMPACT_RATIO_SCALE)?,
    )?;
    Ok((bps.result, [ratio, bps]))
}

fn check_scale(scale: u8) -> Result<u32, SwapError> {
    if scale > MAX_SCALE {
        return Err(SwapError::InvalidAssetPrecision);
    }
    Ok(u32::from(scale))
}

fn net_from_gross(
    kind: DivisionKind,
    gross: u128,
    input_scale: u8,
    fee_pips: u32,
) -> Result<(U512, DivisionWitness), SwapError> {
    let input_scale = check_scale(input_scale)?;
    let (numerator, denominator) = fee_multiplier(fee_pips)?;
    let dividend = mul(
        &mul(&num(gross), &num(numerator))?,
        &pow10(INTERMEDIATE_SCALE - input_scale)?,
    )?;
    let witness = divide(kind, Rounding::Floor, dividend, num(denominator))?;
    Ok((witness.result, witness))
}

/// `fee_adjusted_amount`: the net input `floor_28(gross * (10^6 - fee) / 10^6)`
/// as a scale-28 mantissa, for `gross` in input minor units.
///
/// # Errors
///
/// [`SwapError::InvalidAssetPrecision`] or [`SwapError::InvalidFeePips`].
pub fn fee_adjusted_amount(
    gross: u128,
    input_scale: u8,
    fee_pips: u32,
) -> Result<(U512, DivisionWitness), SwapError> {
    net_from_gross(DivisionKind::NetFromGross, gross, input_scale, fee_pips)
}

/// Output of a scale-28 net input at `price`, floored at `output_scale`
/// (second half of `swap_output_from_gross`).
///
/// # Errors
///
/// [`SwapError::InvalidAssetPrecision`] for `output_scale > 28`,
/// [`SwapError::Overflow`] for a net input beyond the documented bounds.
pub fn output_from_net(
    net_28: &U512,
    price: &BinPrice,
    output_scale: u8,
    direction: Direction,
) -> Result<(U512, DivisionWitness), SwapError> {
    let output_scale = check_scale(output_scale)?;
    let p = price.numerator_at_28();
    let (dividend, divisor) = match direction {
        Direction::BaseIn => (
            mul(net_28, &p)?,
            pow10(2 * INTERMEDIATE_SCALE - output_scale)?,
        ),
        Direction::QuoteIn => (mul(net_28, &pow10(output_scale)?)?, p),
    };
    let witness = divide(
        DivisionKind::OutputFromNet,
        Rounding::Floor,
        dividend,
        divisor,
    )?;
    Ok((witness.result, witness))
}

/// `swap_output_from_gross`: output minor units for `gross` input minor units.
///
/// # Errors
///
/// As [`fee_adjusted_amount`] and [`output_from_net`].
pub fn swap_output_from_gross(
    gross: u128,
    config: &PoolConfig,
    price: &BinPrice,
    direction: Direction,
) -> Result<(U512, [DivisionWitness; 2]), SwapError> {
    let (net, net_witness) =
        fee_adjusted_amount(gross, direction.input_scale(config), config.fee_pips)?;
    let (output, output_witness) =
        output_from_net(&net, price, direction.output_scale(config), direction)?;
    Ok((output, [net_witness, output_witness]))
}

/// `swap_net_for_available`: the scale-28 net input that buys `available`,
/// `ceil_28(available / price)` for base input and `ceil_28(available * price)`
/// for quote input.
///
/// # Errors
///
/// [`SwapError::Overflow`] for an available amount beyond the documented bounds.
pub fn net_for_available(
    available: &ExactDecimal,
    price: &BinPrice,
    direction: Direction,
) -> Result<(U512, DivisionWitness), SwapError> {
    let p = price.numerator_at_28();
    let shift = (2 * INTERMEDIATE_SCALE)
        .checked_sub(available.scale)
        .ok_or(SwapError::Overflow)?;
    let (dividend, divisor) = match direction {
        Direction::BaseIn => (mul(&available.mantissa, &pow10(shift)?)?, p),
        Direction::QuoteIn => (mul(&available.mantissa, &p)?, pow10(available.scale)?),
    };
    let witness = divide(
        DivisionKind::NetForAvailable,
        Rounding::Ceil,
        dividend,
        divisor,
    )?;
    Ok((witness.result, witness))
}

/// `gross_from_net`: `ceil_28(net / ((10^6 - fee) / 10^6))` as a scale-28 mantissa.
///
/// # Errors
///
/// [`SwapError::InvalidFeePips`], or [`SwapError::Overflow`] beyond the bounds.
pub fn gross_from_net(net_28: &U512, fee_pips: u32) -> Result<(U512, DivisionWitness), SwapError> {
    let (numerator, denominator) = fee_multiplier(fee_pips)?;
    let witness = divide(
        DivisionKind::GrossFromNet,
        Rounding::Ceil,
        mul(net_28, &num(denominator))?,
        num(numerator),
    )?;
    Ok((witness.result, witness))
}

fn to_u128(value: &U512) -> Result<u128, SwapError> {
    overflow(value.to_u128())
}

/// Parameters of the single-bin arithmetic shared by both walks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BinArithmetic {
    /// Fee in pips, `0..1_000_000`.
    pub fee_pips: u32,
    /// Input asset scale, `0..=28`.
    pub input_scale: u8,
    /// Output asset scale, `0..=28`.
    pub output_scale: u8,
    /// Input side.
    pub direction: Direction,
}

/// What one bin trades: both amounts are zero when it trades nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BinTrade {
    /// Gross input charged (`gross_used`), input minor units.
    pub gross_in: u128,
    /// Output paid, output minor units.
    pub out: u128,
    /// Fee part of `gross_in`, exact at scale 28.
    pub fee_paid: ExactDecimal,
}

impl BinTrade {
    /// Whether reserves change (`gross_used > 0 && output > 0`).
    pub const fn is_trade(&self) -> bool {
        self.gross_in > 0 && self.out > 0
    }
}

fn output_for_gross(
    arithmetic: &BinArithmetic,
    gross: u128,
    price: &BinPrice,
    steps: &mut Vec<DivisionWitness>,
) -> Result<U512, SwapError> {
    let (net, net_witness) =
        fee_adjusted_amount(gross, arithmetic.input_scale, arithmetic.fee_pips)?;
    let (output, output_witness) =
        output_from_net(&net, price, arithmetic.output_scale, arithmetic.direction)?;
    steps.push(net_witness);
    steps.push(output_witness);
    Ok(output)
}

/// Per-bin arithmetic and trace of LadderV1. The inverse branch runs when
/// the forward output strictly exceeds available inventory. The transparent
/// book also enters the inverse branch on equality.
///
/// `available` is the output reserve above its floor and `gross_limit` the
/// input the bin may take, both exact. Appends, in order, the divisions
/// `GrossLimitToInputScale`, `NetFromGross`, `OutputFromNet`, then on the
/// inverse path `NetForAvailable`, `GrossFromNet`, `GrossToInputScale`,
/// `NetFromGross`, `OutputFromNet`, then `OutputToOutputScale` and, for a
/// trade, `FeePaidNet`.
///
/// # Errors
///
/// [`SwapError::InvalidAssetPrecision`], [`SwapError::InvalidFeePips`] or
/// [`SwapError::Overflow`] outside the documented bounds.
pub fn trade_in_bin(
    arithmetic: &BinArithmetic,
    price: &BinPrice,
    available: &ExactDecimal,
    gross_limit: &ExactDecimal,
    steps: &mut Vec<DivisionWitness>,
) -> Result<BinTrade, SwapError> {
    trade_with_exhaustion(arithmetic, price, available, gross_limit, steps, false)
}

fn trade_with_exhaustion(
    arithmetic: &BinArithmetic,
    price: &BinPrice,
    available: &ExactDecimal,
    gross_limit: &ExactDecimal,
    steps: &mut Vec<DivisionWitness>,
    minimize_equal_fill: bool,
) -> Result<BinTrade, SwapError> {
    let input_scale = check_scale(arithmetic.input_scale)?;
    let output_scale = check_scale(arithmetic.output_scale)?;
    let (gross_limit, witness) = round_to_scale(
        DivisionKind::GrossLimitToInputScale,
        gross_limit,
        input_scale,
        Rounding::Floor,
    )?;
    steps.push(witness);
    let gross_limit = to_u128(&gross_limit)?;

    let mut gross_used = gross_limit;
    let first_output = output_for_gross(arithmetic, gross_limit, price, steps)?;
    let mut output = ExactDecimal::new(first_output, output_scale);
    let exceeds = output.cmp_value(available);
    if !available.is_zero()
        && (exceeds == Ordering::Greater || minimize_equal_fill && exceeds == Ordering::Equal)
    {
        let (net_needed, witness) = net_for_available(available, price, arithmetic.direction)?;
        steps.push(witness);
        let (gross_needed, witness) = gross_from_net(&net_needed, arithmetic.fee_pips)?;
        steps.push(witness);
        let (gross_needed, witness) = round_to_scale(
            DivisionKind::GrossToInputScale,
            &ExactDecimal::new(gross_needed, INTERMEDIATE_SCALE),
            input_scale,
            Rounding::Ceil,
        )?;
        steps.push(witness);
        if num(gross_limit) > gross_needed {
            gross_used = to_u128(&gross_needed)?;
        }
        let second_output = output_for_gross(arithmetic, gross_used, price, steps)?;
        output = ExactDecimal::new(second_output, output_scale);
        if output.cmp_value(available) == Ordering::Greater {
            output = *available;
        }
    }
    let (out, witness) = round_to_scale(
        DivisionKind::OutputToOutputScale,
        &output.min_value(*available),
        output_scale,
        Rounding::Floor,
    )?;
    steps.push(witness);
    let out = to_u128(&out)?;

    if gross_used == 0 || out == 0 {
        return Ok(BinTrade {
            gross_in: 0,
            out: 0,
            fee_paid: ExactDecimal::new(U512::ZERO, INTERMEDIATE_SCALE),
        });
    }
    let (net, witness) = net_from_gross(
        DivisionKind::FeePaidNet,
        gross_used,
        arithmetic.input_scale,
        arithmetic.fee_pips,
    )?;
    steps.push(witness);
    let gross_28 = mul(&num(gross_used), &pow10(INTERMEDIATE_SCALE - input_scale)?)?;
    let fee_paid = ExactDecimal::new(overflow(gross_28.checked_sub(&net))?, INTERMEDIATE_SCALE);
    Ok(BinTrade {
        gross_in: gross_used,
        out,
        fee_paid,
    })
}

mod pool;
pub use pool::*;

mod ladder;

pub use ladder::*;

#[cfg(test)]
mod tests;
