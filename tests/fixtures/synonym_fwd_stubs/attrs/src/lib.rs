use proc_macro::TokenStream;

// Each attribute goes by its own name: callers write `#[first]` or `#[second]`.

#[proc_macro_attribute]
pub fn first(_: TokenStream, item: TokenStream) -> TokenStream {
    keep(item)
}

#[proc_macro_attribute]
pub fn second(_: TokenStream, item: TokenStream) -> TokenStream {
    keep(item)
}

fn keep(item: TokenStream) -> TokenStream {
    item
}
