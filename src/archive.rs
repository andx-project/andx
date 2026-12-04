//! Safe archive extraction.
//!
//! Implements the guarantees from `docs/security.md` §4: no path traversal, no
//! symlinks escaping the destination, a total-size cap, and executable-bit
//! restoration (zips written on Windows lose it).

use std::fs::File;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use zip::ZipArchive;

use crate::error::{Error, Result};
use crate::process::make_executable;

/// Default decompression budget (2× the largest expected artifact).
pub const DEFAULT_SIZE_CAP: u64 = 8 * 1024 * 1024 * 1024;

/// Extracts `archive` into `dest`, which must not already exist.
///
/// Extraction happens in a caller-provided staging directory so the result can
/// be validated and then renamed into place atomically.
pub fn extract_zip(archive: &Path, dest: &Path, size_cap: u64) -> Result<()> {
    let file = File::open(archive).map_err(|err| Error::io(archive, err))?;
    let mut zip = ZipArchive::new(file).map_err(|err| {
        Error::network(format!("{} is not a valid zip archive", archive.display()))
            .why(err.to_string())
            .hint("the download may be corrupted; delete it and retry")
            .caused_by(err)
    })?;

    std::fs::create_dir_all(dest).map_err(|err| Error::io(dest, err))?;

    let mut total: u64 = 0;

    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).map_err(|err| {
            Error::network("failed to read a zip entry")
                .why(err.to_string())
                .caused_by(err)
        })?;

        let raw_name = entry.name().to_string();
        let out_path = safe_join(dest, &raw_name)?;

        // Reject symlinks: they can escape the destination after extraction.
        let is_symlink = entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000);
        if is_symlink {
            return Err(Error::network(format!(
                "refusing to extract symlink `{raw_name}` from {}",
                archive.display()
            ))
            .why("archives must not contain symlinks")
            .hint("report this to the download source; andx will not install it"));
        }

        if entry.is_dir() {
            std::fs::create_dir_all(&out_path).map_err(|err| Error::io(&out_path, err))?;
            continue;
        }

        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| Error::io(parent, err))?;
        }

        total = total.saturating_add(entry.size());
        if total > size_cap {
            return Err(Error::network(format!(
                "{} extracts to more than {} bytes",
                archive.display(),
                size_cap
            ))
            .why("refusing to continue, this looks like a zip bomb")
            .caused_by(std::io::Error::other("size cap exceeded")));
        }

        let mut out = File::create(&out_path).map_err(|err| Error::io(&out_path, err))?;
        std::io::copy(&mut entry, &mut out).map_err(|err| Error::io(&out_path, err))?;
        out.flush().map_err(|err| Error::io(&out_path, err))?;

        // Restore the executable bit for anything that looks runnable.
        if is_executable_entry(&raw_name) {
            make_executable(&out_path)?;
        }
    }

    Ok(())
}

