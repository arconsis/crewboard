//! The sandbox back ends for the checks of `AUTHORITY.md`
//! (docs/design/proposals/sandboxed-checks.md).
//!
//! Two back ends, one for each OS, both with no administrator:
//!
//! - Linux: Landlock. crewboard asks the kernel for the Landlock ABI version; it needs no other
//!   program. The parent makes a rule set from a [`Policy`] ([`Prepared::new`]); the child
//!   applies it before its `exec` ([`Prepared::confine`]).
//! - macOS: Seatbelt through `/usr/bin/sandbox-exec`. The parent writes a profile from the
//!   [`Policy`] ([`seatbelt_profile`]), and the command of the check starts under
//!   `sandbox-exec` ([`Prepared::wrap`]). The probe applies a real profile, so a host where
//!   crewboard itself runs in a sandbox (a sandbox inside a sandbox fails) has no back end.
//!
//! Both deny reads by default: a path that no rule names cannot be read, so the config dir and
//! the state dir of crewboard, `~/.ssh` and the login of `gh` stay out of reach unless a rule
//! names them, and [`clear_of`] keeps them out of the rules.

/// What this host can give a check, from a local probe with no network call.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(
    dead_code,
    reason = "each back end exists on one OS only; the tests use both on every OS"
)]
pub enum Backend {
    /// Landlock with this ABI version (1 = files, 4 = also TCP, 6 = also signals and abstract
    /// sockets).
    Landlock { abi: u32 },
    /// Seatbelt through `/usr/bin/sandbox-exec` (macOS): files, the network and the keychain.
    Seatbelt,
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
            Backend::Seatbelt => "sandbox-exec (it can deny: files, network, keychain)".into(),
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

/// The program of the macOS back end.
#[cfg_attr(
    not(target_os = "macos"),
    allow(dead_code, reason = "used by the macOS back end and the tests")
)]
pub const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// The meaning of the probe of `sandbox-exec`: it ran `/bin/cat` on a canary file under a
/// profile that denies the read of that file. `started`: the program started; `read`: cat
/// exited 0; `stderr`: what was written. Pure.
#[cfg_attr(
    not(target_os = "macos"),
    allow(
        dead_code,
        reason = "only the macOS probe calls it; the tests use it on every OS"
    )
)]
pub fn seatbelt_from(started: bool, read: bool, stderr: &str) -> Backend {
    if !started {
        return Backend::None(format!("sandbox-exec: {SANDBOX_EXEC} cannot start"));
    }
    if read {
        return Backend::None("sandbox-exec: the probe read a file that its profile denies".into());
    }
    // its own errors start with its name; a denied read is an error of cat
    if let Some(line) = stderr.lines().find(|l| l.starts_with("sandbox-exec:")) {
        return Backend::None(format!(
            "sandbox-exec cannot apply a profile here (does crewboard itself run in a sandbox?): {}",
            line.trim()
        ));
    }
    Backend::Seatbelt
}

#[cfg(target_os = "macos")]
fn probe_os() -> Backend {
    if !std::path::Path::new(SANDBOX_EXEC).is_file() {
        return Backend::None(format!("sandbox-exec: {SANDBOX_EXEC} is not on this host"));
    }
    // one dir for each probe: two probes of one process (doctor, parallel tests) must not share
    // it, or one removes the canary of the other
    static PROBES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = PROBES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("crewboard-probe-{}-{n}", std::process::id()));
    let canary = dir.join("canary");
    let made = std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(&canary, "canary"))
        .and_then(|()| std::fs::canonicalize(&canary));
    let canary_real = match made {
        Ok(p) => p,
        Err(e) => {
            crate::base::ignore::best_effort_cleanup(std::fs::remove_dir_all(&dir));
            return Backend::None(format!(
                "sandbox-exec: the probe cannot make its file ({e})"
            ));
        }
    };
    let profile = format!(
        "(version 1)(allow default)(deny file-read-data (literal {}))",
        sb_string(&canary_real).unwrap_or_default()
    );
    let out = std::process::Command::new(SANDBOX_EXEC)
        .args(["-p", &profile, "--", "/bin/cat"])
        .arg(&canary_real)
        .stdin(std::process::Stdio::null())
        .output();
    crate::base::ignore::best_effort_cleanup(std::fs::remove_dir_all(&dir));
    match out {
        Ok(o) => seatbelt_from(
            true,
            o.status.success(),
            &String::from_utf8_lossy(&o.stderr),
        ),
        Err(_) => seatbelt_from(false, false, ""),
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn probe_os() -> Backend {
    Backend::None(format!(
        "no back end on {}; Linux has Landlock, macOS has sandbox-exec",
        std::env::consts::OS
    ))
}

// ---- enforcement -----------------------------------------------------------------------------

/// What a check may touch at the level `sandbox`. Every other path is denied.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Policy {
    /// Directories and files that the check may read and run (the system paths, the
    /// directories of `PATH`, `check_read`).
    pub read: Vec<std::path::PathBuf>,
    /// Directories that the check may change in every way (its work tree and its temp dir).
    pub write: Vec<std::path::PathBuf>,
    /// TCP to and from the network (`check_network`).
    pub network: bool,
    /// The paths that a check must never read, even when a read path holds them or links to
    /// them. The macOS profile denies them last; Landlock has no deny rule, so there
    /// [`clear_of`] keeps them out of `read`.
    pub denied: Vec<std::path::PathBuf>,
}

