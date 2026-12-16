use serde::{Deserialize, Serialize};

use crate::sql::ops::fetchers::shape;

#[derive(Debug, Serialize, Deserialize)]
pub struct Shape {
    pub height: usize,
    pub width: usize,
}

impl From<shape::Shape> for Shape {
    fn from(value: shape::Shape) -> Self {
        Self {
            height: value.height(),
            width: value.width(),
        }
    }
}
