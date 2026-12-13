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

fn describe(shape: &dyn Shape) -> String {
    format!("area {}", shape.area())
}

trait BodyView {
    fn body(&self, id: u32) -> Option<u32>;
}

struct World {
    bodies: Vec<u32>,
}

struct NoBodies;

impl BodyView for World {
    fn body(&self, id: u32) -> Option<u32> {
        self.bodies.iter().copied().find(|&body| body == id)
    }
}

impl BodyView for NoBodies {
    fn body(&self, _id: u32) -> Option<u32> {
        None
    }
}

fn step(world: &impl BodyView, id: u32) -> u32 {
    world.body(id).unwrap_or(0)
}

trait Lights {
    fn level(&self, cell: u32) -> u8;
}

struct Grid {
    cells: Vec<u8>,
}

struct NoLights;

impl Lights for Grid {
    fn level(&self, cell: u32) -> u8 {
        self.cells
            .get(usize::try_from(cell).unwrap_or(usize::MAX))
            .copied()
            .unwrap_or(0)
    }
}

impl Lights for NoLights {
    fn level(&self, _cell: u32) -> u8 {
        0
    }
}

fn shade(lights: &impl Lights, cell: u32) -> u8 {
    lights.level(cell)
}

fn main() {
    let circle = Circle { radius: 2 };
    let square = Square { side: 3 };
    let world = World {
        bodies: vec![1, 2],
    };
    println!(
        "{} {} {} {} {} {}",
        total(&[Circle { radius: 1 }]),
        describe(&circle),
        square.area(),
        step(&world, 1),
        shade(&Grid { cells: vec![3] }, 0),
        shade(&NoLights, 0)
    );
}

#[cfg(test)]
mod tests {
    use super::{NoBodies, step};

    #[test]
    fn empty_world_has_no_body() {
        assert_eq!(step(&NoBodies, 1), 0);
    }
}
