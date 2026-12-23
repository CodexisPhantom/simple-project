//! What can keep the launcher from opening its window. Everything after that is a
//! [`Trouble`](crate::ui::Trouble) in the window.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("I do not understand these arguments")]
    Arguments,
    #[error("the window does not open: {0}")]
    Window(#[from] slint::PlatformError),
}
