//! Attribute-like macro for instrumenting `isi` for `prometheus`
//! metrics. See [`macro@metrics`] for more details.
mod emitter_ext;
use emitter_ext::EmitterExt;
use manyhow::{Emitter, emit, manyhow};
use proc_macro2::TokenStream;
use quote::{ToTokens, quote};
use syn::{
    FnArg, LitStr, Path, Type,
    parse::{Parse, Parser as _},
    punctuated::Punctuated,
    token::Comma,
};
// Procedural macro crates cannot export ordinary constants, so dedicated
// `metric_*_label!` helpers below provide a public surface for downstream crates.
/// Emit the canonical "total" metric label as a string literal.
///
/// Usage: `metric_total_label!()` expands to `"total"`. The macro accepts no input tokens.
#[cfg(feature = "metric-instrumentation")]
#[proc_macro]
pub fn metric_total_label(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    if !input.is_empty() {
        return "compile_error!(\"metric_total_label!() takes no arguments\");"
            .parse()
            .expect("valid TokenStream");
    }
    "\"total\"".parse().expect("valid TokenStream")
}
/// Emit the canonical "success" metric label as a string literal.
///
/// Usage: `metric_success_label!()` expands to `"success"`. The macro accepts no input tokens.
#[cfg(feature = "metric-instrumentation")]
#[proc_macro]
pub fn metric_success_label(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    if !input.is_empty() {
        return "compile_error!(\"metric_success_label!() takes no arguments\");"
            .parse()
            .expect("valid TokenStream");
    }
    "\"success\"".parse().expect("valid TokenStream")
}
fn type_has_metrics_field(ty: &Type) -> bool {
    let named = |path: &Path, name: &str| {
        path.segments
            .last()
            .is_some_and(|segment| segment.ident == name)
    };
    match ty {
        Type::Path(ty) => named(&ty.path, "StateTransaction"),
        Type::ImplTrait(ty) => ty.bounds.iter().any(|bound| {
            matches!(bound, syn::TypeParamBound::Trait(bound) if named(&bound.path, "StateReadOnly"))
        }),
        _ => false,
    }
}

/// The first state reference must bind a name for the generated calls.
fn arg_metrics(input: &Punctuated<FnArg, Comma>) -> Option<&syn::Ident> {
    for arg in input {
        if let FnArg::Typed(arg) = arg
            && let Type::Reference(ty) = arg.ty.as_ref()
            && type_has_metrics_field(&ty.elem)
        {
            return match arg.pat.as_ref() {
                syn::Pat::Ident(binding) => Some(&binding.ident),
                _ => None,
            };
        }
    }
    None
}

type MetricSpecs = Punctuated<MetricSpec, Comma>;

