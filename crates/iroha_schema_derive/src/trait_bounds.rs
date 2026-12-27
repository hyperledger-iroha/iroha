//! Infer the bounds needed by schema names and field registrations.

use proc_macro2::{Ident, TokenStream};
use quote::quote;
use syn::{
    Generics, Type, TypePath, WherePredicate, parse_quote,
    visit::{self, Visit},
};

use crate::{IntoSchemaData, IntoSchemaField, IntoSchemaInput};

/// Type names use every type parameter, even ones used only in skipped fields.
pub(super) fn add_parameters(generics: &mut Generics, bound: TokenStream) -> Vec<Ident> {
    let params: Vec<_> = generics.type_params().map(|p| p.ident.clone()).collect();
    for param in &params {
        generics
            .make_where_clause()
            .predicates
            .push(parse_quote!(#param: #bound));
    }
    params
}

pub(super) fn add_schema_bounds(input: &mut IntoSchemaInput) {
    let params = add_parameters(&mut input.generics, quote!(iroha_schema::IntoSchema));
    if params.is_empty() {
        return;
    }

    let predicates = &mut input.generics.make_where_clause().predicates;
    let mut add = |predicate: WherePredicate| {
        if !predicates.iter().any(|existing| existing == &predicate) {
            predicates.push(predicate);
        }
    };
    let mut visit_field = |field: &IntoSchemaField| {
        // Compact bounds are independent of whether the field is registered.
        if field.codec_attrs.skip && !field.codec_attrs.compact {
            return;
        }
        let ty = &field.ty;
        let mut uses = FieldUses {
            owner: &input.ident,
            params: &params,
            generic: false,
            recursive: false,
            paths: Vec::new(),
        };
        uses.visit_type(ty);
        if !uses.generic {
            return;
        }
        if field.codec_attrs.compact {
            add(parse_quote!(iroha_schema::Compact<#ty>: iroha_schema::IntoSchema));
            return;
        }
        for path in uses.paths {
            add(parse_quote!(#path: iroha_schema::IntoSchema));
        }
        // Arrays, tuples, etc. also need a bound on the field as a whole.
        if !uses.recursive && !matches!(ty, Type::Path(_)) {
            add(parse_quote!(#ty: iroha_schema::IntoSchema));
        }
    };
    match &input.data {
        IntoSchemaData::Struct(fields) => fields.iter().for_each(visit_field),
        IntoSchemaData::Enum(variants) => {
            for variant in variants {
                if !variant.codec_attrs.skip {
                    variant.fields.iter().for_each(&mut visit_field);
                }
            }
        }
    }
}

/// Keep the outermost generic paths that do not contain the type being derived.
/// A bound on `Vec<(Tree<T>, T::Item)>` would create a cycle for `Tree`, but
/// `T::Item` still needs its own bound.
struct FieldUses<'a, 'ast> {
    owner: &'a Ident,
    params: &'a [Ident],
    generic: bool,
    recursive: bool,
    paths: Vec<&'ast TypePath>,
}

impl<'ast> Visit<'ast> for FieldUses<'_, 'ast> {
    fn visit_ident(&mut self, ident: &'ast Ident) {
        self.generic |= self.params.contains(ident);
    }

    fn visit_type_path(&mut self, path: &'ast TypePath) {
        let parent = (self.generic, self.recursive);
        let start = self.paths.len();
        self.generic = false;
        self.recursive = path
            .path
            .segments
            .first()
            .is_some_and(|s| &s.ident == self.owner);
        visit::visit_type_path(self, path);

        if self.generic && !self.recursive {
            // This path covers its descendants. Bare parameters are already bounded.
            self.paths.truncate(start);
            if path.qself.is_some()
                || !path
                    .path
                    .get_ident()
                    .is_some_and(|id| self.params.contains(id))
            {
                self.paths.push(path);
            }
        }
        self.generic |= parent.0;
        self.recursive |= parent.1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use darling::FromDeriveInput;

    #[test]
    fn only_distinct_nonrecursive_field_bounds_are_generated() {
        let declaration = parse_quote! {
            enum Tree<T: Source> where T: Clone {
                Leaf(T),
                AlsoLeaf(Option<T>, Option<T>),
                Branch(Vec<(Tree<T>, T::Item)>),
                Batch { values: [T::Item; 2], #[codec(skip)] cache: Cache<T> },
                Number(#[codec(compact)] T),
                #[codec(skip)]
                Hidden(Other<T>),
            }
        };
        let mut input = IntoSchemaInput::from_derive_input(&declaration).unwrap();
        add_schema_bounds(&mut input);
        let expected: syn::WhereClause = parse_quote! {
            where T: Clone,
                T: iroha_schema::IntoSchema,
                Option<T>: iroha_schema::IntoSchema,
                T::Item: iroha_schema::IntoSchema,
                [T::Item; 2]: iroha_schema::IntoSchema,
                iroha_schema::Compact<T>: iroha_schema::IntoSchema
        };
        assert_eq!(input.generics.where_clause, Some(expected));
    }
}
