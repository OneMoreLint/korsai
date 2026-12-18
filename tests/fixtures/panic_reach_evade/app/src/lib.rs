pub fn get(value: Option<u8>) -> u8 {
    dep::must!(value)
}

pub fn halves(bytes: &[u8]) -> usize {
    let (head, _) = bytes.split_at(4);
    head.len()
}

pub fn all(texts: &[&str]) -> Vec<u32> {
    texts.iter().copied().map(parse_one).collect()
}

fn parse_one(text: &str) -> u32 {
    let at = text.len();
    u32::from(*text.as_bytes().get(at).unwrap())
}

pub fn from_vendored(value: Option<u8>) -> u8 {
    vendored::must!(value)
}

pub fn in_vendored_args(value: Option<u8>) -> u8 {
    vendored::keep!(value.unwrap())
}

pub struct Sorted {
    items: Vec<u32>,
    other: Vec<u32>,
}

impl Sorted {
    pub fn err_removed(&mut self, value: u32) {
        if let Err(slot) = self.items.binary_search(&value) {
            self.items.remove(slot);
        }
    }

    pub fn cleared(&mut self, value: u32) {
        let at = self.items.partition_point(|&item| item < value);
        self.items.clear();
        self.items.insert(at, value);
    }

    pub fn other_vec(&mut self, value: u32) {
        let at = self.items.partition_point(|&item| item < value);
        self.other.insert(at, value);
    }

    pub fn shifted(&mut self, value: u32) {
        let at = self.items.partition_point(|&item| item < value);
        self.items.insert(at + 1, value);
    }

    pub fn repeated(&mut self, value: u32) {
        let Some(at) = self.items.iter().position(|&item| item == value) else {
            return;
        };
        for _ in 0..2 {
            self.items.remove(at);
        }
    }

    fn other_slot(&self, value: u32) -> Result<usize, usize> {
        self.other.binary_search(&value)
    }

    pub fn helper_other_field(&mut self, value: u32) {
        if let Err(at) = self.other_slot(value) {
            self.items.insert(at, value);
        }
    }

    fn offset_slot(&self, value: u32) -> Result<usize, usize> {
        let rest = self.items.get(1..).unwrap_or_default();
        rest.binary_search(&value)
    }

    pub fn helper_with_offset(&mut self, value: u32) {
        if let Err(at) = self.offset_slot(value) {
            self.items.insert(at, value);
        }
    }

    fn outer_slot(&self, value: u32) -> Result<usize, usize> {
        self.inner_slot(value)
    }

    fn inner_slot(&self, value: u32) -> Result<usize, usize> {
        self.items.binary_search(&value)
    }

    pub fn helper_two_levels(&mut self, value: u32) {
        if let Err(at) = self.outer_slot(value) {
            self.items.insert(at, value);
        }
    }

    pub fn tuple_other_position(&mut self, value: u32) {
        let found = self.items.binary_search(&value);
        let other = self.other.binary_search(&value);
        if let (_, Ok(at)) = (found, other) {
            self.items.remove(at);
        }
    }

    pub fn trait_slot(&mut self, value: u32) {
        if let Err(at) = Slots::slot(self, value) {
            self.items.insert(at, value);
        }
    }
}

pub trait Slots {
    fn slot(&self, value: u32) -> Result<usize, usize>;
}

impl Slots for Sorted {
    fn slot(&self, value: u32) -> Result<usize, usize> {
        self.items.binary_search(&value)
    }
}

pub fn cleared_first(values: &mut Vec<u8>) -> u8 {
    if values.is_empty() {
        return 0;
    }
    values.clear();
    values[0]
}

pub fn changed_first(values: &mut Vec<u8>) -> u8 {
    if !values.is_empty() {
        values.clear();
        values[0]
    } else {
        0
    }
}

pub fn second(values: &[u8]) -> u8 {
    if !values.is_empty() { values[1] } else { 0 }
}

