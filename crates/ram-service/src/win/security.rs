//! Access lists, known folders, the current user and random bytes.

use std::ffi::{OsString, c_void};
use std::fs::File;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    GetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    CREATE_NEW, CreateDirectoryW, CreateFileW, FILE_ATTRIBUTE_NORMAL, MOVEFILE_DELAY_UNTIL_REBOOT,
    MoveFileExW,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_ProgramData, FOLDERID_ProgramFiles, SHGetKnownFolderPath,
};

/// Administrators own it; only they and the system may touch it.
pub(crate) const ONLY_ADMINS: &str = "O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)";
/// Users may also read, never write.
pub(crate) const FOLDER: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)";
const SYSTEM: &str = "S-1-5-18";
const ADMINISTRATORS: &str = "S-1-5-32-544";

pub(crate) fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

fn said(what: &str) -> String {
    format!("{what}: {}", io::Error::last_os_error())
}

/// A security descriptor made from its text form.
pub(crate) struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    pub fn new(sddl: &str) -> Result<Self, String> {
        let sddl = wide(sddl);
        let mut descriptor = null_mut();
        // SAFETY: the text ends in NUL; the pointer is a live local.
        let made = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        };
        if made == 0 {
            return Err(said("The access list could not be made"));
        }
        Ok(Self(descriptor))
    }

    /// Valid while `self` lives.
    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: the conversion allocated it with `LocalAlloc`.
        unsafe { LocalFree(self.0) };
    }
}

fn sid_text(sid: PSID) -> Result<String, String> {
    let mut text = null_mut();
    // SAFETY: `sid` is a valid SID from the caller; `text` is a live local.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(said("The user could not be named"));
    }
    let mut length = 0;
    // SAFETY: the text ends in NUL, so every index up to it is inside.
    while unsafe { *text.add(length) } != 0 {
        length += 1;
    }
    // SAFETY: `length` units were just read.
    let owned = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) });
    // SAFETY: allocated by the conversion with `LocalAlloc`.
    unsafe { LocalFree(text.cast()) };
    Ok(owned)
}

/// The SID of the user a token stands for.
pub(crate) fn token_user(token: HANDLE) -> Result<String, String> {
    // Larger than any TOKEN_USER with its SID, and aligned for it.
    let mut buffer = [0u64; 32];
    let mut length = 0;
    // SAFETY: the buffer and its size in bytes belong together.
    let read = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut length,
        )
    };
    if read == 0 {
        return Err(said("The user could not be read"));
    }
    // SAFETY: Windows filled the buffer with a TOKEN_USER, whose SID points
    // into the same buffer.
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    sid_text(user.User.Sid)
}

pub(crate) fn current_user() -> Result<String, String> {
    let mut token = null_mut();
    // SAFETY: the pseudo handle is always valid; `token` is a live local.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(said("The user could not be read"));
    }
    // SAFETY: just opened, and owned by nobody else.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    token_user(token.as_raw_handle())
}

/// For showing only.
pub(crate) fn account_name() -> String {
    std::env::var("USERNAME").unwrap_or_default()
}

fn owner_of(path: &Path) -> Result<String, String> {
    let path = wide(path);
    let mut owner: PSID = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: the path ends in NUL; only the owner is asked for.
    let failed = unsafe {
        GetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        )
    };
    if failed != 0 {
        return Err("The owner of a folder could not be read.".to_owned());
    }
    let text = sid_text(owner);
    // SAFETY: `owner` points into this block, which is not used again.
    unsafe { LocalFree(descriptor) };
    text
}

