//! Atomic owner-only Windows creation. Reuse the existing windows-sys bindings.
use std::{
    ffi::c_void,
    fs::File,
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::Path,
    ptr,
};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, *},
    Storage::FileSystem::*,
    System::Threading::*,
};

struct Local(*mut c_void);
impl Drop for Local {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}
fn wide(path: &Path) -> io::Result<Vec<u16>> {
    let mut text: Vec<_> = path.as_os_str().encode_wide().collect();
    if text.contains(&0) {
        return Err(io::Error::other("NUL in private path"));
    }
    text.push(0);
    Ok(text)
}
fn fail() -> io::Error {
    io::Error::last_os_error()
}
fn descriptor() -> io::Result<Local> {
    unsafe {
        let mut raw = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) == 0 {
            return Err(fail());
        }
        let token = File::from_raw_handle(raw);
        let mut length = 0;
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            ptr::null_mut(),
            0,
            &mut length,
        );
        let mut data = vec![0usize; (length as usize).div_ceil(size_of::<usize>())];
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            data.as_mut_ptr().cast(),
            length,
            &mut length,
        ) == 0
        {
            return Err(fail());
        }
        let user = &*(data.as_ptr().cast::<TOKEN_USER>());
        let mut raw_sid = ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut raw_sid) == 0 {
            return Err(fail());
        }
        let sid = Local(raw_sid.cast());
        let mut count = 0;
        while *raw_sid.add(count) != 0 {
            count += 1;
        }
        let sid_text = String::from_utf16(std::slice::from_raw_parts(raw_sid, count))
            .map_err(io::Error::other)?;
        // Inherit only this user's ACE into SQLite/browser-created children. The DACL itself
        // is protected, so a permissive parent can never add another principal.
        let sddl = wide(Path::new(&format!(
            "O:{sid_text}D:P(A;OICI;FA;;;{sid_text})"
        )))?;
        let mut sd = ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            ptr::null_mut(),
        ) == 0
        {
            return Err(fail());
        }
        drop(sid);
        Ok(Local(sd))
    }
}
fn attributes(sd: &Local) -> SECURITY_ATTRIBUTES {
    SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: 0,
    }
}
fn verify(file: &File) -> io::Result<()> {
    unsafe {
        let expected = descriptor()?;
        let (mut owner, mut dacl, mut raw) = (ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
        let result = GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut dacl,
            ptr::null_mut(),
            &mut raw,
        );
        if result != 0 {
            return Err(io::Error::from_raw_os_error(result as i32));
        }
        let actual = Local(raw);
        let (mut expected_owner, mut defaulted, mut control, mut revision) =
            (ptr::null_mut(), 0, 0, 0);
        if GetSecurityDescriptorOwner(expected.0, &mut expected_owner, &mut defaulted) == 0
            || GetSecurityDescriptorControl(actual.0, &mut control, &mut revision) == 0
        {
            return Err(fail());
        }
        if owner.is_null()
            || dacl.is_null()
            || control & SE_DACL_PROTECTED == 0
            || EqualSid(owner, expected_owner) == 0
            || (*dacl).AceCount != 1
        {
            return Err(io::Error::other(
                "Private path requires a protected owner-only DACL",
            ));
        }
        let mut raw_ace = ptr::null_mut();
        if GetAce(dacl, 0, &mut raw_ace) == 0 {
            return Err(fail());
        }
        let ace = &*(raw_ace.cast::<ACCESS_ALLOWED_ACE>());
        if ace.Header.AceType != 0 // ACCESS_ALLOWED_ACE_TYPE (winnt.h)
            || ace.Header.AceFlags & INHERITED_ACE as u8 != 0
            || ace.Mask != FILE_ALL_ACCESS
            || EqualSid(
                (&ace.SidStart as *const u32).cast_mut().cast(),
                expected_owner,
            ) == 0
        {
            return Err(io::Error::other(
                "Private path grants access beyond its owner",
            ));
        }
        if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::other("Private path cannot be a reparse point"));
        }
        Ok(())
    }
}
fn open(path: &Path, access: u32, disposition: u32) -> io::Result<File> {
    let path = wide(path)?;
    let sd = descriptor()?;
    let attrs = attributes(&sd);
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            access | READ_CONTROL | FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            &attrs,
            disposition,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(fail());
    }
    let file = unsafe { File::from_raw_handle(handle) };
    verify(&file)?;
    Ok(file)
}
pub fn private_mode(path: &Path) -> bool {
    open(path, 0, OPEN_EXISTING).is_ok()
}
pub fn private_dir(path: &Path) -> io::Result<()> {
    if !path.try_exists()? {
        if let Some(parent) = path.parent().filter(|p| !p.exists()) {
            private_dir(parent)?;
        }
        let sd = descriptor()?;
        let attrs = attributes(&sd);
        if unsafe { CreateDirectoryW(wide(path)?.as_ptr(), &attrs) } == 0
            && io::Error::last_os_error().raw_os_error() != Some(ERROR_ALREADY_EXISTS as i32)
        {
            return Err(fail());
        }
    }
    let file = open(path, 0, OPEN_EXISTING)?;
    if !file.metadata()?.is_dir() {
        return Err(io::Error::other("Expected private directory"));
    }
    Ok(())
}
#[derive(Default)]
pub struct Options {
    read: bool,
    write: bool,
    append: bool,
    create: bool,
    create_new: bool,
    truncate: bool,
}
impl Options {
    pub fn read(&mut self, v: bool) -> &mut Self {
        self.read = v;
        self
    }
    pub fn write(&mut self, v: bool) -> &mut Self {
        self.write = v;
        self
    }
    pub fn append(&mut self, v: bool) -> &mut Self {
        self.append = v;
        self
    }
    pub fn create(&mut self, v: bool) -> &mut Self {
        self.create = v;
        self
    }
    pub fn create_new(&mut self, v: bool) -> &mut Self {
        self.create_new = v;
        self
    }
    pub fn truncate(&mut self, v: bool) -> &mut Self {
        self.truncate = v;
        self
    }
    pub fn open(&self, path: impl AsRef<Path>) -> io::Result<File> {
        let access = if self.read { GENERIC_READ } else { 0 }
            | if self.append {
                FILE_APPEND_DATA
            } else if self.write {
                GENERIC_WRITE
            } else {
                0
            };
        // Never truncate before verification of an existing object's ACL and reparse status.
        let file = open(
            path.as_ref(),
            access,
            if self.create_new {
                CREATE_NEW
            } else if self.create {
                OPEN_ALWAYS
            } else {
                OPEN_EXISTING
            },
        )?;
        if self.truncate {
            file.set_len(0)?;
        }
        Ok(file)
    }
}
