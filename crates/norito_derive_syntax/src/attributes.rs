//! Parse the `#[norito(...)]` options of declarations, variants and fields.

use syn::{Attribute, Ident, LitStr, Path, Token, meta::ParseNestedMeta};

use crate::rename::RenameRule;

fn parse_norito(
    attrs: &[Attribute],
    mut parse: impl FnMut(&ParseNestedMeta<'_>) -> syn::Result<()>,
) -> syn::Result<()> {
    for attr in attrs.iter().filter(|attr| attr.path().is_ident("norito")) {
        attr.parse_nested_meta(|meta| parse(&meta))?;
    }
    Ok(())
}

/// The option's name, or an empty string for a path with several segments.
fn option_name(meta: &ParseNestedMeta<'_>) -> String {
    meta.path
        .get_ident()
        .map(ToString::to_string)
        .unwrap_or_default()
}

fn set<T>(
    meta: &ParseNestedMeta<'_>,
    name: &str,
    slot: &mut Option<T>,
    value: T,
) -> syn::Result<()> {
    match slot.replace(value) {
        None => Ok(()),
        Some(_) => Err(meta.error(format!("duplicate {name} attribute"))),
    }
}

fn set_flag(meta: &ParseNestedMeta<'_>, name: &str, flag: &mut bool) -> syn::Result<()> {
    if meta.input.peek(Token![=]) || meta.input.peek(syn::token::Paren) {
        return Err(meta.error(format!("{name} does not take a value")));
    }
    if std::mem::replace(flag, true) {
        return Err(meta.error(format!("duplicate {name} attribute")));
    }
    Ok(())
}

fn string(meta: &ParseNestedMeta<'_>) -> syn::Result<String> {
    Ok(meta.value()?.parse::<LitStr>()?.value())
}

/// A quoted path, such as `"module::helper"`.
fn path(meta: &ParseNestedMeta<'_>) -> syn::Result<Path> {
    let value = string(meta)?;
    syn::parse_str(&value).map_err(|error| meta.error(format!("invalid path `{value}`: {error}")))
}

/// Options on a struct or enum.
#[derive(Default)]
pub struct ContainerAttr {
    rename_all: Option<RenameRule>,
    /// Function that checks a value after binary reconstruction.
    pub validate: Option<Path>,
    /// Reject JSON keys that the declaration does not define.
    pub deny_unknown_fields: bool,
    /// Also implement the borrowed slice decoder.
    pub decode_from_slice: bool,
    /// Decode the fields into a caller's destination.
    pub decode_fields: bool,
    /// Use an existing `Archived` alias instead of generating one.
    pub reuse_archived: bool,
    /// Do not implement the direct JSON reader.
    pub no_fast_from_json: bool,
    /// JSON key that holds an enum's variant name.
    pub tag: Option<String>,
    /// JSON key that holds an enum variant's payload.
    pub content: Option<String>,
}

impl ContainerAttr {
    /// Parse the options, rejecting unknown and repeated names.
    ///
    /// # Errors
    ///
    /// Returns a diagnostic at the first invalid option.
    pub fn parse(attrs: &[Attribute]) -> syn::Result<Self> {
        let mut out = Self::default();
        parse_norito(attrs, |meta| {
            let name = option_name(meta);
            match name.as_str() {
                "rename_all" => {
                    let rule = RenameRule::parse(&meta.value()?.parse()?)?;
                    set(meta, &name, &mut out.rename_all, rule)
                }
                "validate" => set(meta, "`validate`", &mut out.validate, path(meta)?),
                "tag" => set(meta, "`tag`", &mut out.tag, string(meta)?),
                "content" => set(meta, "`content`", &mut out.content, string(meta)?),
                "deny_unknown_fields" => set_flag(meta, &name, &mut out.deny_unknown_fields),
                "decode_from_slice" => set_flag(meta, &name, &mut out.decode_from_slice),
                "decode_fields" => set_flag(meta, &name, &mut out.decode_fields),
                "reuse_archived" => set_flag(meta, &name, &mut out.reuse_archived),
                "no_fast_from_json" => set_flag(meta, &name, &mut out.no_fast_from_json),
                "schema_name" => Err(meta.error(
                    "schema_name is unsupported; declare identity once with NoritoSchema and #[norito_schema(name = \"...\")] (with frame = \"...\" for an explicit projection)",
                )),
                _ => Err(meta.error("unknown `norito` container attribute")),
            }
        })?;
        Ok(out)
    }

    /// The external name of a struct field or enum variant: its explicit name,
    /// else the container's rule, else the Rust identifier.
    #[must_use]
    pub fn rename(&self, ident: &Ident, explicit: Option<&str>) -> String {
        match (explicit, self.rename_all) {
            (Some(name), _) => name.to_owned(),
            (None, Some(rule)) => rule.apply(&ident.to_string()),
            (None, None) => ident.to_string(),
        }
    }
}

/// Options on an enum variant.
#[derive(Default)]
pub struct VariantAttr {
    /// Explicit external name.
    pub rename: Option<String>,
}

impl VariantAttr {
    /// Parse the options, rejecting unknown and repeated names.
    ///
    /// # Errors
    ///
    /// Returns a diagnostic at the first invalid option.
    pub fn parse(attrs: &[Attribute]) -> syn::Result<Self> {
        let mut out = Self::default();
        parse_norito(attrs, |meta| match option_name(meta).as_str() {
            "rename" => set(meta, "`rename`", &mut out.rename, string(meta)?),
            _ => Err(meta.error("unknown `norito` variant attribute")),
        })?;
        Ok(out)
    }
}

/// Options on a field.
#[derive(Default)]
pub struct FieldAttr {
    /// Explicit JSON key.
    pub rename: Option<String>,
    /// Leave the field out of every encoding.
    pub skip: bool,
    /// Require this `Option` field's key to be present in JSON.
    pub required: bool,
    /// Use a default when the field is missing from JSON.
    pub default: bool,
    /// Function that computes the missing field's default.
    pub default_fn: Option<Path>,
    /// Predicate that omits the field from JSON when it returns true.
    pub skip_serializing_if: Option<Path>,
    /// Module with the field's custom JSON functions.
    pub with: Option<Path>,
    /// Function that writes the field into a bounded JSON sink.
    pub bounded_with: Option<Path>,
    /// Merge the field's JSON object into the enclosing one.
    pub flatten: bool,
}

impl FieldAttr {
    /// Parse the options, rejecting unknown, repeated and conflicting names.
    ///
    /// # Errors
    ///
    /// Returns a diagnostic at the first invalid option.
    pub fn parse(attrs: &[Attribute]) -> syn::Result<Self> {
        let mut out = Self::default();
        let mut combined_json = false;
        parse_norito(attrs, |meta| {
            let name = option_name(meta);
            let quoted = format!("`{name}`");
            match name.as_str() {
                "rename" => set(meta, &quoted, &mut out.rename, string(meta)?),
                "skip" => set_flag(meta, &quoted, &mut out.skip),
                "required" => set_flag(meta, &quoted, &mut out.required),
                "flatten" => set_flag(meta, &quoted, &mut out.flatten),
                "default" => {
                    if std::mem::replace(&mut out.default, true) {
                        return Err(meta.error("duplicate `default` attribute"));
                    }
                    if meta.input.peek(Token![=]) {
                        out.default_fn = Some(path(meta)?);
                    }
                    Ok(())
                }
                "skip_serializing_if" => {
                    set(meta, &quoted, &mut out.skip_serializing_if, path(meta)?)
                }
                "with" | "bounded_with" | "json" => {
                    if combined_json
                        || (name == "json" && (out.with.is_some() || out.bounded_with.is_some()))
                    {
                        return Err(
                            meta.error("`json` cannot be combined with `with` or `bounded_with`")
                        );
                    }
                    let helper = path(meta)?;
                    match name.as_str() {
                        "with" => set(meta, &quoted, &mut out.with, helper),
                        "bounded_with" => set(meta, &quoted, &mut out.bounded_with, helper),
                        _ => {
                            combined_json = true;
                            let mut bounded = helper.clone();
                            bounded.segments.push(syn::parse_quote!(serialize_bounded));
                            out.with = Some(helper);
                            out.bounded_with = Some(bounded);
                            Ok(())
                        }
                    }
                }
                _ => Err(meta.error("unknown `norito` field attribute")),
            }
        })?;
        Ok(out)
    }

    /// The JSON key of an enum variant's field: its explicit name, else the
    /// Rust identifier. An enum's `rename_all` names only the variants.
    #[must_use]
    pub fn variant_field_name(&self, ident: &Ident) -> String {
        self.rename.clone().unwrap_or_else(|| ident.to_string())
    }
}

#[cfg(test)]
mod tests {
    use quote::ToTokens as _;
    use syn::parse_quote;

    use super::*;

    const HELPER_CONFLICT: &str = "`json` cannot be combined with `with` or `bounded_with`";

    fn text(path: Option<Path>) -> String {
        path.expect("path").to_token_stream().to_string()
    }

    /// Check that every list is refused, with a message that starts as expected.
    fn rejected<T>(
        parse: fn(&[Attribute]) -> syn::Result<T>,
        cases: impl IntoIterator<Item = (Attribute, &'static str)>,
    ) {
        for (attr, expected) in cases {
            let source = attr.to_token_stream();
            let Err(error) = parse(&[attr]) else {
                panic!("{source} must be rejected");
            };
            assert!(error.to_string().starts_with(expected), "{source}: {error}");
        }
    }

    #[test]
    fn container_options_are_parsed() {
        let attrs = ContainerAttr::parse(&[
            parse_quote!(#[norito(tag = "kind", content = "payload", deny_unknown_fields)]),
            parse_quote!(#[doc = "other attributes are ignored"]),
            parse_quote!(#[norito(
                decode_fields,
                decode_from_slice,
                no_fast_from_json,
                reuse_archived,
                rename_all = "camelCase",
                validate = "Self::checked",
            )]),
        ])
        .expect("known options");
        assert_eq!(attrs.tag.as_deref(), Some("kind"));
        assert_eq!(attrs.content.as_deref(), Some("payload"));
        assert!(attrs.deny_unknown_fields);
        assert!(attrs.decode_fields);
        assert!(attrs.decode_from_slice);
        assert!(attrs.no_fast_from_json);
        assert!(attrs.reuse_archived);
        assert_eq!(text(attrs.validate), "Self :: checked");
    }

    #[test]
    fn explicit_names_win_over_the_container_rule() {
        let field: Ident = parse_quote!(field_name);
        let plain = ContainerAttr::default();
        assert_eq!(plain.rename(&field, None), "field_name");
        assert_eq!(plain.rename(&field, Some("")), "");
        for (rule, expected) in [
            ("lowercase", "field_name"),
            ("UPPERCASE", "FIELD_NAME"),
            ("snake_case", "field_name"),
            ("SCREAMING_SNAKE_CASE", "FIELD_NAME"),
            ("kebab-case", "field-name"),
            ("SCREAMING-KEBAB-CASE", "FIELD-NAME"),
            ("camelCase", "fieldName"),
            ("PascalCase", "FieldName"),
        ] {
            let attrs = ContainerAttr::parse(&[parse_quote!(#[norito(rename_all = #rule)])])
                .expect("supported rule");
            assert_eq!(attrs.rename(&field, None), expected);
            assert_eq!(attrs.rename(&field, Some("other name")), "other name");
        }
    }

    #[test]
    fn a_variant_field_keeps_its_identifier_without_an_explicit_name() {
        let field: Ident = parse_quote!(field_name);
        assert_eq!(
            FieldAttr::default().variant_field_name(&field),
            "field_name"
        );
        let renamed = FieldAttr::parse(&[parse_quote!(#[norito(rename = "other name")])])
            .expect("supported option");
        assert_eq!(renamed.variant_field_name(&field), "other name");
    }

    #[test]
    fn invalid_container_options_are_rejected() {
        rejected(
            ContainerAttr::parse,
            [
                (
                    parse_quote!(#[norito(transparent)]),
                    "unknown `norito` container attribute",
                ),
                (
                    parse_quote!(#[norito(other::tag = "kind")]),
                    "unknown `norito` container attribute",
                ),
                (
                    parse_quote!(#[norito(schema_name = "stable", deny_unknown_fields)]),
                    "schema_name is unsupported; declare identity once with NoritoSchema and #[norito_schema(name = \"...\")] (with frame = \"...\" for an explicit projection)",
                ),
                (
                    parse_quote!(#[norito(rename_all = "Title Case")]),
                    "unsupported rename_all value `Title Case`",
                ),
                (
                    parse_quote!(#[norito(rename_all = "camelCase", rename_all = "camelCase")]),
                    "duplicate rename_all attribute",
                ),
                (
                    parse_quote!(#[norito(tag = "a", tag = "b")]),
                    "duplicate `tag` attribute",
                ),
                (
                    parse_quote!(#[norito(content = "a", content = "b")]),
                    "duplicate `content` attribute",
                ),
                (
                    parse_quote!(#[norito(validate = "Self::first", validate = "Self::second")]),
                    "duplicate `validate` attribute",
                ),
                (parse_quote!(#[norito(validate)]), "expected `=`"),
                (
                    parse_quote!(#[norito(validate = 1)]),
                    "expected string literal",
                ),
                (parse_quote!(#[norito(validate = "")]), "invalid path ``"),
                (
                    parse_quote!(#[norito(validate = "Self::checked()")]),
                    "invalid path `Self::checked()`",
                ),
            ],
        );
    }

    #[test]
    fn container_flags_take_no_value_and_appear_once() {
        for name in [
            "deny_unknown_fields",
            "decode_from_slice",
            "decode_fields",
            "reuse_archived",
            "no_fast_from_json",
        ] {
            let flag = Ident::new(name, proc_macro2::Span::call_site());
            let valued = format!("{name} does not take a value");
            let duplicate = format!("duplicate {name} attribute");
            let cases: [(Vec<Attribute>, &str); 5] = [
                (vec![parse_quote!(#[norito(#flag = true)])], &valued),
                (vec![parse_quote!(#[norito(#flag(true))])], &valued),
                (vec![parse_quote!(#[norito(#flag())])], &valued),
                (vec![parse_quote!(#[norito(#flag, #flag)])], &duplicate),
                (
                    vec![
                        parse_quote!(#[norito(#flag)]),
                        parse_quote!(#[norito(tag = "kind", #flag)]),
                    ],
                    &duplicate,
                ),
            ];
            for (attrs, expected) in cases {
                let error = ContainerAttr::parse(&attrs).err().expect("invalid flag");
                assert_eq!(error.to_string(), expected);
            }
        }
    }

    #[test]
    fn variant_names_are_parsed() {
        let attrs = VariantAttr::parse(&[parse_quote!(#[norito(rename = "wire name")])]);
        assert_eq!(attrs.unwrap().rename.as_deref(), Some("wire name"));
        let lists = [
            parse_quote!(#[norito(rename = "first")]),
            parse_quote!(#[norito(rename = "second")]),
        ];
        for error in [
            VariantAttr::parse(&lists).err(),
            FieldAttr::parse(&lists).err(),
        ] {
            let error = error.expect("a name repeated in another list");
            assert_eq!(error.to_string(), "duplicate `rename` attribute");
        }
        rejected(
            VariantAttr::parse,
            [
                (
                    parse_quote!(#[norito(other)]),
                    "unknown `norito` variant attribute",
                ),
                (
                    parse_quote!(#[norito(rename = "a", rename = "b")]),
                    "duplicate `rename` attribute",
                ),
            ],
        );
    }

    #[test]
    fn field_options_are_parsed() {
        let attrs = FieldAttr::parse(&[
            parse_quote!(#[norito(default, rename = "",)]),
            parse_quote!(#[norito(skip, required, flatten)]),
            parse_quote!(#[norito(
                skip_serializing_if = "Option::is_none",
                with = "helpers",
                bounded_with = "helpers::write"
            )]),
        ])
        .expect("known options");
        assert_eq!(attrs.rename.as_deref(), Some(""));
        assert!(attrs.default && attrs.default_fn.is_none());
        assert!(attrs.skip && attrs.required && attrs.flatten);
        assert_eq!(text(attrs.skip_serializing_if), "Option :: is_none");
        assert_eq!(text(attrs.with), "helpers");
        assert_eq!(text(attrs.bounded_with), "helpers :: write");

        let attrs = FieldAttr::parse(&[parse_quote!(#[norito(default = "fallback::id")])])
            .expect("default function");
        assert!(attrs.default);
        assert_eq!(text(attrs.default_fn), "fallback :: id");

        let attrs = FieldAttr::parse(&[parse_quote!(#[norito(json = "checked")])])
            .expect("combined helper module");
        assert_eq!(text(attrs.with), "checked");
        assert_eq!(text(attrs.bounded_with), "checked :: serialize_bounded");
    }

    #[test]
    fn invalid_field_options_are_rejected() {
        rejected(
            FieldAttr::parse,
            [
                (
                    parse_quote!(#[norito(transparant)]),
                    "unknown `norito` field attribute",
                ),
                // The packed layouts' size hint is retired.
                (
                    parse_quote!(#[norito(needs_size)]),
                    "unknown `norito` field attribute",
                ),
                (
                    parse_quote!(#[norito(default, unknown)]),
                    "unknown `norito` field attribute",
                ),
                (
                    parse_quote!(#[norito(rename = "a", rename = "b")]),
                    "duplicate `rename` attribute",
                ),
                (
                    parse_quote!(#[norito(skip, skip)]),
                    "duplicate `skip` attribute",
                ),
                (
                    parse_quote!(#[norito(required, required)]),
                    "duplicate `required` attribute",
                ),
                (
                    parse_quote!(#[norito(flatten, flatten)]),
                    "duplicate `flatten` attribute",
                ),
                (
                    parse_quote!(#[norito(default, default)]),
                    "duplicate `default` attribute",
                ),
                (
                    parse_quote!(#[norito(skip = true)]),
                    "`skip` does not take a value",
                ),
                (
                    parse_quote!(#[norito(required = true)]),
                    "`required` does not take a value",
                ),
                (
                    parse_quote!(#[norito(flatten())]),
                    "`flatten` does not take a value",
                ),
                (parse_quote!(#[norito(default())]), "expected `,`"),
                (
                    parse_quote!(#[norito(default = "invalid::")]),
                    "invalid path `invalid::`",
                ),
                (
                    parse_quote!(#[norito(with = "bad::")]),
                    "invalid path `bad::`",
                ),
                (
                    parse_quote!(#[norito(with = "a", with = "b")]),
                    "duplicate `with` attribute",
                ),
                (
                    parse_quote!(#[norito(bounded_with = "a::write", bounded_with = "b::write")]),
                    "duplicate `bounded_with` attribute",
                ),
                (
                    parse_quote!(#[norito(skip_serializing_if = "a", skip_serializing_if = "b")]),
                    "duplicate `skip_serializing_if` attribute",
                ),
                (
                    parse_quote!(#[norito(json = "a", json = "b")]),
                    HELPER_CONFLICT,
                ),
                (
                    parse_quote!(#[norito(json = "a", with = "b")]),
                    HELPER_CONFLICT,
                ),
                (
                    parse_quote!(#[norito(with = "a", json = "b")]),
                    HELPER_CONFLICT,
                ),
                (
                    parse_quote!(#[norito(json = "a", bounded_with = "b::write")]),
                    HELPER_CONFLICT,
                ),
                (
                    parse_quote!(#[norito(bounded_with = "b::write", json = "a")]),
                    HELPER_CONFLICT,
                ),
            ],
        );
    }
}
