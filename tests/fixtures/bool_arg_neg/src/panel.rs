pub struct Panel {
    visible: bool,
}

pub const DEBUG: bool = cfg!(debug_assertions);

impl Panel {
    pub fn new() -> Panel {
        Panel { visible: false }
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    pub fn precipitation(&mut self, has_precipitation: bool) {
        self.visible = has_precipitation;
    }

    pub fn tint(&mut self, _tint: bool) {}

    pub fn shown(&self) -> u8 {
        u8::from(self.visible)
    }
}

impl Default for Panel {
    fn default() -> Panel {
        Panel::new()
    }
}

pub fn render(panel: &Panel, fast: bool) -> u8 {
    panel.shown() + u8::from(fast)
}

pub fn keep<T>(value: T) -> Option<T> {
    Some(value)
}

pub fn frame(panel: &mut Panel, fast: bool, steps: u8) -> u8 {
    panel.set_visible(true);
    panel.precipitation(true);
    panel.tint(true);
    let mut slow = false;
    if steps > 3 {
        slow = true;
    }
    let kept = keep(true).map_or(0, u8::from);
    kept + render(panel, fast)
        + render(panel, slow)
        + render(panel, cfg!(debug_assertions))
        + render(panel, DEBUG)
        + render(panel, steps > 1)
}

#[cfg(test)]
mod tests {
    use super::{Panel, render};

    #[test]
    fn renders_fast() {
        assert_eq!(render(&Panel::new(), true), 1);
    }
}
