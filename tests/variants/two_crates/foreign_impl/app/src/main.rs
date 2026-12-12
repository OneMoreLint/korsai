mod key;

use lib::Shown;
use lib::detail::Kept;
use lib::inner::Hidden;

fn main() {
    let key = key::Key { x: 1, z: 2 };
    let pos = lib::pos::Pos::from(key);
    let back = key::Key::from(pos);
    let _ = (Hidden, Shown, size_of::<Kept>(), back.x + back.z);
}
