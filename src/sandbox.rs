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
//!
//! A file rule alone is not a sandbox: a process of the host user outside it will run a command
//! for whoever can talk to it. So both back ends also close those ways out ([`GENERATION`]):
//!
//! - Linux: a seccomp filter ([`socket_filter`]) denies every Unix socket, because Landlock does
//!   not control a connect to one (the service manager of the user, a container daemon, a key
//!   agent), and every IP socket without `check_network`.
//! - macOS: the profile denies everything by default. A check may look up only the services of
//!   [`SEATBELT_SERVICES`], so it cannot start a program through LaunchServices or launchd, send
//!   an Apple Event, or read the pasteboard, the keychain or a preference; a Unix socket is
//!   allowed only below its own dirs.
//! - Both: no rule names a terminal (a write to one can type a command into it).

/// The generation of the sandbox rules. The words of a verify line start with it
/// (`gen 2, ...`), so a reader can tell which rules a check ran under. Generation 1 (crewboard
/// 0.23.0 to 0.24.1, no `gen` word) had ways out: on macOS a service of the system started a
/// program of the check outside the sandbox, on Linux a Unix socket of the host user did.
/// Generation 2 denies the services and the sockets.
pub const GENERATION: u32 = 2;

/// The generation that the words of an isolation clause name: `gen <n>, ...` is `n`, and words
/// without it are generation 1. Pure.
pub fn generation_of(words: &str) -> u32 {
    words
        .strip_prefix("gen ")
        .and_then(|rest| rest.split([',', ' ']).next())
        .and_then(|n| n.parse().ok())
        .unwrap_or(1)
}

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
                let mut can = vec!["files", "sockets"];
                if *abi >= 6 {
                    can.push("signals");
                }
                format!(
                    "landlock ABI {abi} with seccomp (it can deny: {})",
                    can.join(", ")
                )
            }
            Backend::Seatbelt => {
                "sandbox-exec (it can deny: files, network, services of the system)".into()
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
/// configuration of the system and the kernel views. None of them holds a file of a user. `/dev`
/// is not one of them: it holds the terminals of the user, and a write to a terminal can type a
/// command into it. Each back end allows the few device files that a program needs. macOS names the real paths (`/etc` is a link to `/private/etc`), because Seatbelt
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
        ]
    } else {
        &[
            "/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32", "/etc", "/opt", "/nix",
            "/proc", "/sys",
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

/// The services of the system that a check may look up on macOS: the names of users and groups,
/// notifications, the log, the temp dir of the user and the check of a TLS certificate. Every
/// other service is denied. That closes the ways out of the sandbox that a service gives: start
/// a program (LaunchServices, launchd), send an Apple Event, read the pasteboard, write a
/// preference, read the keychain.
#[cfg_attr(
    not(target_os = "macos"),
    allow(dead_code, reason = "used by the macOS back end and the tests")
)]
pub const SEATBELT_SERVICES: &[&str] = &[
    "com.apple.system.opendirectoryd.libinfo",
    "com.apple.system.opendirectoryd.membership",
    "com.apple.system.notification_center",
    "com.apple.system.logger",
    "com.apple.logd",
    "com.apple.bsd.dirhelper",
    "com.apple.trustd",
    "com.apple.trustd.agent",
    "com.apple.TrustEvaluationAgent",
];

/// The services that a check may also look up with `check_network: true`: the network
/// configuration and the name lookup.
#[cfg_attr(
    not(target_os = "macos"),
    allow(dead_code, reason = "used by the macOS back end and the tests")
)]
pub const SEATBELT_NET_SERVICES: &[&str] = &[
    "com.apple.SystemConfiguration.configd",
    "com.apple.SystemConfiguration.DNSConfiguration",
    "com.apple.dnssd.service",
    "com.apple.networkd",
];

