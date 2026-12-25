//! Process shutdown signal handling for `bleng-desktop serve`.

#[cfg(unix)]
pub(crate) async fn shutdown_signal() {
    use std::ffi::c_int;
    use std::io::Read as _;
    use std::os::fd::{AsFd, AsRawFd};
    use std::os::unix::net::UnixStream;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
    use tokio::io::Interest;
    use tokio::io::unix::AsyncFd;

    const SIGINT: c_int = 2;
    const SIGTERM: c_int = 15;
    const SIG_DFL: usize = 0;
    const SIG_ERR: usize = usize::MAX;

    static SIGNAL_PIPE: OnceLock<Result<(UnixStream, UnixStream), ()>> = OnceLock::new();
    static SIGNAL_WRITE_FD: AtomicI32 = AtomicI32::new(-1);
    static SIGNAL_RECEIVED: AtomicBool = AtomicBool::new(false);

    unsafe extern "C" {
        fn signal(sig: c_int, handler: usize) -> usize;
        fn write(fd: c_int, buf: *const u8, count: usize) -> isize;
        #[cfg(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos",
            target_os = "watchos",
            target_os = "visionos",
            target_os = "freebsd"
        ))]
        fn __error() -> *mut c_int;
        #[cfg(any(target_os = "openbsd", target_os = "netbsd", target_os = "android"))]
        fn __errno() -> *mut c_int;
        #[cfg(any(target_os = "linux", target_os = "dragonfly"))]
        fn __errno_location() -> *mut c_int;
        #[cfg(any(target_os = "solaris", target_os = "illumos"))]
        fn ___errno() -> *mut c_int;
    }

    #[inline]
    unsafe fn errno_ptr() -> Option<*mut c_int> {
        #[cfg(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos",
            target_os = "watchos",
            target_os = "visionos",
            target_os = "freebsd"
        ))]
        {
            Some(unsafe { __error() })
        }
        #[cfg(any(target_os = "openbsd", target_os = "netbsd", target_os = "android"))]
        {
            Some(unsafe { __errno() })
        }
        #[cfg(any(target_os = "linux", target_os = "dragonfly"))]
        {
            Some(unsafe { __errno_location() })
        }
        #[cfg(any(target_os = "solaris", target_os = "illumos"))]
        {
            Some(unsafe { ___errno() })
        }
        #[cfg(not(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos",
            target_os = "watchos",
            target_os = "visionos",
            target_os = "freebsd",
            target_os = "dragonfly",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "android",
            target_os = "linux",
            target_os = "solaris",
            target_os = "illumos"
        )))]
        {
            None
        }
    }

    extern "C" fn on_signal(sig: c_int) {
        // Save and restore `errno` around async-signal-safe syscalls so the interrupted thread
        // never observes a clobbered errno.
        let errno_slot = unsafe { errno_ptr() };
        let saved_errno = errno_slot.map(|ptr| unsafe { *ptr });

        SIGNAL_RECEIVED.store(true, Ordering::Release);
        // Restore default disposition immediately so a second SIGINT/SIGTERM
        // force-terminates if graceful shutdown hangs.
        // SAFETY: `signal` and `write` are POSIX async-signal-safe; the socket fd is
        // non-blocking and lives for the process lifetime.
        unsafe {
            signal(SIGINT, SIG_DFL);
            signal(SIGTERM, SIG_DFL);
        }
        let fd = SIGNAL_WRITE_FD.load(Ordering::Acquire);
        if fd >= 0 {
            let byte = sig as u8;
            unsafe {
                let _ = write(fd, &byte, 1);
            }
        }
        if let (Some(ptr), Some(saved)) = (errno_slot, saved_errno) {
            unsafe {
                *ptr = saved;
            }
        }
    }

    struct SignalGuard {
        prev_int: usize,
        prev_term: usize,
    }

    impl Drop for SignalGuard {
        fn drop(&mut self) {
            if SIGNAL_RECEIVED.load(Ordering::Acquire) {
                // Keep default disposition active while graceful shutdown unwinds so a second
                // signal terminates immediately.
                unsafe {
                    signal(SIGINT, SIG_DFL);
                    signal(SIGTERM, SIG_DFL);
                }
            } else {
                // `serve` exited before any signal arrived: restore previous dispositions.
                unsafe {
                    if self.prev_int != SIG_ERR {
                        signal(SIGINT, self.prev_int);
                    }
                    if self.prev_term != SIG_ERR {
                        signal(SIGTERM, self.prev_term);
                    }
                }
            }
        }
    }

    let Ok((reader, writer)) = SIGNAL_PIPE.get_or_init(|| {
        let (read_end, write_end) = UnixStream::pair().map_err(|_| ())?;
        read_end.set_nonblocking(true).map_err(|_| ())?;
        write_end.set_nonblocking(true).map_err(|_| ())?;
        Ok((read_end, write_end))
    }) else {
        std::future::pending::<()>().await;
        return;
    };

    // Drain any bytes left over from an earlier invocation before arming handlers.
    let mut drain = [0u8; 16];
    while (&*reader).read(&mut drain).is_ok_and(|n| n > 0) {}
    SIGNAL_RECEIVED.store(false, Ordering::Release);

    SIGNAL_WRITE_FD.store(writer.as_raw_fd(), Ordering::Release);
    // SAFETY: `reader` is stored in a process-lifetime `OnceLock`, so its file descriptor stays
    // open and valid for at least the lifetime of `async_fd`.
    let Ok(async_fd) =
        (unsafe { AsyncFd::register_with_interest(reader.as_fd(), Interest::READABLE) })
    else {
        std::future::pending::<()>().await;
        return;
    };

    // SAFETY: `on_signal` is async-signal-safe, preserves `errno`, and restores default
    // dispositions on delivery. If `SIGINT` arrived between installing `SIGINT` and `SIGTERM`,
    // re-apply `SIG_DFL` to both so the second install never leaves `SIGTERM` re-armed.
    let _guard = unsafe {
        let prev_int = signal(SIGINT, on_signal as *const () as usize);
        let prev_term = signal(SIGTERM, on_signal as *const () as usize);
        if SIGNAL_RECEIVED.load(Ordering::Acquire) {
            signal(SIGINT, SIG_DFL);
            signal(SIGTERM, SIG_DFL);
        }
        SignalGuard {
            prev_int,
            prev_term,
        }
    };

    loop {
        let Ok(mut ready) = async_fd.readable().await else {
            return;
        };
        let mut buf = [0u8; 16];
        match (&*reader).read(&mut buf) {
            Ok(n) if n > 0 => return,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                ready.clear_ready();
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            _ => return,
        }
    }
}

#[cfg(not(unix))]
pub(crate) async fn shutdown_signal() {
    std::future::pending::<()>().await;
}
