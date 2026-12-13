use crate::frame::Frame;
use crate::handle::{Res, ResMut};
use crate::pace::Pace;
use crate::volume::{Buffer, Volume};
use std::sync::Arc;

pub fn report(pace: &mut Pace) -> usize {
    let report = pace.take_report().unwrap_or(0) as usize;
    let names = pace.take_names();
    report + names.len() + usize::from(pace.take_changed())
}

pub fn by_resource(frame: Res<Frame>) -> u32 {
    let kind = frame.kinds.get(&1).copied().unwrap_or(0);
    let hosts = frame.hosts().to_vec().len() as u32;
    kind + hosts + frame.noise.min_y.max(0) as u32
}

pub fn by_reference(frame: &Frame) -> Arc<[u32]> {
    consume(&frame.label);
    Arc::clone(&frame.origins)
}

fn consume(_: &str) {}

fn sink(_: &Buffer) {}

pub fn upload_shared(volume: &Volume) {
    sink(&volume.pool);
}

pub fn upload_exclusive(volume: &mut Volume) {
    sink(&volume.pool);
}

pub fn upload_resource(volume: ResMut<Volume>) {
    sink(&volume.pool);
}
