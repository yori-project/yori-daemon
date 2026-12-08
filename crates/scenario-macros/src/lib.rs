//! `#[scenario(id = "S-004", tags = ["fast", "control"])]`: turns an async
//! scenario function into a `yori_scenario::Scenario` the harness can list
//! and run.
//!
//! It owns only the registration: it reads the id, the tags and the
//! one-line story (the function's doc comment, without a leading
//! `S-004:`), and emits a `pub(crate) static` named after the function in
//! upper case. Running scenarios is the harness's job. The static has to be
//! listed in `scenarios/mod.rs`; one that isn't is dead code, which
//! `cargo clippy -- -D warnings` refuses, so a scenario can't be forgotten.

use proc_macro::TokenStream;
use quote::{format_ident, quote};
use syn::{Expr, ExprArray, ExprLit, ItemFn, Lit, LitStr, meta::ParseNestedMeta, parse_macro_input, spanned::Spanned};

/// Register an async scenario function. See the crate docs.
#[proc_macro_attribute]
pub fn scenario(attr: TokenStream, item: TokenStream) -> TokenStream {
    let mut args = Args::default();
    let parser = syn::meta::parser(|meta| args.parse(meta));
    parse_macro_input!(attr with parser);
    let func = parse_macro_input!(item as ItemFn);
    match expand(args, func) {
        Ok(tokens) => tokens.into(),
        Err(e) => e.to_compile_error().into(),
    }
}

#[derive(Default)]
struct Args {
    id: Option<LitStr>,
    tags: Vec<LitStr>,
}

impl Args {
    fn parse(&mut self, meta: ParseNestedMeta) -> syn::Result<()> {
        if meta.path.is_ident("id") {
            self.id = Some(meta.value()?.parse()?);
            Ok(())
        } else if meta.path.is_ident("tags") {
            let list: ExprArray = meta.value()?.parse()?;
            for e in list.elems {
                match e {
                    Expr::Lit(ExprLit { lit: Lit::Str(s), .. }) => self.tags.push(s),
                    other => return Err(syn::Error::new(other.span(), "a tag is a string, like \"fast\"")),
                }
            }
            Ok(())
        } else {
            Err(meta.error("expected `id = \"S-000\"` or `tags = [\"...\"]`"))
        }
    }
}

fn expand(args: Args, func: ItemFn) -> syn::Result<proc_macro2::TokenStream> {
    let Some(id) = args.id else {
        return Err(syn::Error::new(func.sig.ident.span(), "a scenario needs an id: #[scenario(id = \"S-000\")]"));
    };
    let id_text = id.value();
    if !is_catalog_id(&id_text) {
        return Err(syn::Error::new(id.span(), "a scenario id looks like \"S-004\" (S, a dash, three digits)"));
    }
    if func.sig.asyncness.is_none() {
        return Err(syn::Error::new(func.sig.fn_token.span(), "a scenario is an `async fn`"));
    }
    if func.sig.inputs.len() != 1 {
        return Err(syn::Error::new(func.sig.inputs.span(), "a scenario takes one argument: `w: &mut World`"));
    }
    for tag in &args.tags {
        let t = tag.value();
        if t.is_empty() || !t.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
            return Err(syn::Error::new(tag.span(), "a tag is lower case letters, digits and dashes"));
        }
    }

    let story = story(&func, &id_text)?;
    let name = &func.sig.ident;
    let name_text = name.to_string();
    let registration = format_ident!("{}", name_text.to_uppercase());
    let run = format_ident!("__yori_scenario_run_{}", name_text);
    let tags = &args.tags;
    Ok(quote! {
        #func

        #[doc(hidden)]
        fn #run(w: &mut ::yori_scenario::World) -> ::yori_scenario::ScenarioFuture<'_> {
            ::std::boxed::Box::pin(#name(w))
        }

        #[doc = concat!("Registration of `", #name_text, "` (", #id, ").")]
        pub(crate) static #registration: ::yori_scenario::Scenario = ::yori_scenario::Scenario {
            id: #id,
            name: #name_text,
            tags: &[#(#tags),*],
            story: #story,
            run: #run,
        };
    })
}

/// The doc comment as one line, without a leading `S-004:`.
fn story(func: &ItemFn, id: &str) -> syn::Result<String> {
    let mut lines = Vec::new();
    for attr in &func.attrs {
        if !attr.path().is_ident("doc") {
            continue;
        }
        if let syn::Meta::NameValue(nv) = &attr.meta
            && let Expr::Lit(ExprLit { lit: Lit::Str(s), .. }) = &nv.value
        {
            let line = s.value().trim().to_string();
            if !line.is_empty() {
                lines.push(line);
            }
        }
    }
    let joined = lines.join(" ");
    let story = joined.strip_prefix(&format!("{id}:")).unwrap_or(&joined).trim().to_string();
    if story.is_empty() {
        return Err(syn::Error::new(
            func.sig.ident.span(),
            format!("a scenario needs a one-line story as its doc comment: /// {id}: what a person sees"),
        ));
    }
    Ok(story)
}

fn is_catalog_id(id: &str) -> bool {
    let b = id.as_bytes();
    b.len() == 5 && b.starts_with(b"S-") && b[2..].iter().all(u8::is_ascii_digit)
}
