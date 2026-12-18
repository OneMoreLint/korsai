use proc_macro::{Delimiter, Group, Ident, Span, TokenStream, TokenTree};

/// Writes items into the module it is put on. They get the span of the name given in the
/// attribute or of the module's name, as `quote_spanned!` does, so they look written by hand
/// at that name; the last re-export keeps the span of the macro call.
#[proc_macro_attribute]
pub fn component(attr: TokenStream, item: TokenStream) -> TokenStream {
    let span = attr
        .into_iter()
        .next()
        .map_or_else(Span::call_site, |tree| tree.span());
    let mut trees: Vec<TokenTree> = item.into_iter().collect();
    let module_name = trees
        .iter()
        .skip_while(|tree| tree.to_string() != "mod")
        .nth(1)
        .map_or(span, TokenTree::span);
    let mut added = respan(WRITTEN.parse().expect("valid tokens"), span);
    added.extend(respan(
        "pub use base::Other;".parse().expect("valid tokens"),
        module_name,
    ));
    added.extend("pub use base::Shared;".parse::<TokenStream>().expect("valid tokens"));
    if let Some(TokenTree::Group(body)) = trees.last_mut() {
        let mut stream = body.stream();
        stream.extend(added);
        let mut group = Group::new(Delimiter::Brace, stream);
        group.set_span(body.span());
        *body = group;
    }
    trees.into_iter().collect()
}

const WRITTEN: &str = "
    #[allow(dead_code)]
    pub type Module = Store;

    pub struct StorePrefix;

    impl Store {
        pub fn prefix() -> StorePrefix {
            StorePrefix
        }

        pub fn index(value: u32) -> u8 {
            let _ = only_generated_uses();
            <u8 as ::core::convert::TryFrom<u32>>::try_from(value).expect(\"fits\")
        }

        pub fn first(values: &[u8]) -> u8 {
            values[0]
        }
    }

    pub type Linked = base::Extra;
";

fn respan(stream: TokenStream, span: Span) -> TokenStream {
    stream
        .into_iter()
        .map(|mut tree| {
            if let TokenTree::Group(group) = &tree {
                let mut inner = Group::new(group.delimiter(), respan(group.stream(), span));
                inner.set_span(span);
                tree = TokenTree::Group(inner);
            } else {
                tree.set_span(span);
            }
            tree
        })
        .collect()
}

/// Keeps the function and adds `<name>_host::<name>`, which calls it, for a host that calls it
/// by symbol. The added function has the user's name and body span and starts at the first
/// token of the input, a doc comment or `fn`, as the span `syn` gives a whole item.
#[proc_macro_attribute]
pub fn exported(_attr: TokenStream, item: TokenStream) -> TokenStream {
    let trees: Vec<TokenTree> = item.clone().into_iter().collect();
    let first = trees.first().map_or_else(Span::call_site, TokenTree::span);
    let name = trees.iter().find_map(|tree| match tree {
        TokenTree::Ident(ident) if !matches!(ident.to_string().as_str(), "pub" | "fn") => {
            Some(ident.clone())
        }
        _ => None,
    });
    let (Some(name), Some(TokenTree::Group(body))) = (name, trees.last()) else {
        return item;
    };
    let call: TokenStream = format!("super::{name}()").parse().expect("valid tokens");
    let module: TokenStream = format!("pub mod {name}_host").parse().expect("valid tokens");
    let mut function = Group::new(Delimiter::Brace, call);
    function.set_span(body.span());
    let mut parens = Group::new(Delimiter::Parenthesis, TokenStream::new());
    parens.set_span(name.span());
    let added: TokenStream = [
        Ident::new("pub", first).into(),
        Ident::new("fn", first).into(),
        TokenTree::Ident(name),
        parens.into(),
        function.into(),
    ]
    .into_iter()
    .collect();
    let mut out = item;
    out.extend(module);
    out.extend([TokenTree::Group(Group::new(Delimiter::Brace, added))]);
    out
}
