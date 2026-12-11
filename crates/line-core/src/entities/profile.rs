//! Our own profile entity.

use serde::{Deserialize, Serialize};

use crate::objects::id::Mid;

/// Subset of our own `Profile`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Profile {
    /// Our mid.
    pub mid: Mid,
    /// `displayName`.
    pub display_name: String,
    /// `statusMessage`.
    pub status_message: Option<String>,
    /// `picturePath`.
    pub picture_path: Option<String>,
    /// `regionCode` (e.g. `"JP"`); the country of the ShopService `Locale`.
    pub region_code: Option<String>,
}