pub fn other_tail<'a>(checked: &[u8], cut: &'a [u8]) -> &'a [u8] {
    if !checked.is_empty() { &cut[1..] } else { cut }
}

pub fn text_tail(text: &str) -> &str {
    if !text.is_empty() { &text[1..] } else { text }
}

pub fn either_tail(values: &[u8], flag: bool) -> &[u8] {
    if flag || !values.is_empty() { &values[1..] } else { values }
}

pub fn reversed_cut(values: &[u8]) -> &[u8] {
    if !values.is_empty() { &values[1..0] } else { values }
}

#[repr(u8)]
#[derive(Clone, Copy)]
pub enum Wide {
    Near,
    Far = 4,
}

pub fn wide(values: [u8; 4], wide: Wide) -> u8 {
    values[wide as usize]
}

pub fn past_end(block: &[u8; 8]) -> &[u8] {
    &block[4..12]
}

pub fn backwards(block: &[u8; 8]) -> &[u8] {
    &block[6..2]
}

pub fn wide_byte(table: &[u8; 255], byte: u8) -> u8 {
    table[usize::from(byte)]
}

pub fn loop_past(out: &mut [u8; 4]) {
    for index in 0..=4 {
        out[index] = 0;
    }
}

pub fn enumerate_longer(out: &mut [u8; 2]) {
    for (index, value) in [1u8, 2, 3].into_iter().enumerate() {
        out[index] = value;
    }
}

pub fn short_copy(lo: u64) -> [u8; 16] {
    let mut array = [0u8; 16];
    array[..4].copy_from_slice(&lo.to_le_bytes());
    array
}

pub fn popped_in_loop(values: &mut Vec<u8>) -> u8 {
    let mut sum = 0;
    for at in 0..values.len() {
        sum += values[at];
        values.pop();
    }
    sum
}

/// Reported although this `Index` returns a default: the rule does not read another crate's.
pub fn lenient(value: &vendored::Lenient) -> u8 {
    value["key"]
}

/// `unwrap` panics when an earlier holder of the lock panicked.
pub fn locked(counter: &std::sync::Mutex<u32>) -> u32 {
    *counter.lock().unwrap()
}

pub fn read_locked(table: &std::sync::RwLock<u32>) -> u32 {
    *table.read().unwrap()
}

/// `borrow` panics while a `borrow_mut` of the same cell is alive.
pub fn shared(cell: &std::cell::RefCell<u32>) -> u32 {
    *cell.borrow()
}

pub fn shared_mut(cell: &std::cell::RefCell<u32>) {
    *cell.borrow_mut() += 1;
}

pub fn at_length(values: &[u8], at: usize) -> u8 {
    if at <= values.len() { values[at] } else { 0 }
}

pub fn too_far(values: &[u8]) -> u8 {
    if values.len() >= 2 { values[2] } else { 0 }
}

pub fn popped(values: &mut Vec<u8>) -> u8 {
    let mut sum = 0u8;
    for at in 0..values.len() {
        values.pop();
        sum = sum.wrapping_add(values[at]);
    }
    sum
}

pub fn other_guard(values: &[u8], other: &[u8], at: usize) -> u8 {
    if at < other.len() { values[at] } else { 0 }
}

pub fn cleared_after_guard(values: &mut Vec<u8>, at: usize) -> u8 {
    if at < values.len() {
        values.clear();
        return values[at];
    }
    0
}

pub fn inclusive_guard(values: &[u8], at: usize) -> u8 {
    if at <= values.len() { values[at] } else { 0 }
}

pub fn unordered_drain(items: &mut Vec<u8>, base: usize, from: usize) {
    if from <= items.len() {
        items.drain(base..from);
    }
}

pub fn other_enumerate(values: &[u8], other: &[u8]) -> u8 {
    other.iter().enumerate().map(|(at, _)| values[at]).sum()
}

pub fn either_guard(values: &[u8], at: usize) -> bool {
    at < values.len() || values[at] > 0
}

pub fn capped_by_other(values: &[u8], other: &[u8], count: usize) -> usize {
    values.split_at(count.min(other.len())).0.len()
}

