//! Write to hnotes' server log, tagged with your plugin's id. A panic in
//! your plugin is logged here too. Messages are cut at 2,000 characters.

use crate::abi;

fn log(level: i32, msg: &str) {
    // SAFETY: pointer to a live, correctly sized buffer. A failed log call
    // (e.g. over the call's limits) is ignored.
    let _ = abi::call(|| unsafe { abi::log(level, msg.as_ptr(), msg.len() as i32) });
}

pub fn debug(msg: impl AsRef<str>) {
    log(0, msg.as_ref())
}

pub fn info(msg: impl AsRef<str>) {
    log(1, msg.as_ref())
}

pub fn warn(msg: impl AsRef<str>) {
    log(2, msg.as_ref())
}

pub fn error(msg: impl AsRef<str>) {
    log(3, msg.as_ref())
}
