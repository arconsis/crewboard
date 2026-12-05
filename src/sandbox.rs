//! The sandbox back ends for the checks of `AUTHORITY.md`
//! (docs/design/proposals/sandboxed-checks.md).
//!
//! Stage 1 has one back end: Landlock on Linux. crewboard asks the kernel for the Landlock ABI
//! version; it needs no other program and no administrator. This module only probes: what the
//! host could give. No check runs in a sandbox yet.

/// What this host can give a check, from a local probe with no network call.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    not(target_os = "linux"),
    allow(
        dead_code,
        reason = "Landlock exists only on Linux; the tests use it on every OS"
    )
)]
pub enum Backend {
    /// Landlock with this ABI version (1 = files, 4 = also TCP, 6 = also signals and abstract
    /// sockets).
    Landlock { abi: u32 },
    /// No back end, with the reason.
    None(String),
}

impl Backend {
    /// The probe of this host.
    pub fn probe() -> Backend {
        probe_os()
    }

    /// One phrase for `doctor`: the back end and what it can deny. Pure.
    pub fn describe(&self) -> String {
        match self {
            Backend::Landlock { abi } => {
                let mut can = vec!["files"];
                if *abi >= 4 {
                    can.push("TCP");
                }
                if *abi >= 6 {
                    can.push("signals");
                }
                format!("landlock ABI {abi} (it can deny: {})", can.join(", "))
            }
            Backend::None(why) => format!("none ({why})"),
        }
    }
}

/// The meaning of the result of `landlock_create_ruleset(NULL, 0, VERSION)`: the ABI version,
/// or the reason from the errno. Pure.
#[cfg_attr(
    not(target_os = "linux"),
    allow(
        dead_code,
        reason = "only the Linux probe calls it; the tests use it on every OS"
    )
)]
pub fn landlock_from(rc: i64, errno: i32) -> Backend {
    if rc > 0 {
        return Backend::Landlock { abi: rc as u32 };
    }
    let why = match errno {
        // ENOSYS: the kernel has no such syscall (older than 5.13, or built without it)
        38 => "landlock: the kernel has no landlock (5.13 or newer, built with it, is needed)",
        // EOPNOTSUPP: built in, but not in the active security modules (boot parameter `lsm=`)
        95 => "landlock: not in the active security modules of the kernel",
        _ => "landlock: the probe failed",
    };
    Backend::None(why.to_string())
}

#[cfg(target_os = "linux")]
fn probe_os() -> Backend {
    // landlock_create_ruleset has the number 444 on every architecture (the generic table)
    const LANDLOCK_CREATE_RULESET: libc::c_long = 444;
    const LANDLOCK_CREATE_RULESET_VERSION: libc::c_uint = 1;
    // SAFETY: with a null attribute pointer, size 0 and the VERSION flag the kernel only returns
    // the ABI version; it reads and writes no memory of this process and creates no file
    // descriptor.
    let rc = unsafe {
        libc::syscall(
            LANDLOCK_CREATE_RULESET,
            std::ptr::null::<libc::c_void>(),
            0usize,
            LANDLOCK_CREATE_RULESET_VERSION,
        )
    };
    let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
    landlock_from(rc as i64, errno)
}

#[cfg(not(target_os = "linux"))]
fn probe_os() -> Backend {
    Backend::None(format!(
        "no back end on {} yet; Linux has Landlock",
        std::env::consts::OS
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_answer_names_the_abi_and_what_it_can_deny() {
        assert_eq!(landlock_from(6, 0), Backend::Landlock { abi: 6 });
        assert_eq!(
            Backend::Landlock { abi: 1 }.describe(),
            "landlock ABI 1 (it can deny: files)"
        );
        assert_eq!(
            Backend::Landlock { abi: 4 }.describe(),
            "landlock ABI 4 (it can deny: files, TCP)"
        );
        assert_eq!(
            Backend::Landlock { abi: 7 }.describe(),
            "landlock ABI 7 (it can deny: files, TCP, signals)"
        );
    }

    #[test]
    fn a_failed_probe_names_the_reason() {
        let none = |e| match landlock_from(-1, e) {
            Backend::None(w) => w,
            other => panic!("{other:?}"),
        };
        assert!(none(38).contains("the kernel has no landlock"));
        assert!(none(95).contains("not in the active security modules"));
        assert_eq!(none(1), "landlock: the probe failed");
        assert!(
            Backend::None("x".into()).describe() == "none (x)",
            "describe of no back end"
        );
    }

    #[test]
    fn the_probe_of_this_host_gives_an_answer() {
        // a Linux runner usually has Landlock; any other OS has no back end yet
        let b = Backend::probe();
        if cfg!(not(target_os = "linux")) {
            assert!(matches!(b, Backend::None(_)), "{b:?}");
        }
        assert!(!b.describe().is_empty());
    }
}