pub fn raised_to_length(values: &[u8], count: usize) -> usize {
    values.split_at(count.max(values.len())).0.len()
}

pub fn insert_second(values: &mut Vec<u8>) {
    values.insert(1, 0);
}

pub fn narrowed_chunks(values: &[u8], per: core::num::NonZeroU16) -> usize {
    values.chunks(usize::from(per.get() as u8)).count()
}

pub fn raised_by_zero(values: &[u8], count: usize) -> usize {
    values.chunks(count.max(0)).count()
}

pub fn longer_source(values: &mut [f32], column: &[f32], at: usize, rows: usize) -> Option<()> {
    values
        .get_mut(at..at + rows)?
        .copy_from_slice(column.get(..rows + 1)?);
    Some(())
}

pub fn grown_between(values: &mut [f32], column: &[f32], count: usize) -> Option<()> {
    let mut rows = count;
    let target = values.get_mut(..rows)?;
    rows += 1;
    target.copy_from_slice(column.get(..rows)?);
    Some(())
}

pub fn other_prefix(out: &mut [f32], other: &[f32], buf: &[f32]) {
    if let Some(buf) = buf.get(..other.len()) {
        out.copy_from_slice(buf);
    }
}

pub fn other_start(values: &mut [f32], column: &[f32], at: usize, skip: usize) -> Option<()> {
    let source = column.get(at..at + 4)?;
    values.get_mut(at..skip + 4)?.copy_from_slice(source);
    Some(())
}

pub fn trimmed_start(mut text: String) -> String {
    let kept = text.trim_start_matches('0').len();
    text.truncate(kept);
    text
}

pub fn trimmed_other(mut text: String, other: &str) -> String {
    text.truncate(other.trim_end().len());
    text
}

pub fn replaced_after_trim(mut text: String, other: String) -> String {
    let kept = text.trim_end().len();
    text = other;
    text.truncate(kept);
    text
}

pub fn clamped_seconds(seconds: f32) -> core::time::Duration {
    core::time::Duration::from_secs_f32(seconds.max(0.05))
}

pub fn signed_rate(rate: core::num::NonZeroI32) -> core::time::Duration {
    core::time::Duration::from_secs_f64(1.0 / f64::from(rate.get()))
}

// The input is constant: whether it panics is fixed, and any test that calls it shows it.
pub const HUGE_SECONDS: f64 = 1e30;

pub fn huge_seconds() -> core::time::Duration {
    core::time::Duration::from_secs_f64(HUGE_SECONDS)
}

pub fn checked_other(first: Option<u8>, second: Option<u8>) -> u8 {
    if first.is_some() { second.unwrap() } else { 0 }
}

pub fn cleared_after_check(mut slot: Option<u8>) -> u8 {
    if slot.is_some() {
        slot = None;
        slot.unwrap()
    } else {
        0
    }
}

pub fn get_wide(value: Option<u16>) -> u16 {
    dep::must!(value)
}

pub fn unwrap_in_must_args(value: Option<Option<u8>>) -> u8 {
    dep::must!(value.unwrap())
}

pub fn filter_below(data: &[f32], rows: u32) -> Option<usize> {
    let size = usize::try_from(rows).ok().filter(|&count| count < 8)?;
    Some(data.chunks_exact(size).count())
}

pub fn filter_or_default(data: &[f32], rows: u32) -> usize {
    let size = usize::try_from(rows)
        .ok()
        .filter(|&count| count > 0)
        .unwrap_or(0);
    data.chunks_exact(size).count()
}

pub fn filter_other_value(data: &[f32], rows: u32, other: usize) -> Option<usize> {
    let size = usize::try_from(rows).ok().filter(|_| other > 0)?;
    Some(data.chunks_exact(size).count())
}

pub fn filter_either(data: &[f32], rows: u32, flag: bool) -> Option<usize> {
    let size = usize::try_from(rows)
        .ok()
        .filter(|&count| count > 0 || flag)?;
    Some(data.chunks_exact(size).count())
}