/// The lowest Landlock ABI that can deny TCP (bind and connect).
#[cfg_attr(
    not(target_os = "linux"),
    allow(dead_code, reason = "used by the Linux back end and the tests")
)]
pub const ABI_TCP: u32 = 4;

/// The system paths that every check may read on this OS. Pure.
pub fn system_read_paths() -> Vec<std::path::PathBuf> {
    system_read_paths_of(std::env::consts::OS)
}

/// The system paths that every check may read on `os`: programs, libraries, certificates, the
/// configuration of the system, the devices and the kernel views. None of them holds a file of
/// a user. macOS names the real paths (`/etc` is a link to `/private/etc`), because Seatbelt
/// matches the path after its links. Pure.
pub fn system_read_paths_of(os: &str) -> Vec<std::path::PathBuf> {
    let paths: &[&str] = if os == "macos" {
        &[
            "/usr",
            "/bin",
            "/sbin",
            "/System",
            "/Library",
            "/Applications",
            "/opt",
            "/nix",
            "/private/etc",
            "/private/var/db/timezone",
            "/private/var/select",
            "/dev",
        ]
    } else {
        &[
            "/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32", "/etc", "/opt", "/nix",
            "/proc", "/sys", "/dev",
        ]
    };
    paths.iter().map(std::path::PathBuf::from).collect()
}

