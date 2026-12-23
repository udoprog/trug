//! `export!` in a crate with strict lints on unsafe code.

#![deny(
    unsafe_op_in_unsafe_fn,
    clippy::missing_safety_doc,
    clippy::undocumented_unsafe_blocks
)]

use trug_module::{ABI, Context, Input};

fn run(_: Input, _: &mut Context) -> Result<(), String> {
    Ok(())
}

trug_module::export!(run);

#[test]
fn exports_run_the_module() {
    assert_eq!(trug_abi(), ABI.encode());
    // SAFETY: a length of 0 passes no buffer.
    let code = unsafe { trug_run(0, 0) };
    // No bytes are not valid input JSON.
    assert_eq!(code, 1);
}
