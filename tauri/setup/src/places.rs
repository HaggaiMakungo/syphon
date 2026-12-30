//! What the registry and the disk say about the copies of Syphon on this computer.

use serde::Serialize;
use std::io;
use std::path::{Path, PathBuf};
use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use winreg::RegKey;

const ENTRY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Syphon";
/// The C# app's entry.
const OLDER: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Syphon.Desktop";
const HOSTS: [(&str, &str); 2] = [
    ("Chrome", r"Software\Google\Chrome\NativeMessagingHosts\com.syphon.downloads"),
    ("Edge", r"Software\Microsoft\Edge\NativeMessagingHosts\com.syphon.downloads"),
];
/// The C# app's own record, in its install folder.
pub const OLDER_MARK: &str = ".syphon-install.json";

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Copy {
    pub version: String,
    pub root: PathBuf,
    /// Installed for all users.
    pub machine: bool,
    /// The C# app, which has its own uninstaller.
    pub older: bool,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Broken {
    pub title: String,
    pub root: PathBuf,
    pub machine: bool,
    #[serde(skip)]
    key: &'static str,
}

/// The two halves of the registry, and the folders Syphon installs to by default.
pub struct Places {
    pub user: RegKey,
    pub machine: RegKey,
    pub local: PathBuf,
    pub programs: PathBuf,
}

fn manifest(root: &Path) -> PathBuf {
    root.join("host").join("com.syphon.downloads.json")
}

pub fn same(a: &Path, b: &Path) -> bool {
    let plain = |p: &Path| p.to_string_lossy().trim_end_matches('\\').to_lowercase();
    plain(a) == plain(b)
}

/// Syphon's program and its uninstaller are both there.
pub fn present(root: &Path) -> bool {
    root.join("syphon.exe").is_file() && root.join("uninstall.exe").is_file()
}

/// Some of a copy is there. One that lost files, to a cleaner for example, can still be repaired.
pub fn remains(root: &Path) -> bool {
    root.join("syphon.exe").is_file() || root.join("uninstall.exe").is_file()
}

fn older_version(root: &Path) -> Option<String> {
    let text = std::fs::read_to_string(root.join(OLDER_MARK)).ok()?;
    let record: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    (record["Product"] == "Syphon.Desktop").then(|| record["Version"].as_str().unwrap_or("Version unavailable").to_string())
}

impl Places {
    pub fn real() -> Self {
        let dir = |name: &str, or: &str| std::env::var_os(name).map_or_else(|| or.into(), PathBuf::from);
        Self {
            user: RegKey::predef(HKEY_CURRENT_USER),
            machine: RegKey::predef(HKEY_LOCAL_MACHINE),
            local: dir("LOCALAPPDATA", r"C:\"),
            programs: dir("ProgramFiles", r"C:\Program Files"),
        }
    }

    fn hives(&self) -> [(bool, &RegKey); 2] {
        [(false, &self.user), (true, &self.machine)]
    }

    pub fn default_root(&self, all: bool) -> PathBuf {
        if all { &self.programs } else { &self.local }.join("Syphon")
    }

    pub fn webview_cache(&self) -> PathBuf {
        self.local.join("app.syphon.desktop")
    }

    fn location(hive: &RegKey, key: &str) -> Option<(PathBuf, String)> {
        let entry = hive.open_subkey(key).ok()?;
        let place: String = entry.get_value("InstallLocation").ok()?;
        let root = PathBuf::from(place.trim_matches('"').trim_end_matches('\\'));
        root.is_absolute().then(|| (root, entry.get_value("DisplayVersion").unwrap_or_default()))
    }

    /// The copies that can be repaired, updated or removed; this edition's first.
    pub fn installed(&self) -> Vec<Copy> {
        let mut found: Vec<Copy> = Vec::new();
        let mut add = |copy: Copy| {
            if !found.iter().any(|c| same(&c.root, &copy.root)) {
                found.push(copy);
            }
        };
        for (machine, hive) in self.hives() {
            if let Some((root, version)) = Self::location(hive, ENTRY).filter(|(root, _)| remains(root)) {
                add(Copy { version, root, machine, older: false });
            }
        }
        let known = [self.programs.join("Syphon"), self.local.join("Programs").join("Syphon")];
        let listed = self.hives().into_iter().filter_map(|(_, hive)| Some(Self::location(hive, OLDER)?.0));
        for root in listed.chain(known) {
            if let Some(version) = older_version(&root) {
                let machine = root.starts_with(&self.programs);
                add(Copy { version, root, machine, older: true });
            }
        }
        found
    }

    /// Records left by a copy whose files are gone. A drive that is not plugged in is not a missing folder.
    pub fn broken(&self) -> Vec<Broken> {
        let mut found: Vec<Broken> = Vec::new();
        let gone = |root: &Path| root.ancestors().last().is_some_and(Path::exists)
            && !["syphon.exe", "uninstall.exe", "app", OLDER_MARK].iter().any(|name| root.join(name).exists());
        let mut roots = vec![self.default_root(false), self.default_root(true), self.local.join("Programs").join("Syphon")];
        for (machine, hive) in self.hives() {
            for key in [ENTRY, OLDER] {
                if let Some((root, version)) = Self::location(hive, key).filter(|(root, _)| gone(root)) {
                    let title = if version.is_empty() { "Broken Syphon entry in Windows Installed apps".into() } else { format!("Syphon {version}") };
                    roots.push(root.clone());
                    found.push(Broken { title, root, machine, key });
                }
            }
        }
        for (machine, hive) in self.hives() {
            for (browser, key) in HOSTS {
                let Some(points_to) = Self::host(hive, key) else { continue };
                if let Some(root) = roots.iter().find(|r| same(&manifest(r), &points_to) && gone(r) && !points_to.exists()) {
                    found.push(Broken { title: format!("Broken {browser} connection to the missing installation"), root: root.clone(), machine, key });
                }
            }
        }
        found
    }

    /// Removes the records found by `broken` in one half of the registry; returns how many.
    pub fn clean(&self, machine: bool) -> io::Result<usize> {
        let hive = if machine { &self.machine } else { &self.user };
        let mut removed = 0;
        for entry in self.broken().iter().filter(|b| b.machine == machine) {
            hive.delete_subkey(entry.key)?;
            removed += 1;
        }
        Ok(removed)
    }

    fn host(hive: &RegKey, key: &str) -> Option<PathBuf> {
        hive.open_subkey(key).ok()?.get_value::<String, _>("").ok().map(PathBuf::from)
    }

    pub fn connected(&self, root: &Path) -> bool {
        let file = manifest(root);
        HOSTS.iter().all(|(_, key)| self.hives().iter().find_map(|(_, hive)| Self::host(hive, key)).is_some_and(|p| same(&p, &file)))
    }

    /// Tells Chrome and Edge where the desktop connection is. Opera reads Chrome's entry.
    pub fn connect(&self, root: &Path, machine: bool) -> io::Result<()> {
        let file = manifest(root);
        if !file.is_file() {
            return Err(io::Error::other("The browser connection files are missing. Run Setup again and choose Repair installation."));
        }
        let hive = if machine { &self.machine } else { &self.user };
        for (_, key) in HOSTS {
            hive.create_subkey(key)?.0.set_value("", &file.as_os_str())?;
        }
        Ok(())
    }

    /// The user's own record wins over the one for all users, so an existing one has to follow.
    pub fn follow(&self, root: &Path) -> io::Result<()> {
        for (_, key) in HOSTS {
            if Self::host(&self.user, key).is_some() {
                self.user.create_subkey(key)?.0.set_value("", &manifest(root).as_os_str())?;
            }
        }
        Ok(())
    }
}
