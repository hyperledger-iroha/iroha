//! Crate with various derive macros.
//!
//! Shared diagnostic and representation helpers live in the companion
//! `iroha_derive_primitives` crate so other proc-macro crates can use them
//! without depending on `iroha_derive` directly.
mod config_base;
mod from_variant;
mod futures;
use manyhow::{Result, manyhow};
use proc_macro::TokenStream as MacroTokenStream;
use proc_macro2::TokenStream;
use quote::quote;
/// Define the private diagnostic-emitter convenience trait used by Iroha's
/// procedural-macro crates.
///
/// The generated trait deliberately stays crate-private. This macro exists so
/// the consumers that already depend on `iroha_derive` share one maintained
/// definition without adding another workspace dependency edge.
#[proc_macro]
pub fn define_emitter_ext(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    if !input.is_empty() {
        return syn::Error::new(
            proc_macro2::Span::call_site(),
            "define_emitter_ext! accepts no input",
        )
        .to_compile_error()
        .into();
    }
    quote! {
        trait EmitterExt {
            fn handle<E: manyhow::ToTokensError + 'static, T>(
                &mut self,
                result: manyhow::Result<T, E>,
            ) -> Option<T>;

            fn finish_token_stream(self) -> proc_macro2::TokenStream
            where
                Self: Sized;

            fn finish_token_stream_with(
                self,
                tokens: proc_macro2::TokenStream,
            ) -> proc_macro2::TokenStream
            where
                Self: Sized;
        }

        impl EmitterExt for manyhow::Emitter {
            fn handle<E: manyhow::ToTokensError + 'static, T>(
                &mut self,
                result: manyhow::Result<T, E>,
            ) -> Option<T> {
                match result {
                    Ok(value) => Some(value),
                    Err(err) => {
                        self.emit(err);
                        None
                    }
                }
            }

            fn finish_token_stream(self) -> proc_macro2::TokenStream
            where
                Self: Sized,
            {
                self.finish_token_stream_with(proc_macro2::TokenStream::new())
            }

            fn finish_token_stream_with(
                mut self,
                mut tokens: proc_macro2::TokenStream,
            ) -> proc_macro2::TokenStream
            where
                Self: Sized,
            {
                if let Err(err) = self.into_result() {
                    manyhow::ToTokensError::to_tokens(&err, &mut tokens);
                }
                tokens
            }
        }
    }
    .into()
}
/// [`FromVariant`] is used for implementing `From<Variant> for Enum`
/// and `TryFrom<Enum> for Variant`.
///
/// ```rust
/// use iroha_macro::FromVariant;
///
/// trait MyTrait {}
///
/// #[derive(FromVariant)]
/// enum Obj {
///     Uint(u32),
///     Int(i32),
///     String(String),
///     // You can skip implementing `From`
///     Vec(#[skip_from] Vec<Obj>),
///     // Conversions always use the exact field type; no container is allocated implicitly.
///     Box(Box<dyn MyTrait>)
/// }
///
/// // For example, to avoid:
/// impl<T: Into<Obj>> From<Vec<T>> for Obj {
///     fn from(vec: Vec<T>) -> Self {
///         # stringify!(
///         ...
///         # );
///         # Obj::Uint(vec.len() as u32)
///     }
/// }
/// ```
#[manyhow]
#[proc_macro_derive(FromVariant, attributes(skip_from, skip_try_from))]
pub fn from_variant_derive(input: TokenStream) -> Result<TokenStream> {
    from_variant::impl_from_variant(syn::parse2(input)?).map_err(Into::into)
}
/// Macro for wrapping future for getting telemetry info about poll times and numbers.
///
/// The expansion delegates to `iroha_futures`, whose `telemetry` feature decides
/// whether the body is instrumented.
#[proc_macro_attribute]
pub fn telemetry_future(args: MacroTokenStream, input: MacroTokenStream) -> MacroTokenStream {
    futures::telemetry_future_impl(&args.into(), input.into()).into()
}
/// Derive `iroha_config_base::read::ReadConfig` trait.
#[proc_macro_derive(ReadConfig, attributes(config))]
pub fn derive_read_config(input: MacroTokenStream) -> MacroTokenStream {
    config_base::derive_read_config_impl(input.into()).into()
}