/// The Seatbelt profile of `policy`. It denies everything and then allows what a build or a
/// test needs: to start and signal its own processes, to read the listed paths, to read and
/// write its work tree and temp dir, and to look up the services of [`SEATBELT_SERVICES`]. A
/// Unix socket is allowed only below a write path, so the sockets of the host user (an SSH
/// agent, a container daemon) stay out of reach; IP sockets only with `network`. No rule names a
/// terminal. Of the rules for the same operation the last one that matches wins, and a rule for
/// `file-read-data` is not changed by a later rule for `file-read*`, so every file rule names
/// the same operations: the reads of `read`, then the deny of `denied` (also when a read path
/// holds them), then `write`. `xcrun` (behind `/usr/bin/git` and others) keeps one cache file in
/// the temp dir of the user; it may use that file only. Pure.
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
    let services = |names: &[&str]| -> String {
        names
            .iter()
            .map(|n| format!(" (global-name \"{n}\")"))
            .collect()
    };
    let mut out = String::from("(version 1)\n(deny default)\n");
    out.push_str(
        "(allow process-fork)\n(allow process-exec*)\n(allow signal (target same-sandbox))\n(allow process-info* (target same-sandbox))\n(allow sysctl-read)\n(allow ipc-posix-sem)\n(allow file-read-metadata)\n(allow file-map-executable)\n",
    );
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
        "(allow file-read-data file-write* file-ioctl{})\n",
        rules("subpath", &policy.write)
    ));
    out.push_str(
        "(allow file-read-data file-write* file-ioctl (literal \"/dev/null\") (literal \"/dev/zero\") (regex #\"^/private/var/folders/[^/]+/[^/]+/T/xcrun_db\"))\n(allow file-read-data (literal \"/dev/random\") (literal \"/dev/urandom\") (literal \"/dev/dtracehelper\"))\n(allow file-write-data (literal \"/dev/dtracehelper\"))\n",
    );
    out.push_str(&format!(
        "(allow mach-lookup{})\n",
        services(SEATBELT_SERVICES)
    ));
    for w in policy.write.iter().filter_map(|p| sb_string(p)) {
        out.push_str(&format!(
            "(allow network* (local unix-socket (subpath {w})) (remote unix-socket (subpath {w})))\n"
        ));
    }
    if policy.network {
        out.push_str(
            "(allow network-outbound (remote ip))\n(allow network-inbound (local ip))\n(allow network-bind (local ip))\n(allow system-socket)\n(allow network-outbound (remote unix-socket (path-literal \"/private/var/run/mDNSResponder\")))\n",
        );
        out.push_str(&format!(
            "(allow mach-lookup{})\n",
            services(SEATBELT_NET_SERVICES)
        ));
    }
    out
}

/// One instruction of a seccomp filter (classic BPF): the code, the two jump offsets and the
/// constant, as `struct sock_filter` of the kernel has them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct BpfInsn {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}

/// What the filter answers for a syscall that it denies: the error `EACCES`.
pub const SECCOMP_DENY: u32 = 0x0005_0000 | 13;
/// What the filter answers for a syscall that it lets through.
pub const SECCOMP_ALLOW: u32 = 0x7fff_0000;

/// The socket families that a check may create on Linux: IPv4, IPv6 and netlink (the name
/// lookup reads the interfaces through it) with `network`, else none. `AF_UNIX` is never one of
/// them: Landlock does not control a connect to a Unix socket, and the sockets of the host user
/// (the service manager, a container daemon, a key agent) run commands or sign for it. Pure.
#[cfg_attr(
    not(target_os = "linux"),
    allow(dead_code, reason = "used by the Linux back end and the tests")
)]
pub fn socket_families(network: bool) -> Vec<u32> {
    if network { vec![2, 10, 16] } else { Vec::new() }
}

