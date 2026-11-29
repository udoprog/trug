//! A module with no dependencies that uses ABI 1.1: includes `include.txt` for
//! the app's build as `include.txt`, and writes `included.txt` to dist.

#[link(wasm_import_module = "trug")]
unsafe extern "C" {
    fn read(path_ptr: *const u8, path_len: usize) -> i64;
    fn write(path_ptr: *const u8, path_len: usize, data_ptr: *const u8, data_len: usize) -> i32;
    fn include(path_ptr: *const u8, path_len: usize, data_ptr: *const u8, data_len: usize)
    -> i32;
}

#[unsafe(no_mangle)]
pub extern "C" fn trug_abi() -> i32 {
    // ABI 1.1, as `(major << 16) | minor`.
    (1 << 16) | 1
}

#[unsafe(no_mangle)]
pub extern "C" fn trug_alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(len);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

#[unsafe(no_mangle)]
pub extern "C" fn trug_run(_: *const u8, _: usize) -> i32 {
    let path = b"include.txt";
    let reply = unsafe { read(path.as_ptr(), path.len()) };
    if reply < 0 {
        return 1;
    }
    let (ptr, len) = ((reply >> 32) as usize as *const u8, (reply & 0xffff_ffff) as usize);
    let code = unsafe { include(path.as_ptr(), path.len(), ptr, len) };
    if code != 0 {
        return code;
    }
    let path = b"included.txt";
    let data = b"yes";
    unsafe { write(path.as_ptr(), path.len(), data.as_ptr(), data.len()) }
}
