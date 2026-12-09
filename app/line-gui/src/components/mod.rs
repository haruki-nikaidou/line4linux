//! Components shared by several views. Colours come only from [`crate::theme::ActiveTokens`],
//! text only from [`crate::strings`].

mod avatar;
pub mod device;
mod empty_state;
mod not_sealed_badge;

pub use avatar::avatar;
pub use empty_state::empty_state;
pub use not_sealed_badge::not_sealed_badge;