/// Makes a folder no normal user can write to. One that is there already must
/// be empty, an administrator's and no link: `ProgramData` lets any user make
/// folders and files.
pub(crate) fn private_folder(path: &Path) -> Result<(), String> {
    let descriptor = Descriptor::new(FOLDER)?;
    let attributes = descriptor.attributes();
    let name = wide(path);
    // SAFETY: the path ends in NUL; `attributes` and `descriptor` are alive.
    let make = || unsafe { CreateDirectoryW(name.as_ptr(), &attributes) } != 0;
    if make() {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() != Some(ERROR_ALREADY_EXISTS as i32) {
        return Err(format!("{} could not be made: {error}", path.display()));
    }
    // Made anew, so that nothing and no access list of before stays.
    check_private(path)?;
    std::fs::remove_dir(path).map_err(|_| {
        format!(
            "{} is not empty. Run suigin-service uninstall, restart Windows, then try again.",
            path.display()
        )
    })?;
    if make() {
        Ok(())
    } else {
        Err(said("A protected folder could not be made"))
    }
}

pub(crate) fn check_private(path: &Path) -> Result<(), String> {
    const REPARSE_POINT: u32 = 0x400;
    let found = std::fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    let owner = owner_of(path)?;
    let ours = found.is_dir()
        && found.file_attributes() & REPARSE_POINT == 0
        && (owner == SYSTEM || owner == ADMINISTRATORS);
    if ours {
        return Ok(());
    }
    Err(format!(
        "{} was not made by an administrator. Look at it and remove it first.",
        path.display()
    ))
}

/// A new file only administrators and the system can read.
pub(crate) fn private_file(path: &Path) -> Result<File, String> {
    remove(path)?;
    create_with(path, ONLY_ADMINS)
}

pub(crate) fn create_with(path: &Path, sddl: &str) -> Result<File, String> {
    let descriptor = Descriptor::new(sddl)?;
    let attributes = descriptor.attributes();
    let name = wide(path);
    // SAFETY: the path ends in NUL; `attributes` and `descriptor` are alive.
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_WRITE,
            0,
            &attributes,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(said("A protected file could not be made"));
    }
    // SAFETY: just created, and owned by nobody else.
    Ok(unsafe { File::from_raw_handle(handle) })
}

/// Removes a file. One that is in use goes at the next start of Windows.
pub(crate) fn remove(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => {
            let name = wide(path);
            // SAFETY: the path ends in NUL; no new name means delete.
            let later = unsafe { MoveFileExW(name.as_ptr(), null(), MOVEFILE_DELAY_UNTIL_REBOOT) };
            if later == 0 {
                return Err(format!("{} could not be removed: {error}", path.display()));
            }
            println!("{} goes when Windows restarts.", path.display());
            Ok(())
        }
    }
}

/// Removes a folder only when nothing is in it.
pub(crate) fn remove_folder(path: &Path) {
    if std::fs::remove_dir(path).is_err() && path.exists() {
        let name = wide(path);
        // After the files in it that wait for the same restart. Windows only
        // removes it if it is empty by then.
        // SAFETY: the path ends in NUL; no new name means delete.
        unsafe { MoveFileExW(name.as_ptr(), null(), MOVEFILE_DELAY_UNTIL_REBOOT) };
        println!(
            "{} is not empty yet; Windows restarting clears it.",
            path.display()
        );
    }
}

pub(crate) fn random(into: &mut [u8]) -> Result<(), String> {
    // SAFETY: the pointer and length are those of the slice.
    let status = unsafe {
        BCryptGenRandom(
            null_mut(),
            into.as_mut_ptr(),
            into.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err("Windows gave no random bytes.".to_owned())
    }
}

fn known_folder(id: &windows_sys::core::GUID) -> Result<PathBuf, String> {
    let mut text = null_mut();
    // SAFETY: `id` is a live GUID and `text` a live local.
    let result = unsafe { SHGetKnownFolderPath(id, 0, null_mut(), &mut text) };
    let path = (result >= 0).then(|| {
        let mut length = 0;
        // SAFETY: the text ends in NUL, so every index up to it is inside.
        while unsafe { *text.add(length) } != 0 {
            length += 1;
        }
        // SAFETY: `length` units were just read.
        let units = unsafe { std::slice::from_raw_parts(text, length) };
        PathBuf::from(OsString::from_wide(units))
    });
    // SAFETY: the call's buffer is freed whether it succeeded or not.
    unsafe { CoTaskMemFree(text.cast::<c_void>()) };
    path.ok_or_else(|| "Windows did not say where a system folder is.".to_owned())
}

pub(crate) fn program_files() -> Result<PathBuf, String> {
    known_folder(&FOLDERID_ProgramFiles)
}

pub(crate) fn program_data() -> Result<PathBuf, String> {
    known_folder(&FOLDERID_ProgramData)
}