/// A path as a string of the profile language of Seatbelt, with its quotes; `None` for a path
/// that is not UTF-8 (the profile then names no rule for it, so it stays denied). Pure.
#[cfg_attr(
    not(target_os = "macos"),
    allow(dead_code, reason = "used by the macOS back end and the tests")
)]
pub fn sb_string(p: &std::path::Path) -> Option<String> {
    let s = p.to_str()?;
    Some(format!(
        "\"{}\"",
        s.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

/// The Seatbelt profile of `policy`. Of the rules for the same operation, the last one that
/// matches wins; a rule for `file-read-data` is not changed by a later rule for `file-read*`,
/// so every rule names the same operations. The order is: deny every read of file content and
/// every write; allow the reads of `read`; deny the paths of `denied` (also when a read path
/// holds them); allow reads and writes in `write` and of the device files; then the network and
/// the keychain. `xcrun` (behind `/usr/bin/git` and
/// others) keeps one cache file in the temp dir of the user; it may use that file only. Pure.
#[cfg_attr(
    not(target_os = "macos"),
    allow(dead_code, reason = "used by the macOS back end and the tests")
)]
pub fn seatbelt_profile(policy: &Policy) -> String {
    let rules = |kind: &str, paths: &[std::path::PathBuf]| -> String {
        paths
            .iter()
            .filter_map(|p| sb_string(p))
            .map(|s| format!(" ({kind} {s})"))
            .collect()
    };
    let mut out = String::from("(version 1)\n(allow default)\n");
    out.push_str("(deny file-read-data)\n(deny file-write*)\n");
    out.push_str(&format!(
        "(allow file-read-data (literal \"/\"){})\n",
        rules("subpath", &policy.read)
    ));
    if !policy.denied.is_empty() {
        out.push_str(&format!(
            "(deny file-read-data file-write*{})\n",
            rules("subpath", &policy.denied)
        ));
    }
    out.push_str(&format!(
        "(allow file-read-data file-write*{})\n",
        rules("subpath", &policy.write)
    ));
    out.push_str(
        "(allow file-read-data file-write* (literal \"/dev/null\") (literal \"/dev/zero\") (literal \"/dev/tty\") (literal \"/dev/dtracehelper\") (regex #\"^/private/var/folders/[^/]+/[^/]+/T/xcrun_db\"))\n",
    );
    if !policy.network {
        out.push_str(
            "(deny network*)\n(allow network* (local unix-socket) (remote unix-socket))\n",
        );
    }
    out.push_str("(deny mach-lookup (global-name \"com.apple.SecurityServer\") (global-name \"com.apple.securityd.xpc\"))\n");
    out
}

/// Is `path` free of every path that a check must never read (`denied`): not one of them, not
/// inside one, and not a directory that holds one? Pure (no read of the disk).
pub fn clear_of(path: &std::path::Path, denied: &[std::path::PathBuf]) -> bool {
    denied
        .iter()
        .all(|d| !(path.starts_with(d) || d.starts_with(path)))
}

/// The directories of a `PATH` value that a check may read: absolute ones that are clear of
/// `denied` (an agent's own `gh` shim lives in its config dir, and `PATH` may name the home).
/// Pure.
pub fn path_dirs(path_var: &str, denied: &[std::path::PathBuf]) -> Vec<std::path::PathBuf> {
    let mut out: Vec<std::path::PathBuf> = Vec::new();
    for d in std::env::split_paths(path_var) {
        if d.is_absolute() && clear_of(&d, denied) && !out.contains(&d) {
            out.push(d);
        }
    }
    out
}

/// A rule set made in the parent, ready for the child ([`Prepared::confine`]).
pub struct Prepared {
    #[cfg(target_os = "linux")]
    ruleset: std::os::fd::OwnedFd,
    #[cfg(target_os = "macos")]
    profile: String,
    /// The words for the verify line and `doctor`, for example `landlock 8`.
    pub label: String,
}

impl Prepared {
    /// Make the rule set of `policy` for this host. `Err` with the reason when the host cannot
    /// give the level `sandbox` with this policy; the caller refuses with `check-not-run` then
    /// and runs nothing (fail closed).
    pub fn new(policy: &Policy) -> Result<Prepared, String> {
        prepare_os(policy)
    }

    /// Confine the child of `cmd` before its `exec` (Linux: no new privileges, then the rule
    /// set; macOS: nothing, see [`Prepared::wrap`]). The caller calls both.
    pub fn confine(&self, cmd: &mut std::process::Command) {
        confine_os(self, cmd);
    }

    /// The command line of a check in the sandbox (macOS: under `sandbox-exec` with the
    /// profile; Linux: the same line, see [`Prepared::confine`]). The caller calls both.
    pub fn wrap(&self, argv: Vec<String>) -> Vec<String> {
        wrap_os(self, argv)
    }
}

#[cfg(target_os = "macos")]
fn wrap_os(p: &Prepared, argv: Vec<String>) -> Vec<String> {
    let mut out = vec![
        SANDBOX_EXEC.to_string(),
        "-p".to_string(),
        p.profile.clone(),
        "--".to_string(),
    ];
    out.extend(argv);
    out
}

#[cfg(not(target_os = "macos"))]
fn wrap_os(_p: &Prepared, argv: Vec<String>) -> Vec<String> {
    argv
}

/// The Landlock access rights of files (`LANDLOCK_ACCESS_FS_*`) that the ABI `abi` handles.
/// Pure.
#[cfg_attr(
    not(target_os = "linux"),
    allow(dead_code, reason = "used by the Linux back end and the tests")
)]
pub fn fs_rights_of(abi: u32) -> u64 {
    // ABI 1: EXECUTE .. MAKE_SYM (13 rights); 2: REFER; 3: TRUNCATE; 5: IOCTL_DEV
    let mut r = (1u64 << 13) - 1;
    if abi >= 2 {
        r |= 1 << 13;
    }
    if abi >= 3 {
        r |= 1 << 14;
    }
    if abi >= 5 {
        r |= 1 << 15;
    }
    r
}

