trait Shape {
    fn area(&self) -> u32;
}

struct Circle {
    radius: u32,
}

struct Square {
    side: u32,
}

impl Shape for Circle {
    fn area(&self) -> u32 {
        self.radius * self.radius * 3
    }
}

impl Shape for Square {
    fn area(&self) -> u32 {
        self.side * self.side
    }
}

fn total<S: Shape>(shapes: &[S]) -> u32 {
    shapes.iter().map(|shape| shape.area()).sum()
}

trait Clock {
    fn now(&self) -> u64;
}

struct Wall {
    offset: u64,
}

struct Frozen {
    at: u64,
}

impl Clock for Wall {
    fn now(&self) -> u64 {
        self.offset
    }
}

impl Clock for Frozen {
    fn now(&self) -> u64 {
        self.at
    }
}

fn stamp<C: Clock>(clock: &C) -> u64 {
    clock.now()
}

trait Painter {
    fn paint(&self) -> u8;
}

struct Brush {
    width: u8,
}

struct Roller {
    length: u8,
}

impl Painter for Brush {
    fn paint(&self) -> u8 {
        self.width
    }
}

impl Painter for Roller {
    fn paint(&self) -> u8 {
        self.length
    }
}

fn tool(width: u8) -> impl Painter {
    Brush { width }
}

fn apply<P: Painter>(painter: &P) -> u8 {
    painter.paint()
}

trait Engine {
    fn tick(&self) -> u32;
}

struct Live {
    rate: u32,
}

struct Replay {
    frames: Vec<u32>,
}

impl Engine for Live {
    fn tick(&self) -> u32 {
        self.rate
    }
}

impl Engine for Replay {
    fn tick(&self) -> u32 {
        self.frames.len().try_into().unwrap_or(u32::MAX)
    }
}

fn drive<E: Engine>(engine: &E) -> u32 {
    engine.tick()
}

fn main() {
    let roller = Roller { length: 2 };
    println!(
        "{} {} {} {} {} {}",
        total(&[Circle { radius: 1 }]),
        total(&[Square { side: 2 }]),
        stamp(&Wall { offset: 3 }),
        Frozen { at: 4 }.now(),
        apply(&tool(1)) + roller.paint(),
        drive(&Live { rate: 2 })
    );
}

#[cfg(test)]
mod tests {
    use super::{Clock, Replay, drive, stamp};

    struct Fixed;

    impl Clock for Fixed {
        fn now(&self) -> u64 {
            7
        }
    }

    #[test]
    fn replay_ticks_per_frame() {
        assert_eq!(drive(&Replay { frames: vec![1, 2] }), 2);
    }

    #[test]
    fn stamp_reads_the_clock() {
        assert_eq!(stamp(&Fixed), 7);
    }
}
