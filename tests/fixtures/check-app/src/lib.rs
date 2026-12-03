pub mod style;

pub fn live() -> &'static str {
    style::LIVE
}

pub fn tone(class: &mut String, tone: &str) {
    *class = format!("app-tone-{tone}");
}

pub fn typo() -> &'static str {
    let class = "app-live app-typo";
    class
}

pub fn renamed() -> &'static str {
    let class = "button";
    class
}

#[cfg(test)]
mod tests {
    const CLASS: &str = "app-dead";
}
