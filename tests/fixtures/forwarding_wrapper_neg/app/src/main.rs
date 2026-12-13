struct Label(String);

impl TryFrom<Label> for ids::Code {
    type Error = Label;

    fn try_from(label: Label) -> Result<Self, Label> {
        if label.0.is_empty() {
            Err(label)
        } else {
            Ok(ids::Code(label.0))
        }
    }
}

fn main() {
    let port = ids::Port::try_new(80).map(|port| port.to_be_bytes());
    let total = ids::Meters::new(1.0) + ids::Meters::new(2.0);
    let code = ids::Code::try_from(Label(String::from("a"))).map(|code| code.len());
    let hidden = ids::hidden().len();
    let line = ids::Polyline(vec![1.0]);
    let _ = (port, total, code, hidden, line.len(), line.length());
    let mask = ids::Mask(5);
    let level = ids::Level(-1.0);
    let _ = (mask.bits(), mask.phase(), level.abs(), level.scaled(2.0));
}
