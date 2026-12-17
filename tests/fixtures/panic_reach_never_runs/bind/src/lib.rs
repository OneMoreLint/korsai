use proc_macro::{Group, TokenStream, TokenTree};

fn respan(stream: TokenStream, span: proc_macro::Span) -> TokenStream {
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

/// Expands like sqlx's `query!` bind arguments: a never-run type check carrying the span of
/// the argument.
#[proc_macro]
pub fn check_bind(input: TokenStream) -> TokenStream {
    let span = input
        .clone()
        .into_iter()
        .next()
        .map_or_else(proc_macro::Span::call_site, |tree| tree.span());
    let Ok(check) = "if false { let _ = &(); ::std::unreachable!(); }".parse::<TokenStream>() else {
        return input;
    };
    let mut body = respan(check, span);
    body.extend(input);
    TokenTree::Group(Group::new(proc_macro::Delimiter::Brace, body)).into()
}
