//! Renders `Button`, never `Fancy`.

pub fn view() -> lib_classes::Button {
    let class = "app-main";
    let _ = class;
    lib_classes::Button
}

#[cfg(test)]
mod tests {
    fn fancy() -> lib_classes::Fancy {
        lib_classes::Fancy
    }
}
