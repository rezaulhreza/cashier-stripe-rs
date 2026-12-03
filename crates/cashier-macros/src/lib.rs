//! The `Billable` derive macro of `cashier-stripe-rs`.
//!
//! Use the macro through the `cashier` crate, which re-exports it beside the
//! `Billable` trait:
//!
//! ```ignore
//! use cashier::prelude::*;
//!
//! #[derive(Billable)]
//! struct User {
//!     id: i64,
//!     email: String,
//!     stripe_id: Option<String>,
//! }
//! ```
//!
//! The documentation of `cashier::Billable` lists the fields that the macro
//! reads.

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::quote;
use syn::punctuated::Punctuated;
use syn::{Data, DeriveInput, Field, Fields, Ident, LitStr, Path, Token, parse_macro_input};

/// Implements `cashier::Billable` for a struct with named fields.
///
/// The macro reads these fields by name:
///
/// - `id` (or the field marked `#[billable(id)]`): the billable key. Its type
///   must convert into `cashier::store::BillableId`, for example `i64`, `i32`,
///   `u32`, `uuid::Uuid` or `String`. Required.
/// - `stripe_id: Option<String>`: the Stripe customer ID. Required.
/// - `pm_type` and `pm_last_four` (`Option<String>`) and `trial_ends_at`
///   (`Option<chrono::DateTime<chrono::Utc>>`): optional.
/// - `name`, `email` and `phone` (`String` or `Option<String>`), or the fields
///   marked `#[billable(name)]`, `#[billable(email)]` and `#[billable(phone)]`:
///   optional. They become the name, email and phone sent to Stripe.
///
/// The struct attribute `#[billable(crate = "path")]` sets the path of the
/// `cashier` crate when the dependency has another name.
#[proc_macro_derive(Billable, attributes(billable))]
pub fn derive_billable(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// A field role that a `#[billable(..)]` field attribute can assign.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Id,
    Name,
    Email,
    Phone,
}

impl Role {
    const ALL: [Role; 4] = [Role::Id, Role::Name, Role::Email, Role::Phone];

    fn key(self) -> &'static str {
        match self {
            Role::Id => "id",
            Role::Name => "name",
            Role::Email => "email",
            Role::Phone => "phone",
        }
    }

    fn from_ident(ident: &Ident) -> Option<Role> {
        Role::ALL.into_iter().find(|role| ident == role.key())
    }
}

fn expand(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let krate = crate_path(input)?;
    let fields = named_fields(input)?;

    let mut marked: Vec<(Role, &Field)> = Vec::new();
    for field in fields {
        for role in field_roles(field)? {
            if marked.iter().any(|(other, _)| *other == role) {
                return Err(syn::Error::new_spanned(
                    field,
                    format!(
                        "`#[billable({})]` is set on more than one field",
                        role.key()
                    ),
                ));
            }
            marked.push((role, field));
        }
    }
    let field_for = |role: Role| -> Option<&Ident> {
        marked
            .iter()
            .find(|(other, _)| *other == role)
            .map(|(_, field)| field)
            .copied()
            .or_else(|| named(fields, role.key()))
            .and_then(|field| field.ident.as_ref())
    };

    let Some(id) = field_for(Role::Id) else {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "`#[derive(Billable)]` needs an `id` field or a field marked `#[billable(id)]`",
        ));
    };
    if named(fields, "stripe_id").is_none() {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "`#[derive(Billable)]` needs a `stripe_id: Option<String>` field",
        ));
    }

    let details = [
        (Role::Name, quote!(stripe_name)),
        (Role::Email, quote!(stripe_email)),
        (Role::Phone, quote!(stripe_phone)),
    ]
    .into_iter()
    .filter_map(|(role, method)| {
        let field = field_for(role)?;
        Some(quote! {
            fn #method(&self) -> ::core::option::Option<::std::string::String> {
                #krate::__private::BillableField::to_stripe_value(&self.#field)
            }
        })
    });

    let columns = column_methods(&krate, fields);

    let ident = &input.ident;
    let (impl_generics, type_generics, where_clause) = input.generics.split_for_impl();
    Ok(quote! {
        impl #impl_generics #krate::Billable for #ident #type_generics #where_clause {
            fn billable_id(&self) -> #krate::store::BillableId {
                ::core::convert::From::from(::core::clone::Clone::clone(&self.#id))
            }

            fn stripe_id(&self) -> ::core::option::Option<&str> {
                ::core::option::Option::as_deref(&self.stripe_id)
            }

            fn set_stripe_id(&mut self, stripe_id: ::core::option::Option<::std::string::String>) {
                self.stripe_id = stripe_id;
            }

            #(#details)*
            #columns
        }
    })
}