/// Read, list and run.
#[cfg_attr(
    not(target_os = "linux"),
    allow(dead_code, reason = "used by the Linux back end and the tests")
)]
pub const FS_READ: u64 = 1 | 4 | 8;
/// The rights that apply to a file that is not a directory: EXECUTE, WRITE_FILE, READ_FILE,
/// TRUNCATE, IOCTL_DEV.
#[cfg_attr(
    not(target_os = "linux"),
    allow(dead_code, reason = "used by the Linux back end and the tests")
)]
pub const FS_FILE: u64 = 1 | 2 | 4 | (1 << 14) | (1 << 15);

#[cfg(target_os = "linux")]
fn prepare_os(policy: &Policy) -> Result<Prepared, String> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    const CREATE_RULESET: libc::c_long = 444;
    const ADD_RULE: libc::c_long = 445;
    const RULE_PATH_BENEATH: libc::c_int = 1;
    let abi = match Backend::probe() {
        Backend::Landlock { abi } => abi,
        Backend::None(why) => return Err(why),
        Backend::Seatbelt => return Err("sandbox-exec exists only on macOS".into()),
    };
    if !policy.network && abi < ABI_TCP {
        return Err(format!(
            "landlock ABI {abi} cannot deny TCP (ABI {ABI_TCP}, Linux 6.7, is needed); the owner sets check_network: true, or the host gets a newer kernel"
        ));
    }
    let fs = fs_rights_of(abi);
    let net: u64 = if !policy.network { 1 | 2 } else { 0 };
    // ABI 6: deny abstract unix sockets and signals to processes outside the sandbox
    let scoped: u64 = if abi >= 6 { 1 | 2 } else { 0 };
    #[repr(C)]
    struct RulesetAttr {
        fs: u64,
        net: u64,
        scoped: u64,
    }
    let attr = RulesetAttr { fs, net, scoped };
    // the kernel reads only the fields that the ABI knows
    let size = if abi >= 6 {
        24usize
    } else if abi >= ABI_TCP {
        16
    } else {
        8
    };
    // SAFETY: `attr` lives until the call returns, and `size` is at most its size.
    let fd = unsafe { libc::syscall(CREATE_RULESET, &attr as *const RulesetAttr, size, 0u32) };
    if fd < 0 {
        return Err(format!(
            "landlock: cannot create a rule set ({})",
            std::io::Error::last_os_error()
        ));
    }
    // SAFETY: the kernel returned a new file descriptor that nothing else owns.
    let ruleset = unsafe { OwnedFd::from_raw_fd(fd as i32) };
    #[repr(C, packed)]
    struct PathBeneath {
        allowed: u64,
        parent: i32,
    }
    let add = |p: &std::path::Path, want: u64| -> Result<(), String> {
        let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else {
            return Ok(());
        };
        // SAFETY: `c` is a valid C string; O_PATH opens no content and makes a new descriptor.
        let raw = unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
        if raw < 0 {
            // a path that this host does not have (/lib64 on arm64, a missing check_read
            // entry): nothing to allow
            return Ok(());
        }
        // SAFETY: `open` returned a new descriptor that nothing else owns.
        let dir = unsafe { OwnedFd::from_raw_fd(raw) };
        let is_dir = std::fs::metadata(p).map(|m| m.is_dir()).unwrap_or(false);
        let allowed = want & fs & if is_dir { u64::MAX } else { FS_FILE };
        let rule = PathBeneath {
            allowed,
            parent: dir.as_raw_fd(),
        };
        // SAFETY: `rule` lives until the call returns; the kernel copies it.
        let rc = unsafe {
            libc::syscall(
                ADD_RULE,
                ruleset.as_raw_fd(),
                RULE_PATH_BENEATH,
                &rule as *const PathBeneath,
                0u32,
            )
        };
        if rc < 0 {
            return Err(format!(
                "landlock: cannot allow {} ({})",
                p.display(),
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    };
    for p in &policy.read {
        add(p, FS_READ)?;
    }
    for p in &policy.write {
        add(p, fs)?;
    }
    // the device files that every program writes or reads
    for p in ["/dev/null", "/dev/zero", "/dev/full", "/dev/tty"] {
        add(std::path::Path::new(p), FS_READ | 2 | (1 << 14))?;
    }
    let net_word = if policy.network { "TCP on" } else { "TCP off" };
    Ok(Prepared {
        ruleset,
        label: format!("landlock {abi}, {net_word}"),
    })
}

#[cfg(target_os = "macos")]
fn prepare_os(policy: &Policy) -> Result<Prepared, String> {
    if let Backend::None(why) = Backend::probe() {
        return Err(why);
    }
    // Seatbelt matches the path after its links (/var is /private/var), so the rules name the
    // real paths; a path that does not exist keeps its name and allows nothing
    let real = |ps: &[std::path::PathBuf]| -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        for p in ps {
            out.push(p.clone());
            if let Ok(r) = std::fs::canonicalize(p)
                && &r != p
            {
                out.push(r);
            }
        }
        out
    };
    let real_policy = Policy {
        read: real(&policy.read),
        write: real(&policy.write),
        network: policy.network,
        denied: real(&policy.denied),
    };
    let net_word = if policy.network {
        "network on"
    } else {
        "network off"
    };
    Ok(Prepared {
        profile: seatbelt_profile(&real_policy),
        label: format!("seatbelt, {net_word}"),
    })
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn prepare_os(_policy: &Policy) -> Result<Prepared, String> {
    match Backend::probe() {
        Backend::None(why) => Err(why),
        _ => Err("no sandbox back end on this OS".into()),
    }
}

#[cfg(target_os = "linux")]
fn confine_os(p: &Prepared, cmd: &mut std::process::Command) {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    const RESTRICT_SELF: libc::c_long = 446;
    let fd = p.ruleset.as_raw_fd();
    // SAFETY: the closure runs in the child between fork and exec. It only calls prctl and one
    // syscall, both async-signal-safe; it allocates nothing and takes no lock. The descriptor
    // `fd` is open in the child, because `Prepared` lives until the spawn returns.
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::syscall(RESTRICT_SELF, fd, 0u32) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

#[cfg(not(target_os = "linux"))]
fn confine_os(_p: &Prepared, _cmd: &mut std::process::Command) {
    // macOS: the profile is in the command line (`Prepared::wrap`); other OSes: `Prepared::new`
    // never succeeds, so there is nothing to apply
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
        // a Linux runner usually has Landlock, a Mac has sandbox-exec; any other OS has none
        let b = Backend::probe();
        if cfg!(not(any(target_os = "linux", target_os = "macos"))) {
            assert!(matches!(b, Backend::None(_)), "{b:?}");
        }
        if cfg!(target_os = "linux") {
            assert!(!matches!(b, Backend::Seatbelt), "{b:?}");
        }
        if cfg!(target_os = "macos") {
            assert!(!matches!(b, Backend::Landlock { .. }), "{b:?}");
        }
        assert!(!b.describe().is_empty());
    }

    #[test]
    fn a_path_is_clear_when_it_neither_is_nor_holds_nor_lies_in_a_denied_one() {
        let denied = [
            std::path::PathBuf::from("/home/u/.ssh"),
            std::path::PathBuf::from("/home/u/.config/crewboard"),
        ];
        let clear = |p: &str| clear_of(std::path::Path::new(p), &denied);
        assert!(clear("/usr/bin"));
        assert!(clear("/home/u/.cargo"));
        assert!(clear("/home/u/.config/rustup"));
        assert!(!clear("/home/u/.ssh"));
        assert!(!clear("/home/u/.ssh/id_ed25519"));
        assert!(!clear("/home/u"), "the home holds .ssh");
        assert!(
            !clear("/home/u/.config"),
            "it holds the config dir of crewboard"
        );
        assert!(!clear("/"));
        assert_eq!(
            path_dirs("/usr/bin:rel:/home/u:/home/u/.cargo/bin:/usr/bin", &denied),
            vec![
                std::path::PathBuf::from("/usr/bin"),
                std::path::PathBuf::from("/home/u/.cargo/bin")
            ]
        );
    }

    #[test]
    fn the_rights_grow_with_the_abi() {
        assert_eq!(fs_rights_of(1), (1 << 13) - 1);
        assert_eq!(fs_rights_of(2), (1 << 14) - 1);
        assert_eq!(fs_rights_of(3), (1 << 15) - 1);
        assert_eq!(fs_rights_of(4), (1 << 15) - 1);
        assert_eq!(fs_rights_of(5), (1 << 16) - 1);
        assert_eq!(fs_rights_of(8), (1 << 16) - 1);
        assert_eq!(FS_READ & !fs_rights_of(1), 0);
    }

    #[test]
    fn the_seatbelt_probe_names_why_it_failed() {
        assert_eq!(
            seatbelt_from(true, false, "cat: /x: Operation not permitted\n"),
            Backend::Seatbelt
        );
        let Backend::None(why) = seatbelt_from(false, false, "") else {
            panic!("a program that cannot start is a back end")
        };
        assert!(why.contains("cannot start"), "{why}");
        let Backend::None(why) = seatbelt_from(true, true, "") else {
            panic!("a readable canary is a back end")
        };
        assert!(why.contains("read a file that its profile denies"), "{why}");
        let Backend::None(why) = seatbelt_from(
            true,
            false,
            "sandbox-exec: sandbox_apply: Operation not permitted\n",
        ) else {
            panic!("a sandbox inside a sandbox is a back end")
        };
        assert!(
            why.contains("sandbox_apply: Operation not permitted"),
            "{why}"
        );
        assert_eq!(
            Backend::Seatbelt.describe(),
            "sandbox-exec (it can deny: files, network, keychain)"
        );
    }

    #[test]
    fn macos_names_the_real_system_paths() {
        let mac = system_read_paths_of("macos");
        for want in ["/System", "/private/etc", "/usr", "/dev"] {
            assert!(mac.contains(&std::path::PathBuf::from(want)), "{want}");
        }
        // /etc is a link on macOS, and no path of a user is readable
        for not in ["/etc", "/Users", "/private/var", "/private/tmp"] {
            assert!(!mac.contains(&std::path::PathBuf::from(not)), "{not}");
        }
        assert!(system_read_paths_of("linux").contains(&std::path::PathBuf::from("/etc")));
    }

    #[test]
    fn the_profile_denies_by_default_and_the_last_rules_are_the_denied_and_the_write_paths() {
        let policy = Policy {
            read: vec!["/usr".into(), "/opt/a \"b\"".into()],
            write: vec!["/w/tree".into()],
            network: false,
            denied: vec!["/h/.ssh".into()],
        };
        let p = seatbelt_profile(&policy);
        let at = |needle: &str| p.find(needle).unwrap_or_else(|| panic!("{needle}: {p}"));
        assert!(p.starts_with(
            "(version 1)\n(allow default)\n(deny file-read-data)\n(deny file-write*)\n"
        ));
        // the read rules come before the deny of the secrets, and the write rules after it
        assert!(at("(subpath \"/usr\")") < at("(subpath \"/h/.ssh\")"));
        assert!(at("(subpath \"/h/.ssh\")") < at("(subpath \"/w/tree\")"));
        assert!(p.contains("(subpath \"/opt/a \\\"b\\\"\")"), "{p}");
        assert!(p.contains(
            "(deny network*)\n(allow network* (local unix-socket) (remote unix-socket))"
        ));
        assert!(p.contains("(global-name \"com.apple.SecurityServer\")"));
        let open = seatbelt_profile(&Policy {
            network: true,
            ..policy
        });
        assert!(!open.contains("network"), "{open}");
        assert!(open.contains("com.apple.securityd.xpc"));
    }

    /// On a macOS host with sandbox-exec: a confined child reads an allowed file, cannot read a
    /// file outside the rules or a denied file inside an allowed dir, writes only in its write
    /// dir, and cannot open TCP. Without a back end (crewboard in a sandbox) the host refuses to
    /// prepare, and the test checks that instead.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_seatbelt_child_reads_and_writes_only_what_the_policy_names() {
        let base = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(base.path()).unwrap();
        let allowed = base.join("allowed");
        let secret = base.join("secret");
        let work = base.join("work");
        for d in [&allowed, &secret, &work, &allowed.join("hidden")] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(allowed.join("a.txt"), "open").unwrap();
        std::fs::write(allowed.join("hidden").join("h.txt"), "key").unwrap();
        std::fs::write(secret.join("s.txt"), "key").unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let policy = |network: bool| Policy {
            read: {
                let mut r = system_read_paths();
                r.push(allowed.clone());
                r
            },
            write: vec![work.clone()],
            network,
            denied: vec![allowed.join("hidden")],
        };
        let prepared = match Prepared::new(&policy(false)) {
            Ok(p) => p,
            Err(why) => {
                assert!(matches!(Backend::probe(), Backend::None(_)), "{why}");
                return;
            }
        };
        let run = |p: &Prepared, script: &str| {
            let argv = p.wrap(vec!["/bin/sh".into(), "-c".into(), script.into()]);
            let mut c = std::process::Command::new(&argv[0]);
            c.args(&argv[1..]).current_dir(&work);
            p.confine(&mut c);
            c.output().unwrap()
        };
        let ok = run(
            &prepared,
            &format!("cat {}", allowed.join("a.txt").display()),
        );
        assert!(ok.status.success(), "{ok:?}");
        assert_eq!(String::from_utf8_lossy(&ok.stdout), "open");
        for f in [secret.join("s.txt"), allowed.join("hidden").join("h.txt")] {
            let denied = run(&prepared, &format!("cat {}", f.display()));
            assert!(
                !denied.status.success(),
                "{} was read: {denied:?}",
                f.display()
            );
        }
        let wrote = run(&prepared, "echo x > made.txt");
        assert!(wrote.status.success(), "{wrote:?}");
        assert!(work.join("made.txt").exists());
        let outside = run(
            &prepared,
            &format!("echo x > {}", secret.join("new.txt").display()),
        );
        assert!(!outside.status.success(), "{outside:?}");
        assert!(!secret.join("new.txt").exists());
        // curl exits 7 when it cannot connect; with the network on it connects to the listener
        // and then waits for an answer until its limit
        let tcp = format!("/usr/bin/curl -s -m 2 http://127.0.0.1:{port}/");
        let off = run(&prepared, &tcp);
        assert_eq!(off.status.code(), Some(7), "{off:?}");
        let on = run(&Prepared::new(&policy(true)).unwrap(), &tcp);
        assert_ne!(on.status.code(), Some(7), "{on:?}");
        assert_eq!(prepared.label, "seatbelt, network off");
        drop(listener);
    }

    /// On a Linux host with Landlock: a confined child reads an allowed file, cannot read a
    /// file outside the rules, and writes only in its write dir. Without Landlock the host
    /// refuses to prepare (fail closed), and the test checks that instead.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_confined_child_reads_and_writes_only_what_the_policy_names() {
        let base = tempfile::tempdir().unwrap();
        let allowed = base.path().join("allowed");
        let secret = base.path().join("secret");
        let work = base.path().join("work");
        for d in [&allowed, &secret, &work] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(allowed.join("a.txt"), "open").unwrap();
        std::fs::write(secret.join("s.txt"), "key").unwrap();
        let policy = Policy {
            read: {
                let mut r = system_read_paths();
                r.push(allowed.clone());
                r
            },
            write: vec![work.clone()],
            network: true,
            denied: Vec::new(),
        };
        let prepared = match Prepared::new(&policy) {
            Ok(p) => p,
            Err(why) => {
                assert!(matches!(Backend::probe(), Backend::None(_)), "{why}");
                return;
            }
        };
        let run = |script: &str| {
            let mut c = std::process::Command::new("/bin/sh");
            c.arg("-c").arg(script).current_dir(&work);
            prepared.confine(&mut c);
            c.output().unwrap()
        };
        let ok = run(&format!("cat {}", allowed.join("a.txt").display()));
        assert!(ok.status.success(), "{ok:?}");
        assert_eq!(String::from_utf8_lossy(&ok.stdout), "open");
        let denied = run(&format!("cat {}", secret.join("s.txt").display()));
        assert!(!denied.status.success(), "the secret was read: {denied:?}");
        let wrote = run("echo x > made.txt");
        assert!(wrote.status.success(), "{wrote:?}");
        assert!(work.join("made.txt").exists());
        let outside = run(&format!("echo x > {}", secret.join("new.txt").display()));
        assert!(!outside.status.success(), "{outside:?}");
        assert!(!secret.join("new.txt").exists());
        assert!(
            prepared.label.starts_with("landlock "),
            "{}",
            prepared.label
        );
    }
}
