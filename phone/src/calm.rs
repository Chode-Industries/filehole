//! Android ends an app's program on the spot for using a system call that its list doesn't have yet, where any other Linux
//! would answer "I don't know that one" and the program would do it another way. This gives that answer instead.
use libc::{c_int, c_void, siginfo_t, ucontext_t};

extern "C" fn unknown(_: c_int, _: *mut siginfo_t, context: *mut c_void) {
    // SAFETY: with SA_SIGINFO the system hands over the interrupted thread's own registers, and this thread waits for us.
    // Only the register that holds the call's answer is written.
    unsafe {
        let c = &mut *context.cast::<ucontext_t>();
        #[cfg(target_arch = "aarch64")]
        { c.uc_mcontext.regs[0] = (-i64::from(libc::ENOSYS)) as u64 }
        #[cfg(target_arch = "x86_64")]
        { c.uc_mcontext.gregs[libc::REG_RAX as usize] = -i64::from(libc::ENOSYS) }
    }
}

pub fn down() {
    // SAFETY: the handler touches nothing but the saved registers, so it can run at any moment.
    unsafe {
        let mut a: libc::sigaction = std::mem::zeroed();
        a.sa_sigaction = unknown as extern "C" fn(c_int, *mut siginfo_t, *mut c_void) as usize;
        a.sa_flags = libc::SA_SIGINFO | libc::SA_NODEFER | libc::SA_ONSTACK;
        libc::sigemptyset(&mut a.sa_mask);
        libc::sigaction(libc::SIGSYS, &a, std::ptr::null_mut());
    }
}
