//! Convenience extensions for accumulating procedural-macro diagnostics.

use manyhow::{Emitter, ToTokensError};
use proc_macro2::TokenStream;

/// Convenience methods shared by Iroha's procedural-macro crates.
pub trait EmitterExt {
    /// Returns successful output or emits the error and returns `None`.
    fn handle<E: ToTokensError + 'static, T>(&mut self, result: manyhow::Result<T, E>)
    -> Option<T>;

    /// Returns successful output or emits the error and returns `T::default()`.
    #[allow(dead_code)]
    fn handle_or_default<E: ToTokensError + 'static, T: Default>(
        &mut self,
        result: manyhow::Result<T, E>,
    ) -> T;

    /// Finishes diagnostic emission, returning only generated diagnostics.
    fn finish_token_stream(self) -> TokenStream
    where
        Self: Sized;

    /// Appends generated diagnostics to `tokens` and returns the result.
    fn finish_token_stream_with(self, tokens: TokenStream) -> TokenStream
    where
        Self: Sized;
}

impl EmitterExt for Emitter {
    fn handle<E: ToTokensError + 'static, T>(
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

    fn handle_or_default<E: ToTokensError + 'static, T: Default>(
        &mut self,
        result: manyhow::Result<T, E>,
    ) -> T {
        self.handle(result).unwrap_or_default()
    }

    fn finish_token_stream(self) -> TokenStream
    where
        Self: Sized,
    {
        self.finish_token_stream_with(TokenStream::new())
    }

    fn finish_token_stream_with(mut self, mut tokens: TokenStream) -> TokenStream
    where
        Self: Sized,
    {
        if let Err(err) = self.into_result() {
            err.to_tokens(&mut tokens);
        }
        tokens
    }
}
