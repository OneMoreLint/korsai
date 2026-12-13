//! The part of ratatui's layout API that the fixture uses.

pub mod layout {
    use std::rc::Rc;

    #[derive(Clone, Copy, Default)]
    pub struct Rect;

    #[derive(Clone, Copy)]
    pub enum Constraint {
        Length(u16),
        Min(u16),
    }

    #[derive(Default)]
    pub struct Layout {
        constraints: Vec<Constraint>,
    }

    impl Layout {
        pub fn vertical<const N: usize>(constraints: [Constraint; N]) -> Layout {
            Layout { constraints: constraints.to_vec() }
        }

        pub fn constraints<const N: usize>(self, constraints: [Constraint; N]) -> Layout {
            Layout { constraints: constraints.to_vec() }
        }

        pub fn split(&self, _area: Rect) -> Rc<[Rect]> {
            self.constraints.iter().map(|_| Rect).collect()
        }
    }
}