/// Extracts a `.tar.gz` archive into `dest` with the same safety guarantees.
pub fn extract_tar_gz(archive: &Path, dest: &Path, size_cap: u64) -> Result<()> {
    let file = File::open(archive).map_err(|err| Error::io(archive, err))?;
    let decoder = flate2::read::GzDecoder::new(file);
    let mut tar = tar::Archive::new(decoder);

    std::fs::create_dir_all(dest).map_err(|err| Error::io(dest, err))?;

    let mut total: u64 = 0;
    let mut links: Vec<PendingLink> = Vec::new();

    let entries = tar.entries().map_err(|err| {
        Error::network(format!(
            "{} is not a valid tar.gz archive",
            archive.display()
        ))
        .why(err.to_string())
        .hint("the download may be corrupted; delete it and retry")
        .caused_by(err)
    })?;

    for entry in entries {
        let mut entry = entry.map_err(|err| {
            Error::network(format!("failed to read {} entries", archive.display()))
                .why(err.to_string())
                .caused_by(err)
        })?;

        let path = entry.path().map_err(|err| {
            Error::network("archive contains an invalid path")
                .why(err.to_string())
                .caused_by(err)
        })?;
        let name = path.to_string_lossy().to_string();

        let kind = entry.header().entry_type();

        // Links are collected and created after every regular entry, so an
        // archive cannot use one to write through a directory it controls.
        // Official JDK tarballs contain them (`legal/<module>/ADDITIONAL_LICENSE_INFO`
        // points at `../../LICENSE`), so refusing every link rejected a genuine
        // Adoptium JDK; only links that *escape* are refused now
        // (`docs/security.md` §4).
        if kind.is_symlink() || kind.is_hard_link() {
            let target = entry
                .link_name()
                .map_err(|err| {
                    Error::network("archive contains an invalid link name")
                        .why(err.to_string())
                        .caused_by(err)
                })?
                .ok_or_else(|| {
                    Error::network(format!(
                        "archive contains a link without a target: `{name}`"
                    ))
                })?
                .to_path_buf();

            let out_path = safe_join(dest, &name)?;

            let link = if kind.is_symlink() {
                // Stored as written by the archive; the resolved path is only
                // used to prove it stays inside `dest`.
                resolve_within(dest, &out_path, &target)?;
                PendingLink::Symlink {
                    path: out_path,
                    target,
                }
            } else {
                // A hard link names another entry relative to the archive root.
                PendingLink::Hardlink {
                    target: safe_join(dest, &target.to_string_lossy())?,
                    path: out_path,
                }
            };

            links.push(link);
            continue;
        }

        let out_path = safe_join(dest, &name)?;

        if kind.is_dir() {
            std::fs::create_dir_all(&out_path).map_err(|err| Error::io(&out_path, err))?;
            continue;
        }

        total = total.saturating_add(entry.header().size().unwrap_or(0));
        if total > size_cap {
            return Err(Error::network(format!(
                "{} extracts to more than {} bytes",
                archive.display(),
                size_cap
            ))
            .why("refusing to continue, this looks like a zip bomb")
            .caused_by(std::io::Error::other("size cap exceeded")));
        }

        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| Error::io(parent, err))?;
        }

        entry
            .unpack(&out_path)
            .map_err(|err| Error::io(&out_path, err))?;
    }

    for link in links {
        match link {
            PendingLink::Symlink { path, target } => {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|err| Error::io(parent, err))?;
                }
                create_symlink(&target, &path).map_err(|err| {
                    Error::network(format!(
                        "could not create the link `{}` from {}",
                        path.display(),
                        archive.display()
                    ))
                    .why(err.to_string())
                    .caused_by(err)
                })?;
            }
            PendingLink::Hardlink { path, target } => {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|err| Error::io(parent, err))?;
                }
                std::fs::hard_link(&target, &path).map_err(|err| {
                    Error::network(format!(
                        "could not link `{}` to `{}` from {}",
                        path.display(),
                        target.display(),
                        archive.display()
                    ))
                    .why(err.to_string())
                    .caused_by(err)
                })?;
            }
        }
    }

    Ok(())
}

/// A link held back until every regular entry has been extracted.
enum PendingLink {
    Symlink { path: PathBuf, target: PathBuf },
    Hardlink { path: PathBuf, target: PathBuf },
}

/// Resolves a symlink target and rejects one that leaves `dest`.
///
/// `..` is allowed as long as it does not escape: JDK layouts use
/// `legal/<module>/ADDITIONAL_LICENSE_INFO -> ../../LICENSE`. Symlinks are
/// created after all regular files, so no later entry can be written through
/// one, which is what made the textual check sufficient.
fn resolve_within(dest: &Path, link: &Path, target: &Path) -> Result<PathBuf> {
    let mut resolved = link.parent().unwrap_or(dest).to_path_buf();

    for component in target.components() {
        match component {
            Component::RootDir | Component::Prefix(_) => {
                return Err(link_escape(link, target, "it is an absolute path"));
            }
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
                if !resolved.starts_with(dest) {
                    return Err(link_escape(link, target, "`..` leaves the destination"));
                }
            }
            Component::Normal(part) => resolved.push(part),
        }
    }

    Ok(resolved)
}