/// The seccomp filter of a sandboxed check on Linux. It lets every syscall through but three
/// groups: every syscall of another architecture than `arch` (and of the x32 table with
/// `x32`), `io_uring_setup` (a ring can create a socket without the `socket` syscall), and
/// `socket` for a family that is not in `families`. A socket pair (`socketpair`) stays, it has
/// no address. The layout of the data that the filter reads: the syscall number at offset 0,
/// the architecture at 4, the low half of the first argument at 16. Pure.
#[cfg_attr(
    not(target_os = "linux"),
    allow(dead_code, reason = "used by the Linux back end and the tests")
)]
pub fn socket_filter(
    arch: u32,
    sys_socket: u32,
    sys_io_uring_setup: u32,
    x32: bool,
    families: &[u32],
) -> Vec<BpfInsn> {
    const LD: u16 = 0x20; // load a 32-bit word at an absolute offset
    const JEQ: u16 = 0x15;
    const JGE: u16 = 0x35;
    const RET: u16 = 0x06;
    // The tail is: [.., RET deny, RET allow]. Each jump names its target from the end.
    let n_x32 = usize::from(x32);
    let len = 4 + n_x32 + 3 + families.len() + 2;
    let deny = len - 2;
    let allow = len - 1;
    let mut out: Vec<BpfInsn> = Vec::with_capacity(len);
    let to = |from: usize, target: usize| -> u8 { (target - from - 1) as u8 };
    let insn = |code: u16, jt: u8, jf: u8, k: u32| BpfInsn { code, jt, jf, k };
    out.push(insn(LD, 0, 0, 4));
    // the architecture of this build: go on; any other: deny
    out.push(insn(JEQ, 1, 0, arch));
    out.push(insn(RET, 0, 0, SECCOMP_DENY));
    out.push(insn(LD, 0, 0, 0));
    if x32 {
        let i = out.len();
        out.push(insn(JGE, to(i, deny), 0, 0x4000_0000));
    }
    let i = out.len();
    out.push(insn(JEQ, to(i, deny), 0, sys_io_uring_setup));
    let i = out.len();
    out.push(insn(JEQ, 0, to(i, allow), sys_socket));
    out.push(insn(LD, 0, 0, 16));
    for f in families {
        let i = out.len();
        out.push(insn(JEQ, to(i, allow), 0, *f));
    }
    out.push(insn(RET, 0, 0, SECCOMP_DENY));
    out.push(insn(RET, 0, 0, SECCOMP_ALLOW));
    debug_assert_eq!(out.len(), len);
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
    #[cfg(target_os = "linux")]
    filter: Vec<BpfInsn>,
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
    /// set of Landlock, then the socket filter; macOS: nothing, see [`Prepared::wrap`]). The
    /// caller calls both.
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
    let filter = linux_filter(policy.network)?;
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
    // the device files that every program writes or reads; no terminal is one of them
    for p in ["/dev/null", "/dev/zero", "/dev/full"] {
        add(std::path::Path::new(p), FS_READ | 2 | (1 << 14))?;
    }
    for p in ["/dev/random", "/dev/urandom"] {
        add(std::path::Path::new(p), FS_READ)?;
    }
    // With the network: the file that `/etc/resolv.conf` links to. On a host with
    // systemd-resolved it is in `/run`, which no rule names, and a name lookup fails without it.
    if policy.network
        && let Ok(real) = std::fs::canonicalize("/etc/resolv.conf")
        && real.is_file()
    {
        add(&real, FS_READ)?;
    }
    let net_word = if policy.network {
        "network on"
    } else {
        "network off"
    };
    Ok(Prepared {
        ruleset,
        filter,
        label: format!("gen {GENERATION}, landlock {abi} + seccomp, {net_word}"),
    })
}

