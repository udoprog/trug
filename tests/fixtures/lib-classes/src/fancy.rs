use crate::class;

pub struct Fancy;

pub fn fancy() -> [&'static str; 2] {
    [class::FANCY, class::BUILT]
}
