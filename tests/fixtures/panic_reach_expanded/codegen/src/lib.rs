use proc_macro::TokenStream;

/// Keeps the item and adds `index`, which expects what the code that composes the items
/// guarantees.
#[proc_macro_attribute]
pub fn with_index(attr: TokenStream, item: TokenStream) -> TokenStream {
    let name = item
        .clone()
        .into_iter()
        .nth(2)
        .map(|tree| tree.to_string())
        .expect("an item with a name");
    let offset: u32 = attr.to_string().parse().unwrap_or(0);
    let added = format!(
        "impl {name} {{ pub fn index() -> u32 {{ ::std::option::Option::Some({offset}).filter(|n| *n > 0).expect(\"composed by the runtime\") }} }}"
    );
    let mut out = item;
    out.extend(added.parse::<TokenStream>().unwrap_or_default());
    out
}
