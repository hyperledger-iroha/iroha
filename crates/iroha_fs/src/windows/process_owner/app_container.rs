//! Per-launch AppContainer profile and creation-time security capabilities.

use std::{ffi::OsString, io, os::windows::ffi::OsStringExt as _, path::PathBuf, ptr};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Globalization::lstrlenW,
    Security::{
        Authorization::ConvertSidToStringSidW,
        Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
        FreeSid,
        Isolation::{
            CreateAppContainerProfile, DeleteAppContainerProfile, GetAppContainerFolderPath,
        },
        SECURITY_CAPABILITIES,
    },
    System::Com::CoTaskMemFree,
};

/// Only successful exclusive creation confers authority to remove a profile.
#[derive(Debug)]
pub(super) struct Profile(Vec<u16>);

/// The SID is needed only while creating the process. It never enters the reaper.
pub(super) struct Sandbox {
    pub(super) capabilities: SECURITY_CAPABILITIES,
}

pub(super) fn create() -> io::Result<(Profile, Sandbox)> {
    let mut nonce = [0_u8; 16];
    // SAFETY: initialized storage covers exactly the requested random byte count.
    let status = unsafe {
        BCryptGenRandom(
            ptr::null_mut(),
            nonce.as_mut_ptr(),
            16,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        return Err(io::Error::other(format!(
            "AppContainer nonce failed: {status:#x}"
        )));
    }
    let name = format!("Iroha.Worker.{:032x}\0", u128::from_le_bytes(nonce))
        .encode_utf16()
        .collect::<Vec<_>>();
    let mut sid = ptr::null_mut();
    // SAFETY: terminated strings remain live throughout the call. No capabilities
    // are requested. In particular, an existing profile is never opened or reused.
    let status = unsafe {
        CreateAppContainerProfile(
            name.as_ptr(),
            name.as_ptr(),
            name.as_ptr(),
            ptr::null(),
            0,
            &raw mut sid,
        )
    };
    if status != 0 {
        return Err(io::Error::other(format!(
            "AppContainer creation failed: {status:#x}"
        )));
    }
    let profile = Profile(name);
    if sid.is_null() {
        return Err(io::Error::other("AppContainer returned no SID"));
    }
    Ok((
        profile,
        Sandbox {
            capabilities: SECURITY_CAPABILITIES {
                AppContainerSid: sid,
                Capabilities: ptr::null_mut(),
                CapabilityCount: 0,
                Reserved: 0,
            },
        },
    ))
}

impl Sandbox {
    pub(super) fn directory(&self) -> io::Result<PathBuf> {
        let mut text = ptr::null_mut();
        // SAFETY: this SID remains owned until the native attribute list is destroyed.
        if unsafe { ConvertSidToStringSidW(self.capabilities.AppContainerSid, &raw mut text) } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut folder = ptr::null_mut();
        // SAFETY: the converted SID is terminated and allocated by LocalAlloc.
        let status = unsafe { GetAppContainerFolderPath(text, &raw mut folder) };
        unsafe { LocalFree(text.cast()) };
        if status != 0 || folder.is_null() {
            return Err(io::Error::other(format!(
                "AppContainer folder lookup failed: {status:#x}"
            )));
        }
        // SAFETY: success transfers one NUL-terminated task-allocator string.
        let path = unsafe {
            let units = std::slice::from_raw_parts(folder, lstrlenW(folder) as usize);
            let path = PathBuf::from(OsString::from_wide(units));
            CoTaskMemFree(folder.cast());
            path
        };
        if !path.is_absolute() {
            return Err(io::Error::other("invalid AppContainer directory"));
        }
        Ok(path)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        // SAFETY: the profile API allocated this SID; we are its only owner.
        unsafe { FreeSid(self.capabilities.AppContainerSid) };
    }
}

impl Profile {
    fn remove(&mut self) -> io::Result<()> {
        self.remove_with(|name| {
            // SAFETY: the terminated name belongs exclusively to this launch.
            unsafe { DeleteAppContainerProfile(name.as_ptr()) }
        })
    }

    fn remove_with(&mut self, delete: impl FnOnce(&[u16]) -> i32) -> io::Result<()> {
        if !self.0.is_empty() {
            let status = delete(&self.0);
            if status != 0 {
                return Err(io::Error::other(format!(
                    "AppContainer removal failed: {status:#x}"
                )));
            }
            self.0.clear();
        }
        Ok(())
    }
}

pub(super) fn close(profile: &mut Option<Profile>) -> io::Result<()> {
    if let Some(profile) = profile {
        profile.remove()?;
    }
    Ok(())
}

impl Drop for Profile {
    fn drop(&mut self) {
        // Covers failed process creation and retries cleanup on a failed wait.
        if self.remove().is_err() {
            std::thread::sleep(std::time::Duration::from_millis(20));
            let _ = self.remove();
        }
    }
}

#[test]
fn app_container_refused_cleanup_keeps_the_same_name_until_success() {
    let (mut profile, sandbox) = create().unwrap();
    let folder = sandbox.directory().unwrap();
    drop(sandbox);
    let original = profile.0.clone();
    assert!(profile.remove_with(|_| -1).is_err());
    assert_eq!(profile.0, original);
    assert!(folder.is_dir());
    profile.remove().unwrap();
    assert!(!folder.try_exists().unwrap());
    profile
        .remove_with(|_| panic!("profile already removed"))
        .unwrap();
}
