#[derive(Debug)]
pub struct Failure;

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

pub fn lift<T>(value: T) -> Result<T, Failure> {
    Ok(value)
}

pub fn make(text: &str) -> Result<Width, Failure> {
    Ok(Width(text.len()))
}

pub async fn lift_later<T>(value: T) -> Option<T> {
    Some(value)
}

pub fn wrapped(text: &str) -> Result<usize, Failure> {
    let pair = lift((1, 2))?;
    let (left, _) = lift((5, 6))?;
    Ok(lift((3, 4))?.0 + make(text)?.0 + pair.1 + left)
}

pub async fn wrapped_later(text: &str) -> Option<usize> {
    let held = lift_later((7, 8)).await?;
    Some(lift_later((1, 2)).await?.0 + held.1 + text.len())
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
