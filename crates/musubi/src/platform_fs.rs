//! Qualified platform primitives shared by hostile local-file readers.

use std::{fs, fs::OpenOptions};

use iroha_data_model::name::Name;

#[cfg(unix)]
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};

#[cfg(all(
    target_os = "android",
    not(any(
        target_arch = "aarch64",
        target_arch = "arm",
        target_arch = "riscv64",
        target_arch = "x86",
        target_arch = "x86_64"
    ))
))]
compile_error!("Musubi file reads are not qualified for this Android architecture");

#[cfg(all(
    unix,
    not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))
))]
compile_error!("Musubi file reads are not qualified for this Unix target");

#[cfg(all(target_os = "android", target_arch = "riscv64"))]
const NO_FOLLOW_FLAG: i32 = 0x400000;

#[cfg(all(
    target_os = "android",
    any(target_arch = "aarch64", target_arch = "arm")
))]
const NO_FOLLOW_FLAG: i32 = 0x8000;

#[cfg(all(
    target_os = "android",
    any(target_arch = "x86", target_arch = "x86_64")
))]
const NO_FOLLOW_FLAG: i32 = 0x20000;

#[cfg(all(
    target_os = "linux",
    any(
        target_arch = "aarch64",
        target_arch = "arm",
        target_arch = "m68k",
        target_arch = "powerpc",
        target_arch = "powerpc64"
    )
))]
const NO_FOLLOW_FLAG: i32 = 0x8000;

#[cfg(all(
    target_os = "linux",
    not(any(
        target_arch = "aarch64",
        target_arch = "arm",
        target_arch = "m68k",
        target_arch = "powerpc",
        target_arch = "powerpc64"
    ))
))]
const NO_FOLLOW_FLAG: i32 = 0x20000;

#[cfg(all(
    unix,
    not(any(target_os = "linux", target_os = "android")),
    any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    )
))]
const NO_FOLLOW_FLAG: i32 = 0x100;

#[cfg(all(
    target_os = "linux",
    any(
        target_arch = "mips",
        target_arch = "mips32r6",
        target_arch = "mips64",
        target_arch = "mips64r6"
    )
))]
const NONBLOCKING_FLAG: i32 = 0x80;

#[cfg(all(
    target_os = "linux",
    any(target_arch = "sparc", target_arch = "sparc64")
))]
const NONBLOCKING_FLAG: i32 = 0x4000;

#[cfg(any(
    target_os = "android",
    all(
        target_os = "linux",
        not(any(
            target_arch = "mips",
            target_arch = "mips32r6",
            target_arch = "mips64",
            target_arch = "mips64r6",
            target_arch = "sparc",
            target_arch = "sparc64"
        ))
    )
))]
const NONBLOCKING_FLAG: i32 = 0x800;

#[cfg(all(
    unix,
    not(any(target_os = "linux", target_os = "android")),
    any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    )
))]
const NONBLOCKING_FLAG: i32 = 0x4;

/// Secure descriptor-open flags on qualified Unix targets.
#[cfg(unix)]
pub(crate) const SECURE_OPEN_FLAGS: Option<i32> = Some(NO_FOLLOW_FLAG | NONBLOCKING_FLAG);

/// No qualified secure descriptor-open flags exist on non-Unix targets.
#[cfg(not(unix))]
pub(crate) const SECURE_OPEN_FLAGS: Option<i32> = None;

/// Apply only the qualified no-follow descriptor flag.
pub(crate) fn set_no_follow(options: &mut OpenOptions) {
    #[cfg(unix)]
    options.custom_flags(NO_FOLLOW_FLAG);
    #[cfg(not(unix))]
    let _ = options;
}

/// Apply the qualified no-follow and nonblocking descriptor flags.
pub(crate) fn set_no_follow_nonblocking(options: &mut OpenOptions) {
    #[cfg(unix)]
    options.custom_flags(NO_FOLLOW_FLAG | NONBLOCKING_FLAG);
    #[cfg(not(unix))]
    let _ = options;
}

