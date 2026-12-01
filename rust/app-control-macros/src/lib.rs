#![forbid(unsafe_code)]

//! An ops-only impl transform: receiver and Fetch return types determine kind.
//! Query metadata supports only `project` and `refetch`; doc comments describe ops.
//! Projections inject ordered source values before public input parameters.
use proc_macro::TokenStream;
use proc_macro2::TokenStream as Tokens;
use quote::{format_ident, quote};
use syn::{
    Attribute, Error, FnArg, GenericArgument, Ident, ImplItem, ImplItemFn, ItemImpl, LitStr, Meta,
    Pat, PathArguments, ReturnType, Token, Type, Visibility,
    parse::{Parse, ParseStream},
    parse_macro_input, parse_quote,
    spanned::Spanned,
    visit_mut::VisitMut,
};

#[proc_macro_attribute]
pub fn app(args: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(args as AppArgs);
    let item = parse_macro_input!(item as ItemImpl);
    expand(args, item)
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

struct AppArgs {
    name: LitStr,
}
impl Parse for AppArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let key: Ident = input.parse()?;
        if key != "name" {
            return Err(Error::new(
                key.span(),
                "expected name = \"application-name\"",
            ));
        }
        input.parse::<Token![=]>()?;
        let name: LitStr = input.parse()?;
        if name.value().trim().is_empty() {
            return Err(Error::new(
                name.span(),
                "application name must not be empty",
            ));
        }
        if input.peek(Token![,]) {
            input.parse::<Token![,]>()?;
        }
        if !input.is_empty() {
            return Err(input.error("unexpected app option"));
        }
        Ok(Self { name })
    }
}

#[derive(Default)]
struct OpArgs {
    project: Option<Vec<Ident>>,
    refetch: Option<Ident>,
}
impl Parse for OpArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut args = Self::default();
        while !input.is_empty() {
            let key: Ident = input.parse()?;
            input.parse::<Token![=]>()?;
            if key == "project" {
                if args.project.is_some() {
                    return Err(Error::new(key.span(), "duplicate project option"));
                }
                let sources = if input.peek(syn::token::Bracket) {
                    let content;
                    syn::bracketed!(content in input);
                    content
                        .parse_terminated(Ident::parse, Token![,])?
                        .into_iter()
                        .collect::<Vec<_>>()
                } else {
                    vec![input.parse()?]
                };
                if sources.is_empty() {
                    return Err(Error::new(
                        key.span(),
                        "project requires at least one source",
                    ));
                }
                args.project = Some(sources);
            } else if key == "refetch" {
                if args.refetch.is_some() {
                    return Err(Error::new(key.span(), "duplicate refetch option"));
                }
                let name: LitStr = input.parse()?;
                args.refetch = Some(
                    syn::parse_str::<Ident>(&name.value())
                        .map_err(|_| Error::new(name.span(), "refetch must name a Rust method"))?,
                );
            } else {
                return Err(Error::new(
                    key.span(),
                    "expected project = source or refetch = \"command_name\"",
                ));
            }
            if input.is_empty() {
                break;
            }
            input.parse::<Token![,]>()?;
        }
        if args.project.is_none() && args.refetch.is_none() {
            return Err(input.error(
                "query metadata requires project or refetch; operation kinds are inferred",
            ));
        }
        Ok(args)
    }
}

struct ReplaceSelf<'a>(&'a Type);
impl VisitMut for ReplaceSelf<'_> {
    fn visit_type_mut(&mut self, ty: &mut Type) {
        if matches!(ty, Type::Path(path) if path.qself.is_none() && path.path.is_ident("Self")) {
            *ty = self.0.clone();
        } else {
            syn::visit_mut::visit_type_mut(self, ty);
        }
    }
}

fn type_argument(ty: &Type, name: &str) -> Option<Type> {
    let Type::Path(path) = ty else {
        return None;
    };
    let segment = path.path.segments.last()?;
    if segment.ident != name {
        return None;
    }
    let PathArguments::AngleBracketed(arguments) = &segment.arguments else {
        return None;
    };
    arguments.args.iter().find_map(|arg| match arg {
        GenericArgument::Type(ty) => Some(ty.clone()),
        _ => None,
    })
}

