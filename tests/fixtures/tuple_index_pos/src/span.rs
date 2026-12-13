pub struct Text(pub String);

impl Text {
    pub fn bounds(&self) -> (usize, usize, usize) {
        (0, self.0.len(), self.0.lines().count())
    }
}

pub fn split(text: &str) -> (String, String) {
    let (head, tail) = text.split_at(text.len() / 2);
    (head.to_owned(), tail.to_owned())
}

pub fn measure(text: &Text) -> usize {
    split(&text.0).0.len() + text.bounds().2
}
