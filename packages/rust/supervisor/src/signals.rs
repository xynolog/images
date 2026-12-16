//! The signals between the supervisor and the service: TERM to stop it, and
//! every signal at its default in it. This crate's only unsafe code: the
//! standard library and tokio send a child KILL alone, and leave a signal the
//! supervisor was started with ignored ignored in every child.
#![allow(unsafe_code)]

use tokio::process::{Child, Command};

/// Sends `child` TERM, if it has not been reaped. A child that has exited
/// and is not yet reaped keeps its pid, so the TERM cannot reach another
/// process.
pub fn terminate(child: &Child) {
    let Some(pid) = child.id().and_then(|pid| libc::pid_t::try_from(pid).ok()) else {
        return;
    };
    // SAFETY: kill(2) takes two integers and touches no memory of this process.
    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }
}

/// Starts `command` with every signal at its default. The standard library
/// clears the signal mask and SIGPIPE in a child; any other signal ignored
/// in the supervisor stays ignored across exec, so each is put back here.
pub fn at_defaults(command: &mut Command) {
    // SAFETY: the closure runs in the child, between fork and exec. It
    // allocates nothing and calls sigaction(2) alone, which is
    // async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            // Linux numbers its signals 1 to 64, and sigaction refuses any past the last.
            for signal in 1..=64 {
                let mut current: libc::sigaction = std::mem::zeroed();
                let read = libc::sigaction(signal, std::ptr::null(), &raw mut current);
                if read == 0 && current.sa_sigaction == libc::SIG_IGN {
                    let mut default: libc::sigaction = std::mem::zeroed();
                    default.sa_sigaction = libc::SIG_DFL;
                    if libc::sigaction(signal, &raw const default, std::ptr::null_mut()) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
            }
            Ok(())
        });
    }
}