/// The getters and setters of the `pm_type`, `pm_last_four` and
/// `trial_ends_at` fields that the struct has.
fn column_methods(krate: &Path, fields: &Punctuated<Field, Token![,]>) -> TokenStream2 {
    let payment_method = ["pm_type", "pm_last_four"]
        .into_iter()
        .filter(|name| named(fields, name).is_some())
        .map(|name| {
            let field = Ident::new(name, Span::call_site());
            let setter = Ident::new(&format!("set_{name}"), Span::call_site());
            quote! {
                fn #field(&self) -> ::core::option::Option<&str> {
                    ::core::option::Option::as_deref(&self.#field)
                }

                fn #setter(&mut self, value: ::core::option::Option<::std::string::String>) {
                    self.#field = value;
                }
            }
        });

    let trial = named(fields, "trial_ends_at").map(|_| {
        quote! {
            fn trial_ends_at(
                &self,
            ) -> ::core::option::Option<
                #krate::__private::chrono::DateTime<#krate::__private::chrono::Utc>,
            > {
                ::core::clone::Clone::clone(&self.trial_ends_at)
            }

            fn set_trial_ends_at(
                &mut self,
                value: ::core::option::Option<
                    #krate::__private::chrono::DateTime<#krate::__private::chrono::Utc>,
                >,
            ) {
                self.trial_ends_at = value;
            }
        }
    });

    quote! {
        #(#payment_method)*
        #trial
    }
}

/// The path of the `cashier` crate: `::cashier`, or the path from
/// `#[billable(crate = "..")]`.
fn crate_path(input: &DeriveInput) -> syn::Result<Path> {
    let mut path: Option<Path> = None;
    for attr in input.attrs.iter().filter(|a| a.path().is_ident("billable")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("crate") {
                let value: LitStr = meta.value()?.parse()?;
                path = Some(value.parse()?);
                Ok(())
            } else {
                Err(meta.error("unknown struct attribute; expected `crate = \"path\"`"))
            }
        })?;
    }
    Ok(path.unwrap_or_else(|| syn::parse_quote!(::cashier)))
}

fn named_fields(input: &DeriveInput) -> syn::Result<&Punctuated<Field, Token![,]>> {
    match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(fields) => Ok(&fields.named),
            _ => Err(syn::Error::new_spanned(
                &input.ident,
                "`#[derive(Billable)]` needs a struct with named fields",
            )),
        },
        Data::Enum(_) | Data::Union(_) => Err(syn::Error::new_spanned(
            &input.ident,
            "`#[derive(Billable)]` needs a struct with named fields",
        )),
    }
}

/// The roles that the `#[billable(..)]` attributes of `field` assign.
fn field_roles(field: &Field) -> syn::Result<Vec<Role>> {
    let mut roles = Vec::new();
    for attr in field.attrs.iter().filter(|a| a.path().is_ident("billable")) {
        attr.parse_nested_meta(|meta| {
            match meta.path.get_ident().and_then(Role::from_ident) {
                Some(role) => roles.push(role),
                None => {
                    return Err(meta.error(
                        "unknown field attribute; expected `id`, `name`, `email` or `phone`",
                    ));
                }
            }
            Ok(())
        })?;
    }
    Ok(roles)
}

fn named<'a>(fields: &'a Punctuated<Field, Token![,]>, name: &str) -> Option<&'a Field> {
    fields
        .iter()
        .find(|field| field.ident.as_ref().is_some_and(|ident| ident == name))
}