struct MetricSpec {
    metric_name: LitStr,
    #[cfg(feature = "metric-instrumentation")]
    timing: bool,
}
impl Parse for MetricSpec {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let timing_requested = <syn::Token![+]>::parse(input).is_ok();
        let metric_name_lit = syn::Lit::parse(input)?;
        let metric_name = match metric_name_lit {
            syn::Lit::Str(lit_str) => {
                if lit_str.value().contains(' ') {
                    return Err(syn::Error::new(
                        proc_macro2::Span::call_site(),
                        "Spaces are not allowed. Use underscores '_'",
                    ));
                }
                lit_str
            }
            _ => {
                return Err(syn::Error::new(
                    proc_macro2::Span::call_site(),
                    "Must be a string literal. Format `[+]\"name_of_metric\"`.",
                ));
            }
        };
        #[cfg(not(feature = "metric-instrumentation"))]
        let _ = timing_requested;
        Ok(Self {
            metric_name,
            #[cfg(feature = "metric-instrumentation")]
            timing: timing_requested,
        })
    }
}
impl ToTokens for MetricSpec {
    fn to_tokens(&self, tokens: &mut proc_macro2::TokenStream) {
        self.metric_name.to_tokens(tokens);
    }
}
/// Macro for instrumenting an `isi`'s `impl execute` to track a given metric. To specify a metric,
/// put it as an attribute parameter inside quotes.
///
/// This will increment the `prometheus::IntVec` metric corresponding to the literal provided in
/// quotes, with the second argument being `METRIC_TOTAL_LABEL == "total"`. If the execution of the
/// `Fn`'s body doesn't result in an [`Err`] variant, another metric with the same first argument
/// and `METRIC_SUCCESS_LABEL = "success"` is also incremented. Thus one can infer the number of
/// rejected transactions based on this parameter. If necessary, this macro should be edited to
/// record different [`Err`] variants as different rejections, so we could (in theory), record the
/// number of transactions that got rejected because of e.g. `SignatureCondition` failure.
///
/// If you also want to track the execution time of the `isi`, you should prefix the quoted metric
/// with the `+` symbol. Timing metrics are emitted only when the `metric-instrumentation` feature
/// is enabled; without it the `+` prefix is accepted but timings are a no-op.
///
/// # Examples
///
/// ```rust
/// use iroha_telemetry_derive::metrics;
///
/// # struct Metrics;
/// # impl Metrics {
/// #     fn record_isi_total(&self, _: &str) {}
/// #     fn record_isi_success(&self, _: &str) {}
/// #     fn record_isi_time(&self, _: &str, _: std::time::Duration) {}
/// # }
/// # struct StateTransaction {
/// #     metrics: Metrics,
/// # }
/// # impl StateTransaction {
/// #     fn metrics(&self) -> &Metrics {
/// #         &self.metrics
/// #     }
/// # }
///
/// #[metrics(+"test_query", "another_test_query_without_timing")]
/// fn execute(state: &StateTransaction) -> Result<(), ()> {
///     Ok(())
/// }
/// ```
#[manyhow]
#[proc_macro_attribute]
pub fn metrics(attr: TokenStream, item: TokenStream) -> TokenStream {
    let mut emitter = Emitter::new();
    let Some(func): Option<syn::ItemFn> = emitter.handle(syn::parse2(item)) else {
        return emitter.finish_token_stream();
    };
    if func.sig.ident != "execute" {
        emit!(
            emitter,
            func.sig.ident,
            "Function should be an `impl execute`"
        );
    }
    if func.sig.inputs.is_empty() {
        emit!(
            emitter,
            func.sig,
            "Function must have at least one argument of type `StateTransaction` or `StateReadOnly`."
        );
        return emitter.finish_token_stream();
    }
    let Some(metric_specs) = emitter.handle(MetricSpecs::parse_terminated.parse2(attr)) else {
        return emitter.finish_token_stream();
    };
    let result = impl_metrics(&mut emitter, &metric_specs, &func);
    emitter.finish_token_stream_with(result)
}
fn impl_metrics(emitter: &mut Emitter, specs: &MetricSpecs, func: &syn::ItemFn) -> TokenStream {
    let sig = &func.sig;
    let block = &func.block;
    match &sig.output {
        syn::ReturnType::Default => emit!(
            emitter,
            sig.output,
            "`Fn` must return `Result`. Returns nothing instead. "
        ),
        syn::ReturnType::Type(_, typ) => match typ.as_ref() {
            Type::Path(pth) => {
                let type_name = &pth.path.segments.last().expect("non-empty path").ident;
                if *type_name != "Result" {
                    emit!(
                        emitter,
                        type_name,
                        "Should return `Result`. Found {}",
                        type_name
                    );
                }
            }
            _ => emit!(
                emitter,
                typ,
                "Should return `Result`. Non-path result type specification found"
            ),
        },
    }
    let Some(metric_arg_ident) = arg_metrics(&sig.inputs) else {
        emit!(
            emitter,
            sig.inputs,
            "At least one argument must be a `StateTransaction` or `StateReadOnly`."
        );
        return TokenStream::new();
    };
    #[cfg(feature = "metric-instrumentation")]
    let generated = {
        let mut totals = TokenStream::new();
        let mut successes = TokenStream::new();
        let mut times = TokenStream::new();
        let record = |call| wrap_metrics(metric_arg_ident, call);
        for spec in specs {
            totals.extend(record(quote!(record_isi_total(#spec))));
            successes.extend(record(quote!(record_isi_success(#spec))));
            if spec.timing {
                times.extend(record(quote!(record_isi_time(#spec, started_at.elapsed()))));
            }
        }
        let timing_start = (!times.is_empty()).then(|| {
            quote!(
                #[cfg(feature = "telemetry")]
                let started_at = std::time::Instant::now();
            )
        });
        quote!(
            #timing_start
            // Preserve the two separate pipe tokens emitted by syn for a closure.
            let res = (| | #block)();
            #times
            #totals
            if res.is_ok() {
                #successes
            }
            res
        )
    };
    #[cfg(not(feature = "metric-instrumentation"))]
    let generated = {
        let _ = (specs, metric_arg_ident);
        quote!(#block)
    };
    // Keep inner attributes on the function body, outside the instrumented closure.
    let outer = func
        .attrs
        .iter()
        .filter(|attr| matches!(attr.style, syn::AttrStyle::Outer));
    let inner = func
        .attrs
        .iter()
        .filter(|attr| matches!(attr.style, syn::AttrStyle::Inner(_)));
    let vis = &func.vis;
    quote!(#(#outer)* #vis #sig { #(#inner)* #generated })
}

#[cfg(feature = "metric-instrumentation")]
fn wrap_metrics(metric_arg_ident: &proc_macro2::Ident, call: TokenStream) -> TokenStream {
    quote!(
        #[cfg(feature = "telemetry")]
        {
            #metric_arg_ident.metrics().#call;
        }
        #[cfg(not(feature = "telemetry"))]
        {
            let _ = &#metric_arg_ident;
        }
    )
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_matching_state_reference_must_bind_an_identifier() {
        let func: syn::ItemFn = syn::parse_quote! {
            fn execute(x: StateTransaction, tx: &mut crate::StateTransaction<'_>, other: &StateTransaction) {}
        };
        assert_eq!(arg_metrics(&func.sig.inputs).unwrap(), "tx");
        let func: syn::ItemFn = syn::parse_quote! {
            fn execute(view: &impl crate::StateReadOnly) {}
        };
        assert_eq!(arg_metrics(&func.sig.inputs).unwrap(), "view");
        let func: syn::ItemFn = syn::parse_quote! {
            fn execute(_: &StateTransaction, other: &StateTransaction) {}
        };
        assert!(arg_metrics(&func.sig.inputs).is_none());
    }

    #[test]
    fn expansion_preserves_attributes_signature_and_metric_order() {
        let func: syn::ItemFn = syn::parse_quote! {
            #[inline]
            pub(crate) fn execute<T>(x: T, tx: &mut crate::StateTransaction<'_>) -> std::result::Result<(), ()>
            where T: Copy {
                #![allow(unused_variables)]
                Ok(())
            }
        };
        let specs: MetricSpecs = syn::parse_quote!(+"first", "plain", +"last",);
        let mut emitter = Emitter::new();
        let expanded = impl_metrics(&mut emitter, &specs, &func);
        assert!(emitter.finish_token_stream().is_empty());
        let mut output: syn::ItemFn = syn::parse2(expanded).unwrap();
        let body = std::mem::replace(&mut output.block, func.block.clone());
        assert_eq!(quote!(#output).to_string(), quote!(#func).to_string());
        #[cfg(not(feature = "metric-instrumentation"))]
        assert_eq!(
            quote!(#body).to_string(),
            quote!({ { Ok(()) } }).to_string()
        );
        #[cfg(feature = "metric-instrumentation")]
        {
            let body = quote!(#body).to_string();
            let calls: Vec<_> = body
                .split("record_isi_")
                .skip(1)
                .map(|call| call.split_once('(').unwrap())
                .map(|(name, args)| (name.trim(), args.split('"').nth(1).unwrap()))
                .collect();
            assert_eq!(
                calls,
                [
                    ("time", "first"),
                    ("time", "last"),
                    ("total", "first"),
                    ("total", "plain"),
                    ("total", "last"),
                    ("success", "first"),
                    ("success", "plain"),
                    ("success", "last"),
                ]
            );
        }
    }

    #[test]
    fn metric_spec_parses_plus_prefix() {
        let spec: MetricSpec = syn::parse_str("+\"timed_metric\"").expect("parse metric spec");
        assert_eq!(spec.metric_name.value(), "timed_metric");
        #[cfg(feature = "metric-instrumentation")]
        assert!(spec.timing);
    }
    #[test]
    fn metric_spec_parses_plain_name() {
        let spec: MetricSpec = syn::parse_str("\"plain_metric\"").expect("parse metric spec");
        assert_eq!(spec.metric_name.value(), "plain_metric");
        #[cfg(feature = "metric-instrumentation")]
        assert!(!spec.timing);
    }
    #[cfg(feature = "metric-instrumentation")]
    #[test]
    fn wrap_metrics_emits_cfg_blocks() {
        let metric_ident = proc_macro2::Ident::new("state_tx", proc_macro2::Span::call_site());
        let wrapped = wrap_metrics(&metric_ident, quote!(record_isi_total("x")));
        let compact: String = wrapped
            .to_string()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        assert!(compact.contains(r#"state_tx.metrics().record_isi_total("x");"#));
        assert!(compact.contains("cfg(feature=\"telemetry\")"));
        assert!(compact.contains("cfg(not(feature=\"telemetry\"))"));
        assert!(compact.contains("let_=&state_tx;"));
    }
}
