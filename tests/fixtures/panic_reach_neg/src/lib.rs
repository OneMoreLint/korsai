pub fn check(values: &[u8]) -> usize {
    debug_assert!(values.len() < 64, "callers pass short slices");
    debug_assert!(valid(values), "callers pass sorted slices");
    #[cfg(debug_assertions)]
    validate(values);
    if cfg!(debug_assertions) {
        validate(values);
    }
    values.len()
}

fn valid(values: &[u8]) -> bool {
    values.windows(2).all(|pair| pair[0] <= pair[1])
}

#[cfg(debug_assertions)]
fn validate(values: &[u8]) {
    assert!(values.first().copied().unwrap() < 200, "small values");
}

pub fn quiet(values: &mut Vec<u8>, table: [u8; 4]) -> u8 {
    let mut sum = table[0].wrapping_add(table[3]);
    for value in values.iter().step_by(2) {
        sum = sum.wrapping_add(*value);
    }
    for chunk in values.chunks(STRIDE) {
        sum = sum.wrapping_add(chunk.len() as u8);
    }
    sum = sum.wrapping_add(values[..].len() as u8);
    values.drain(..);
    sum.wrapping_add(LIMIT)
}

const STRIDE: usize = 4;

const LIMIT: u8 = {
    assert!(STRIDE > 0, "a stride of zero never advances");
    3
};

