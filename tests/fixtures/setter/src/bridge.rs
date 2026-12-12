use crate::guard::MoveGuard;

pub fn write_queue(guard: &mut MoveGuard) {
    guard.teleport_sent(7);
    *guard.ticks_mut() += 1;
}
