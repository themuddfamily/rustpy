#![cfg(windows)]

/// The stack the executable's header reserves for the main thread, in bytes.
fn stack_reserve(image: &[u8]) -> u64 {
    let at = |offset: usize, len: usize| &image[offset..offset + len];
    let header = u32::from_le_bytes(at(0x3c, 4).try_into().unwrap()) as usize;
    assert_eq!(at(header, 4), b"PE\0\0", "not a Windows executable");
    let optional = header + 24;
    match u16::from_le_bytes(at(optional, 2).try_into().unwrap()) {
        // PE32+ (64-bit) and PE32 keep the reserve at the same offset, in
        // eight and four bytes.
        0x20b => u64::from_le_bytes(at(optional + 72, 8).try_into().unwrap()),
        0x10b => u64::from(u32::from_le_bytes(at(optional + 72, 4).try_into().unwrap())),
        magic => panic!("unknown optional header {magic:#x}"),
    }
}

/// The IDE is built on the main thread, and the 1 MB Windows gives it by
/// default overflowed at start-up; the other platforms give it 8 MB.
#[test]
fn main_thread_has_the_stack_the_other_platforms_give_it() {
    let image = std::fs::read(env!("CARGO_BIN_EXE_rustpy")).unwrap();
    assert_eq!(stack_reserve(&image), 8 * 1024 * 1024);
}
