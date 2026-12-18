use std::ops::Deref;

pub struct Inner {
    pub count: u32,
}

pub struct Q {
    pub(crate) tag: u32,
    limit: usize,
    inner: Inner,
}

impl Q {
    pub fn new() -> Q {
        Q { tag: 0, limit: 8, inner: Inner { count: 3 } }
    }

    pub fn tag(&self) -> u32 {
        self.tag
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    pub fn count(&self) -> u32 {
        self.inner.count
    }
}

impl Deref for Q {
    type Target = Inner;

    fn deref(&self) -> &Inner {
        &self.inner
    }
}

pub struct Open {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Open {
    pub fn with_x(mut self, x: f32) -> Open {
        self.x = x;
        self
    }

    pub fn set_y(&mut self, y: f32) {
        self.y = y;
    }

    pub fn coords(&self) -> [f32; 3] {
        [self.x, self.y, self.z]
    }
}

#[derive(Clone)]
pub struct Development {
    pub tests: Option<String>,
    pub path: String,
}

pub struct Host {
    pub development: Option<Development>,
    #[cfg(target_os = "macos")]
    pub preedit: Option<String>,
    #[cfg(not(target_os = "macos"))]
    pub preedit: (),
}

impl Host {
    /// The development without its tests: a new value, not the field.
    pub fn development_without_tests(&self) -> Option<Development> {
        let development = self.development.clone()?;
        Some(Development { tests: None, ..development })
    }

    /// The field on one platform, nothing on the others.
    pub fn preedit(&self) -> Option<&str> {
        #[cfg(target_os = "macos")]
        return self.preedit.as_deref();
        #[cfg(not(target_os = "macos"))]
        None
    }
}
