//! A wrapper type around [`manyhow::Emitter`] that provides a more ergonomic API.
use manyhow::ToTokensError;
use proc_macro2::TokenStream;
#[cfg(feature = "diagnostic-prefix")]
use proc_macro2::{Group, Literal, TokenTree};
/// A wrapper type around [`manyhow::Emitter`] that provides a more ergonomic API.
///
/// This type accumulates errors during parsing and code generation. Call one of the
/// `finish*` methods before dropping to avoid a panic.
pub struct Emitter {
    inner: manyhow::Emitter,
    #[cfg(feature = "diagnostic-prefix")]
    prefix: &'static str,
    bomb: DropBomb,
}
impl Emitter {
    /// Creates a new emitter. Must be consumed before dropping or it will panic.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: manyhow::Emitter::new(),
            #[cfg(feature = "diagnostic-prefix")]
            prefix: "",
            bomb: DropBomb::new("Emitter dropped without consuming accumulated errors"),
        }
    }

    /// Prepend a macro name or other context to each emitted diagnostic.
    /// The prefix is used verbatim, including any trailing separator.
    #[cfg(feature = "diagnostic-prefix")]
    #[must_use]
    pub fn with_prefix(prefix: &'static str) -> Self {
        Self {
            prefix,
            ..Self::new()
        }
    }
    /// Add a new error to the emitter.
    pub fn emit<E: ToTokensError + 'static>(&mut self, err: E) {
        self.inner.emit(err);
    }
    /// Handle a [`manyhow::Result`] by either returning the value or emitting the error.
    ///
    /// If the passed value is `Err`, the error will be emitted and `None` will be returned.
    pub fn handle<E: ToTokensError + 'static, T>(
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
    /// Consume the emitter, returning a [`manyhow::Error`] if any errors were emitted.
    ///
    /// # Errors
    ///
    /// This function returns an error if the emitter has some errors accumulated.
    pub(crate) fn finish(mut self) -> manyhow::Result<()> {
        self.bomb.defuse();
        self.inner.into_result()
    }
    fn finish_to_token_stream(self, tokens: &mut TokenStream) {
        #[cfg(feature = "diagnostic-prefix")]
        let prefix = self.prefix;
        if let Err(error) = self.finish() {
            #[cfg(feature = "diagnostic-prefix")]
            if !prefix.is_empty() {
                tokens.extend(prefixed_diagnostics(error.to_token_stream(), prefix));
                return;
            }
            error.to_tokens(tokens);
        }
    }
    /// Consume the emitter, convert all errors into a token stream.
    pub fn finish_token_stream(self) -> TokenStream {
        self.finish_token_stream_with(TokenStream::new())
    }
    /// Consume the emitter, convert all errors into a token stream and append it to the given token stream.
    pub fn finish_token_stream_with(self, mut tokens: TokenStream) -> TokenStream {
        self.finish_to_token_stream(&mut tokens);
        tokens
    }
}

// manyhow and syn both render diagnostics as a sequence of compile_error!
// invocations. Keep the original paths and spans, including multi-span errors.
// Only inspect diagnostic tokens, never the macro's successful expansion.
#[cfg(feature = "diagnostic-prefix")]
fn prefixed_diagnostics(errors: TokenStream, prefix: &str) -> TokenStream {
    let mut compile_error = false;
    let mut bang = false;
    errors
        .into_iter()
        .map(|token| {
            let is_message = bang;
            bang = compile_error && matches!(&token, TokenTree::Punct(p) if p.as_char() == '!');
            compile_error = matches!(&token, TokenTree::Ident(i) if i == "compile_error");
            if is_message
                && let TokenTree::Group(group) = &token
                && let Ok(message) = syn::parse2::<syn::LitStr>(group.stream())
            {
                let mut literal = Literal::string(&format!("{prefix}{}", message.value()));
                literal.set_span(message.span());
                let mut argument =
                    Group::new(group.delimiter(), TokenTree::Literal(literal).into());
                argument.set_span(group.span());
                return TokenTree::Group(argument);
            }
            token
        })
        .collect()
}

impl Default for Emitter {
    fn default() -> Self {
        Self::new()
    }
}

// `manyhow::emit!` reports one or more diagnostics through `Extend`, so this
// implementation is part of the emitter's required integration surface.
impl<E: ToTokensError + 'static> Extend<E> for Emitter {
    fn extend<T: IntoIterator<Item = E>>(&mut self, iter: T) {
        self.inner.extend(iter);
    }
}

/// Guard that panics when dropped unless [`DropBomb::defuse`] was called.
///
/// The panic is skipped while the thread is already unwinding, so a failing
/// macro never turns into an abort.
#[must_use]
struct DropBomb {
    message: &'static str,
    defused: bool,
}

impl DropBomb {
    /// Arm a guard that panics with `message` if dropped undefused.
    const fn new(message: &'static str) -> Self {
        Self {
            message,
            defused: false,
        }
    }

    /// Disarm the guard so dropping it is a no-op.
    fn defuse(&mut self) {
        self.defused = true;
    }
}

impl Drop for DropBomb {
    fn drop(&mut self) {
        if !self.defused && !std::thread::panicking() {
            panic!("{}", self.message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "diagnostic-prefix")]
    #[test]
    fn prefixes_each_diagnostic_but_preserves_other_tokens() {
        let mut emitter = Emitter::with_prefix("[example]: ");
        manyhow::emit!(emitter, "first");
        let mut errors = syn::Error::new(proc_macro2::Span::call_site(), "second");
        errors.combine(syn::Error::new(proc_macro2::Span::call_site(), "third"));
        assert_eq!(emitter.handle::<_, u8>(Err(errors)), None);
        let original = quote::quote! { compile_error!("user"); };
        let rendered = emitter
            .finish_token_stream_with(original.clone())
            .to_string();
        assert!(rendered.starts_with(&original.to_string()));
        for message in ["first", "second", "third"] {
            assert!(
                rendered.contains(&format!("[example]: {message}")),
                "{rendered}"
            );
        }
        assert_eq!(rendered.matches("[example]").count(), 3);
    }

    #[cfg(feature = "diagnostic-prefix")]
    #[test]
    fn preserves_unrecognized_diagnostic_tokens_and_escaped_strings() {
        let input = quote::quote! {
            other!("untouched");
            compile_error!(concat!("unknown", "shape"));
            compile_error! { "escaped \"quote\"\n" }
        };
        let expected = quote::quote! {
            other!("untouched");
            compile_error!(concat!("unknown", "shape"));
            compile_error! { "derive: escaped \"quote\"\n" }
        };
        assert_eq!(
            prefixed_diagnostics(input, "derive: ").to_string(),
            expected.to_string()
        );
        assert!(
            Emitter::with_prefix("derive: ")
                .finish_token_stream()
                .is_empty()
        );
    }

    #[test]
    #[should_panic(expected = "Emitter dropped without consuming accumulated errors")]
    fn unconsumed_emitter_panics_on_drop() {
        drop(Emitter::new());
    }

    #[test]
    fn defused_drop_bomb_drops_quietly() {
        let mut bomb = DropBomb::new("unused");
        bomb.defuse();
        drop(bomb);
    }

    #[test]
    fn drop_bomb_stays_quiet_while_unwinding() {
        let result = std::panic::catch_unwind(|| {
            let _bomb = DropBomb::new("second panic");
            panic!("first panic");
        });
        let payload = result.expect_err("the first panic propagates");
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"first panic"));
    }
}
