const POINTER_MAX_SIZE: u64 = 1024;
const UNUSED_LIMIT: u64 = 7;

fn is_pointer(size: u64) -> bool {
    matches!(size, 1..=POINTER_MAX_SIZE)
}

type Callback = extern "C" fn(*const u8);

#[repr(C)]
struct Context {
    count: u32,
}

unsafe extern "C" {
    fn register(callback: Callback, context: *const Context);
}

extern "C" fn on_event(_: *const u8) {}

fn main() {
    if is_pointer(12) {
        let context = Context { count: 0 };
        // SAFETY: the callback and the context outlive the registration in this example.
        unsafe { register(on_event, &raw const context) };
        println!("{}", context.count);
    }
}
