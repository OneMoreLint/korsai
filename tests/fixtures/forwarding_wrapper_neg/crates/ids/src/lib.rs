use std::ops::Add;

pub struct Port(u16);

impl Port {
    pub fn try_new(port: u16) -> Option<Port> {
        if port == 0 { None } else { Some(Port(port)) }
    }

    pub fn to_be_bytes(&self) -> [u8; 2] {
        self.0.to_be_bytes()
    }
}

#[derive(Clone, Copy)]
pub struct Meters(f64);

impl Meters {
    pub fn new(meters: f64) -> Self {
        Meters(meters)
    }
}

impl Add for Meters {
    type Output = Meters;

    fn add(self, other: Meters) -> Meters {
        Meters(self.0 + other.0)
    }
}

pub struct Code(pub String);

impl Code {
    pub fn len(&self) -> usize {
        self.0.len()
    }
}

pub struct Hidden(Vec<u8>);

impl Hidden {
    pub fn len(&self) -> usize {
        self.0.len()
    }
}

pub fn hidden() -> Hidden {
    Hidden(vec![1])
}

pub struct Polyline(pub Vec<f64>);

impl Polyline {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn length(&self) -> f64 {
        self.0.iter().map(|step| step * step).sum::<f64>().sqrt()
    }
}