fn link_escape(link: &Path, target: &Path, why: &str) -> Error {
    Error::network(format!(
        "refusing to extract link `{}` -> `{}`",
        link.display(),
        target.display()
    ))
    .why(format!("the link target is not inside the archive: {why}"))
    .hint("archives must not escape the extraction directory")
}

#[cfg(unix)]
fn create_symlink(target: &Path, path: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, path)
}

#[cfg(not(unix))]
fn create_symlink(_target: &Path, _path: &Path) -> std::io::Result<()> {
    Err(std::io::Error::other(
        "symbolic links are not supported on this platform",
    ))
}

/// Extracts `archive` based on its file name (`.zip` or `.tar.gz`/`.tgz`).
/// Archive kinds andx understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Zip,
    TarGz,
}

/// Extracts `archive` into `dest`, deciding the format by its **contents**.
///
/// Never by the file name: verified downloads live in the cache under a hash
/// with no extension (`cache/dlcache/fa348fb24ac7b275`), so name-based dispatch
/// rejected every JDK install that had to download one
/// (`unsupported archive format: fa348fb24ac7b275`).
pub fn extract_auto(archive: &Path, dest: &Path, size_cap: u64) -> Result<()> {
    match sniff(archive)? {
        Format::Zip => extract_zip(archive, dest, size_cap),
        Format::TarGz => extract_tar_gz(archive, dest, size_cap),
    }
}

/// Reads the leading magic bytes and names the format.
fn sniff(archive: &Path) -> Result<Format> {
    use std::io::Read;

    let mut file = File::open(archive).map_err(|err| Error::io(archive, err))?;
    let mut head = [0_u8; 4];
    let mut filled = 0;
    while filled < head.len() {
        let read = file
            .read(&mut head[filled..])
            .map_err(|err| Error::io(archive, err))?;
        if read == 0 {
            break;
        }
        filled += read;
    }
    let head = &head[..filled];

    // Empty (PK\x05\x06) and spanned (PK\x07\x08) zip archives start differently.
    if head.starts_with(b"PK\x03\x04")
        || head.starts_with(b"PK\x05\x06")
        || head.starts_with(b"PK\x07\x08")
    {
        return Ok(Format::Zip);
    }
    if head.starts_with(&[0x1f, 0x8b]) {
        return Ok(Format::TarGz);
    }

    Err(Error::internal(format!(
        "{} is not a zip or tar.gz archive",
        archive.display()
    ))
    .why(format!("its first bytes are {}", hex(head)))
    .hint("the download may be corrupt or from an unexpected source; delete it and retry"))
}

/// Lowercase hex of a byte slice, for "show me what you actually got".
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    if out.is_empty() {
        "none".to_string()
    } else {
        out
    }
}

/// Joins an archive entry name to `dest`, rejecting traversal and absolutes.
fn safe_join(dest: &Path, name: &str) -> Result<PathBuf> {
    let candidate = Path::new(name);

    if candidate.is_absolute() {
        return Err(traversal_error(name, "absolute path"));
    }

    let mut out = dest.to_path_buf();
    for component in candidate.components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir => return Err(traversal_error(name, "`..` component")),
            Component::RootDir | Component::Prefix(_) => {
                return Err(traversal_error(name, "root prefix"));
            }
        }
    }

    if !out.starts_with(dest) {
        return Err(traversal_error(name, "escapes the destination"));
    }

    Ok(out)
}

fn traversal_error(name: &str, reason: &str) -> Error {
    Error::network(format!("refusing to extract unsafe path `{name}`"))
        .why(format!("the entry contains {reason}"))
        .hint("report this to the download source; andx will not install it")
}

