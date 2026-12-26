//! Priced private settlement: payment-versus-payment at a pool price.
//!
//! Two currencies move in one atomic step, each inside its issuer's private
//! data space, at the price of a public swap pool whose book only its
//! liquidity provider updates. The ledger keeps four tables next to the
//! ordinary private-settlement tables it shares notes with: swap pools, priced
//! bundles, one exclusion key per pool with a live registration, and every
//! pool transition.
//!
//! - [`carrier`] binds each instruction to the single direct instruction of a
//!   signed transaction and decides who may sign and pay for each kind.
//! - [`protocol`] signs, aggregates and verifies priced phase certificates and
//!   defines the seam to the swap-proof system, which links the APX1 STARK.
//! - [`planner`] plans the five instructions as pure functions over point
//!   reads, each returning an infallible write set.
//! - [`recovery`] validates the swap tables together with the shared note
//!   tables when a snapshot is restored.
//!
//! Execution against the World is `crate::state::private_swap_execution`; the
//! instruction handlers are `crate::smartcontracts::isi::private_swap`.
//!
//! The protocol refines `formal/private_settlement/PricedSettlementV1.tla`.
//! There is no abort of a registered priced bundle before its expiry; after
//! expiry anyone may release exactly the registered locks.
//!
//! [`carrier`]: crate::private_swap::carrier
//! [`protocol`]: crate::private_swap::protocol
//! [`planner`]: crate::private_swap::planner
//! [`recovery`]: crate::private_swap::recovery

pub mod auditor;
pub mod availability;
pub mod carrier;
pub mod committee;
pub mod coordinator;
pub mod planner;
pub mod protocol;
pub mod recovery;
pub mod transport;

#[cfg(test)]
pub(crate) mod apx1_tests;
#[cfg(test)]
pub(crate) mod committee_tests;
#[cfg(test)]
pub(crate) mod tests;
