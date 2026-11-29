include!("style.rs");

fn main() -> Result<(), trug_include::Error> {
    style().compile();
    trug_include::include("manual.rs", b"")?;
    Ok(())
}
