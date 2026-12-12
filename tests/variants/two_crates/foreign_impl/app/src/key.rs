use lib::pos::Pos;

pub struct Key {
    pub x: i32,
    pub z: i32,
}

impl From<Key> for Pos {
    fn from(key: Key) -> Pos {
        Pos { x: key.x, z: key.z }
    }
}

impl From<Pos> for Key {
    fn from(pos: Pos) -> Key {
        Key { x: pos.x, z: pos.z }
    }
}