pub fn filter_then_mutated(data: &[f32], rows: u32) -> Option<usize> {
    let mut size = usize::try_from(rows).ok().filter(|&count| count > 0)?;
    size -= 1;
    Some(data.chunks_exact(size).count())
}

pub fn tuple_middle(values: &mut [u8], middle: &[u8], source: &[u8], at: usize, width: usize) {
    let (Some(to), Some(from), Some(_)) = (
        values.get_mut(at..at + width),
        middle.get(..width + 1),
        source.get(..width),
    ) else {
        return;
    };
    to.copy_from_slice(from);
}

pub fn tuple_cast_other(values: &mut [f32], column: &[f32], at: usize, rows: u32) {
    if let (Some(to), Some(from)) = (
        values.get_mut(at..at + rows as usize),
        column.get(at..at + (rows as u8) as usize),
    ) {
        to.copy_from_slice(from);
    }
}

pub fn tuple_mutable_width(values: &mut [f32], column: &[f32], at: usize, mut rows: u32) {
    rows += 1;
    if let (Some(to), Some(from)) = (
        values.get_mut(at..at + rows as usize),
        column.get(at..at + rows as usize),
    ) {
        to.copy_from_slice(from);
    }
}

pub fn tuple_rest(values: &mut [f32], column: &[f32], other: &[f32], at: usize, rows: u32) {
    if let (Some(to), .., Some(from)) = (
        values.get_mut(at..at + rows as usize),
        column.get(at..at + rows as usize),
        other.get(at..at + rows as usize + 1),
    ) {
        to.copy_from_slice(from);
    }
}

pub fn put_wider(records: &mut [u8], start: usize, length: u64) {
    if let Some(prefix) = records.get_mut(start..start + 4) {
        prefix.copy_from_slice(&length.to_be_bytes());
    }
}

pub fn put_inclusive(out: &mut [u8], offset: usize, color: [u8; 4]) {
    if let Some(pixel) = out.get_mut(offset..=offset + 4) {
        pixel.copy_from_slice(&color);
    }
}

pub fn put_defaulted(out: &mut [u8], pair: [u8; 2]) {
    out.get_mut(..2)
        .unwrap_or_default()
        .copy_from_slice(&pair);
}

pub fn header_past_end(bytes: &[u8]) -> Option<(usize, usize)> {
    let header = bytes.get(4..16)?;
    let (kind, size) = header.split_at(4);
    let (width, height) = size.split_at(9);
    Some((kind.len() + width.len(), height.len()))
}

pub fn header_unbounded(bytes: &[u8], from: usize) -> Option<usize> {
    let header = bytes.get(from..16)?;
    let (kind, _) = header.split_at(4);
    Some(kind.len())
}

pub fn header_shifted(bytes: &[u8]) -> Option<usize> {
    let header = bytes.get(4..16)?;
    let (_, size) = header.split_at(4);
    let (_, rest) = size.split_at(11);
    Some(rest.len())
}

pub fn map_or_other_default(mut grouped: Vec<u8>, other: &[u8], item: u8) -> Vec<u8> {
    let end = grouped
        .iter()
        .rposition(|present| *present == item)
        .map_or(other.len(), |index| index + 1);
    grouped.insert(end, item);
    grouped
}

pub fn map_or_two_past(mut grouped: Vec<u8>, item: u8) -> Vec<u8> {
    let end = grouped
        .iter()
        .rposition(|present| *present == item)
        .map_or(grouped.len(), |index| index + 2);
    grouped.insert(end, item);
    grouped
}

pub fn map_or_scaled(mut grouped: Vec<u8>, item: u8) -> Vec<u8> {
    let end = grouped
        .iter()
        .position(|present| *present == item)
        .map_or(grouped.len(), |index| index * 2);
    grouped.insert(end, item);
    grouped
}

