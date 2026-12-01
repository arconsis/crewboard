//! Where the crewboard binary is installed: whether a package manager owns it, and a path to it
//! that stays valid across a package upgrade. Unix paths only; the functions compile everywhere.

use std::path::{Path, PathBuf};

/// The Homebrew keg part of a binary path: `<prefix>/Cellar/crewboard/<version>/bin/crewboard`.
const CELLAR: &str = "/Cellar/crewboard/";

/// The directory of the dpkg file lists (`<package>.list`, one installed path per line).
pub const DPKG_INFO: &str = "/var/lib/dpkg/info";

/// A package manager that owns an installed binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageManager {
    /// A Homebrew keg: `<prefix>/Cellar/crewboard/<version>/bin/crewboard`.
    Homebrew,
    /// A deb or rpm package installed the binary to `/usr/bin`.
    System,
}

/// The package manager that owns the binary at `exe` (a canonical unix path, links resolved),
/// or `None`. Homebrew: a path with `/Cellar/crewboard/` under any prefix. A system package: the
/// binary is directly in `/usr/bin` and `owned(exe)` says that a deb or rpm package installed
/// it (a copy by hand or `install.sh --prefix /usr` is not owned). `/usr/local/bin` and
/// `~/.local/bin` hold manual installs (a Homebrew link there resolves to the Cellar).
pub fn package_manager(exe: &str, owned: &dyn Fn(&str) -> bool) -> Option<PackageManager> {
    if exe.contains(CELLAR) {
        return Some(PackageManager::Homebrew);
    }
    let dir = exe.rsplit_once('/').map(|(d, _)| d)?;
    (dir == "/usr/bin" && owned(exe)).then_some(PackageManager::System)
}

/// Does a dpkg file list of a crewboard package (`crewboard.list`, `crewboard:<arch>.list` in
/// `info_dir`) name `exe` as a line? Any read error counts as no.
pub fn dpkg_lists(info_dir: &Path, exe: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(info_dir) else {
        return false;
    };
    entries.flatten().any(|e| {
        let name = e.file_name();
        let name = name.to_string_lossy();
        let is_list =
            name == "crewboard.list" || (name.starts_with("crewboard:") && name.ends_with(".list"));
        is_list && std::fs::read_to_string(e.path()).is_ok_and(|t| t.lines().any(|l| l == exe))
    })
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
/// `opt` link when `exe` resolves into a Cellar and that link resolves into a keg of crewboard
/// in the same prefix (any version: after `brew upgrade` the running keg is the old one until
/// `brew cleanup`), else `exe` as given.
pub fn stable_exe(exe: &Path) -> PathBuf {
    let Ok(real) = exe.canonicalize() else {
        return exe.to_path_buf();
    };
    let Some(opt) = homebrew_opt_path(&real.to_string_lossy()) else {
        return exe.to_path_buf();
    };
    let same_prefix = Path::new(&opt)
        .canonicalize()
        .is_ok_and(|p| homebrew_opt_path(&p.to_string_lossy()).as_deref() == Some(opt.as_str()));
    if same_prefix {
        PathBuf::from(opt)
    } else {
        exe.to_path_buf()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a test fails by panic")]
    use super::*;

    #[test]
    fn package_managed_paths_are_found_by_the_canonical_path() {
        use PackageManager::{Homebrew, System};
        let yes = |_: &str| true;
        let no = |_: &str| false;
        for p in [
            "/opt/homebrew/Cellar/crewboard/0.17.0/bin/crewboard",
            "/usr/local/Cellar/crewboard/0.17.0/bin/crewboard",
            "/home/linuxbrew/.linuxbrew/Cellar/crewboard/0.17.0/bin/crewboard",
            "/home/u/.linuxbrew/Cellar/crewboard/0.17.0_1/bin/crewboard",
        ] {
            // Homebrew needs no probe
            assert_eq!(package_manager(p, &no), Some(Homebrew), "{p}");
        }
        // /usr/bin only with proof that a package installed it
        assert_eq!(package_manager("/usr/bin/crewboard", &yes), Some(System));
        assert_eq!(package_manager("/usr/bin/crewboard", &no), None);
        for p in [
            "/usr/sbin/crewboard",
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
            assert_eq!(package_manager(p, &yes), None, "{p}");
        }
    }

    #[test]
    fn a_dpkg_list_of_crewboard_must_name_the_exact_path() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        assert!(!dpkg_lists(d, "/usr/bin/crewboard"));
        assert!(!dpkg_lists(&d.join("missing"), "/usr/bin/crewboard"));
        // another package that lists the path does not count
        std::fs::write(d.join("other.list"), "/usr/bin/crewboard\n").unwrap();
        assert!(!dpkg_lists(d, "/usr/bin/crewboard"));
        std::fs::write(d.join("crewboard.md5sums"), "/usr/bin/crewboard\n").unwrap();
        assert!(!dpkg_lists(d, "/usr/bin/crewboard"));
        // the list of crewboard: an exact line only
        std::fs::write(d.join("crewboard.list"), "/.\n/usr\n/usr/bin/crewboard-x\n").unwrap();
        assert!(!dpkg_lists(d, "/usr/bin/crewboard"));
        std::fs::write(
            d.join("crewboard.list"),
            "/.\n/usr/bin\n/usr/bin/crewboard\n",
        )
        .unwrap();
        assert!(dpkg_lists(d, "/usr/bin/crewboard"));
        // the multi-arch name (a `:` is not allowed in a Windows file name)
        #[cfg(unix)]
        {
            std::fs::remove_file(d.join("crewboard.list")).unwrap();
            std::fs::write(d.join("crewboard:arm64.list"), "/usr/bin/crewboard\n").unwrap();
            assert!(dpkg_lists(d, "/usr/bin/crewboard"));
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
    fn stable_exe_takes_the_opt_link_when_it_resolves_into_a_keg_of_the_same_prefix() {
        use std::os::unix::fs::symlink;
        let t = tempfile::tempdir().unwrap();
        let root = t.path().canonicalize().unwrap();
        let keg = |prefix: &Path, v: &str| {
            let bin = prefix.join(format!("Cellar/crewboard/{v}/bin"));
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join("crewboard"), v).unwrap();
            bin.join("crewboard")
        };
        let new = keg(&root, "1.1.0");
        let old = keg(&root, "1.0.0");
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
        // the old keg after `brew upgrade`, before `brew cleanup`: the opt link already points
        // to the new keg of the same prefix
        assert_eq!(stable_exe(&old), opt);
        // an opt link into another prefix, or to something that is no keg: as given
        let other = root.join("other");
        let foreign = keg(&other, "1.1.0");
        std::fs::create_dir_all(other.join("opt")).unwrap();
        symlink(
            root.join("Cellar/crewboard/1.1.0"),
            other.join("opt/crewboard"),
        )
        .unwrap();
        assert_eq!(stable_exe(&foreign), foreign);
        let third = root.join("third");
        let lone = keg(&third, "2.0.0");
        std::fs::create_dir_all(third.join("opt/crewboard/bin")).unwrap();
        std::fs::write(third.join("opt/crewboard/bin/crewboard"), "x").unwrap();
        assert_eq!(stable_exe(&lone), lone);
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