pub fn name() -> &'static str {
    const {
        match "on".len() {
            2 => "on",
            _ => panic!("the literal has two bytes"),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses() {
        assert_eq!("4".parse::<u8>().unwrap(), 4);
    }
}

pub fn copy(out: &mut [u8; 4], from: &[u8; 4]) {
    out.copy_from_slice(from);
}

pub struct Sorted {
    items: Vec<u32>,
}

impl Sorted {
    pub fn add(&mut self, value: u32) {
        let at = self.items.partition_point(|&item| item < value);
        self.items.insert(at, value);
    }

    pub fn set(&mut self, value: u32) {
        match self.items.binary_search(&value) {
            Ok(at) => {
                if let Some(slot) = self.items.get_mut(at) {
                    *slot = value;
                }
            }
            Err(at) => self.items.insert(at, value),
        }
    }

    pub fn take(&mut self, value: u32) -> Option<u32> {
        let at = self.items.iter().position(|&item| item == value)?;
        Some(self.items.swap_remove(at))
    }

    pub fn read(&self, value: u32) -> u32 {
        let found = self.items.binary_search(&value);
        if let Ok(at) = found { self.items[at] } else { 0 }
    }

    fn slot_of(&self, value: u32) -> Result<usize, usize> {
        self.items.binary_search(&value)
    }

    pub fn upsert(&mut self, value: u32) {
        match self.slot_of(value) {
            Ok(at) => {
                self.items.remove(at);
            }
            Err(at) => self.items.insert(at, value),
        }
    }

    pub fn record(&mut self, add: bool, value: u32) {
        let found = slot_in(&self.items, value);
        match (add, found) {
            (true, Err(at)) => self.items.insert(at, value),
            (false, Ok(at)) => {
                self.items.remove(at);
            }
            _ => {}
        }
    }
}

fn slot_in(items: &[u32], value: u32) -> Result<usize, usize> {
    items.binary_search(&value)
}

pub fn batched(out: &mut [f32]) -> usize {
    let whole = out.len() - out.len() % 4;
    let (head, _) = out.split_at_mut(whole);
    head.len()
}

pub fn matches(glob: &[u8], text: &[u8]) -> bool {
    match glob.split_first() {
        None => text.is_empty(),
        Some((b'?', rest)) => !text.is_empty() && matches(rest, &text[1..]),
        Some((byte, rest)) => text.first() == Some(byte) && matches(rest, &text[1..]),
    }
}

pub fn without_self(params: &[u32]) -> &[u32] {
    let has_self = params.first().is_some_and(|&param| param == 0);
    if has_self { &params[1..] } else { params }
}

pub fn head(values: &Vec<u8>) -> u8 {
    if values.is_empty() { 0 } else { values[0] }
}

pub fn lead(values: &[u8]) -> &[u8] {
    if let Some(&first) = values.get(0) && first > 0 { &values[..1] } else { values }
}

pub fn tail_len(values: &[u8]) -> usize {
    if values.len() > 0 { values[1..].len() } else { 0 }
}

pub fn rest_or_all(values: &[u8]) -> &[u8] {
    if values.first().is_none() { values } else { &values[1..] }
}

pub fn without_receiver<'a>(params: &'a [(u32, Option<&'a str>)]) -> &'a [(u32, Option<&'a str>)] {
    let has_receiver = params.first().and_then(|param| param.1).is_some_and(|name| name == "self");
    if has_receiver { &params[1..] } else { params }
}

#[derive(Clone, Copy)]
pub enum Axis {
    X,
    Y,
    Z,
}

#[repr(u8)]
#[derive(Clone, Copy)]
pub enum Face {
    Down = 1,
    Up = 5,
}

pub fn along(values: [f64; 3], axis: Axis) -> f64 {
    let at = axis as usize;
    values[axis as usize] + values[at]
}

pub fn face(sides: &[u8; 6], face: Face) -> u8 {
    sides[face as usize]
}

const HEADER: usize = 16;
const CORNERS: [u8; 4] = [0, 1, 2, 3];
const LAST: usize = CORNERS.len() - 1;

pub fn source(block: &[u8; 36]) -> &[u8] {
    let rest = &block[HEADER..];
    let _ = &block[..=LAST];
    if rest.is_empty() { &block[..HEADER] } else { &block[4..HEADER * 2] }
}

pub fn corner() -> u8 {
    CORNERS[LAST] + CORNERS[1..][0]
}

pub fn by_byte(table: &[u16; 256], byte: u8, flag: bool) -> u16 {
    table[usize::from(byte)] + table[byte as usize] + table[usize::from(flag)]
}

pub fn faces(out: &mut [bool; 6], from: [bool; 6]) {
    for face in 0..6 {
        out[face] = from[face];
    }
    for (index, value) in CORNERS.into_iter().enumerate() {
        out[index] = value > 0;
    }
}

pub fn seed(lo: u64, hi: u64) -> [u8; 16] {
    let mut array = [0u8; 16];
    array[..8].copy_from_slice(&lo.to_le_bytes());
    array[8..16].copy_from_slice(&hi.to_le_bytes());
    array
}

pub fn move_down(items: &mut Vec<u8>, base: usize, from: usize) {
    if from > base && from <= items.len() {
        items.drain(base..from);
    }
}

pub fn guarded(values: &mut Vec<u8>, at: usize) -> u8 {
    let first = if at < values.len() && values[at] > 0 { values[at] } else { 0 };
    if at >= values.len() || values[..=at].is_empty() {
        return first;
    }
    let last = values.len();
    if at < last {
        values.remove(at);
    }
    first
}

pub fn walk(values: &mut Vec<u8>) -> u8 {
    let mut sum = 0;
    for at in 0..values.len() {
        values[at] = values[at].wrapping_add(1);
        sum += values[at];
    }
    for (at, value) in values.iter().enumerate() {
        sum += *value + values[..at].len() as u8;
    }
    (0..values.len()).filter(|&at| values[at] > 1).count() as u8 + sum
}

pub fn decode<const N: usize>(decoded: &mut [u8; N], input: &[u8]) -> bool {
    for (at, slot) in decoded.iter_mut().enumerate() {
        match input.get(at) {
            Some(&byte) => *slot = byte,
            None => {
                decoded[..at].fill(0);
                return false;
            }
        }
    }
    true
}

pub fn capped(values: &mut Vec<u8>, count: usize, low: usize) -> usize {
    values.insert(0, 1);
    let (head, _) = values.split_at(count.min(values.len()));
    let take = core::cmp::min(count, values.len());
    let kept = head.len() + values[..low.clamp(0, values.len())].len();
    values.drain(..take);
    kept
}

pub fn grouped(
    values: &[u8],
    per: core::num::NonZeroUsize,
    step: core::num::NonZeroU8,
    count: usize,
) -> usize {
    let width = per.get();
    values.chunks(width).count()
        + values.chunks_exact(usize::from(step.get())).count()
        + values.windows(count.max(1)).count()
        + (0..values.len()).step_by(step.get() as usize).count()
}

pub fn inline(source: &[u8]) -> Option<[u8; 16]> {
    let mut bytes = [0; 16];
    bytes.get_mut(..source.len())?.copy_from_slice(source);
    Some(bytes)
}

pub fn patch(output: &mut [u8], at: usize, bytes: &[u8]) -> Result<(), ()> {
    let end = at.checked_add(bytes.len()).ok_or(())?;
    output.get_mut(at..end).ok_or(())?.copy_from_slice(bytes);
    Ok(())
}

pub fn columns(values: &mut [f32], column: &[f32], stride: usize, rows: usize) -> Option<()> {
    for k in 0..4 {
        let at = k * stride;
        let source = column.get(k * stride..k * stride + rows)?;
        values.get_mut(at..at + rows)?.copy_from_slice(source);
    }
    Some(())
}

pub fn prefix(out: &mut [f32], buf: &[f32]) {
    if let Some(buf) = buf.get(..out.len()) {
        out.copy_from_slice(buf);
    }
}

pub fn trimmed(mut text: String) -> String {
    let kept = text.trim_end_matches('0').trim_end_matches('.').len();
    text.truncate(kept);
    text
}

pub const POLL_SECONDS: f32 = 0.5;

pub fn poll() -> core::time::Duration {
    core::time::Duration::from_secs_f32(POLL_SECONDS)
}

pub fn tick(rate: core::num::NonZeroU32) -> core::time::Duration {
    core::time::Duration::from_secs_f64(1.0 / f64::from(rate.get()))
}

pub fn finish(slot: &mut Option<Result<u8, ()>>) -> Option<u8> {
    if slot.as_ref().is_some_and(Result::is_ok)
        && let Ok(value) = slot.take().unwrap()
    {
        return Some(value);
    }
    None
}

pub fn positive_rows(data: &[f32], rows: i32) -> Option<usize> {
    let size = usize::try_from(rows).ok().filter(|&count| count > 0)?;
    Some(data.chunks_exact(size).count())
}

pub fn nonzero_rows(data: &[f32], rows: u32) -> Result<usize, ()> {
    let size = usize::try_from(rows)
        .ok()
        .filter(|count| *count != 0)
        .ok_or(())?;
    Ok(data.chunks(size).count())
}

pub fn tuple_copy(values: &mut [f32], column: &[f32], at: usize, start: usize, rows: u32) {
    if let (Some(to), Some(from)) = (
        values.get_mut(at..at + rows as usize),
        column.get(start..start + rows as usize),
    ) {
        to.copy_from_slice(from);
    }
}

pub fn tuple_third(values: &mut [u8], middle: &[u8], source: &[u8], at: usize, width: usize) {
    let (Some(to), Some(_), Some(from)) = (
        values.get_mut(at..at + width),
        middle.get(..width + 1),
        source.get(..width),
    ) else {
        return;
    };
    to.copy_from_slice(from);
}

const LENGTH_BYTES: usize = 4;

pub fn put_length(records: &mut [u8], start: usize, length: u32) {
    if let Some(prefix) = records.get_mut(start..start + LENGTH_BYTES) {
        prefix.copy_from_slice(&length.to_be_bytes());
    }
}

pub fn put_color(out: &mut [u8], offset: usize, color: u32) {
    if let Some(pixel) = out.get_mut(offset..offset + 4) {
        pixel.copy_from_slice(&[(color >> 16) as u8, (color >> 8) as u8, color as u8, 255]);
    }
}

pub fn put_pair(out: &mut [u8], pair: [u8; 2]) -> Option<()> {
    out.get_mut(..2)?.copy_from_slice(&pair);
    Some(())
}

pub fn header_sizes(bytes: &[u8]) -> Option<(usize, usize)> {
    let header = bytes.get(4..16)?;
    let (kind, size) = header.split_at(4);
    let (width, height) = size.split_at(4);
    Some((kind.len() + width.len(), height.len()))
}

pub fn grouped_pairs(mut grouped: Vec<(u8, u8)>, item: (u8, u8)) -> Vec<(u8, u8)> {
    let end = grouped
        .iter()
        .rposition(|present| present.0 == item.0)
        .map_or(grouped.len(), |index| index + 1);
    grouped.insert(end, item);
    grouped
}

pub fn after_leading(mut jobs: Vec<u8>) -> Vec<u8> {
    let at = jobs.iter().take_while(|job| **job == 0).count();
    jobs.insert(at, 1);
    jobs
}

pub fn after_skipped(mut jobs: Vec<u8>) -> Vec<u8> {
    let at = jobs.iter().skip(1).filter(|job| **job > 0).count();
    jobs.insert(at, 1);
    jobs
}

pub fn ready(slots: &mut std::collections::VecDeque<u64>, tick: u64) {
    let at = slots.partition_point(|slot| *slot < tick);
    match slots.get_mut(at) {
        Some(slot) if *slot == tick => *slot = 0,
        _ => slots.insert(at, tick),
    }
}