pub fn counted_chain(mut jobs: Vec<u8>, other: &[u8]) -> Vec<u8> {
    let at = jobs.iter().chain(other).count();
    jobs.insert(at, 1);
    jobs
}

pub fn counted_other(mut jobs: Vec<u8>, other: &[u8]) -> Vec<u8> {
    let at = other.iter().take_while(|job| **job == 0).count();
    jobs.insert(at, 1);
    jobs
}

pub fn counted_then_cleared(mut jobs: Vec<u8>) -> Vec<u8> {
    let at = jobs.iter().take_while(|job| **job == 0).count();
    jobs.clear();
    jobs.insert(at, 1);
    jobs
}

pub fn ready_after_pop(slots: &mut std::collections::VecDeque<u64>, tick: u64) {
    let at = slots.partition_point(|slot| *slot < tick);
    slots.pop_front();
    slots.insert(at, tick);
}

pub fn moved_index(values: &[u8], mut at: usize) -> u8 {
    if at < values.len() {
        at += 1;
        values[at]
    } else {
        0
    }
}

pub fn other_option(checked: Option<u8>, taken: Option<u8>) -> u8 {
    if checked.is_some() { taken.unwrap() } else { 0 }
}

pub fn reset(value: Option<u8>) -> u8 {
    let mut value = value;
    if value.is_some() {
        value = None;
        value.unwrap()
    } else {
        0
    }
}

pub fn nibble(byte: u8) -> u8 {
    const DIGITS: [u8; 16] = *b"0123456789abcdef";
    DIGITS[byte as usize]
}

pub fn panels(area: ratatui::layout::Rect) -> [ratatui::layout::Rect; 2] {
    use ratatui::layout::{Constraint, Layout};
    let rows = Layout::default()
        .constraints([Constraint::Length(1), Constraint::Min(0), Constraint::Length(1)])
        .split(area);
    let columns = Layout::vertical([Constraint::Min(0), Constraint::Min(0)]).split(rows[1]);
    [rows[2], columns[1]]
}

pub fn beyond_panels(area: ratatui::layout::Rect) -> ratatui::layout::Rect {
    use ratatui::layout::{Constraint, Layout};
    let columns = Layout::vertical([Constraint::Min(0), Constraint::Min(0)]).split(area);
    columns[2]
}

pub fn cleared_in_closure(values: &mut Vec<u8>) -> u8 {
    if values.is_empty() {
        return 0;
    }
    let mut take = || {
        values.clear();
        values[0]
    };
    take()
}

pub fn wide_prefix(text: &str) -> &str {
    if text.starts_with('é') { &text[1..] } else { text }
}

pub fn after_letter(text: &str) -> &str {
    let bytes = text.as_bytes();
    if !bytes.is_empty() && bytes[0] >= b'a' { &text[1..] } else { text }
}

pub fn shrinking(text: &str) -> &str {
    let mut end = 3;
    end -= 2;
    if text.len() > 3 { &text[2..end] } else { text }
}

pub fn widest_unchecked(widths: &[u32]) -> u32 {
    *widths.iter().max().unwrap()
}

pub fn sized_elsewhere(params: &[u32], other: &[u32], at: usize) -> Option<u32> {
    let placed = vec![0u32; other.len()];
    if at >= params.len() {
        return None;
    }
    Some(placed[at])
}

pub fn past_pattern(line: &str) -> &str {
    match line.find(':') {
        Some(colon) => &line[colon + 2..],
        None => line,
    }
}

pub fn other_text<'a>(line: &str, cut: &'a str) -> &'a str {
    let end = line.find(':').unwrap_or(line.len());
    &cut[..end]
}

pub fn through_inclusive(text: &str) -> &str {
    if text.starts_with('a') { &text[..=1] } else { text }
}

pub fn rows_capped(data: &[f32], width: i32) -> usize {
    data.chunks(width.min(1) as usize).count()
}

pub fn rows_at_least_zero(data: &[f32], width: i32) -> usize {
    data.chunks(width.max(0) as usize).count()
}