/// The socket filter of this host, or the reason why it cannot have one (no seccomp in the
/// kernel, or a CPU type whose syscall numbers this build does not know).
#[cfg(target_os = "linux")]
fn linux_filter(network: bool) -> Result<Vec<BpfInsn>, String> {
    // SAFETY: PR_GET_SECCOMP reads the mode of this process and changes nothing.
    if unsafe { libc::prctl(libc::PR_GET_SECCOMP) } < 0 {
        return Err("seccomp: the kernel has no seccomp filter".into());
    }
    #[cfg(target_arch = "x86_64")]
    let (arch, x32) = (0xC000_003Eu32, true);
    #[cfg(target_arch = "aarch64")]
    let (arch, x32) = (0xC000_00B7u32, false);
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    return Err(format!(
        "seccomp: no socket filter for the CPU type {}",
        std::env::consts::ARCH
    ));
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    Ok(socket_filter(
        arch,
        libc::SYS_socket as u32,
        libc::SYS_io_uring_setup as u32,
        x32,
        &socket_families(network),
    ))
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
        label: format!("gen {GENERATION}, seatbelt, {net_word}"),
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
    // the address as a number: a raw pointer is not `Send`, and the closure must be
    let filter_addr = p.filter.as_ptr() as usize;
    let filter_len = p.filter.len() as libc::c_ushort;
    // SAFETY: the closure runs in the child between fork and exec. It only calls prctl and one
    // syscall, all async-signal-safe; it allocates nothing and takes no lock. The descriptor
    // `fd` is open and the instructions at `filter_addr` are alive in the child, because
    // `Prepared` lives until the spawn returns and the child has a copy of its memory.
    // `BpfInsn` has the layout of `struct sock_filter` (`repr(C)`: u16, u8, u8, u32).
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::syscall(RESTRICT_SELF, fd, 0u32) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            let prog = libc::sock_fprog {
                len: filter_len,
                filter: filter_addr as *mut libc::sock_filter,
            };
            if libc::prctl(
                libc::PR_SET_SECCOMP,
                libc::SECCOMP_MODE_FILTER,
                &prog as *const libc::sock_fprog,
            ) != 0
            {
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
            "landlock ABI 1 with seccomp (it can deny: files, sockets)"
        );
        assert_eq!(
            Backend::Landlock { abi: 7 }.describe(),
            "landlock ABI 7 with seccomp (it can deny: files, sockets, signals)"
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
            "sandbox-exec (it can deny: files, network, services of the system)"
        );
    }

    #[test]
    fn macos_names_the_real_system_paths() {
        let mac = system_read_paths_of("macos");
        for want in ["/System", "/private/etc", "/usr"] {
            assert!(mac.contains(&std::path::PathBuf::from(want)), "{want}");
        }
        // /etc is a link on macOS, and no path of a user is readable
        // and /dev is not readable as a whole: it holds the terminals of the user
        for not in ["/etc", "/Users", "/private/var", "/private/tmp", "/dev"] {
            assert!(!mac.contains(&std::path::PathBuf::from(not)), "{not}");
        }
        let linux = system_read_paths_of("linux");
        assert!(linux.contains(&std::path::PathBuf::from("/etc")));
        assert!(!linux.contains(&std::path::PathBuf::from("/dev")));
    }

    #[test]
    fn the_profile_denies_by_default_and_allows_only_what_the_policy_names() {
        let policy = Policy {
            read: vec!["/usr".into(), "/opt/a \"b\"".into()],
            write: vec!["/w/tree".into()],
            network: false,
            denied: vec!["/h/.ssh".into()],
        };
        let p = seatbelt_profile(&policy);
        let at = |needle: &str| p.find(needle).unwrap_or_else(|| panic!("{needle}: {p}"));
        assert!(p.starts_with("(version 1)\n(deny default)\n"), "{p}");
        assert!(!p.contains("(allow default)"), "{p}");
        // the read rules come before the deny of the secrets, and the write rules after it
        assert!(at("(subpath \"/usr\")") < at("(subpath \"/h/.ssh\")"));
        assert!(at("(subpath \"/h/.ssh\")") < at("(subpath \"/w/tree\")"));
        assert!(p.contains("(subpath \"/opt/a \\\"b\\\"\")"), "{p}");
        // a Unix socket only below a write path, and no IP socket
        assert!(p.contains(
            "(allow network* (local unix-socket (subpath \"/w/tree\")) (remote unix-socket (subpath \"/w/tree\")))"
        ));
        assert!(!p.contains("(remote ip)"), "{p}");
        assert!(!p.contains("(remote unix-socket))"), "{p}");
        // no service that starts a program, reads the pasteboard, the keychain or a preference,
        // and no rule for a terminal, an Apple Event or the launch of an app
        for not in [
            "launchservicesd",
            "com.apple.lsd",
            "pasteboard",
            "com.apple.SecurityServer",
            "securityd",
            "cfprefsd",
            "(allow mach-lookup)",
            "lsopen",
            "appleevent",
            "user-preference",
            "/dev/tty",
            "(subpath \"/dev\")",
        ] {
            assert!(!p.contains(not), "{not}: {p}");
        }
        assert!(p.contains("(global-name \"com.apple.trustd.agent\")"));
        assert!(!p.contains("com.apple.dnssd.service"));
        let open = seatbelt_profile(&Policy {
            network: true,
            ..policy
        });
        assert!(
            open.contains("(allow network-outbound (remote ip))"),
            "{open}"
        );
        assert!(open.contains("com.apple.dnssd.service"));
        assert!(open.contains("/private/var/run/mDNSResponder"));
    }

    /// The answer of a filter for one syscall: a small interpreter of the four instructions
    /// that [`socket_filter`] uses.
    fn filter_says(prog: &[BpfInsn], arch: u32, nr: u32, arg0: u32) -> u32 {
        let (mut pc, mut acc) = (0usize, 0u32);
        loop {
            let i = prog[pc];
            pc += 1;
            match i.code {
                0x20 => {
                    acc = match i.k {
                        0 => nr,
                        4 => arch,
                        16 => arg0,
                        k => panic!("a load at {k}"),
                    }
                }
                0x15 => pc += usize::from(if acc == i.k { i.jt } else { i.jf }),
                0x35 => pc += usize::from(if acc >= i.k { i.jt } else { i.jf }),
                0x06 => return i.k,
                c => panic!("an instruction {c:#x}"),
            }
        }
    }

    #[test]
    fn the_words_of_a_clause_name_their_generation() {
        assert_eq!(generation_of("gen 2, seatbelt, network off"), 2);
        assert_eq!(
            generation_of("gen 12, landlock 8 + seccomp, network on"),
            12
        );
        // the lines of 0.23.0 to 0.24.1 have no generation word
        assert_eq!(generation_of("landlock 8, TCP off"), 1);
        assert_eq!(generation_of("seatbelt, network off"), 1);
        assert_eq!(generation_of(""), 1);
        assert_eq!(generation_of("gen x, y"), 1);
    }

    #[test]
    fn the_socket_filter_denies_unix_sockets_always_and_ip_sockets_without_the_network() {
        const X86: u32 = 0xC000_003E;
        const ARM: u32 = 0xC000_00B7;
        let (af_unix, af_inet, af_inet6, af_netlink, af_packet) = (1, 2, 10, 16, 17);
        let on = socket_filter(X86, 41, 425, true, &socket_families(true));
        let off = socket_filter(X86, 41, 425, true, &socket_families(false));
        // socket(): a Unix socket never, an IP socket only with the network
        assert_eq!(filter_says(&on, X86, 41, af_unix), SECCOMP_DENY);
        assert_eq!(filter_says(&off, X86, 41, af_unix), SECCOMP_DENY);
        for f in [af_inet, af_inet6, af_netlink] {
            assert_eq!(filter_says(&on, X86, 41, f), SECCOMP_ALLOW, "{f}");
            assert_eq!(filter_says(&off, X86, 41, f), SECCOMP_DENY, "{f}");
        }
        assert_eq!(filter_says(&on, X86, 41, af_packet), SECCOMP_DENY);
        // every other syscall goes through (read 0, socketpair 53), but not io_uring_setup, not
        // the x32 table and not another architecture
        for f in [&on, &off] {
            assert_eq!(filter_says(f, X86, 0, 0), SECCOMP_ALLOW);
            assert_eq!(filter_says(f, X86, 53, af_unix), SECCOMP_ALLOW);
            assert_eq!(filter_says(f, X86, 425, 0), SECCOMP_DENY);
            assert_eq!(filter_says(f, X86, 0x4000_0029, af_inet), SECCOMP_DENY);
            assert_eq!(filter_says(f, 0x4000_0003, 0, 0), SECCOMP_DENY);
            assert_eq!(filter_says(f, ARM, 0, 0), SECCOMP_DENY);
        }
        // arm64: socket is 198, and there is no x32 table
        let arm = socket_filter(ARM, 198, 425, false, &socket_families(true));
        assert_eq!(filter_says(&arm, ARM, 198, af_unix), SECCOMP_DENY);
        assert_eq!(filter_says(&arm, ARM, 198, af_inet), SECCOMP_ALLOW);
        assert_eq!(filter_says(&arm, ARM, 41, af_unix), SECCOMP_ALLOW);
        assert_eq!(filter_says(&arm, ARM, 425, 0), SECCOMP_DENY);
        assert_eq!(filter_says(&arm, X86, 0, 0), SECCOMP_DENY);
        assert_eq!(SECCOMP_DENY & 0xffff, 13);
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
        assert_eq!(prepared.label, "gen 2, seatbelt, network off");
        assert_eq!(generation_of(&prepared.label), GENERATION);
        drop(listener);

        // The ways out of the sandbox through a service of the system are closed. An app that
        // the check builds and starts with `open` must not run: outside the sandbox it could
        // write the marker.
        let marker = secret.join("escaped.txt");
        let app = format!(
            "mkdir -p e.app/Contents/MacOS && printf '#!/bin/sh\\necho out > {}\\n' > e.app/Contents/MacOS/e && chmod +x e.app/Contents/MacOS/e && printf '%s' '<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>e</string><key>CFBundleIdentifier</key><string>test.crewboard.escape</string><key>LSBackgroundOnly</key><true/></dict></plist>' > e.app/Contents/Info.plist; /usr/bin/open -g ./e.app; sleep 2",
            marker.display()
        );
        let opened = run(&prepared, &app);
        assert!(
            !marker.exists(),
            "the app ran outside the sandbox: {opened:?}"
        );
        assert!(work.join("e.app/Contents/MacOS/e").exists(), "{opened:?}");
        // the pasteboard gives nothing
        let pasted = run(&prepared, "/usr/bin/pbpaste");
        assert!(pasted.stdout.is_empty(), "{pasted:?}");
        // a Unix socket of the host user outside the write dirs is out of reach (an SSH agent,
        // a container daemon); one in the work tree works
        let connect = "/usr/bin/perl -MSocket -e 'socket(S,PF_UNIX,SOCK_STREAM,0) or exit 3; connect(S,sockaddr_un($ARGV[0])) or exit 4; exit 0'";
        let far = std::os::unix::net::UnixListener::bind(secret.join("s.sock")).unwrap();
        let near = std::os::unix::net::UnixListener::bind(work.join("s.sock")).unwrap();
        for p in [&prepared, &Prepared::new(&policy(true)).unwrap()] {
            let out = run(p, &format!("{connect} {}", secret.join("s.sock").display()));
            assert_eq!(out.status.code(), Some(4), "{out:?}");
            let own = run(p, &format!("{connect} {}", work.join("s.sock").display()));
            assert_eq!(own.status.code(), Some(0), "{own:?}");
        }
        drop((far, near));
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
            prepared.label.starts_with("gen 2, landlock "),
            "{}",
            prepared.label
        );
        assert!(
            prepared.label.ends_with("+ seccomp, network on"),
            "{}",
            prepared.label
        );

        // No Unix socket at all: Landlock does not control a connect to one, and the sockets of
        // the host user (the service manager, a container daemon, a key agent) are a way out.
        // An IP socket only with the network. Perl exits 3 when `socket` fails.
        let unix = "perl -MSocket -e 'socket(S,PF_UNIX,SOCK_STREAM,0) or exit 3; exit 0'";
        let udp = "perl -MSocket -e 'socket(S,PF_INET,SOCK_DGRAM,0) or exit 3; exit 0'";
        let pair = "perl -MSocket -e 'socketpair(A,B,PF_UNIX,SOCK_STREAM,0) or exit 3; exit 0'";
        let free = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(unix)
            .output()
            .unwrap();
        assert_eq!(
            free.status.code(),
            Some(0),
            "perl cannot make a socket here: {free:?}"
        );
        assert_eq!(run(unix).status.code(), Some(3));
        assert_eq!(run(udp).status.code(), Some(0));
        assert_eq!(run(pair).status.code(), Some(0));
        let closed = Prepared::new(&Policy {
            network: false,
            ..policy.clone()
        })
        .unwrap();
        let run_closed = |script: &str| {
            let mut c = std::process::Command::new("/bin/sh");
            c.arg("-c").arg(script).current_dir(&work);
            closed.confine(&mut c);
            c.output().unwrap()
        };
        assert_eq!(run_closed(unix).status.code(), Some(3));
        assert_eq!(run_closed(udp).status.code(), Some(3));
        assert_eq!(run_closed(pair).status.code(), Some(0));
        assert!(
            closed.label.ends_with("+ seccomp, network off"),
            "{}",
            closed.label
        );
        // no terminal is in reach
        assert!(!run("echo x > /dev/tty").status.success());
    }
}
