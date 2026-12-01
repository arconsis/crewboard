//! Where the crewboard binary is installed: whether a package manager owns it, and a path to it
//! that stays valid across a package upgrade. Unix paths only; the functions compile everywhere.

use std::path::{Path, PathBuf};

/// The Homebrew keg part of a binary path: `<prefix>/Cellar/crewboard/<version>/bin/crewboard`.
const CELLAR: &str = "/Cellar/crewboard/";

/// A package manager that owns an installed binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageManager {
    /// A Homebrew keg: `<prefix>/Cellar/crewboard/<version>/bin/crewboard`.
    Homebrew,
    /// A system package (`.deb` or `.rpm`): `/usr/bin` or `/usr/sbin`.
    System,
}

/// The package manager that owns the binary at `exe` (a canonical unix path, links resolved),
/// or `None`. Homebrew: a path with `/Cellar/crewboard/` under any prefix. A system package: the
/// binary is directly in `/usr/bin` or `/usr/sbin`. `/usr/local/bin` and `~/.local/bin` hold
/// manual installs and are not package-managed (a Homebrew link there resolves to the Cellar).
pub fn package_manager(exe: &str) -> Option<PackageManager> {
    if exe.contains(CELLAR) {
        return Some(PackageManager::Homebrew);
    }
    let dir = exe.rsplit_once('/').map(|(d, _)| d)?;
    matches!(dir, "/usr/bin" | "/usr/sbin").then_some(PackageManager::System)
}

/// The stable Homebrew link for a binary in a Cellar:
/// `<prefix>/Cellar/crewboard/<version>/bin/crewboard` gives
/// `<prefix>/opt/crewboard/bin/crewboard`. `None` for any other path. The versioned keg goes
/// away with `brew upgrade` and `brew cleanup`; the `opt` link moves to the new keg.
pub fn homebrew_opt_path(exe: &str) -> Option<String> {
    let (prefix, rest) = exe.split_once(CELLAR)?;
    let (version, tail) = rest.split_once('/')?;
    (!version.is_empty() && tail == "bin/crewboard")
        .then(|| format!("{prefix}/opt/crewboard/bin/crewboard"))
}

/// The path of `exe` to record for later runs (in a shim or a scheduler job): the Homebrew
/// `opt` link when `exe` resolves into a Cellar and that link resolves to the same file, else
/// `exe` as given.
pub fn stable_exe(exe: &Path) -> PathBuf {
    let Ok(real) = exe.canonicalize() else {
        return exe.to_path_buf();
    };
    match homebrew_opt_path(&real.to_string_lossy()) {
        Some(opt) if Path::new(&opt).canonicalize().is_ok_and(|p| p == real) => PathBuf::from(opt),
        _ => exe.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a test fails by panic")]
    use super::*;

    #[test]
    fn package_managed_paths_are_found_by_the_canonical_path() {
        use PackageManager::{Homebrew, System};
        for p in [
            "/opt/homebrew/Cellar/crewboard/0.17.0/bin/crewboard",
            "/usr/local/Cellar/crewboard/0.17.0/bin/crewboard",
            "/home/linuxbrew/.linuxbrew/Cellar/crewboard/0.17.0/bin/crewboard",
            "/home/u/.linuxbrew/Cellar/crewboard/0.17.0_1/bin/crewboard",
        ] {
            assert_eq!(package_manager(p), Some(Homebrew), "{p}");
        }
        assert_eq!(package_manager("/usr/bin/crewboard"), Some(System));
        assert_eq!(package_manager("/usr/sbin/crewboard"), Some(System));
        for p in [
            "/usr/local/bin/crewboard",
            "/home/u/.local/bin/crewboard",
            "/Users/u/.cargo/bin/crewboard",
            "/opt/homebrew/bin/crewboard",
            "/usr/bin/sub/crewboard",
            "/usr/binx/crewboard",
            "/opt/Cellar/other/1.0/bin/crewboard",
            "/home/u/Cellar/crewboard",
            "crewboard",
            "",
        ] {
            assert_eq!(package_manager(p), None, "{p}");
        }
    }

    #[test]
    fn a_cellar_binary_maps_to_the_opt_link_of_its_prefix() {
        for (exe, opt) in [
            (
                "/opt/homebrew/Cellar/crewboard/0.17.0/bin/crewboard",
                "/opt/homebrew/opt/crewboard/bin/crewboard",
            ),
            (
                "/usr/local/Cellar/crewboard/0.17.0/bin/crewboard",
                "/usr/local/opt/crewboard/bin/crewboard",
            ),
            (
                "/home/linuxbrew/.linuxbrew/Cellar/crewboard/0.17.0_1/bin/crewboard",
                "/home/linuxbrew/.linuxbrew/opt/crewboard/bin/crewboard",
            ),
        ] {
            assert_eq!(homebrew_opt_path(exe).as_deref(), Some(opt), "{exe}");
        }
        for exe in [
            "/usr/bin/crewboard",
            "/usr/local/bin/crewboard",
            "/opt/homebrew/bin/crewboard",
            "/opt/homebrew/Cellar/crewboard//bin/crewboard",
            "/opt/homebrew/Cellar/crewboard/0.17.0/libexec/crewboard",
            "/opt/homebrew/Cellar/crewboard/0.17.0/bin/crewboard-old",
            "/opt/homebrew/Cellar/other/1.0/bin/crewboard",
            "",
        ] {
            assert_eq!(homebrew_opt_path(exe), None, "{exe}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn stable_exe_takes_the_opt_link_only_when_it_resolves_to_the_same_file() {
        use std::os::unix::fs::symlink;
        let t = tempfile::tempdir().unwrap();
        let root = t.path().canonicalize().unwrap();
        let keg = |v: &str| {
            let bin = root.join(format!("Cellar/crewboard/{v}/bin"));
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join("crewboard"), v).unwrap();
            bin.join("crewboard")
        };
        let new = keg("1.1.0");
        let old = keg("1.0.0");
        // no opt link yet: the path as given
        assert_eq!(stable_exe(&new), new);
        // `<prefix>/opt/crewboard` links to the keg of 1.1.0, as Homebrew makes it
        std::fs::create_dir_all(root.join("opt")).unwrap();
        symlink("../Cellar/crewboard/1.1.0", root.join("opt/crewboard")).unwrap();
        let opt = root.join("opt/crewboard/bin/crewboard");
        assert_eq!(stable_exe(&new), opt);
        // a link `<prefix>/bin/crewboard` to the keg resolves the same way
        std::fs::create_dir_all(root.join("bin")).unwrap();
        let link = root.join("bin/crewboard");
        symlink(&new, &link).unwrap();
        assert_eq!(stable_exe(&link), opt);
        // the opt link points to another keg: keep the path as given
        assert_eq!(stable_exe(&old), old);
        // not a Cellar path, or a path that does not exist: as given
        let plain = root.join("plain");
        std::fs::write(&plain, "x").unwrap();
        assert_eq!(stable_exe(&plain), plain);
        assert_eq!(
            stable_exe(Path::new("/nonexistent/x")),
            Path::new("/nonexistent/x")
        );
    }
}