/// Return whether metadata names a singly linked inode.
pub(crate) fn metadata_has_one_hard_link(metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        metadata.nlink() == 1
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        false
    }
}

/// Return whether metadata names a symlink or an unqualified reparse target.
pub(crate) fn metadata_is_link_or_reparse(metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        metadata.file_type().is_symlink()
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        true
    }
}

/// Return whether a character can alter the displayed direction of a path.
pub(crate) const fn is_bidi_control(character: char) -> bool {
    matches!(
        character,
        '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
    )
}

/// Return whether a component aliases a reserved Windows device name.
pub(crate) fn is_reserved_windows_component(component: &str) -> bool {
    let basename = component.split('.').next().unwrap_or(component);
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "CLOCK$"]
        .iter()
        .any(|reserved| basename.eq_ignore_ascii_case(reserved))
    {
        return true;
    }
    if let (Some(prefix), Some(suffix)) = (basename.get(..3), basename.get(3..)) {
        let numbered = prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT");
        let digit = suffix.len() == 1 && matches!(suffix.as_bytes()[0], b'1'..=b'9');
        return numbered && (digit || matches!(suffix, "¹" | "²" | "³"));
    }
    false
}

/// Normalize a portable path component while preserving allowed separators.
pub(crate) fn normalize_portable_component(component: &str) -> Result<String, ()> {
    let mut output = String::with_capacity(component.len());
    let mut segment = String::new();
    let flush = |segment: &mut String, output: &mut String| -> Result<(), ()> {
        if segment.is_empty() {
            return Ok(());
        }
        let normalized = component_name(segment)?;
        output.push_str(normalized.as_ref());
        segment.clear();
        Ok(())
    };
    for character in component.chars() {
        if matches!(character, '@' | '#' | '$') || character.is_whitespace() {
            flush(&mut segment, &mut output)?;
            output.push(character);
        } else {
            segment.push(character);
        }
    }
    flush(&mut segment, &mut output)?;
    Ok(output)
}

fn component_name(segment: &str) -> Result<Name, ()> {
    segment.parse().map_err(|_| ())
}

/// Compare every stable file field used by bounded single-link readers.
pub(crate) fn same_single_link_file_snapshot(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        left.dev() == right.dev()
            && left.ino() == right.ino()
            && left.file_type() == right.file_type()
            && left.len() == right.len()
            && left.mtime() == right.mtime()
            && left.mtime_nsec() == right.mtime_nsec()
            && left.ctime() == right.ctime()
            && left.ctime_nsec() == right.ctime_nsec()
            && metadata_has_one_hard_link(left)
            && metadata_has_one_hard_link(right)
    }
    #[cfg(not(unix))]
    {
        let _ = (left, right);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_component_policy_covers_display_and_device_hazards() {
        assert!(is_bidi_control('\u{202e}'));
        assert!(!is_bidi_control('a'));
        assert!(is_reserved_windows_component("con.txt"));
        assert!(is_reserved_windows_component("LPT³"));
        assert!(!is_reserved_windows_component("console"));
        assert_eq!(
            normalize_portable_component("alpha @ beta"),
            Ok("alpha @ beta".into())
        );
    }

    #[cfg(unix)]
    #[test]
    fn stable_regular_file_metadata_is_single_link_and_self_equal() {
        let directory = tempfile::tempdir().expect("temporary metadata root");
        let path = directory.path().join("entry");
        fs::write(&path, b"musubi").expect("write metadata fixture");
        let metadata = fs::symlink_metadata(path).expect("read fixture metadata");

        assert!(metadata_has_one_hard_link(&metadata));
        assert!(!metadata_is_link_or_reparse(&metadata));
        assert!(same_single_link_file_snapshot(&metadata, &metadata));
    }
}
