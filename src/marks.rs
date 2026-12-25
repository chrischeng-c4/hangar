//! Only for the numbers of #352: when a step of the start was reached.
use std::sync::Mutex;
use std::time::Instant;

static ALL: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());

pub fn mark(name: impl Into<String>) {
    ALL.lock().unwrap().push((name.into(), Instant::now()));
}

pub fn take() -> Vec<(String, Instant)> {
    std::mem::take(&mut ALL.lock().unwrap())
}
