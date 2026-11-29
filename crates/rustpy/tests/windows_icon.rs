#![cfg(windows)]

use std::{ffi::OsStr, os::windows::ffi::OsStrExt, ptr};

#[link(name = "shell32")]
unsafe extern "system" {
    fn ExtractIconExW(
        file: *const u16,
        index: i32,
        large_icons: *mut *mut std::ffi::c_void,
        small_icons: *mut *mut std::ffi::c_void,
        count: u32,
    ) -> u32;
}

#[test]
fn executable_has_an_embedded_icon() {
    let executable: Vec<u16> = OsStr::new(env!("CARGO_BIN_EXE_rustpy"))
        .encode_wide()
        .chain([0])
        .collect();
    // SAFETY: The path is NUL-terminated. Index -1 and null output pointers request only a count.
    let groups =
        unsafe { ExtractIconExW(executable.as_ptr(), -1, ptr::null_mut(), ptr::null_mut(), 0) };
    assert_eq!(groups, 1, "expected one icon group in rustpy.exe");
}
