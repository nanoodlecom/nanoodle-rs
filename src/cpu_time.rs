//! For tests: how long this thread has worked. A clock on the wall also
//! counts what other programs do.

#[cfg(unix)]
pub(crate) fn seconds() -> f64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `time` is a valid place to write to, and outlives the call.
    assert_eq!(unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) }, 0);
    time.tv_sec as f64 + time.tv_nsec as f64 / 1e9
}

/// Elsewhere these tests only show that nothing breaks.
#[cfg(not(unix))]
pub(crate) fn seconds() -> f64 {
    0.0
}
