use crate::screen::Screen;

pub enum Reason {
    Timeout,
    Kicked,
}

impl Screen {
    pub fn for_reason(reason: &Reason) -> Screen {
        let title = match reason {
            Reason::Timeout => "timed out",
            Reason::Kicked => "kicked",
        };
        Screen {
            title: title.to_owned(),
        }
    }
}

pub fn open(screen: Screen) -> usize {
    screen.title.len()
}
