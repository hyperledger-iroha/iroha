//! Module wht [`main`](super::main) macro implementation

use manyhow::{Emitter, emit};
use proc_macro2::TokenStream;
use quote::quote;

mod export {
    pub const TRIGGER_MAIN: &str = "_iroha_trigger_main";
}

/// [`main`](super::main()) macro implementation
#[allow(clippy::needless_pass_by_value)]
pub fn impl_entrypoint(emitter: &mut Emitter, item: syn::ItemFn) -> TokenStream {
    let syn::ItemFn {
        attrs,
        vis,
        sig,
        block,
    } = item;

    if sig.output != syn::ReturnType::Default {
        emit!(
            emitter,
            sig.output,
            "Trigger `main()` function must not have a return type"
        );
    }

    let fn_name = &sig.ident;
    let main_fn_name = syn::Ident::new(export::TRIGGER_MAIN, proc_macro2::Span::call_site());

    quote! {
        iroha_trigger::utils::register_getrandom_err_callback!();

        /// Smart contract entrypoint
        #[unsafe(no_mangle)]
        #[doc(hidden)]
        unsafe extern "C" fn #main_fn_name(context: *const u8) {
            let host = ::iroha_trigger::Iroha;
            let context = ::iroha_trigger::utils::__decode_trigger_context(context);
            #fn_name(host, context)
        }

        // NOTE: Host objects are always passed by value to the IVM
        #[allow(clippy::needless_pass_by_value)]
        #(#attrs)*
        #[inline]
        #vis #sig
        #block
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emitter_ext::EmitterExt;

    #[test]
    fn trigger_rejects_an_explicit_return_type() {
        let mut emitter = Emitter::new();
        let input = syn::parse_quote!(
            fn main() -> u32 {
                1
            }
        );
        let _ = impl_entrypoint(&mut emitter, input);
        let diagnostic = emitter.finish_token_stream().to_string();
        assert!(diagnostic.contains("Trigger `main()` function must not have a return type"));
    }
}