fn type_arguments(ty: &Type, name: &str) -> Vec<Type> {
    let Type::Path(path) = ty else {
        return Vec::new();
    };
    let Some(segment) = path.path.segments.last() else {
        return Vec::new();
    };
    if segment.ident != name {
        return Vec::new();
    }
    let PathArguments::AngleBracketed(arguments) = &segment.arguments else {
        return Vec::new();
    };
    arguments
        .args
        .iter()
        .filter_map(|arg| match arg {
            GenericArgument::Type(ty) => Some(ty.clone()),
            _ => None,
        })
        .collect()
}

fn is_tasks(ty: &Type) -> bool {
    matches!(ty, Type::Reference(reference) if reference.mutability.is_some() && type_argument(&reference.elem, "Tasks").is_some())
}

fn words(name: &str) -> Vec<String> {
    let name = name.trim_start_matches("r#");
    let chars: Vec<_> = name.chars().collect();
    let mut result = Vec::new();
    let mut word = String::new();
    for (index, ch) in chars.iter().copied().enumerate() {
        if ch == '_' {
            if !word.is_empty() {
                result.push(std::mem::take(&mut word));
            }
            continue;
        }
        if ch.is_uppercase()
            && !word.is_empty()
            && (chars[index - 1].is_lowercase()
                || chars[index - 1].is_numeric()
                || chars.get(index + 1).is_some_and(|c| c.is_lowercase()))
        {
            result.push(std::mem::take(&mut word));
        }
        word.extend(ch.to_lowercase());
    }
    if !word.is_empty() {
        result.push(word);
    }
    result
}
fn pascal(name: &str) -> String {
    words(name)
        .into_iter()
        .map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
                .unwrap_or_default()
        })
        .collect()
}
fn camel(name: &str) -> String {
    let mut parts = words(name).into_iter();
    let first = parts.next().unwrap_or_default();
    first + &parts.map(|part| pascal(&part)).collect::<String>()
}
fn description(method: &ImplItemFn) -> syn::Result<LitStr> {
    let docs: Vec<_> = method
        .attrs
        .iter()
        .filter_map(|attr| {
            if !attr.path().is_ident("doc") {
                return None;
            }
            let Meta::NameValue(meta) = &attr.meta else {
                return None;
            };
            let syn::Expr::Lit(value) = &meta.value else {
                return None;
            };
            let syn::Lit::Str(value) = &value.lit else {
                return None;
            };
            Some(value.value().trim().to_owned())
        })
        .collect();
    let text = docs.join(" ");
    if !text.trim().is_empty() {
        return Ok(LitStr::new(text.trim(), method.sig.ident.span()));
    }
    let mut text = words(&method.sig.ident.to_string()).join(" ");
    if let Some(first) = text.chars().next() {
        text = first.to_uppercase().collect::<String>() + &text[first.len_utf8()..];
    }
    eprintln!(
        "warning: app-control operation `{}` has no description; using `{text}`",
        method.sig.ident
    );
    Ok(LitStr::new(&text, method.sig.ident.span()))
}

fn operation_attribute(attr: &Attribute) -> bool {
    attr.path().is_ident("query") || attr.path().is_ident("command")
}

