pub fn bound(version: i64) -> i64 {
    bind::check_bind!(version)
}

pub fn written() {
    if false {
        panic!("never runs");
    }
}

fn only_in_dead_branch() {
    panic!("not reached");
}

pub fn calls_dead() {
    if false {
        only_in_dead_branch();
    }
}

pub fn runtime(flag: bool) {
    if flag {
        unreachable!();
    }
}

pub fn else_branch() {
    if false {
    } else {
        panic!("runs");
    }
}

pub fn negated() {
    if !true {
        panic!("known gap: only the literal `false` is recognised");
    }
}

fn shared() {
    panic!("reached");
}

pub fn calls_shared(flag: bool) {
    if false {
        shared();
    }
    if flag {
        shared();
    }
}

pub fn platform() {
    if cfg!(target_os = "windows") {
        panic!("runs on Windows");
    }
}
