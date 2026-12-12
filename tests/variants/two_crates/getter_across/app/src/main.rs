use lib::Shown;
use lib::detail::Kept;
use lib::inner::Hidden;
use lib::versioned::Versioned;

fn first(names: &Versioned<Vec<String>>) -> Option<&String> {
    names.value().first()
}

fn main() {
    let mut names = Versioned::new(vec!["a".to_owned()]);
    names.bump();
    let _ = (Hidden, Shown, size_of::<Kept>(), first(&names), names.value().len());
}