/// True for entries that should keep an executable bit.
fn is_executable_entry(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    const EXECUTABLE_SUFFIXES: &[&str] = &[".sh", ".exe", ".bat", ".cmd", ".dll", ".so", ".dylib"];
    if EXECUTABLE_SUFFIXES.iter().any(|s| lower.ends_with(s)) {
        return true;
    }
    // Tools live in bin/ directories (bin/java, bin/gradle, bin/sdkmanager).
    let in_bin = lower.contains("/bin/");
    let has_extension = Path::new(&lower)
        .extension()
        .is_some_and(|ext| ext != "txt" && ext != "md" && ext != "json" && ext != "xml");
    in_bin && !has_extension
}

/// Creates a zip archive from `(name, contents)` pairs. Test helper.
#[cfg(test)]
pub fn write_test_zip(path: &Path, entries: &[(&str, &[u8])]) -> Result<()> {
    let file = File::create(path).map_err(|err| Error::io(path, err))?;
    let mut writer = zip::ZipWriter::new(file);
    let options: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);

    for (name, contents) in entries {
        writer
            .start_file(*name, options)
            .map_err(|err| Error::internal("failed to write test zip").caused_by(err))?;
        writer
            .write_all(contents)
            .map_err(|err| Error::internal("failed to write test zip").caused_by(err))?;
    }

    writer
        .finish()
        .map_err(|err| Error::internal("failed to finish test zip").caused_by(err))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_regular_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let archive = dir.path().join("a.zip");
        write_test_zip(
            &archive,
            &[("pkg/bin/tool", b"#!/bin/sh\n"), ("pkg/readme.txt", b"hi")],
        )
        .expect("zip");

        let out = dir.path().join("out");
        extract_zip(&archive, &out, DEFAULT_SIZE_CAP).expect("extract");

        assert_eq!(
            std::fs::read(out.join("pkg/readme.txt")).expect("read"),
            b"hi"
        );
        assert!(out.join("pkg/bin/tool").is_file());
    }

    #[test]
    fn rejects_parent_directory_escape() {
        let dir = tempfile::tempdir().expect("tempdir");
        let archive = dir.path().join("evil.zip");
        write_test_zip(&archive, &[("../escaped.txt", b"bad")]).expect("zip");

        let out = dir.path().join("out");
        let err = extract_zip(&archive, &out, DEFAULT_SIZE_CAP).unwrap_err();
        assert!(err.summary().contains("unsafe path"));
        assert!(!dir.path().join("escaped.txt").exists());
    }

    #[test]
    fn rejects_nested_escape() {
        let dir = tempfile::tempdir().expect("tempdir");
        let archive = dir.path().join("evil2.zip");
        write_test_zip(&archive, &[("a/../../escaped.txt", b"bad")]).expect("zip");

        let err = extract_zip(&archive, &dir.path().join("out"), DEFAULT_SIZE_CAP).unwrap_err();
        assert!(err.summary().contains("unsafe path"));
    }

    #[test]
    fn rejects_absolute_paths() {
        let dir = tempfile::tempdir().expect("tempdir");
        let archive = dir.path().join("abs.zip");
        write_test_zip(&archive, &[("/tmp/absolute-evil.txt", b"bad")]).expect("zip");

        let err = extract_zip(&archive, &dir.path().join("out"), DEFAULT_SIZE_CAP).unwrap_err();
        assert!(err.summary().contains("unsafe path"));
    }

    #[test]
    fn enforces_the_size_cap() {
        let dir = tempfile::tempdir().expect("tempdir");
        let archive = dir.path().join("big.zip");
        let payload = vec![b'x'; 4096];
        write_test_zip(&archive, &[("big.bin", &payload)]).expect("zip");

        let err = extract_zip(&archive, &dir.path().join("out"), 1024).unwrap_err();
        assert!(err.summary().contains("extracts to more than"));
    }

    #[test]
    fn corrupt_archive_is_a_network_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let archive = dir.path().join("corrupt.zip");
        std::fs::write(&archive, b"not a zip").expect("write");

        let err = extract_zip(&archive, &dir.path().join("out"), DEFAULT_SIZE_CAP).unwrap_err();
        assert_eq!(err.kind(), crate::error::ErrorKind::Network);
        assert!(err.summary().contains("not a valid zip"));
    }

    fn write_test_tar_gz(path: &Path, entries: &[(&str, &[u8])]) -> Result<()> {
        let file = File::create(path).map_err(|err| Error::io(path, err))?;
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut builder = tar::Builder::new(encoder);

        for (name, contents) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(contents.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, *name, *contents)
                .map_err(|err| Error::internal("failed to build test tar").caused_by(err))?;
        }

        let encoder = builder
            .into_inner()
            .map_err(|err| Error::internal("failed to finish test tar").caused_by(err))?;
        encoder
            .finish()
            .map_err(|err| Error::internal("failed to finish test gzip").caused_by(err))?;
        Ok(())
    }

    #[test]
    fn extracts_tar_gz_archives() {
        let dir = tempfile::tempdir().expect("tempdir");
        let archive = dir.path().join("a.tar.gz");
        write_test_tar_gz(
            &archive,
            &[
                ("jdk-21/bin/java", b"#!/bin/sh\n"),
                ("jdk-21/readme.txt", b"hi"),
            ],
        )
        .expect("tar");

        let out = dir.path().join("out");
        extract_tar_gz(&archive, &out, DEFAULT_SIZE_CAP).expect("extract");

        assert_eq!(
            std::fs::read(out.join("jdk-21/readme.txt")).expect("read"),
            b"hi"
        );
        assert!(out.join("jdk-21/bin/java").is_file());
    }

    #[test]
    fn tar_gz_rejects_symlink_entries() {
        // The tar crate refuses to *build* `..` entries, so exercise the other
        // dangerous shape it can build: a symlink pointing outside the target.
        let dir = tempfile::tempdir().expect("tempdir");
        let archive = dir.path().join("evil.tar.gz");

        let file = File::create(&archive).expect("create");
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut builder = tar::Builder::new(encoder);

        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        header.set_link_name("/etc/passwd").expect("link name");
        header.set_path("escape").expect("path");
        header.set_cksum();
        builder.append(&header, std::io::empty()).expect("append");

        let encoder = builder.into_inner().expect("inner");
        encoder.finish().expect("finish");

        let err = extract_tar_gz(&archive, &dir.path().join("out"), DEFAULT_SIZE_CAP).unwrap_err();
        assert!(
            err.summary().contains("refusing to extract link"),
            "got: {err}"
        );
    }

    #[test]
    fn extract_auto_dispatches_on_content_not_name() {
        let dir = tempfile::tempdir().expect("tempdir");

        let zip_path = dir.path().join("a.zip");
        write_test_zip(&zip_path, &[("x.txt", b"1")]).expect("zip");
        extract_auto(&zip_path, &dir.path().join("z"), DEFAULT_SIZE_CAP).expect("zip ok");

        let tar_path = dir.path().join("a.tar.gz");
        write_test_tar_gz(&tar_path, &[("y.txt", b"2")]).expect("tar");
        extract_auto(&tar_path, &dir.path().join("t"), DEFAULT_SIZE_CAP).expect("tar ok");

        let unknown = dir.path().join("a.rar");
        std::fs::write(&unknown, b"x").expect("write");
        let err = extract_auto(&unknown, &dir.path().join("r"), DEFAULT_SIZE_CAP).unwrap_err();
        assert!(err.summary().contains("not a zip or tar.gz"), "{err}");
        assert!(err.why_text().unwrap_or_default().contains("78"), "{err:?}");
    }

    #[test]
    fn an_extensionless_cache_name_still_extracts() {
        // Regression: downloads are cached as `cache/dlcache/<hash>`, so every
        // JDK install that actually had to download one failed here with
        // `unsupported archive format: fa348fb24ac7b275`.
        let dir = tempfile::tempdir().expect("tempdir");

        let cached = dir.path().join("fa348fb24ac7b275");
        write_test_tar_gz(&cached, &[("jdk-21/bin/java", b"#!/bin/sh\n")]).expect("tar");
        let out = dir.path().join("jdk");
        extract_auto(&cached, &out, DEFAULT_SIZE_CAP).expect("extensionless tar.gz");

        assert!(out.join("jdk-21/bin/java").is_file(), "extracted tree");

        let cached_zip = dir.path().join("0123456789abcdef");
        write_test_zip(&cached_zip, &[("gradle", b"#!/bin/sh\n")]).expect("zip");
        extract_auto(&cached_zip, &dir.path().join("gradle"), DEFAULT_SIZE_CAP)
            .expect("extensionless zip");
    }

    #[test]
    fn executable_entries_are_recognised() {
        assert!(is_executable_entry("gradle-9.9.3/bin/gradle"));
        assert!(is_executable_entry("jdk-21/bin/java"));
        assert!(is_executable_entry("tools/foo.exe"));
        assert!(!is_executable_entry("jdk-21/lib/modules"));
        assert!(!is_executable_entry("pkg/readme.txt"));
    }

    /// Builds a tar.gz with regular files and link entries.
    fn write_tar_with_links(
        path: &Path,
        files: &[(&str, &[u8])],
        links: &[(&str, &str, bool)],
    ) -> std::io::Result<()> {
        let encoder =
            flate2::write::GzEncoder::new(File::create(path)?, flate2::Compression::default());
        let mut builder = tar::Builder::new(encoder);

        for (name, contents) in files {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Regular);
            header.set_size(contents.len() as u64);
            header.set_mode(0o644);
            header.set_path(name)?;
            header.set_cksum();
            builder.append(&header, *contents)?;
        }

        for (name, target, hard) in links {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(if *hard {
                tar::EntryType::Link
            } else {
                tar::EntryType::Symlink
            });
            header.set_size(0);
            header.set_mode(0o777);
            header.set_link_name(target)?;
            header.set_path(name)?;
            header.set_cksum();
            builder.append(&header, std::io::empty())?;
        }

        builder.into_inner()?.finish()?;
        Ok(())
    }

    #[test]
    fn tar_gz_keeps_links_that_stay_inside() {
        // The shape a real Adoptium JDK has: a license file linked up and over.
        let dir = tempfile::tempdir().expect("tempdir");
        let archive = dir.path().join("jdk.tar.gz");
        write_tar_with_links(
            &archive,
            &[("LICENSE", b"terms"), ("legal/jdk.jlink/NOTICE", b"notice")],
            &[
                (
                    "legal/jdk.jlink/ADDITIONAL_LICENSE_INFO",
                    "../../LICENSE",
                    false,
                ),
                ("LICENSE_ALIAS", "LICENSE", true),
            ],
        )
        .expect("tar");

        let out = dir.path().join("out");
        extract_tar_gz(&archive, &out, DEFAULT_SIZE_CAP)
            .expect("links inside the destination must be allowed");

        let link = out.join("legal/jdk.jlink/ADDITIONAL_LICENSE_INFO");
        assert!(
            std::fs::symlink_metadata(&link)
                .expect("lstat")
                .file_type()
                .is_symlink(),
            "the link must stay a link, not be followed during extraction"
        );
        assert_eq!(
            std::fs::read_to_string(&link).expect("read through the link"),
            "terms"
        );

        assert_eq!(
            std::fs::read_to_string(out.join("LICENSE_ALIAS")).expect("hard link"),
            "terms"
        );
    }

    #[test]
    fn tar_gz_rejects_a_relative_escape() {
        let dir = tempfile::tempdir().expect("tempdir");
        let archive = dir.path().join("evil.tar.gz");
        write_tar_with_links(&archive, &[], &[("evil", "../../etc/passwd", false)]).expect("tar");

        let err = extract_tar_gz(&archive, &dir.path().join("out"), DEFAULT_SIZE_CAP).unwrap_err();
        assert!(err.summary().contains("refusing to extract link"), "{err}");
        assert!(
            err.why_text()
                .unwrap_or_default()
                .contains("leaves the destination"),
            "{err:?}"
        );
    }
}
