/// Keeps other programs of the same account from attaching to this process
/// and a crash from writing its memory to disk.
///
/// A second line only: what keeps the agent away is its confinement.
pub fn harden() {
    let none = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: each call takes plain values or a pointer to a live struct, and
    // a refusal leaves the process as it was.
    unsafe {
        libc::setrlimit(libc::RLIMIT_CORE, &raw const none);
        // Many runs at once need more files than some systems grant at first.
        let mut files = none;
        if libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut files) == 0 {
            files.rlim_cur = files.rlim_max.min(8192).max(files.rlim_cur);
            libc::setrlimit(libc::RLIMIT_NOFILE, &raw const files);
        }
        #[cfg(target_os = "linux")]
        libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0);
        #[cfg(target_os = "macos")]
        libc::ptrace(libc::PT_DENY_ATTACH, 0, std::ptr::null_mut(), 0);
    }
}
