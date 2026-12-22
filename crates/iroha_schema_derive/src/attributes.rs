//! Validate shared Norito attributes and retain the names used in schema metadata.

use std::collections::BTreeSet;

use darling::FromMeta;
use syn::{Attribute, LitStr, Token, meta::ParseNestedMeta};

use crate::rename::RenameRule;

fn parse_norito(
    attrs: &[Attribute],
    mut parse: impl FnMut(&ParseNestedMeta<'_>) -> syn::Result<()>,
) -> darling::Result<()> {
    for attr in attrs.iter().filter(|attr| attr.path().is_ident("norito")) {
        attr.parse_nested_meta(|meta| parse(&meta))?;
    }
    Ok(())
}

fn string_attr(meta: &ParseNestedMeta<'_>, value: &mut Option<String>) -> syn::Result<()> {
    let lit: LitStr = meta.value()?.parse()?;
    if value.replace(lit.value()).is_some() {
        let name = meta.path.require_ident()?;
        return Err(meta.error(format!("duplicate `{name}` attribute")));
    }
    Ok(())
}

fn check_helper_path(meta: &ParseNestedMeta<'_>) -> syn::Result<()> {
    let value = meta.value()?.parse::<LitStr>()?.value();
    syn::parse_str::<syn::Path>(&value)
        .map(|_| ())
        .map_err(|err| meta.error(format!("invalid path `{value}`: {err}")))
}

fn has_value(meta: &ParseNestedMeta<'_>) -> bool {
    meta.input.peek(Token![=]) || meta.input.peek(syn::token::Paren)
}

#[derive(Debug, Default)]
pub(super) struct NoritoContainerAttrs {
    pub(super) rename_all: Option<RenameRule>,
    pub(super) tag: Option<String>,
    pub(super) content: Option<String>,
}

impl NoritoContainerAttrs {
    pub(super) fn from_attributes(attrs: &[Attribute]) -> darling::Result<Self> {
        let mut parsed = Self::default();
        let mut seen = BTreeSet::new();
        parse_norito(attrs, |meta| {
            let Some(ident) = meta.path.get_ident() else {
                return Err(meta.error("unknown `norito` container attribute"));
            };
            let name = ident.to_string();
            match name.as_str() {
                "rename_all" => {
                    let lit: LitStr = meta.value()?.parse()?;
                    if parsed.rename_all.is_some() {
                        return Err(darling::Error::duplicate_field("rename_all").into());
                    }
                    parsed.rename_all = Some(RenameRule::from_string(&lit.value())?);
                }
                "tag" => string_attr(meta, &mut parsed.tag)?,
                "content" => string_attr(meta, &mut parsed.content)?,
                "validate" => {
                    check_helper_path(meta)?;
                    if !seen.insert(name) {
                        return Err(meta.error("duplicate `validate` attribute"));
                    }
                }
                "decode_fields" | "no_fast_from_json" | "reuse_archived" | "decode_from_slice"
                | "deny_unknown_fields" => {
                    if has_value(meta) {
                        return Err(meta.error(if name == "decode_fields" {
                            "decode_fields does not take a value"
                        } else {
                            "this `norito` container flag does not take a value"
                        }));
                    }
                    if !seen.insert(name) {
                        return Err(meta.error(format!("duplicate {ident} attribute")));
                    }
                }
                "schema_name" => return Err(meta.error(
                    "schema_name is unsupported; declare identity once with NoritoSchema and #[norito_schema(name = \"...\")] (with frame = \"...\" for an explicit projection)",
                )),
                _ => return Err(meta.error("unknown `norito` container attribute")),
            }
            Ok(())
        })?;
        Ok(parsed)
    }
}

pub(super) fn variant_rename(attrs: &[Attribute]) -> darling::Result<Option<String>> {
    let mut rename = None;
    parse_norito(attrs, |meta| {
        if !meta.path.is_ident("rename") {
            return Err(meta.error("unknown `norito` variant attribute"));
        }
        string_attr(meta, &mut rename)
    })?;
    Ok(rename)
}

pub(super) fn field_rename(attrs: &[Attribute]) -> darling::Result<Option<String>> {
    const CONFLICT: &str = "`json` cannot be combined with `with` or `bounded_with`";
    let mut rename = None;
    let mut seen = BTreeSet::new();
    parse_norito(attrs, |meta| {
        let Some(ident) = meta.path.get_ident() else {
            return Err(meta.error("unknown `norito` field attribute"));
        };
        let name = ident.to_string();
        match name.as_str() {
            "rename" => return string_attr(meta, &mut rename),
            "skip" | "required" | "flatten" => {
                if has_value(meta) {
                    return Err(meta.error(format!("`{name}` does not take a value")));
                }
            }
            "default" => {
                if seen.contains("default") {
                    return Err(meta.error("duplicate `default` attribute"));
                }
                if has_value(meta) {
                    check_helper_path(meta)?;
                }
            }
            "skip_serializing_if" => check_helper_path(meta)?,
            "with" | "bounded_with" | "json" => {
                if seen.contains("json")
                    || (name == "json" && (seen.contains("with") || seen.contains("bounded_with")))
                {
                    return Err(meta.error(CONFLICT));
                }
                check_helper_path(meta)?;
            }
            _ => return Err(meta.error("unknown `norito` field attribute")),
        }
        if !seen.insert(name) {
            return Err(meta.error(format!("duplicate `{ident}` attribute")));
        }
        Ok(())
    })?;
    Ok(rename)
}

#[cfg(test)]
mod tests {
    use super::*;
    use syn::parse_quote;

    #[test]
    fn retired_frame_identity_is_rejected_by_schema_derives() {
        let error = NoritoContainerAttrs::from_attributes(&[parse_quote!(
            #[norito(schema_name = "unused")]
        )])
        .unwrap_err();
        assert!(error.to_string().contains("schema_name is unsupported"));
        assert!(error.to_string().contains("NoritoSchema"));
    }

    #[test]
    fn attributes_are_checked_across_separate_lists() {
        let names = [
            parse_quote!(#[norito(rename = "first")]),
            parse_quote!(#[norito(rename = "second")]),
        ];
        for error in [
            field_rename(&names).unwrap_err(),
            variant_rename(&names).unwrap_err(),
        ] {
            assert!(error.to_string().contains("duplicate `rename` attribute"));
        }
        let flags = [
            parse_quote!(#[norito(decode_from_slice)]),
            parse_quote!(#[norito(deny_unknown_fields, decode_from_slice)]),
        ];
        let error = NoritoContainerAttrs::from_attributes(&flags).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("duplicate decode_from_slice attribute")
        );
    }

    #[test]
    fn default_does_not_consume_the_following_attribute() {
        let attrs = [parse_quote!(#[norito(default, rename = "",)])];
        assert_eq!(field_rename(&attrs).unwrap().as_deref(), Some(""));
        for attr in [
            parse_quote!(#[norito(default, default)]),
            parse_quote!(#[norito(default, unknown)]),
            parse_quote!(#[norito(default = "invalid::")]),
            parse_quote!(#[norito(default())]),
        ] {
            assert!(field_rename(&[attr]).is_err());
        }
    }
}
