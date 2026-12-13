mod net;
mod util;

fn main() {
    println!("{}", util::helper());
    println!("{}", app::net::fetch());
    println!("{}", app::start());
    println!("{}", common::log_event!("started"));
    let point = common::Point::default();
    println!("{:?} {:?}", point.clone(), common::Tagged::default());
}
