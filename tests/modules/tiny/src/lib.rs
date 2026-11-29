//! A module with no dependencies: writes its input JSON to `tiny.txt`.

#[link(wasm_import_module = "trug")]
unsafe extern "C" {
    fn write(path_ptr: *const u8, path_len: usize, data_ptr: *const u8, data_len: usize) -> i32;
}

#[unsafe(no_mangle)]
pub extern "C" fn trug_abi() -> i32 {
    // ABI 1.0, as `(major << 16) | minor`.
    1 << 16
}

#[unsafe(no_mangle)]
pub extern "C" fn trug_alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(len);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

#[unsafe(no_mangle)]
pub extern "C" fn trug_run(ptr: *const u8, len: usize) -> i32 {
    let path = b"tiny.txt";
    unsafe { write(path.as_ptr(), path.len(), ptr, len) }
}
