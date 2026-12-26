//! Crate containing procedural macros for `iroha_primitives`.
use manyhow::{Result, manyhow};
use proc_macro2::TokenStream;
mod numeric;
mod socket_addr;
/// Convenience macro to concisely construct a `SocketAddr`
///
/// # Examples
/// ```
/// # use iroha_primitives_derive::socket_addr;
///
/// let localhost = socket_addr!(127.0.0.1:8080);
/// let remote = socket_addr!([2001:db8::1]:8080);
/// ```
///
/// It is also possible to use an expression in port position:
///
/// ```
/// # use iroha_primitives_derive::socket_addr;
///
/// let port = 8080;
///
/// let localhost = socket_addr!(127.0.0.1:port);
/// ```
#[manyhow]
#[proc_macro]
pub fn socket_addr(input: TokenStream) -> Result<TokenStream> {
    socket_addr::socket_addr_impl(input)
}
/// Convenience macro to concisely construct a `Numeric`
///
/// The canonical mantissa must fit a signed 512-bit integer and the scale
/// must not exceed 28 after removing trailing fractional zeroes.
///
/// # Examples
/// ```
/// # use iroha_primitives_derive::numeric;
/// # use iroha_primitives::numeric::Numeric;
///
/// let a = numeric!(42);
/// let b = numeric!(12.3);
/// assert_eq!(numeric!(12.30000000000000000000000000000), b);
/// ```
#[manyhow]
#[proc_macro]
pub fn numeric(input: TokenStream) -> Result<TokenStream> {
    numeric::numeric_impl(input)
}
