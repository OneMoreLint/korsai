pub struct Width(pub usize);

pub fn split(text: &str) -> (String, String) {
    let (head, tail) = text.split_at(text.len() / 2);
    (head.to_owned(), tail.to_owned())
}

pub fn widths(text: &str) -> (usize, usize) {
    (text.len(), text.chars().count())
}

pub fn same<T>(value: T) -> T {
    value
}

pub fn width(text: &str) -> Width {
    Width(text.len())
}

pub fn measure(text: &str) -> usize {
    let (head, tail) = split(text);
    let pair = split(text);
    let (left, _) = pair;
    head.len() + tail.len() + left.len() + same((1, 2)).0 + width(text).0 + text.split_at(1).0.len()
}

#[cfg(test)]
mod tests {
    #[test]
    fn widths_count_bytes_first() {
        assert_eq!(super::widths("é").0, 2);
    }
}