pub fn rows_at_least_negative(data: &[f32], width: i32) -> usize {
    data.chunks(width.max(-1) as usize).count()
}

pub fn rows_narrowed(data: &[f32], width: i32) -> usize {
    data.chunks(width.max(256) as u8 as usize).count()
}

pub fn rows_shifted(data: &[f32], width: i32) -> usize {
    data.chunks((width.max(1) - 1) as usize).count()
}

pub fn rows_mutable(data: &[f32], width: i32) -> usize {
    let mut side = width.max(1);
    side -= 1;
    data.chunks(side as usize).count()
}

pub fn last_unchecked(values: &[u8]) -> u8 {
    values[values.len() - 1]
}

pub fn before_unchecked(values: &[u8], at: usize) -> u8 {
    if at < values.len() { values[at - 1] } else { 0 }
}

/// `serde_json::Value` returns `Null` for a missing key or an index past the end.
pub fn json_key(value: &serde_json::Value) -> &serde_json::Value {
    &value["key"]
}

pub fn json_chain(value: &serde_json::Value) -> &serde_json::Value {
    &value["a"][0]["b"]
}

/// A string key writes into an object or a null, which becomes an object.
pub fn json_object(x: u64) -> serde_json::Value {
    let mut body = serde_json::json!({});
    body["a"] = serde_json::json!(x);
    body["b"] = serde_json::json!(x);
    body
}

pub fn json_null(x: u64) -> serde_json::Value {
    let mut body = serde_json::Value::Null;
    body["a"] = serde_json::json!(x);
    body
}

/// Reported: a string key into an array panics.
pub fn json_reassigned(x: u64) -> serde_json::Value {
    let mut body = serde_json::json!({});
    body = serde_json::json!([]);
    body["a"] = serde_json::json!(x);
    body
}

/// Reported: a position into an object panics.
pub fn json_position(x: u64) -> serde_json::Value {
    let mut body = serde_json::json!({});
    body[0] = serde_json::json!(x);
    body
}

/// Reported: what the caller passes can be anything.
pub fn json_any(body: &mut serde_json::Value, x: u64) {
    body["a"] = serde_json::json!(x);
}

/// Reported: a map's `Index` panics on a missing key.
pub fn json_map(map: &serde_json::Map) -> &serde_json::Value {
    &map["key"]
}

/// Newtypes whose `Index` passes the index on to an array have its length.
pub fn address_last(address: &alloy_primitives::Address) -> u8 {
    address[19]
}

pub fn word_tail(word: alloy_primitives::B256) -> u8 {
    word[12..][0]
}

pub fn hash_prefix(bytes: &[u8]) -> &'static [u8] {
    let _ = &alloy_primitives::keccak256(bytes)[..8];
    &[]
}

/// Reported: past the end of the 20 bytes.
pub fn address_past(address: &alloy_primitives::Address) -> u8 {
    address[20]
}

/// Reported: past the end of the 32 bytes.
pub fn hash_past(bytes: &[u8]) -> usize {
    alloy_primitives::keccak256(bytes)[..40].len()
}

/// Reported: this `Index` does not pass the index on.
pub fn picky(value: &alloy_primitives::Picky) -> u8 {
    value[1]
}

/// Each window and exact chunk has the length asked for.
pub fn window_sum(bytes: &[u8]) -> usize {
    let mut sum = 0;
    for window in bytes.windows(5) {
        sum += usize::from(window[4]) + window[1..].len();
    }
    for chunk in bytes.chunks_exact(4) {
        sum += usize::from(chunk[3]);
    }
    sum
}

/// Reported: past the end of the window.
pub fn window_past(bytes: &[u8]) -> u8 {
    let mut last = 0;
    for window in bytes.windows(5) {
        last = window[5];
    }
    last
}

/// Reported: the last chunk can be shorter.
pub fn chunk_short(bytes: &[u8]) -> u8 {
    let mut last = 0;
    for chunk in bytes.chunks(4) {
        last = chunk[3];
    }
    last
}
