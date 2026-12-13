#[derive(Debug)]
pub struct Failure;

pub fn parse(text: &str) -> Result<(String, usize), Failure> {
    Ok((text.to_owned(), text.len()))
}

pub fn find(text: &str) -> Option<(usize, usize)> {
    Some((0, text.len()))
}

pub async fn fetch(text: &str) -> (String, usize) {
    (text.to_owned(), text.len())
}

pub async fn load(text: &str) -> Result<(String, usize), Failure> {
    Ok((text.to_owned(), text.len()))
}

pub fn later(text: &str) -> impl Future<Output = (usize, usize)> {
    async move { (0, text.len()) }
}

pub fn bound(text: &str) -> Result<(usize, usize, usize), Failure> {
    Ok((0, text.len(), 1))
}

pub async fn open(text: &str) -> Option<(usize, usize)> {
    Some((0, text.len()))
}

pub fn try_read(text: &str) -> Result<usize, Failure> {
    Ok(parse(text)?.1)
}

pub fn option_read(text: &str) -> Option<usize> {
    Some(find(text)?.0)
}

pub async fn await_read(text: &str) -> usize {
    fetch(text).await.1
}

pub async fn await_try_read(text: &str) -> Result<usize, Failure> {
    Ok(load(text).await?.1)
}

pub async fn future_read(text: &str) -> usize {
    later(text).await.0
}

pub fn try_bound(text: &str) -> Result<usize, Failure> {
    let size = bound(text)?;
    Ok(size.2)
}

pub async fn await_try_bound(text: &str) -> Option<usize> {
    let span = open(text).await?;
    Some(span.1)
}
