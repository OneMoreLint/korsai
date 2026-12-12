use crate::queue::Queue;

macro_rules! drain {
    ($queue:expr) => {
        $queue.spare.clear()
    };
}

pub fn verify(queue: &mut Queue) {
    assert_eq!(queue.items.pop(), None);
    drain!(queue);
}