fn expand(args: AppArgs, mut item: ItemImpl) -> syn::Result<Tokens> {
    if item.trait_.is_some()
        || !item.generics.params.is_empty()
        || item.generics.where_clause.is_some()
    {
        return Err(Error::new(
            item.span(),
            "app requires a nongeneric inherent impl",
        ));
    }
    let state = (*item.self_ty).clone();
    let Type::Path(state_path) = &state else {
        return Err(Error::new(state.span(), "app requires a named state type"));
    };
    let state_ident = &state_path
        .path
        .segments
        .last()
        .ok_or_else(|| Error::new(state.span(), "missing state type"))?
        .ident;
    let handle = format_ident!("{}App", state_ident);
    let frame = format_ident!("{}Frame", state_ident);
    let module = format_ident!("{}_tauri", words(&state_ident.to_string()).join("_"));
    let handler = format_ident!(
        "{}_tauri_handler",
        words(&state_ident.to_string()).join("_")
    );
    let name = args.name;
    let mut inputs = Vec::new();
    let mut registrations = Vec::new();
    let mut methods = Vec::new();
    let mut wrappers = Vec::new();
    let mut wrapper_names = Vec::new();
    let mut wire_names = std::collections::HashSet::new();

    for member in &mut item.items {
        let ImplItem::Fn(method) = member else {
            continue;
        };
        let attrs: Vec<_> = method
            .attrs
            .iter()
            .filter(|attr| operation_attribute(attr))
            .cloned()
            .collect();
        if attrs.len() > 1 {
            return Err(Error::new(method.span(), "duplicate operation metadata"));
        }
        let options = if let Some(attr) = attrs.first() {
            if !attr.path().is_ident("query") {
                return Err(Error::new(
                    attr.span(),
                    "command kinds are inferred from &mut self",
                ));
            }
            attr.parse_args::<OpArgs>()?
        } else {
            OpArgs::default()
        };
        if method.sig.asyncness.is_some()
            || method.sig.constness.is_some()
            || method.sig.unsafety.is_some()
            || method.sig.abi.is_some()
            || method.sig.variadic.is_some()
            || !method.sig.generics.params.is_empty()
            || method.sig.generics.where_clause.is_some()
        {
            return Err(Error::new(
                method.sig.span(),
                "operations must be safe, synchronous, nongeneric methods; async queries return Fetch<T>",
            ));
        }
        let receiver = method.sig.receiver().ok_or_else(|| {
            Error::new(method.sig.span(), "operations require &self or &mut self")
        })?;
        if receiver.reference.is_none() || receiver.colon_token.is_some() {
            return Err(Error::new(
                receiver.span(),
                "operations require &self or &mut self",
            ));
        }
        let query = receiver.mutability.is_none();
        if !query && (options.project.is_some() || options.refetch.is_some()) {
            return Err(Error::new(
                method.span(),
                "only queries may declare project or refetch metadata",
            ));
        }
        let op = method.sig.ident.clone();
        if [
            "watch",
            "snapshot",
            "rpc",
            "enable",
            "into_app",
            "typescript",
            "app_snapshot",
            "control",
        ]
        .contains(&op.to_string().as_str())
        {
            return Err(Error::new(
                op.span(),
                "operation name is reserved by the generated app handle",
            ));
        }
        let wire = LitStr::new(&camel(&op.to_string()), op.span());
        if !wire_names.insert(wire.value()) {
            return Err(Error::new(
                op.span(),
                "operation names collide after camelCase conversion",
            ));
        }
        let desc = description(method)?;
        method.attrs.retain(|attr| !operation_attribute(attr));
        method.vis = Visibility::Inherited;
        let input_type = format_ident!("{}{}Input", state_ident, pascal(&op.to_string()));
        let mut fields = Vec::new();
        let mut parameters = Vec::new();
        let mut arguments = Vec::new();
        let mut names = Vec::new();
        let mut tasks_seen = false;
        let sources = options.project.as_deref().unwrap_or_default();
        let projected = options.project.is_some();
        let mut source_names = Vec::new();
        let mut source_types = Vec::new();
        for argument in method.sig.inputs.iter().skip(1) {
            let FnArg::Typed(argument) = argument else {
                unreachable!()
            };
            if is_tasks(&argument.ty) {
                if query || tasks_seen {
                    return Err(Error::new(
                        argument.span(),
                        "only commands can inject one &mut Tasks<Self> parameter",
                    ));
                }
                tasks_seen = true;
                arguments.push(quote!(__appctl_tasks));
                continue;
            }
            let Pat::Ident(pattern) = &*argument.pat else {
                return Err(Error::new(
                    argument.pat.span(),
                    "operation arguments must be named identifiers",
                ));
            };
            if pattern.by_ref.is_some() || pattern.subpat.is_some() {
                return Err(Error::new(
                    pattern.span(),
                    "operation arguments must be owned named values",
                ));
            }
            let ident = pattern.ident.clone();
            let mut ty = (*argument.ty).clone();
            ReplaceSelf(&state).visit_type_mut(&mut ty);
            if matches!(ty, Type::Reference(_)) {
                return Err(Error::new(
                    ty.span(),
                    "operation inputs must be owned deserializable values",
                ));
            }
            if source_names.len() < sources.len() {
                arguments.push(quote!(#ident));
                source_names.push(ident);
                source_types.push(ty);
            } else {
                fields.push(quote!(pub #ident: #ty));
                parameters.push(quote!(#ident: #ty));
                arguments.push(quote!(__appctl_input.#ident));
                names.push(ident);
            }
        }
        if source_names.len() != sources.len() {
            return Err(Error::new(
                method.sig.span(),
                "project requires one value parameter per source before public inputs",
            ));
        }
        let mut output: Type = match &method.sig.output {
            ReturnType::Default => parse_quote!(()),
            ReturnType::Type(_, ty) => (**ty).clone(),
        };
        ReplaceSelf(&state).visit_type_mut(&mut output);
        let fallible = !query && type_argument(&output, "Result").is_some();
        if fallible {
            output = type_argument(&output, "Result").expect("checked Result type");
        }
        let asynchronous = query && type_argument(&output, "Fetch").is_some();
        if asynchronous && options.project.is_some() {
            return Err(Error::new(
                output.span(),
                "projected queries return their value, not Fetch",
            ));
        }
        if options.refetch.is_some() && !asynchronous {
            return Err(Error::new(
                method.span(),
                "refetch metadata requires a Fetch query",
            ));
        }
        let fetch_error = type_arguments(&output, "Fetch")
            .get(1)
            .cloned()
            .unwrap_or_else(|| parse_quote!(::app_control::Error));
        if asynchronous {
            output = type_argument(&output, "Fetch").expect("checked Fetch return type");
        }
        inputs.push(quote! {
            #[derive(::app_control::serde::Serialize, ::app_control::serde::Deserialize, ::app_control::schemars::JsonSchema)]
            #[serde(crate = "app_control::serde", rename_all = "camelCase", deny_unknown_fields)]
            #[schemars(crate = "app_control::schemars")]
            pub struct #input_type { #(#fields,)* }
        });
        let invoke = quote!(__appctl_state.#op(#(#arguments),*));
        let registration = if projected {
            let source_wires = sources
                .iter()
                .map(|source| LitStr::new(&camel(&source.to_string()), source.span()));
            quote!(.projected_query::<#input_type, (#(#source_types,)*), #output>(
                #wire, #desc, &[#(#source_wires),*],
                |__appctl_state, __appctl_input, (#(#source_names,)*)| #invoke
            ))
        } else if asynchronous {
            quote!(.async_query::<#input_type, #output, #fetch_error>(#wire, #desc, |__appctl_state, __appctl_input| #invoke))
        } else if query {
            quote!(.query::<#input_type, #output>(#wire, #desc, |__appctl_state, __appctl_input| #invoke))
        } else {
            let body = if fallible {
                invoke
            } else {
                quote!(::core::result::Result::Ok(#invoke))
            };
            quote!(.command::<#input_type, #output>(#wire, #desc, |__appctl_state, __appctl_input, __appctl_tasks| #body))
        };
        registrations.push(registration);
        let receipt = if query {
            let value = if asynchronous || projected {
                quote!(::app_control::AsyncValue<#output>)
            } else {
                quote!(#output)
            };
            quote!(::app_control::QueryReceipt<#value>)
        } else {
            quote!(::app_control::CommandReceipt<#output>)
        };
        let rpc_method = if query { "app.query" } else { "app.invoke" };
        methods.push(quote! {
            #[doc = #desc]
            pub async fn #op(&self, #(#parameters),*) -> ::app_control::Result<#receipt> {
                let input = ::app_control::serde_json::to_value(#input_type { #(#names),* })
                    .map_err(|error| ::app_control::Error::new("InvalidInput", error.to_string()))?;
                let value = self.__appctl_control.call(#rpc_method, ::app_control::serde_json::json!({"name": #wire, "input": input})).await?;
                ::app_control::serde_json::from_value(value)
                    .map_err(|error| ::app_control::Error::new("InternalError", error.to_string()))
            }
        });
        if let Some(refetch) = options.refetch {
            if [
                "watch",
                "snapshot",
                "rpc",
                "enable",
                "into_app",
                "typescript",
                "app_snapshot",
                "control",
            ]
            .contains(&refetch.to_string().as_str())
            {
                return Err(Error::new(
                    refetch.span(),
                    "refetch command name is reserved",
                ));
            }
            let refetch_wire = LitStr::new(&camel(&refetch.to_string()), refetch.span());
            if !wire_names.insert(refetch_wire.value()) {
                return Err(Error::new(
                    refetch.span(),
                    "generated refetch command collides with an operation",
                ));
            }
            let refetch_desc =
                LitStr::new(&format!("Revalidate {}.", wire.value()), refetch.span());
            registrations
                .push(quote!(.refetch_command::<#input_type>(#refetch_wire, #refetch_desc, #wire)));
            methods.push(quote! {
                #[doc = #refetch_desc]
                pub async fn #refetch(&self, #(#parameters),*) -> ::app_control::Result<::app_control::CommandReceipt<::app_control::TaskRef>> {
                    let input = ::app_control::serde_json::to_value(#input_type { #(#names),* })
                        .map_err(|error| ::app_control::Error::new("InvalidInput", error.to_string()))?;
                    let value = self.__appctl_control.call("app.invoke", ::app_control::serde_json::json!({"name": #refetch_wire, "input": input})).await?;
                    ::app_control::serde_json::from_value(value)
                        .map_err(|error| ::app_control::Error::new("InternalError", error.to_string()))
                }
            });
            wrappers.push(quote! {
                #[::tauri::command]
                pub async fn #refetch(__appctl_app: ::tauri::State<'_, super::#handle>, #(#parameters),*) -> ::app_control::Result<::app_control::CommandReceipt<::app_control::TaskRef>> {
                    __appctl_app.#refetch(#(#names),*).await
                }
            });
            wrapper_names.push(refetch);
        }
        wrappers.push(quote! {
            #[::tauri::command]
            pub async fn #op(__appctl_app: ::tauri::State<'_, super::#handle>, #(#parameters),*) -> ::app_control::Result<#receipt> {
                __appctl_app.#op(#(#names),*).await
            }
        });
        wrapper_names.push(op);
    }
    if registrations.is_empty() {
        return Err(Error::new(
            item.span(),
            "app impl must contain at least one query or command",
        ));
    }
    wrappers.push(quote! {
        #[::tauri::command]
        pub async fn app_snapshot(__appctl_app: ::tauri::State<'_, super::#handle>) -> ::app_control::Result<super::#frame> {
            __appctl_app.snapshot().await
        }
    });
    wrapper_names.push(format_ident!("app_snapshot"));
    Ok(quote! {
        #item
        #(#inputs)*
        #[derive(::app_control::serde::Serialize, ::app_control::serde::Deserialize)]
        #[serde(crate = "app_control::serde", deny_unknown_fields)]
        pub struct #frame { pub revision: u64, pub queries: ::std::vec::Vec<::app_control::SnapshotEntry> }
        pub struct #handle { __appctl_control: ::app_control::Control<#state> }
        impl ::core::clone::Clone for #handle {
            fn clone(&self) -> Self { Self { __appctl_control: self.__appctl_control.clone() } }
        }
        impl #state {
            pub fn into_app(self) -> #handle {
                #handle { __appctl_control: ::app_control::App::new(#name, self) #(#registrations)* .build() }
            }
        }
        impl #handle {
            #(#methods)*
            pub fn control(&self) -> ::app_control::Control<#state> { self.__appctl_control.clone() }
            pub fn watch(&self) -> ::app_control::Watch<#frame> { self.__appctl_control.watch() }
            pub async fn snapshot(&self) -> ::app_control::Result<#frame> {
                let value = self.__appctl_control.snapshot().await?;
                ::app_control::serde_json::from_value(value)
                    .map_err(|error| ::app_control::Error::new("InternalError", error.to_string()))
            }
            pub fn enable(&self) -> ::app_control::DevSession { self.__appctl_control.enable() }
            pub async fn typescript(&self) -> ::app_control::Result<String> { self.__appctl_control.typescript().await }
            pub async fn rpc(&self, method: &str, params: ::app_control::serde_json::Value) -> ::app_control::Result<::app_control::serde_json::Value> {
                self.__appctl_control.call(method, params).await
            }
        }
        #[cfg(feature = "tauri")]
        pub mod #module {
            use super::*;
            #(#wrappers)*
        }
        #[cfg(feature = "tauri")]
        #[macro_export]
        macro_rules! #handler {
            () => { ::tauri::generate_handler![#($crate::#module::#wrapper_names),*] };
            ($($module:ident)::+) => { ::tauri::generate_handler![#($($module)::+::#wrapper_names),*] };
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expansion(source: &str) -> syn::Result<Tokens> {
        expand(syn::parse_str("name = \"test\"")?, syn::parse_str(source)?)
    }

    #[test]
    fn derives_names_and_handles_acronyms() {
        assert_eq!(camel("mark_unread"), "markUnread");
        assert_eq!(words("HTTPInbox"), ["http", "inbox"]);
        assert_eq!(pascal("item_detail"), "ItemDetail");
        assert_eq!(camel("r#type"), "type");
    }

    #[test]
    fn expansion_is_valid_rust_and_consumes_operation_attributes() {
        let tokens = expansion("impl Inbox { fn items(&self) -> Vec<String> { vec![] } pub fn mark_unread(&mut self, item_id: String) {} #[query(refetch = \"reload_detail\")] fn detail(&self, id: String) -> Fetch<String> { loop {} } }").unwrap();
        let syntax: syn::File = syn::parse2(tokens.clone()).unwrap();
        let syn::Item::Impl(original_impl) = &syntax.items[0] else {
            panic!("missing original impl")
        };
        let ImplItem::Fn(original) = &original_impl.items[1] else {
            panic!("missing method")
        };
        assert!(matches!(original.vis, Visibility::Inherited));
        assert!(!original.attrs.iter().any(operation_attribute));
        let text = tokens.to_string();
        assert!(text.contains("InboxMarkUnreadInput"));
        assert!(text.contains("deny_unknown_fields"));
        assert!(text.contains("AsyncValue < String >"));
        assert!(text.contains("reload_detail"));
        assert!(text.contains("inbox_tauri_handler"));
    }

    #[test]
    fn rejects_invalid_operation_contracts() {
        for source in [
            "impl Inbox { #[query] fn items(&mut self) {} }",
            "impl Inbox { #[command] fn open(&self) {} }",
            "impl Inbox { #[command(async)] fn open(&mut self) {} }",
            "impl Inbox { #[query] async fn items(&self) {} }",
            "impl Inbox { #[query(async)] fn items(&self) -> String { String::new() } }",
            "impl Inbox { fn open(&mut self, id: &str) {} }",
            "impl<T> Inbox<T> { fn items(&self) {} }",
            "impl Inbox { #[query] #[command] fn items(&self) {} }",
            "impl Inbox { fn mark_unread(&self) {} fn markUnread(&self) {} }",
            "impl Inbox { fn items(&self, tasks: &mut Tasks<Self>) {} }",
            "impl Inbox { #[query(project = detail)] fn open(&mut self, detail: String) {} }",
            "impl Inbox { #[query(project = [])] fn items(&self) {} }",
            "impl Inbox { #[query(project = detail, async)] fn items(&self, detail: String) {} }",
            "impl Inbox { #[query(async, project = detail)] fn items(&self, detail: String) {} }",
            "impl Inbox { #[query(project = detail)] fn items(&self) {} }",
            "impl Inbox { #[query(project = [first, second])] fn items(&self, first: String) {} }",
            "impl Inbox { #[query(project = detail)] fn items(&self, tasks: &mut Tasks<Self>) {} }",
            "impl Inbox { #[query(project = detail)] fn items(&self, detail: &str) {} }",
            "impl Inbox { #[query(project = detail, project = other)] fn items(&self, detail: String) {} }",
            "impl Inbox { #[query(project = [detail other])] fn items(&self, detail: String) {} }",
            "impl Inbox { #[query(project = \"detail\")] fn items(&self, detail: String) {} }",
            "impl Inbox { fn items(self) {} }",
            "impl Inbox { fn constructor() -> Self { loop {} } }",
            "impl Inbox { #[query(refetch = \"reload\")] fn items(&self) {} }",
            "impl Inbox { #[query(refetch = \"reload\")] fn items(&self) -> Fetch<String> { loop {} } fn reload(&mut self) {} }",
            "impl Inbox { fn reload(&mut self) {} #[query(refetch = \"reload\")] fn items(&self) -> Fetch<String> { loop {} } }",
            "impl Inbox { #[query(refetch = \"watch\")] fn items(&self) -> Fetch<String> { loop {} } }",
            "impl Inbox { #[query(refetch = \"bad-name\")] fn items(&self) -> Fetch<String> { loop {} } }",
            "impl Inbox { #[query(refetch = \"reload\", refetch = \"again\")] fn items(&self) -> Fetch<String> { loop {} } }",
        ] {
            assert!(
                expansion(source).is_err(),
                "accepted invalid operation: {source}"
            );
        }
    }

    #[test]
    fn injects_tasks_and_unwraps_command_results() {
        let tokens = expansion("impl Inbox { fn sync(&mut self, tasks: &mut Tasks<Self>) -> Result<TaskRef> { loop {} } }").unwrap();
        let text = tokens.to_string();
        assert!(text.contains("command :: < InboxSyncInput , TaskRef >"));
        assert!(text.contains("__appctl_state . sync (__appctl_tasks)"));
        assert!(!text.contains("pub tasks :"));
    }

    #[test]
    fn doc_descriptions_reach_registration() {
        let tokens = expansion("impl Inbox { /// Read all items.\n fn items(&self) {} /// Open selected item.\n fn open(&mut self) {} }").unwrap().to_string();
        assert!(tokens.contains("Read all items."));
        assert!(tokens.contains("Open selected item."));
    }
    #[test]
    fn projected_queries_inject_ordered_values_and_hide_them_from_public_surfaces() {
        for (project, parameters, tuple, invoke) in [
            (
                "item_detail",
                "detail: String, id: String",
                "(String ,)",
                "detail_view (detail , __appctl_input . id)",
            ),
            (
                "[item_detail, item_count,]",
                "detail: String, count: usize, id: String",
                "(String , usize ,)",
                "detail_view (detail , count , __appctl_input . id)",
            ),
        ] {
            let source = format!(
                "impl Inbox {{ fn item_detail(&self, id: String) -> Fetch<String> {{ loop {{}} }} /// Render detail.\n #[query(project = {project})] pub fn detail_view(&self, {parameters}) -> String {{ loop {{}} }} }}"
            );
            let tokens = expansion(&source).unwrap();
            let syntax: syn::File = syn::parse2(tokens.clone()).unwrap();
            let input = syntax
                .items
                .iter()
                .find_map(|item| match item {
                    syn::Item::Struct(item) if item.ident == "InboxDetailViewInput" => Some(item),
                    _ => None,
                })
                .unwrap();
            assert_eq!(input.fields.len(), 1);
            assert_eq!(
                input.fields.iter().next().unwrap().ident.as_ref().unwrap(),
                "id"
            );
            for item in &syntax.items {
                let methods: Vec<_> = match item {
                    syn::Item::Impl(item) if matches!(&*item.self_ty, Type::Path(ty) if ty.path.is_ident("InboxApp")) => {
                        item.items
                            .iter()
                            .filter_map(|member| match member {
                                ImplItem::Fn(method) if method.sig.ident == "detail_view" => {
                                    Some(&method.sig)
                                }
                                _ => None,
                            })
                            .collect()
                    }
                    syn::Item::Mod(item) => item
                        .content
                        .as_ref()
                        .unwrap()
                        .1
                        .iter()
                        .filter_map(|member| match member {
                            syn::Item::Fn(method) if method.sig.ident == "detail_view" => {
                                Some(&method.sig)
                            }
                            _ => None,
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                for signature in methods {
                    assert_eq!(signature.inputs.len(), 2);
                    assert!(
                        quote!(#signature)
                            .to_string()
                            .contains("AsyncValue < String >")
                    );
                }
            }
            let text = tokens.to_string();
            assert!(text.contains(&format!(
                "projected_query :: < InboxDetailViewInput , {tuple} , String >"
            )));
            assert!(text.contains(invoke));
            assert!(text.contains("\"itemDetail\""));
            if project.starts_with('[') {
                assert!(text.contains("& [\"itemDetail\" , \"itemCount\"]"));
            }
            assert!(text.contains("Render detail."));
            let syn::Item::Impl(original) = &syntax.items[0] else {
                panic!("missing original impl")
            };
            let ImplItem::Fn(selector) = &original.items[1] else {
                panic!("missing selector")
            };
            assert!(matches!(selector.vis, Visibility::Inherited));
            assert!(!selector.attrs.iter().any(operation_attribute));
        }
    }

    #[test]
    fn frame_preserves_the_snapshot_entry_array() {
        let tokens = expansion("impl Inbox { fn count(&self) -> usize { 0 } }")
            .unwrap()
            .to_string();
        assert!(tokens.contains("Vec < :: app_control :: SnapshotEntry >"));
        assert!(!tokens.contains("InboxQueries"));
    }

    #[test]
    fn generated_refetch_is_a_typed_command_on_every_host() {
        let tokens = expansion("impl Inbox { #[query(refetch = \"reload_detail\")] fn detail(&self, id: String) -> Fetch<String, DetailError> { loop {} } }").unwrap();
        let syntax: syn::File = syn::parse2(tokens.clone()).unwrap();
        let text = tokens.to_string();
        assert!(text.contains("async_query :: < InboxDetailInput , String , DetailError >"));
        assert!(text.contains("refetch_command :: < InboxDetailInput >"));
        assert!(text.contains("\"reloadDetail\""));
        assert!(text.contains("feature = \"tauri\""));
        assert!(!text.contains("tauri-v1"));
        assert!(!text.contains("tauri-v2"));
        for item in syntax.items {
            let signatures: Vec<_> = match item {
                syn::Item::Impl(item) if matches!(&*item.self_ty, Type::Path(ty) if ty.path.is_ident("InboxApp")) => {
                    item.items
                        .into_iter()
                        .filter_map(|member| match member {
                            ImplItem::Fn(method) if method.sig.ident == "reload_detail" => {
                                Some(method.sig)
                            }
                            _ => None,
                        })
                        .collect()
                }
                syn::Item::Mod(item) => item
                    .content
                    .unwrap()
                    .1
                    .into_iter()
                    .filter_map(|member| match member {
                        syn::Item::Fn(method) if method.sig.ident == "reload_detail" => {
                            Some(method.sig)
                        }
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            for signature in signatures {
                assert_eq!(signature.inputs.len(), 2);
                assert!(
                    quote!(#signature)
                        .to_string()
                        .contains("CommandReceipt < :: app_control :: TaskRef >")
                );
            }
        }
    }
}
