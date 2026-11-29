use trug_module::{Context, Input};

fn run(input: Input, ctx: &mut Context) -> Result<(), String> {
    let greeting = input.config["greeting"].as_str().ok_or("config.greeting is missing")?;
    let name = ctx.read_to_string("name.txt")?;
    let entries = ctx.list("")?;
    if let Err(error) = ctx.read("secret.txt") {
        ctx.warn(&error.to_string());
    }
    let user = ctx.env("HELLO_USER")?.unwrap_or_default();
    let names: Vec<_> = entries.iter().map(|e| e.name.as_str()).collect();
    ctx.write(
        "hello.txt",
        format!("{greeting}, {}! {user} {}", name.trim(), names.join(",")),
    )?;
    Ok(())
}

trug_module::export!(run);
