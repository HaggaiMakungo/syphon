//! The stock installer carried at the end of the setup program, and the list of files it should leave behind.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// What follows the program's own sections: this, the two lengths, the list, the installer.
pub const MAGIC: &[u8; 16] = b"SYPHON-PAYLOAD-1";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Item {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Manifest {
    pub version: String,
    /// Of the installer itself.
    pub sha256: String,
    pub files: Vec<Item>,
}

impl Manifest {
    pub fn size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    /// The names directly inside the install folder that belong to Syphon.
    pub fn tops(&self) -> Vec<String> {
        let mut tops = vec!["uninstall.exe".to_string()];
        for file in &self.files {
            let top = file.path.split('/').next().unwrap_or_default().to_string();
            if !tops.iter().any(|t| t.eq_ignore_ascii_case(&top)) {
                tops.push(top);
            }
        }
        tops
    }

    fn check(&self) -> io::Result<()> {
        let safe = |p: &str| !p.is_empty() && !p.contains(['\\', ':']) && p.split('/').all(|s| !matches!(s, "" | "." | ".."));
        if self.files.is_empty() || !self.files.iter().all(|f| safe(&f.path)) {
            return Err(damaged());
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct Payload {
    pub manifest: Manifest,
    program: PathBuf,
    at: u64,
    len: u64,
}

fn damaged() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "A package file failed integrity verification. Download a fresh installer.")
}

/// Where the program's own sections end. A signature added later goes after the payload, so the end of the file is no guide.
fn sections_end(file: &mut File) -> io::Result<u64> {
    let mut at = |offset: u64, len: usize| -> io::Result<Vec<u8>> {
        let mut bytes = vec![0; len];
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(&mut bytes)?;
        Ok(bytes)
    };
    let word = |b: &[u8], i: usize| u16::from_le_bytes([b[i], b[i + 1]]) as u64;
    let long = |b: &[u8], i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as u64;
    let header = long(&at(0x3c, 4)?, 0);
    let coff = at(header, 24)?;
    if &coff[..4] != b"PE\0\0" {
        return Err(damaged());
    }
    let (sections, optional) = (word(&coff, 6), word(&coff, 20));
    let table = at(header + 24 + optional, sections as usize * 40)?;
    Ok(table.chunks(40).map(|s| long(s, 16) + long(s, 20)).max().unwrap_or(0))
}

impl Payload {
    /// None for the copy kept in the install folder, which only removes Syphon.
    pub fn open(program: &Path) -> io::Result<Option<Self>> {
        let mut file = File::open(program)?;
        let start = sections_end(&mut file)?;
        file.seek(SeekFrom::Start(start))?;
        let mut head = [0; 32];
        if file.read_exact(&mut head).is_err() || &head[..16] != MAGIC {
            return Ok(None);
        }
        let number = |i: usize| u64::from_le_bytes(head[i..i + 8].try_into().unwrap());
        let (listed, len) = (number(16), number(24));
        if listed > 2_000_000 {
            return Err(damaged());
        }
        let mut list = vec![0; listed as usize];
        file.read_exact(&mut list).map_err(|_| damaged())?;
        let manifest: Manifest = serde_json::from_slice(&list).map_err(|_| damaged())?;
        manifest.check()?;
        Ok(Some(Self { manifest, program: program.into(), at: start + 32 + listed, len }))
    }

    /// Writes the installer out and checks it. The returned handle keeps anyone from changing it until it has run.
    pub fn extract(&self, to: &Path) -> io::Result<File> {
        let mut from = File::open(&self.program)?;
        from.seek(SeekFrom::Start(self.at))?;
        let mut out = OpenOptions::new().write(true).create_new(true).open(to)?;
        if io::copy(&mut from.take(self.len), &mut out)? != self.len {
            return Err(damaged());
        }
        out.flush()?;
        drop(out);
        // Read only for everyone else, and checked after that took effect.
        let held = OpenOptions::new().read(true).share_mode(1).open(to)?;
        if hash(&held)? != self.manifest.sha256.to_lowercase() {
            return Err(damaged());
        }
        Ok(held)
    }
}

fn hash(mut file: &File) -> io::Result<String> {
    let (mut sum, mut buffer) = (Sha256::new(), vec![0; 1 << 17]);
    loop {
        match file.read(&mut buffer)? {
            0 => return Ok(hex::encode(sum.finalize())),
            n => sum.update(&buffer[..n]),
        }
    }
}

/// The first listed file that is missing or not what it should be.
pub fn wrong_file(root: &Path, manifest: &Manifest) -> Option<String> {
    manifest.files.iter().find(|f| {
        let path = root.join(&f.path);
        let same = || Some(std::fs::metadata(&path).ok()?.len() == f.size && hash(&File::open(&path).ok()?).ok()? == f.sha256.to_lowercase());
        same() != Some(true)
    }).map(|f| f.path.clone())
}

/// Puts a payload after a program, as the build script does.
pub fn attach(program: &Path, manifest: &Manifest, installer: &[u8], to: &Path) -> io::Result<()> {
    let list = serde_json::to_vec(manifest)?;
    let mut bytes = std::fs::read(program)?;
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&(list.len() as u64).to_le_bytes());
    bytes.extend_from_slice(&(installer.len() as u64).to_le_bytes());
    bytes.extend_from_slice(&list);
    bytes.extend_from_slice(installer);
    std::fs::write(to, bytes)
}
