use lib_classes::class;

pub fn classes() -> [&'static str; 4] {
    // `lc-extra` is gated on a feature this app leaves off.
    [class::BUTTON, class::EXTRA, class::HOOK, "app-main"]
}

pub fn literal() -> &'static str {
    let class = "lc-extra";
    class
}
